use anyhow::{bail, Context, Result};
use aws_credential_types::provider::ProvideCredentials;
use colored::Colorize;
use s3::creds::Credentials;
use s3::Region;
use serde::Serialize;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::Semaphore;

use crate::config::RvcConfig;
use crate::lock::RvcLock;
use crate::remote::{
    self, cache_rel_file, cache_rel_manifest, has_etag, parse_s3_url, resolve_cache_files,
    s3_key, write_etag, CacheFile,
};

/// Resolved remote configuration.
struct RemoteConfig {
    bucket_name: String,
    prefix: String,
    bucket: Box<s3::Bucket>,
}

#[derive(Default, Clone)]
struct DisplayEntry {
    paths: Vec<String>,
    roles: Vec<String>,
    top_level: bool,
    size_hints: Vec<u64>,
}

type DisplayMap = HashMap<String, DisplayEntry>;

#[derive(Debug, Clone)]
struct Selector {
    step: String,
    kind: Option<&'static str>,
    name: Option<String>,
}

fn parse_selectors(tokens: &[String]) -> Result<Vec<Selector>> {
    let mut selectors = Vec::new();
    for token in tokens {
        let parts: Vec<&str> = token.split('.').collect();
        let selector = match parts.as_slice() {
            [step] => Selector {
                step: (*step).to_string(),
                kind: None,
                name: None,
            },
            [step, kind] if *kind == "input" || *kind == "output" => Selector {
                step: (*step).to_string(),
                kind: Some(if *kind == "input" { "input" } else { "output" }),
                name: None,
            },
            [step, kind, name] if *kind == "input" || *kind == "output" => Selector {
                step: (*step).to_string(),
                kind: Some(if *kind == "input" { "input" } else { "output" }),
                name: Some((*name).to_string()),
            },
            _ => {
                bail!(
                    "Invalid selector '{}'. Use one of: step, step.input, step.output, step.input.NAME, step.output.NAME",
                    token
                )
            }
        };
        selectors.push(selector);
    }
    Ok(selectors)
}

fn selector_matches(selector: &Selector, step: &str, kind: &str, name: &str) -> bool {
    if selector.step != step {
        return false;
    }
    if let Some(k) = selector.kind {
        if k != kind {
            return false;
        }
    }
    if let Some(n) = &selector.name {
        if n != name {
            return false;
        }
    }
    true
}

fn selected_hashes(lock: &RvcLock, selectors: &[Selector]) -> BTreeSet<String> {
    let mut hashes = BTreeSet::new();
    for (step_name, step_lock) in &lock.steps {
        for (name, file_lock) in &step_lock.outputs {
            let matched = selectors.is_empty()
                || selectors
                    .iter()
                    .any(|s| selector_matches(s, step_name, "output", name));
            if matched {
                hashes.insert(file_lock.hash.clone());
            }
        }
        for (name, file_lock) in &step_lock.inputs {
            let matched = selectors.is_empty()
                || selectors
                    .iter()
                    .any(|s| selector_matches(s, step_name, "input", name));
            if matched {
                hashes.insert(file_lock.hash.clone());
            }
        }
    }
    hashes
}

fn ignored_persist_hashes(
    lock: &RvcLock,
    selectors: &[Selector],
) -> HashSet<String> {
    let mut ignored = HashSet::new();

    for (step_name, step_lock) in &lock.steps {
        for (name, file_lock) in &step_lock.outputs {
            let matched = selectors.is_empty()
                || selectors
                    .iter()
                    .any(|s| selector_matches(s, step_name, "output", name));
            if !matched {
                continue;
            }

            if file_lock.is_persist() {
                ignored.insert(file_lock.hash.clone());
            }
        }
    }

    ignored
}


/// Build an S3 Bucket client from config + CLI overrides.
async fn create_remote(
    config: &RvcConfig,
    cli_remote: &Option<String>,
    cli_endpoint: &Option<String>,
) -> Result<RemoteConfig> {
    let remote_url = cli_remote
        .as_deref()
        .or(config.settings.remote.as_deref())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "No remote configured. Add to rvc.yaml:\n  \
                 settings:\n    remote: s3://bucket/prefix\n  \
                 Or pass --remote s3://bucket/prefix"
            )
        })?;

    let (bucket_name, prefix) = parse_s3_url(remote_url)?;

    let sdk_config = aws_config::from_env().load().await;

    let provider = sdk_config.credentials_provider().ok_or_else(|| {
        anyhow::anyhow!(
            "No AWS credentials provider available from AWS configuration resolution"
        )
    })?;

    let resolved = provider
        .provide_credentials()
        .await
        .map_err(|e| anyhow::anyhow!("Failed to resolve AWS credentials: {}", e))?;

    let credentials = Credentials::new(
        Some(resolved.access_key_id()),
        Some(resolved.secret_access_key()),
        None,
        resolved.session_token(),
        None,
    )
    .map_err(|e| anyhow::anyhow!("Failed to build S3 credentials: {}", e))?;

    let endpoint = cli_endpoint
        .as_deref()
        .or(config.settings.endpoint.as_deref())
        .or_else(|| sdk_config.endpoint_url());

    let region_name = config
        .settings
        .region
        .as_deref()
        .map(str::to_string)
        .or_else(|| sdk_config.region().map(|r| r.as_ref().to_string()))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "No AWS region resolved. Set settings.region in rvc.yaml or configure a default region in AWS configuration."
            )
        })?;

    let region = if let Some(ep) = endpoint {
        Region::Custom {
            region: region_name.clone(),
            endpoint: ep.to_string(),
        }
    } else {
        region_name
            .parse()
            .map_err(|e| anyhow::anyhow!("Invalid AWS region '{}': {}", region_name, e))?
    };

    let bucket = s3::Bucket::new(&bucket_name, region, credentials)
        .map_err(|e| anyhow::anyhow!("Failed to create S3 client: {}", e))?;

    let bucket = if endpoint.is_some() {
        bucket.with_path_style()
    } else {
        bucket
    };

    Ok(RemoteConfig {
        bucket_name,
        prefix,
        bucket,
    })
}

fn remote_display(rc: &RemoteConfig) -> String {
    format!(
        "s3://{}{}",
        rc.bucket_name,
        if rc.prefix.is_empty() {
            String::new()
        } else {
            format!("/{}", rc.prefix)
        }
    )
}

/// Verify that the bucket is reachable and the credentials work.
/// Uses a lightweight list with a prefix that won't match anything.
async fn verify_bucket_access(rc: &RemoteConfig) -> Result<()> {
    let probe_prefix = format!(
        "{}__rvc_probe__",
        if rc.prefix.is_empty() {
            String::new()
        } else {
            format!("{}/", rc.prefix)
        }
    );

    match rc.bucket.list(probe_prefix, Some("/".to_string())).await {
        Ok(_) => Ok(()),
        Err(e) => {
            let msg = e.to_string();
            let hint = if msg.contains("404")
                || msg.contains("NoSuchBucket")
                || msg.contains("missing field")
            {
                format!(
                    "Bucket '{}' not found. Check that it exists and the region is correct.\n  \
                     Current region: {}",
                    rc.bucket_name,
                    rc.bucket.region(),
                )
            } else if msg.contains("403")
                || msg.contains("AccessDenied")
                || msg.contains("Forbidden")
            {
                format!(
                    "Access denied to bucket '{}'. Check your AWS credentials and bucket permissions.",
                    rc.bucket_name
                )
            } else if msg.contains("could not be resolved")
                || msg.contains("dns")
                || msg.contains("connect")
            {
                format!(
                    "Cannot reach S3 endpoint. Check your network and endpoint configuration.\n  \
                     Bucket: {}, Region: {}",
                    rc.bucket_name,
                    rc.bucket.region(),
                )
            } else {
                format!(
                    "Cannot access bucket '{}': {}\n  Region: {}",
                    rc.bucket_name,
                    msg,
                    rc.bucket.region(),
                )
            };
            bail!("{}", hint)
        }
    }
}

/// Print S3 connection details when verbose is enabled.
fn print_connection_info(rc: &RemoteConfig) {
    println!("{}", "S3 connection:".dimmed());
    println!("  {} {}", "Bucket:".dimmed(), rc.bucket_name);
    if !rc.prefix.is_empty() {
        println!("  {} {}", "Prefix:".dimmed(), rc.prefix);
    }
    println!("  {} {}", "Region:".dimmed(), rc.bucket.region());
    let endpoint = format!("{}://{}", rc.bucket.scheme(), rc.bucket.path_style_host());
    println!("  {} {}", "Endpoint:".dimmed(), endpoint);
}

/// Run `rvc push`: upload cache files for the current lock to remote storage.
pub async fn run_push(
    config_path: &str,
    lock_path: &Path,
    base_dir: &Path,
    dry_run: bool,
    verbose: bool,
    steps: &[String],
    jobs: usize,
    force: bool,
) -> Result<()> {
    let config = RvcConfig::load(Path::new(config_path))
        .with_context(|| format!("Failed to load {}", config_path))?;

    let lock = RvcLock::load(lock_path).with_context(|| "Failed to load rvc.lock")?;
    if lock.steps.is_empty() {
        bail!("rvc.lock is empty — run the pipeline first");
    }

    let remote = create_remote(&config, &None, &None).await?;

    if verbose {
        print_connection_info(&remote);
    }

    let selectors = parse_selectors(steps)?;
    let mut hashes = selected_hashes(&lock, &selectors);
    if !steps.is_empty() && hashes.is_empty() {
        bail!("No artifacts match selector(s): {}", steps.join(", "));
    }
    let ignored_hashes = ignored_persist_hashes(&lock, &selectors);
    hashes.retain(|h| !ignored_hashes.contains(h));

    let cache_dir = base_dir.join(".rvc").join("cache");
    let ref_map = build_display_map(&lock, &selectors, &cache_dir);

    let cache_files =
        resolve_cache_files(&hashes, &cache_dir).with_context(|| "Failed to resolve cache files")?;

    if verbose {
        println!(
            "\n{} {} hash(es) from lock, {} cache file(s) resolved",
            "Files:".dimmed(),
            hashes.len(),
            cache_files.len()
        );
    }

    // Check all files exist locally
    let missing: Vec<&CacheFile> = cache_files
        .iter()
        .filter(|f| !cache_dir.join(&f.cache_rel).exists())
        .collect();

    if !missing.is_empty() {
        let names: Vec<&str> = missing.iter().map(|f| f.cache_rel.as_str()).collect();
        bail!(
            "Cannot push: {} cache file(s) missing locally:\n  {}",
            missing.len(),
            names.join("\n  ")
        );
    }

    if cache_files.is_empty() {
        println!("{}", "Nothing to push (no cached files in lock)".yellow());
        return Ok(());
    }

    // Filter out files that already have a valid etag for this remote (unless --force)
    let mut skipped = 0usize;
    let to_push: Vec<&CacheFile> = cache_files
        .iter()
        .filter(|f| {
            if force {
                return true;
            }
            let s3_uri = format!(
                "s3://{}/{}",
                remote.bucket_name,
                s3_key(&remote.prefix, &f.cache_rel)
            );
            let already = has_etag(&cache_dir, &f.cache_rel, &s3_uri);
            if already {
                if verbose {
                    println!("  {} {} (etag match)", "skip".dimmed(), f.cache_rel);
                }
                skipped += 1;
            }
            !already
        })
        .collect();

    if to_push.is_empty() {
        println!(
            "{} ({} file(s) already pushed)",
            "Everything up to date".green(),
            cache_files.len()
        );
        return Ok(());
    }

    let display = remote_display(&remote);
    println!(
        "\nPushing {} file(s) to {}{}",
        to_push.len(),
        display.cyan(),
        if skipped > 0 {
            format!(" ({} already pushed)", skipped)
        } else {
            String::new()
        }
    );

    if dry_run {
        for f in &to_push {
            let roles = roles_text(&f.cache_rel, &ref_map);
            if !verbose && !is_top_level(&f.cache_rel, &ref_map) {
                continue;
            }
            let path = paths_text(&f.cache_rel, &ref_map);
            let key = s3_key(&remote.prefix, &f.cache_rel);
            let local = cache_dir.join(&f.cache_rel);
            let size = std::fs::metadata(&local).map(|m| m.len()).unwrap_or(0);
            let (display_size, manifest_count) = std::fs::read(&local)
                .ok()
                .map(|bytes| {
                    (
                        manifest_total_size(&f.cache_rel, &bytes, &cache_dir).unwrap_or(size),
                        manifest_file_count(&f.cache_rel, &bytes),
                    )
                })
                .unwrap_or((size, None));
            let hint = size_hint_for(&f.cache_rel, &ref_map).unwrap_or(0);
            let effective_size = std::cmp::max(display_size, hint);
            let stats = format_artifact_stats(effective_size, manifest_count);

            let s3_uri = format!("s3://{}/{}", remote.bucket_name, key);
            print_transfer_item(
                &format!("{}", "would push".dimmed()),
                &path,
                &stats,
                &roles,
                verbose,
                if verbose { Some(&s3_uri) } else { None },
                None,
            );
        }
        return Ok(());
    }

    // Verify bucket is reachable before starting transfers
    verify_bucket_access(&remote).await?;

    let semaphore = Arc::new(Semaphore::new(jobs));
    let bucket = Arc::new(remote.bucket);
    let mut handles = Vec::new();

    for file in &to_push {
        let sem = Arc::clone(&semaphore);
        let bucket = Arc::clone(&bucket);
        let local = cache_dir.join(&file.cache_rel);
        let key = s3_key(&remote.prefix, &file.cache_rel);
        let cache_rel = file.cache_rel.clone();
        let bucket_name = remote.bucket_name.clone();
        let cache_root = cache_dir.clone();
        let handle = tokio::spawn(async move {
            let _permit = sem.acquire().await.unwrap();
            let content = tokio::fs::read(&local)
                .await
                .map_err(|e| anyhow::anyhow!("Failed to read {}: {}", local.display(), e))?;

            let size = content.len() as u64;
            let manifest_count = manifest_file_count(&cache_rel, &content);
            let display_size = manifest_total_size(&cache_rel, &content, &cache_root).unwrap_or(size);

            let response = bucket
                .put_object(&key, &content)
                .await
                .map_err(|e| anyhow::anyhow!("PUT s3://{}/{}: {}", bucket_name, key, e))?;

            if response.status_code() >= 300 {
                bail!(
                    "PUT s3://{}/{}: HTTP {}",
                    bucket_name,
                    key,
                    response.status_code(),
                );
            }

            let etag = extract_etag(response.headers());
            Ok((
                cache_rel,
                key,
                etag,
                display_size,
                response.status_code(),
                manifest_count,
            ))
        });
        handles.push(handle);
    }

    let mut errors = Vec::new();
    for handle in handles {
        match handle.await.with_context(|| "Transfer task panicked")? {
            Ok((cache_rel, key, etag, size, status, manifest_count)) => {
                let s3_uri = format!("s3://{}/{}", remote.bucket_name, key);
                if !etag.is_empty() {
                    let _ = write_etag(&cache_dir, &cache_rel, &s3_uri, &etag);
                }

                let roles = roles_text(&cache_rel, &ref_map);
                if !verbose && !is_top_level(&cache_rel, &ref_map) {
                    continue;
                }

                let path = paths_text(&cache_rel, &ref_map);
                let hint = size_hint_for(&cache_rel, &ref_map).unwrap_or(0);
                let effective_size = std::cmp::max(size, hint);
                let stats = format_artifact_stats(effective_size, manifest_count);

                let meta = format!(
                    "etag: {}, HTTP {}",
                    if etag.is_empty() { "-" } else { &etag },
                    status
                );
                print_transfer_item(
                    &format!("{}", "✓".green()),
                    &path,
                    &stats,
                    &roles,
                    verbose,
                    if verbose { Some(&s3_uri) } else { None },
                    if verbose { Some(&meta) } else { None },
                );
            }
            Err(e) => {
                eprintln!("  {} {}", "✗".red(), e);
                errors.push(e.to_string());
            }
        }
    }

    if !errors.is_empty() {
        bail!(
            "Push completed with {} error(s):\n  {}",
            errors.len(),
            errors.join("\n  ")
        );
    }

    println!(
        "{} {} file(s) pushed",
        "Done.".green().bold(),
        to_push.len()
    );
    Ok(())
}

/// Run `rvc pull`: download cache files from remote storage and restore to workspace.
pub async fn run_pull(
    config_path: &str,
    lock_path: &Path,
    base_dir: &Path,
    dry_run: bool,
    verbose: bool,
    steps: &[String],
    jobs: usize,
    force: bool,
) -> Result<()> {
    let config = RvcConfig::load(Path::new(config_path))
        .with_context(|| format!("Failed to load {}", config_path))?;

    let lock = RvcLock::load(lock_path).with_context(|| "Failed to load rvc.lock")?;
    if lock.steps.is_empty() {
        bail!("rvc.lock is empty — nothing to pull");
    }

    let remote = create_remote(&config, &None, &None).await?;

    if verbose {
        print_connection_info(&remote);
    }

    let selectors = parse_selectors(steps)?;
    let mut hashes = selected_hashes(&lock, &selectors);
    if !steps.is_empty() && hashes.is_empty() {
        bail!("No artifacts match selector(s): {}", steps.join(", "));
    }
    let ignored_hashes = ignored_persist_hashes(&lock, &selectors);
    hashes.retain(|h| !ignored_hashes.contains(h));

    if hashes.is_empty() {
        println!("{}", "Nothing to pull (no cached files in lock)".yellow());
        return Ok(());
    }

    let cache_dir = base_dir.join(".rvc").join("cache");
    std::fs::create_dir_all(&cache_dir)
        .with_context(|| format!("Failed to create {}", cache_dir.display()))?;
    let ref_map = build_display_map(&lock, &selectors, &cache_dir);

    let display = remote_display(&remote);
    println!(
        "Pulling from {} ({} hash(es))",
        display.cyan(),
        hashes.len()
    );

    if dry_run {
        for hash in &hashes {
            let file_local = cache_dir.join(cache_rel_file(hash));
            let manifest_local = cache_dir.join(cache_rel_manifest(hash));
            if !force && (file_local.exists() || manifest_local.exists()) {
                if verbose {
                    println!("  {} {} (in cache)", "skip".dimmed(), cache_rel_file(hash));
                }
                continue;
            }
            let rel = cache_rel_file(hash);
            let roles = roles_text(&rel, &ref_map);
            if !verbose && !is_top_level(&rel, &ref_map) {
                continue;
            }
            let path = paths_text(&rel, &ref_map);
            let key = s3_key(&remote.prefix, &rel);
            let size_text = size_hint_for(&rel, &ref_map)
                .map(format_size)
                .or_else(|| std::fs::metadata(&cache_dir.join(&rel)).ok().map(|m| format_size(m.len())))
                .unwrap_or_else(|| "?".to_string());
            let stats = format!("({})", size_text);
            let s3_uri = format!("s3://{}/{}", remote.bucket_name, key);
            print_transfer_item(
                &format!("{}", "would pull".dimmed()),
                &path,
                &stats,
                &roles,
                verbose,
                if verbose { Some(&s3_uri) } else { None },
                None,
            );
        }
        let restored = selected_restore_preview(&lock, base_dir, &selectors);
        if !restored.is_empty() {
            println!("\nWould restore:");
            for r in &restored {
                println!("  {}", r);
            }
        }
        return Ok(());
    }

    // Verify bucket is reachable before starting transfers
    verify_bucket_access(&remote).await?;

    let bucket = Arc::new(remote.bucket);

    // Phase 1: For each hash, probe remote for file or manifest, download whichever exists.
    let phase1 = probe_and_download(
        &hashes.iter().cloned().collect::<Vec<_>>(),
        &cache_dir,
        &remote.bucket_name,
        &remote.prefix,
        &bucket,
        jobs,
        verbose,
        force,
        &ref_map,
    )
    .await?;

    // Phase 2: Parse downloaded manifests and fetch sub-files.
    let mut sub_hashes = Vec::new();
    for hash in &hashes {
        let manifest_path = cache_dir.join(cache_rel_manifest(hash));
        if manifest_path.exists() {
            let content = std::fs::read_to_string(&manifest_path)
                .with_context(|| format!("Failed to read manifest {}", manifest_path.display()))?;
            for line in content.lines() {
                if let Some(sub_hash) = line.split('\t').nth(1) {
                    if force || !cache_dir.join(cache_rel_file(sub_hash)).exists() {
                        sub_hashes.push(sub_hash.to_string());
                    }
                }
            }
        }
    }

    if !sub_hashes.is_empty() {
        println!(
            "Downloading {} sub-file(s) from directory manifests",
            sub_hashes.len()
        );
        let ref_map_nested = build_display_map(&lock, &selectors, &cache_dir);
        download_files(
            &sub_hashes
                .iter()
                .map(|h| cache_rel_file(h))
                .collect::<Vec<_>>(),
            &cache_dir,
            &remote.bucket_name,
            &remote.prefix,
            &bucket,
            jobs,
            verbose,
            &ref_map_nested,
        )
        .await?;
    }

    // Verify all needed cache files now exist
    let resolved = resolve_cache_files(&hashes, &cache_dir)
        .with_context(|| "Failed to resolve cache files after download")?;
    let still_missing: Vec<&CacheFile> = resolved
        .iter()
        .filter(|f| !cache_dir.join(&f.cache_rel).exists())
        .collect();

    if !still_missing.is_empty() {
        let names: Vec<&str> = still_missing.iter().map(|f| f.cache_rel.as_str()).collect();
        bail!(
            "Pull failed: {} cache file(s) missing on remote:\n  {}",
            still_missing.len(),
            names.join("\n  ")
        );
    }

    // When force-pulling, remove existing workspace files so they get re-linked from cache
    if force {
        remove_workspace_files(&lock, base_dir, &selectors)?;
    }

    // Restore files to workspace
    let restored = restore_selected_from_cache(&lock, base_dir, &selectors)
        .with_context(|| "Failed to restore files from cache")?;

    if restored.is_empty() && phase1 == 0 {
        println!(
            "{} (all files already in workspace)",
            "Everything up to date".green()
        );
    } else {
        if !restored.is_empty() {
            if verbose {
                println!("\nRestored {} file(s):", restored.len());
                for r in &restored {
                    println!("  {} {}", "✓".green(), r);
                }
            } else {
                println!("Restored {} file(s)", restored.len());
            }
        }
        println!("{}", "Done.".green().bold());
    }

    Ok(())
}

#[derive(Debug, Serialize)]
pub struct CacheStatusOutput {
    pub artifacts: Vec<CacheArtifactStatus>,
}

#[derive(Debug, Serialize)]
#[derive(Clone)]
pub struct CacheArtifactStatus {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    #[serde(skip_serializing_if = "is_false")]
    pub manifest: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest_files: Option<usize>,
    #[serde(skip_serializing_if = "is_false")]
    pub ignored: bool,
    pub roles: Vec<String>,
}

fn is_false(v: &bool) -> bool {
    !*v
}

pub fn run_cache_status(
    config_path: &str,
    lock_path: &Path,
    base_dir: &Path,
    steps: &[String],
    json: bool,
    yaml: bool,
) -> Result<()> {
    let config = RvcConfig::load(Path::new(config_path))
        .with_context(|| format!("Failed to load {}", config_path))?;
    let lock = RvcLock::load(lock_path).with_context(|| "Failed to load rvc.lock")?;

    let cache_dir = base_dir.join(".rvc").join("cache");
    let remote = config
        .settings
        .remote
        .as_deref()
        .and_then(|url| parse_s3_url(url).ok());

    let selectors = parse_selectors(steps)?;
    let selected = selected_hashes(&lock, &selectors);
    if !steps.is_empty() && selected.is_empty() {
        bail!("No artifacts match selector(s): {}", steps.join(", "));
    }
    let display_map = build_display_map(&lock, &selectors, &cache_dir);

    let mut rows: HashMap<(String, String), CacheArtifactStatus> = HashMap::new();

    for (step_name, step_lock) in &lock.steps {
        for (kind, files) in [
            ("output", &step_lock.outputs),
            ("input", &step_lock.inputs),
        ] {
            for (name, file_lock) in files {
                let matched = selectors.is_empty()
                    || selectors
                        .iter()
                        .any(|s| selector_matches(s, step_name, kind, name));
                if !matched {
                    continue;
                }

                let key = (file_lock.path.clone(), file_lock.hash.clone());
                let ignored = kind == "output" && file_lock.is_persist();

                // Use canonical state checking
                let is_cached = is_artifact_cached(&cache_dir, &file_lock.hash);
                let is_pushed = is_artifact_pushed(&cache_dir, &file_lock.hash);
                
                let cache_rel = cache_rel_for_hash(&cache_dir, &file_lock.hash);
                let cache_path = if is_cached {
                    cache_rel.as_ref().map(|rel| format!(".rvc/cache/{}", rel))
                } else {
                    None
                };
                
                let manifest = cache_rel
                    .as_ref()
                    .map(|rel| rel.ends_with(".manifest"))
                    .unwrap_or(false);
                
                let manifest_files = if manifest {
                    cache_rel.as_ref().and_then(|rel| {
                        let manifest_path = cache_dir.join(rel);
                        std::fs::read(&manifest_path).ok().and_then(|bytes| {
                            manifest_hashes(rel, &bytes).map(|hashes| hashes.len())
                        })
                    })
                } else {
                    None
                };

                let remote_uri = if is_pushed && remote.is_some() {
                    cache_rel.as_ref().and_then(|rel| {
                        remote.as_ref().map(|(bucket, prefix)| {
                            format!("s3://{}/{}", bucket, s3_key(prefix, rel))
                        })
                    })
                } else {
                    None
                };

                let rel_for_roles = cache_rel
                    .as_ref()
                    .cloned()
                    .unwrap_or_else(|| cache_rel_file(&file_lock.hash));
                let roles = role_labels(&rel_for_roles, &display_map);

                rows.entry(key)
                    .and_modify(|e| {
                        e.ignored |= ignored;
                        e.manifest |= manifest;
                        if e.manifest_files.is_none() && manifest_files.is_some() {
                            e.manifest_files = manifest_files;
                        }
                        if e.cache.is_none() {
                            e.cache = cache_path.clone();
                        }
                        if e.remote.is_none() {
                            e.remote = remote_uri.clone();
                        }
                        for r in &roles {
                            if !e.roles.contains(r) {
                                e.roles.push(r.clone());
                            }
                        }
                        e.roles.sort();
                    })
                    .or_insert_with(|| CacheArtifactStatus {
                        path: file_lock.path.clone(),
                        cache: cache_path,
                        remote: remote_uri,
                        manifest,
                        manifest_files,
                        ignored,
                        roles,
                    });
            }
        }
    }

    let mut artifacts: Vec<CacheArtifactStatus> = rows.into_values().collect();
    artifacts.sort_by(|a, b| a.path.cmp(&b.path));

    // For JSON/YAML output, expand manifests into individual member entries
    if json || yaml {
        let mut expanded = Vec::new();
        for artifact in artifacts {
            expanded.push(artifact.clone());
            
            if artifact.manifest && artifact.cache.is_some() {
                let cache_rel = artifact.cache.as_ref().unwrap().strip_prefix(".rvc/cache/").unwrap_or("");
                let manifest_path = cache_dir.join(cache_rel);
                
                if let Ok(content) = std::fs::read(&manifest_path) {
                    if let Some(members) = manifest_members(cache_rel, &content) {
                        let base_path = std::path::Path::new(&artifact.path);
                        
                        for (member_rel_path, member_hash) in members {
                            let member_path = base_path.join(&member_rel_path);
                            let member_cache_rel = cache_rel_file(&member_hash);
                            
                            // Use canonical state checking for each member
                            let member_cached = is_file_cached(&cache_dir, &member_hash);
                            let member_pushed = is_file_pushed(&cache_dir, &member_hash);
                            
                            let member_cache = if member_cached {
                                Some(format!(".rvc/cache/{}", member_cache_rel))
                            } else {
                                None
                            };
                            
                            let member_remote = if member_pushed && remote.is_some() {
                                remote.as_ref().map(|(bucket, prefix)| {
                                    format!("s3://{}/{}", bucket, s3_key(prefix, &member_cache_rel))
                                })
                            } else {
                                None
                            };
                            
                            // Members inherit roles from parent manifest
                            let member_roles = artifact.roles.clone();
                            
                            expanded.push(CacheArtifactStatus {
                                path: member_path.to_string_lossy().to_string(),
                                cache: member_cache,
                                remote: member_remote,
                                manifest: false,
                                manifest_files: None,
                                ignored: false,
                                roles: member_roles,
                            });
                        }
                    }
                }
            }
        }
        artifacts = expanded;
    }

    let output = CacheStatusOutput { artifacts };

    if json {
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(());
    }
    if yaml {
        println!("{}", serde_yaml::to_string(&output)?);
        return Ok(());
    }

    if output.artifacts.is_empty() {
        println!("No cached artifacts in rvc.lock");
        return Ok(());
    }

    // For plain text: compute manifest push state using canonical functions
    let mut manifest_fully_pushed = std::collections::HashMap::new();
    for a in &output.artifacts {
        if a.manifest {
            // Extract hash from the lock (we need to find it)
            // The artifact path should match a lock entry
            for (_step_name, step_lock) in &lock.steps {
                for file_lock in step_lock.outputs.values().chain(step_lock.inputs.values()) {
                    if file_lock.path == a.path {
                        let is_pushed = is_manifest_pushed(&cache_dir, &file_lock.hash);
                        manifest_fully_pushed.insert(a.path.clone(), is_pushed);
                        break;
                    }
                }
            }
        }
    }

    for a in &output.artifacts {
        let marker = if a.ignored {
            format!("{}", "🞊".dimmed())
        } else if a.cache.is_some() {
            // For manifests, check if all members are pushed
            let is_pushed = if a.manifest {
                manifest_fully_pushed.get(&a.path).copied().unwrap_or(false)
            } else {
                a.remote.is_some()
            };
            
            if is_pushed {
                format!("{}", "⏺".green())
            } else {
                format!("{}", "◒".yellow())
            }
        } else {
            format!("{}", "○".red())
        };

        let manifest = if a.manifest {
            if let Some(count) = a.manifest_files {
                format!(" (manifest, {} files)", count)
            } else {
                " (manifest)".to_string()
            }
        } else {
            String::new()
        };
        println!("{} {}{}", marker, a.path, manifest);
    }

    Ok(())
}

pub fn run_cache_clean(
    _config_path: &str,
    lock_path: &Path,
    base_dir: &Path,
    ignore_tags: bool,
    ignore_branches: bool,
    dry_run: bool,
    verbose: bool,
) -> Result<()> {
    let current_lock = RvcLock::load(lock_path).with_context(|| "Failed to load rvc.lock")?;
    let mut keep_hashes = selected_hashes(&current_lock, &[]);

    let repo = git2::Repository::discover(base_dir)
        .with_context(|| "Not a git repository (required for cache clean refs)")?;
    let workdir = repo
        .workdir()
        .ok_or_else(|| anyhow::anyhow!("Bare repositories are not supported"))?;
    let lock_rel = lock_path
        .strip_prefix(workdir)
        .unwrap_or(Path::new("rvc.lock"))
        .to_string_lossy()
        .to_string();

    let mut refs = Vec::new();
    if !ignore_branches {
        if let Ok(iter) = repo.branches(Some(git2::BranchType::Local)) {
            for item in iter.flatten() {
                let (branch, _) = item;
                if let Some(name) = branch.name().ok().flatten() {
                    refs.push(format!("refs/heads/{}", name));
                }
            }
        }
    }
    if !ignore_tags {
        if let Ok(tags) = repo.tag_names(None) {
            for name in tags.iter().flatten() {
                refs.push(format!("refs/tags/{}", name));
            }
        }
    }
    refs.sort();
    refs.dedup();

    let mut refs_scanned = Vec::new();
    refs_scanned.push("(working tree)".to_string());
    for git_ref in &refs {
        refs_scanned.push(git_ref.clone());
        if let Some(content) = crate::git::read_file_from_ref(workdir, git_ref, &lock_rel) {
            if let Ok(lock) = serde_yaml::from_str::<RvcLock>(&content) {
                keep_hashes.extend(selected_hashes(&lock, &[]));
            }
        }
    }

    let cache_dir = base_dir.join(".rvc").join("cache");
    expand_keep_hashes_from_manifests(&cache_dir, &mut keep_hashes);

    let mut removed = 0usize;
    let mut removed_bytes = 0u64;
    let mut total_bytes = 0u64;
    let mut deleted_entries: Vec<(String, u64)> = Vec::new();

    for rel in walk_cache_files(&cache_dir)? {
        if rel.ends_with(".etag") {
            continue;
        }

        let path = cache_dir.join(&rel);
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        total_bytes = total_bytes.saturating_add(size);

        let hash = hash_from_cache_rel(&rel);
        if keep_hashes.contains(&hash) {
            continue;
        }

        let etag_path = cache_dir.join(format!("{}.etag", rel));
        let has_etag = etag_path.exists();

        if !dry_run {
            let _ = std::fs::remove_file(&path);
            if has_etag {
                let _ = std::fs::remove_file(&etag_path);
            }
        }

        removed += 1;
        removed_bytes = removed_bytes.saturating_add(size);
        if verbose {
            deleted_entries.push((rel, size));
        }
    }

    if verbose {
        println!("refs:");
        for r in &refs_scanned {
            println!("  - {}", r);
        }
        if !deleted_entries.is_empty() {
            println!("delete:");
            for (rel, size) in &deleted_entries {
                println!("  - {} ({})", rel, format_size(*size));
            }
        }
    }

    let remaining_bytes = total_bytes.saturating_sub(removed_bytes);
    println!(
        "cache clean: scanned {} refs, {} {} files, {}, remaining {}",
        refs_scanned.len(),
        if dry_run { "would delete" } else { "deleted" },
        removed,
        format_size(removed_bytes),
        format_size(remaining_bytes)
    );

    Ok(())
}

fn expand_keep_hashes_from_manifests(cache_dir: &Path, keep: &mut BTreeSet<String>) {
    let mut stack: Vec<String> = keep.iter().cloned().collect();
    while let Some(hash) = stack.pop() {
        let rel = cache_rel_manifest(&hash);
        let path = cache_dir.join(&rel);
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Some(hashes) = manifest_hashes(&rel, &bytes) else {
            continue;
        };
        for h in hashes {
            if keep.insert(h.clone()) {
                stack.push(h);
            }
        }
    }
}

fn walk_cache_files(cache_dir: &Path) -> Result<Vec<String>> {
    let mut out = Vec::new();
    if !cache_dir.exists() {
        return Ok(out);
    }
    walk_cache_files_rec(cache_dir, cache_dir, &mut out)?;
    out.sort();
    Ok(out)
}

fn walk_cache_files_rec(base: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
    for entry in std::fs::read_dir(dir)
        .map_err(|e| anyhow::anyhow!("read_dir {}: {}", dir.display(), e))?
    {
        let entry = entry.map_err(|e| anyhow::anyhow!("read_dir entry error: {}", e))?;
        let path = entry.path();
        if path.is_dir() {
            walk_cache_files_rec(base, &path, out)?;
        } else {
            let rel = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();
            out.push(rel);
        }
    }
    Ok(())
}

fn cache_rel_for_hash(cache_dir: &Path, hash: &str) -> Option<String> {
    let file_rel = cache_rel_file(hash);
    if cache_dir.join(&file_rel).exists() {
        return Some(file_rel);
    }

    let manifest_rel = cache_rel_manifest(hash);
    let manifest_path = cache_dir.join(&manifest_rel);
    if !manifest_path.exists() {
        return None;
    }

    let bytes = std::fs::read(&manifest_path).ok()?;
    let hashes = manifest_hashes(&manifest_rel, &bytes)?;
    let all_present = hashes
        .iter()
        .all(|h| cache_dir.join(cache_rel_file(h)).exists());

    if all_present {
        Some(manifest_rel)
    } else {
        None
    }
}

/// Probe remote for each hash: try file first, then manifest. Download whichever exists.
/// Returns count of downloaded files.
async fn probe_and_download(
    hashes: &[String],
    cache_dir: &Path,
    bucket_name: &str,
    prefix: &str,
    bucket: &Arc<Box<s3::Bucket>>,
    jobs: usize,
    verbose: bool,
    force: bool,
    ref_map: &DisplayMap,
) -> Result<usize> {
    let semaphore = Arc::new(Semaphore::new(jobs));
    let mut handles = Vec::new();

    for hash in hashes {
        let file_rel = cache_rel_file(hash);
        let manifest_rel = cache_rel_manifest(hash);

        // Skip if already cached (unless --force)
        if !force
            && (cache_dir.join(&file_rel).exists() || cache_dir.join(&manifest_rel).exists())
        {
            if verbose {
                println!("  {} {} (in cache)", "skip".dimmed(), file_rel);
            }
            continue;
        }

        let sem = Arc::clone(&semaphore);
        let bucket = Arc::clone(bucket);
        let cache_dir = cache_dir.to_path_buf();
        let bucket_name = bucket_name.to_string();
        let prefix = prefix.to_string();
        let file_key = s3_key(&prefix, &file_rel);
        let manifest_key = s3_key(&prefix, &manifest_rel);
        let file_rel_owned = file_rel.clone();
        let manifest_rel_owned = manifest_rel.clone();

        let handle = tokio::spawn(async move {
            let _permit = sem.acquire().await.unwrap();

            // Try file first
            match bucket.get_object(&file_key).await {
                Ok(resp) if resp.status_code() < 300 => {
                    let bytes = resp.bytes();
                    let size = bytes.len() as u64;
                    let manifest_count = manifest_file_count(&file_rel_owned, bytes);
                    let local = cache_dir.join(&file_rel_owned);
                    if let Some(parent) = local.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    std::fs::write(&local, bytes)
                        .map_err(|e| anyhow::anyhow!("write {}: {}", local.display(), e))?;

                    let etag = extract_etag(resp.headers());
                    if !etag.is_empty() {
                        let s3_uri = format!("s3://{}/{}", bucket_name, file_key);
                        let _ = write_etag(&cache_dir, &file_rel_owned, &s3_uri, &etag);
                    }
                    return Ok(Some((file_rel_owned, size, etag, manifest_count)));
                }
                _ => {}
            }

            // Try manifest
            match bucket.get_object(&manifest_key).await {
                Ok(resp) if resp.status_code() < 300 => {
                    let bytes = resp.bytes();
                    let size = bytes.len() as u64;
                    let manifest_count = manifest_file_count(&manifest_rel_owned, bytes);
                    let local = cache_dir.join(&manifest_rel_owned);
                    if let Some(parent) = local.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    std::fs::write(&local, bytes)
                        .map_err(|e| anyhow::anyhow!("write {}: {}", local.display(), e))?;

                    let etag = extract_etag(resp.headers());
                    if !etag.is_empty() {
                        let s3_uri = format!("s3://{}/{}", bucket_name, manifest_key);
                        let _ = write_etag(&cache_dir, &manifest_rel_owned, &s3_uri, &etag);
                    }
                    return Ok(Some((manifest_rel_owned, size, etag, manifest_count)));
                }
                _ => {}
            }

            // Neither exists on remote
            bail!(
                "Not found on remote: s3://{}/{} (tried file and manifest)",
                bucket_name,
                file_key
            );
        });
        handles.push(handle);
    }

    let mut downloaded = 0usize;
    let mut errors = Vec::new();

    for handle in handles {
        match handle.await.with_context(|| "Transfer task panicked")? {
            Ok(Some((rel, size, etag, manifest_count))) => {
                let key = s3_key(prefix, &rel);
                let roles = roles_text(&rel, ref_map);
                if !verbose && !is_top_level(&rel, ref_map) {
                    downloaded += 1;
                    continue;
                }

                let path = paths_text(&rel, ref_map);
                let effective_size = size_hint_for(&rel, ref_map).unwrap_or(size);
                let stats = format_artifact_stats(effective_size, manifest_count);

                let s3_uri = format!("s3://{}/{}", bucket_name, key);
                let meta = format!("etag: {}", if etag.is_empty() { "-" } else { &etag });
                print_transfer_item(
                    &format!("{}", "↓".green()),
                    &path,
                    &stats,
                    &roles,
                    verbose,
                    if verbose { Some(&s3_uri) } else { None },
                    if verbose { Some(&meta) } else { None },
                );
                downloaded += 1;
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!("  {} {}", "✗".red(), e);
                errors.push(e.to_string());
            }
        }
    }

    if !errors.is_empty() {
        bail!(
            "Pull failed: {} file(s) not found on remote:\n  {}",
            errors.len(),
            errors.join("\n  ")
        );
    }

    Ok(downloaded)
}

/// Download specific cache files (by cache_rel path) from S3.
async fn download_files(
    cache_rels: &[String],
    cache_dir: &Path,
    bucket_name: &str,
    prefix: &str,
    bucket: &Arc<Box<s3::Bucket>>,
    jobs: usize,
    verbose: bool,
    ref_map: &DisplayMap,
) -> Result<()> {
    let semaphore = Arc::new(Semaphore::new(jobs));
    let mut handles = Vec::new();

    for cache_rel in cache_rels {
        let sem = Arc::clone(&semaphore);
        let bucket = Arc::clone(bucket);
        let cache_dir = cache_dir.to_path_buf();
        let key = s3_key(prefix, cache_rel);
        let cache_rel = cache_rel.clone();
        let bucket_name = bucket_name.to_string();

        let handle = tokio::spawn(async move {
            let _permit = sem.acquire().await.unwrap();

            let response = bucket
                .get_object(&key)
                .await
                .map_err(|e| anyhow::anyhow!("GET s3://{}/{}: {}", bucket_name, key, e))?;

            if response.status_code() >= 300 {
                bail!(
                    "GET s3://{}/{}: HTTP {}",
                    bucket_name,
                    key,
                    response.status_code(),
                );
            }

            let bytes = response.bytes();
            let size = bytes.len() as u64;
            let manifest_count = manifest_file_count(&cache_rel, bytes);
            let local = cache_dir.join(&cache_rel);
            if let Some(parent) = local.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::write(&local, bytes)
                .map_err(|e| anyhow::anyhow!("write {}: {}", local.display(), e))?;

            let etag = extract_etag(response.headers());
            if !etag.is_empty() {
                let s3_uri = format!("s3://{}/{}", bucket_name, key);
                let _ = write_etag(&cache_dir, &cache_rel, &s3_uri, &etag);
            }

            Ok((cache_rel, size, etag, manifest_count))
        });
        handles.push(handle);
    }

    let mut errors = Vec::new();
    for handle in handles {
        match handle.await.with_context(|| "Transfer task panicked")? {
            Ok((rel, size, etag, manifest_count)) => {
                let key = s3_key(prefix, &rel);
                let roles = roles_text(&rel, ref_map);
                if !verbose && !is_top_level(&rel, ref_map) {
                    continue;
                }

                let path = paths_text(&rel, ref_map);
                let effective_size = size_hint_for(&rel, ref_map).unwrap_or(size);
                let stats = format_artifact_stats(effective_size, manifest_count);

                let s3_uri = format!("s3://{}/{}", bucket_name, key);
                let meta = format!("etag: {}", if etag.is_empty() { "-" } else { &etag });
                print_transfer_item(
                    &format!("{}", "↓".green()),
                    &path,
                    &stats,
                    &roles,
                    verbose,
                    if verbose { Some(&s3_uri) } else { None },
                    if verbose { Some(&meta) } else { None },
                );
            }
            Err(e) => {
                eprintln!("  {} {}", "✗".red(), e);
                errors.push(e.to_string());
            }
        }
    }

    if !errors.is_empty() {
        bail!(
            "{} download(s) failed:\n  {}",
            errors.len(),
            errors.join("\n  ")
        );
    }

    Ok(())
}

fn build_display_map(lock: &RvcLock, selectors: &[Selector], cache_dir: &Path) -> DisplayMap {
    let mut map: DisplayMap = HashMap::new();

    let steps: Vec<(&String, &crate::lock::StepLock)> = lock.steps.iter().collect();

    let mut add_entry = |hash: &str,
                         path: String,
                         role: String,
                         top_level: bool,
                         size_hint: Option<u64>| {
        let entry = map.entry(hash.to_string()).or_default();
        entry.paths.push(path);
        entry.roles.push(role);
        entry.top_level |= top_level;
        if let Some(s) = size_hint {
            entry.size_hints.push(s);
        }
    };

    for (step_name, step_lock) in steps {
        for (kind, files) in [
            ("output", &step_lock.outputs),
            ("input", &step_lock.inputs),
        ] {
            for (name, file_lock) in files {
                let matched = selectors.is_empty()
                    || selectors
                        .iter()
                        .any(|s| selector_matches(s, step_name, kind, name));
                if !matched {
                    continue;
                }

                let role = format!("{}.{}.{}", step_name, kind, name);
                add_entry(
                    &file_lock.hash,
                    file_lock.path.clone(),
                    role.clone(),
                    true,
                    file_lock.size,
                );

                let manifest_path = cache_dir.join(cache_rel_manifest(&file_lock.hash));
                if manifest_path.exists() {
                    if let Ok(content) = std::fs::read_to_string(&manifest_path) {
                        for line in content.lines() {
                            let mut parts = line.splitn(2, '\t');
                            let rel = parts.next().unwrap_or("");
                            let sub_hash = parts.next().unwrap_or("");
                            if rel.is_empty() || sub_hash.is_empty() {
                                continue;
                            }
                            let nested = join_rel_path(&file_lock.path, rel);
                            let sub_size = std::fs::metadata(cache_dir.join(cache_rel_file(sub_hash)))
                                .ok()
                                .map(|m| m.len());
                            add_entry(sub_hash, nested, role.clone(), false, sub_size);
                        }
                    }
                }
            }
        }
    }

    for entry in map.values_mut() {
        entry.paths.sort();
        entry.paths.dedup();
        entry.roles.sort();
        entry.roles.dedup();
        entry.size_hints.sort();
        entry.size_hints.dedup();
    }

    map
}

fn join_rel_path(base: &str, rel: &str) -> String {
    let base = base.trim_end_matches('/');
    if base.is_empty() {
        rel.to_string()
    } else {
        format!("{}/{}", base, rel)
    }
}

fn hash_from_cache_rel(cache_rel: &str) -> String {
    let leaf = cache_rel.rsplit('/').next().unwrap_or(cache_rel);
    leaf.strip_suffix(".manifest").unwrap_or(leaf).to_string()
}

fn role_labels(cache_rel: &str, refs: &DisplayMap) -> Vec<String> {
    let hash = hash_from_cache_rel(cache_rel);
    refs.get(&hash)
        .map(|e| e.roles.clone())
        .unwrap_or_default()
}

fn path_labels(cache_rel: &str, refs: &DisplayMap) -> Vec<String> {
    let hash = hash_from_cache_rel(cache_rel);
    refs.get(&hash)
        .map(|e| e.paths.clone())
        .unwrap_or_default()
}

fn roles_text(cache_rel: &str, refs: &DisplayMap) -> String {
    let roles = role_labels(cache_rel, refs);
    roles.join(", ")
}

fn paths_text(cache_rel: &str, refs: &DisplayMap) -> String {
    let paths = path_labels(cache_rel, refs);
    if paths.is_empty() {
        cache_rel.to_string()
    } else {
        paths.join(", ")
    }
}

fn is_top_level(cache_rel: &str, refs: &DisplayMap) -> bool {
    let hash = hash_from_cache_rel(cache_rel);
    refs.get(&hash).map(|e| e.top_level).unwrap_or(false)
}

fn size_hint_for(cache_rel: &str, refs: &DisplayMap) -> Option<u64> {
    let hash = hash_from_cache_rel(cache_rel);
    refs.get(&hash).and_then(|e| e.size_hints.iter().max().copied())
}

fn manifest_hashes(cache_rel: &str, content: &[u8]) -> Option<Vec<String>> {
    if !cache_rel.ends_with(".manifest") {
        return None;
    }
    let text = std::str::from_utf8(content).ok()?;
    let hashes = text
        .lines()
        .filter_map(|line| line.split('\t').nth(1))
        .filter(|h| !h.is_empty())
        .map(|h| h.to_string())
        .collect::<Vec<_>>();
    Some(hashes)
}

fn manifest_members(cache_rel: &str, content: &[u8]) -> Option<Vec<(String, String)>> {
    if !cache_rel.ends_with(".manifest") {
        return None;
    }
    let text = std::str::from_utf8(content).ok()?;
    let members = text
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let path = parts.next()?.to_string();
            let hash = parts.next()?.to_string();
            if path.is_empty() || hash.is_empty() {
                return None;
            }
            Some((path, hash))
        })
        .collect::<Vec<_>>();
    Some(members)
}

// ============================================================================
// Canonical artifact state checking - single source of truth
// ============================================================================

/// Check if a single file artifact is cached locally.
fn is_file_cached(cache_dir: &Path, hash: &str) -> bool {
    let file_rel = cache_rel_file(hash);
    cache_dir.join(&file_rel).exists()
}

/// Check if a single file artifact is pushed (has etag).
fn is_file_pushed(cache_dir: &Path, hash: &str) -> bool {
    if !is_file_cached(cache_dir, hash) {
        return false;
    }
    let file_rel = cache_rel_file(hash);
    let etag_path = cache_dir.join(format!("{}.etag", file_rel));
    etag_path.exists()
}

/// Check if a manifest artifact is cached locally (manifest + all members).
fn is_manifest_cached(cache_dir: &Path, hash: &str) -> bool {
    let manifest_rel = cache_rel_manifest(hash);
    let manifest_path = cache_dir.join(&manifest_rel);
    
    if !manifest_path.exists() {
        return false;
    }
    
    let Ok(content) = std::fs::read(&manifest_path) else {
        return false;
    };
    
    let Some(members) = manifest_members(&manifest_rel, &content) else {
        return false;
    };
    
    members.iter().all(|(_, member_hash)| is_file_cached(cache_dir, member_hash))
}

/// Check if a manifest artifact is fully pushed (manifest etag + all member etags).
fn is_manifest_pushed(cache_dir: &Path, hash: &str) -> bool {
    let manifest_rel = cache_rel_manifest(hash);
    let manifest_path = cache_dir.join(&manifest_rel);
    let manifest_etag = cache_dir.join(format!("{}.etag", manifest_rel));
    
    if !manifest_etag.exists() {
        return false;
    }
    
    let Ok(content) = std::fs::read(&manifest_path) else {
        return false;
    };
    
    let Some(members) = manifest_members(&manifest_rel, &content) else {
        return false;
    };
    
    members.iter().all(|(_, member_hash)| is_file_pushed(cache_dir, member_hash))
}

/// Get missing member hashes for a manifest (for pull operations).
#[allow(dead_code)]
fn get_manifest_missing_members(cache_dir: &Path, hash: &str) -> Vec<String> {
    let manifest_rel = cache_rel_manifest(hash);
    let manifest_path = cache_dir.join(&manifest_rel);
    
    let Ok(content) = std::fs::read(&manifest_path) else {
        return Vec::new();
    };
    
    let Some(members) = manifest_members(&manifest_rel, &content) else {
        return Vec::new();
    };
    
    members
        .into_iter()
        .filter_map(|(_, member_hash)| {
            if !is_file_cached(cache_dir, &member_hash) {
                Some(member_hash)
            } else {
                None
            }
        })
        .collect()
}

/// Get unpushed member hashes for a manifest (for push operations).
#[allow(dead_code)]
fn get_manifest_unpushed_members(cache_dir: &Path, hash: &str) -> Vec<String> {
    let manifest_rel = cache_rel_manifest(hash);
    let manifest_path = cache_dir.join(&manifest_rel);
    
    let Ok(content) = std::fs::read(&manifest_path) else {
        return Vec::new();
    };
    
    let Some(members) = manifest_members(&manifest_rel, &content) else {
        return Vec::new();
    };
    
    members
        .into_iter()
        .filter_map(|(_, member_hash)| {
            if is_file_cached(cache_dir, &member_hash) && !is_file_pushed(cache_dir, &member_hash) {
                Some(member_hash)
            } else {
                None
            }
        })
        .collect()
}

/// Determine if artifact (file or manifest) is cached.
fn is_artifact_cached(cache_dir: &Path, hash: &str) -> bool {
    // Try manifest first
    if is_manifest_cached(cache_dir, hash) {
        return true;
    }
    // Fall back to single file
    is_file_cached(cache_dir, hash)
}

/// Determine if artifact (file or manifest) is pushed.
fn is_artifact_pushed(cache_dir: &Path, hash: &str) -> bool {
    // Try manifest first
    let manifest_rel = cache_rel_manifest(hash);
    if cache_dir.join(&manifest_rel).exists() {
        return is_manifest_pushed(cache_dir, hash);
    }
    // Fall back to single file
    is_file_pushed(cache_dir, hash)
}

fn manifest_file_count(cache_rel: &str, content: &[u8]) -> Option<usize> {
    manifest_hashes(cache_rel, content).map(|v| v.len())
}

fn manifest_total_size(cache_rel: &str, content: &[u8], cache_dir: &Path) -> Option<u64> {
    let hashes = manifest_hashes(cache_rel, content)?;
    let mut total = 0u64;
    for hash in hashes {
        let path = cache_dir.join(cache_rel_file(&hash));
        let meta = std::fs::metadata(&path).ok()?;
        total = total.saturating_add(meta.len());
    }
    Some(total)
}

fn format_artifact_stats(size_bytes: u64, manifest_count: Option<usize>) -> String {
    match manifest_count {
        Some(n) => format!("({}, manifest: {} files)", format_size(size_bytes), n),
        None => format!("({})", format_size(size_bytes)),
    }
}

fn print_transfer_item(
    label: &str,
    path: &str,
    stats: &str,
    roles: &str,
    verbose: bool,
    s3_uri: Option<&str>,
    meta: Option<&str>,
) {
    if verbose {
        println!("  {} {} {}", label, path, stats);
        if !roles.is_empty() {
            println!("      roles: {}", roles);
        }
        if let Some(uri) = s3_uri {
            println!("      s3: {}", uri);
        }
        if let Some(extra) = meta {
            println!("      {}", extra);
        }
    } else {
        println!("  {} {} {}", label, path, stats);
    }
}

fn selected_restore_preview(lock: &RvcLock, base_dir: &Path, selectors: &[Selector]) -> Vec<String> {
    let mut out = Vec::new();
    for (step_name, step_lock) in &lock.steps {
        let wdir = step_lock
            .wdir
            .as_ref()
            .map(|w| base_dir.join(w))
            .unwrap_or_else(|| base_dir.to_path_buf());

        for (name, file_lock) in &step_lock.outputs {
            if file_lock.is_persist() {
                continue;
            }
            let matched = selectors.is_empty()
                || selectors
                    .iter()
                    .any(|s| selector_matches(s, step_name, "output", name));
            if matched {
                let target = wdir.join(&file_lock.path);
                if !target.exists() {
                    out.push(format!("{}:output.{} → {}", step_name, name, file_lock.path));
                }
            }
        }

        for (name, file_lock) in &step_lock.inputs {
            let matched = selectors.is_empty()
                || selectors
                    .iter()
                    .any(|s| selector_matches(s, step_name, "input", name));
            if matched {
                let target = wdir.join(&file_lock.path);
                if !target.exists() {
                    out.push(format!("{}:input.{} → {}", step_name, name, file_lock.path));
                }
            }
        }
    }
    out
}

fn restore_selected_from_cache(
    lock: &RvcLock,
    base_dir: &Path,
    selectors: &[Selector],
) -> Result<Vec<String>> {
    let mut restored = Vec::new();

    for (step_name, step_lock) in &lock.steps {
        let wdir = step_lock
            .wdir
            .as_ref()
            .map(|w| base_dir.join(w))
            .unwrap_or_else(|| base_dir.to_path_buf());

        for (name, file_lock) in &step_lock.outputs {
            if file_lock.is_persist() {
                continue;
            }
            let matched = selectors.is_empty()
                || selectors
                    .iter()
                    .any(|s| selector_matches(s, step_name, "output", name));
            if !matched {
                continue;
            }
            let target = wdir.join(&file_lock.path);
            if target.exists() {
                continue;
            }
            remote::restore_hash_to_path(base_dir, &file_lock.hash, &target)?;
            restored.push(format!("{}:output.{} → {}", step_name, name, file_lock.path));
        }

        for (name, file_lock) in &step_lock.inputs {
            let matched = selectors.is_empty()
                || selectors
                    .iter()
                    .any(|s| selector_matches(s, step_name, "input", name));
            if !matched {
                continue;
            }
            let target = wdir.join(&file_lock.path);
            if target.exists() {
                continue;
            }
            remote::restore_hash_to_path(base_dir, &file_lock.hash, &target)?;
            restored.push(format!("{}:input.{} → {}", step_name, name, file_lock.path));
        }
    }

    Ok(restored)
}

/// Remove workspace files for selected locked outputs/inputs so they can be re-restored.
fn remove_workspace_files(lock: &RvcLock, base_dir: &Path, selectors: &[Selector]) -> Result<()> {
    for (step_name, step_lock) in &lock.steps {
        let wdir = step_lock
            .wdir
            .as_ref()
            .map(|w| base_dir.join(w))
            .unwrap_or_else(|| base_dir.to_path_buf());

        for (name, file_lock) in &step_lock.outputs {
            if file_lock.is_persist() {
                continue;
            }
            let matched = selectors.is_empty()
                || selectors
                    .iter()
                    .any(|s| selector_matches(s, step_name, "output", name));
            if !matched {
                continue;
            }
            let target = wdir.join(&file_lock.path);
            if target.exists() {
                if target.is_dir() {
                    let _ = std::fs::remove_dir_all(&target);
                } else {
                    let _ = std::fs::remove_file(&target);
                }
            }
        }

        for (name, file_lock) in &step_lock.inputs {
            let matched = selectors.is_empty()
                || selectors
                    .iter()
                    .any(|s| selector_matches(s, step_name, "input", name));
            if !matched {
                continue;
            }
            let target = wdir.join(&file_lock.path);
            if target.exists() {
                if target.is_dir() {
                    let _ = std::fs::remove_dir_all(&target);
                } else {
                    let _ = std::fs::remove_file(&target);
                }
            }
        }
    }
    Ok(())
}

fn format_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;
    if bytes >= GB {
        format!("{:.1}GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.1}MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1}KB", bytes as f64 / KB as f64)
    } else {
        format!("{}B", bytes)
    }
}

fn extract_etag(headers: std::collections::HashMap<String, String>) -> String {
    headers
        .get("etag")
        .or_else(|| headers.get("ETag"))
        .or_else(|| headers.get("Etag"))
        .cloned()
        .unwrap_or_default()
        .trim_matches('"')
        .to_string()
}
