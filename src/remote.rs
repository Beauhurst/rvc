use crate::error::{Result, RvcError};
use crate::lock::RvcLock;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// A cache file that needs to be synced with a remote.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CacheFile {
    /// Relative path within .rvc/cache/ (e.g., "ab/abc123" or "ab/abc123.manifest")
    pub cache_rel: String,
}

/// Collect top-level hashes from the lock file (inputs + outputs).
/// Deps and metrics are tracked in git, not cached.
pub fn collect_lock_hashes(lock: &RvcLock) -> BTreeSet<String> {
    let mut hashes = BTreeSet::new();
    for step in lock.steps.values() {
        for file_lock in step.inputs.values() {
            hashes.insert(file_lock.hash.clone());
        }
        for file_lock in step.outputs.values() {
            hashes.insert(file_lock.hash.clone());
        }
    }
    hashes
}

/// Collect top-level hashes only for the given steps.
pub fn collect_step_hashes(lock: &RvcLock, step_names: &[String]) -> BTreeSet<String> {
    let mut hashes = BTreeSet::new();
    for name in step_names {
        if let Some(step) = lock.steps.get(name) {
            for file_lock in step.inputs.values() {
                hashes.insert(file_lock.hash.clone());
            }
            for file_lock in step.outputs.values() {
                hashes.insert(file_lock.hash.clone());
            }
        }
    }
    hashes
}

/// Given a set of top-level hashes and the local cache dir, resolve all
/// cache files that need syncing. For directories (detected by manifest
/// presence), includes the manifest and all individual file hashes.
pub fn resolve_cache_files(hashes: &BTreeSet<String>, cache_dir: &Path) -> Result<Vec<CacheFile>> {
    let mut files = BTreeSet::new();
    let mut sub_hashes: Vec<String> = Vec::new();

    for hash in hashes {
        let manifest_rel = cache_rel_manifest(hash);
        let manifest_path = cache_dir.join(&manifest_rel);

        if manifest_path.exists() {
            // Directory: include manifest + sub-files
            files.insert(CacheFile {
                cache_rel: manifest_rel,
            });
            let content =
                std::fs::read_to_string(&manifest_path).map_err(|e| RvcError::FileRead {
                    path: manifest_path.display().to_string(),
                    source: e,
                })?;
            for line in content.lines() {
                if let Some(file_hash) = line.split('\t').nth(1) {
                    sub_hashes.push(file_hash.to_string());
                }
            }
        } else {
            // Regular file
            files.insert(CacheFile {
                cache_rel: cache_rel_file(hash),
            });
        }
    }

    // Add sub-file entries from manifests
    for hash in &sub_hashes {
        files.insert(CacheFile {
            cache_rel: cache_rel_file(hash),
        });
    }

    Ok(files.into_iter().collect())
}

/// Cache-relative path for a file hash: "{prefix}/{hash}"
pub fn cache_rel_file(hash: &str) -> String {
    let prefix = &hash[..2.min(hash.len())];
    format!("{}/{}", prefix, hash)
}

/// Cache-relative path for a directory manifest: "{prefix}/{hash}.manifest"
pub fn cache_rel_manifest(hash: &str) -> String {
    let prefix = &hash[..2.min(hash.len())];
    format!("{}/{}.manifest", prefix, hash)
}

/// Build the S3 object key for a cache file.
pub fn s3_key(s3_prefix: &str, cache_rel: &str) -> String {
    if s3_prefix.is_empty() {
        format!("cache/{}", cache_rel)
    } else {
        format!("{}/cache/{}", s3_prefix, cache_rel)
    }
}

/// Parse an S3 URL into (bucket, key_prefix).
/// e.g., "s3://my-bucket/some/prefix" → ("my-bucket", "some/prefix")
pub fn parse_s3_url(url: &str) -> Result<(String, String)> {
    let stripped = url.strip_prefix("s3://").ok_or_else(|| {
        RvcError::InvalidFormat(format!("remote must start with s3://, got: {}", url))
    })?;

    let (bucket, prefix) = match stripped.find('/') {
        Some(i) => {
            let prefix = stripped[i + 1..].trim_end_matches('/');
            (stripped[..i].to_string(), prefix.to_string())
        }
        None => (stripped.to_string(), String::new()),
    };

    if bucket.is_empty() {
        return Err(RvcError::InvalidFormat(
            "S3 bucket name is empty".to_string(),
        ));
    }

    Ok((bucket, prefix))
}

// ---------------------------------------------------------------------------
// ETag sidecar files
//
// After a successful upload, we store the S3 ETag alongside the cache file
// as proof that the content exists on the remote. The sidecar contains the
// remote S3 URI and ETag, so changing remotes correctly invalidates it.
//
// Format: "{s3_uri}\t{etag}" (single line)
// Path:   .rvc/cache/ab/abc123.etag
// ---------------------------------------------------------------------------

/// Path to the etag sidecar for a cache file.
pub fn etag_path(cache_dir: &Path, cache_rel: &str) -> PathBuf {
    cache_dir.join(format!("{}.etag", cache_rel))
}

/// Check whether a cache file has a valid etag sidecar for the given S3 URI.
pub fn has_etag(cache_dir: &Path, cache_rel: &str, expected_s3_uri: &str) -> bool {
    match read_etag(cache_dir, cache_rel) {
        Some((uri, _etag)) => uri == expected_s3_uri,
        None => false,
    }
}

/// Read the stored (s3_uri, etag) from a sidecar file.
pub fn read_etag(cache_dir: &Path, cache_rel: &str) -> Option<(String, String)> {
    let path = etag_path(cache_dir, cache_rel);
    let content = std::fs::read_to_string(&path).ok()?;
    let mut parts = content.trim().splitn(2, '\t');
    let uri = parts.next()?.to_string();
    let etag = parts.next()?.to_string();
    if uri.is_empty() || etag.is_empty() {
        None
    } else {
        Some((uri, etag))
    }
}

/// Write the etag sidecar after a successful upload or download.
pub fn write_etag(cache_dir: &Path, cache_rel: &str, s3_uri: &str, etag: &str) -> Result<()> {
    let path = etag_path(cache_dir, cache_rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| RvcError::FileWrite {
            path: parent.display().to_string(),
            source: e,
        })?;
    }
    let content = format!("{}\t{}", s3_uri, etag);
    std::fs::write(&path, content).map_err(|e| RvcError::FileWrite {
        path: path.display().to_string(),
        source: e,
    })
}

/// Restore all locked outputs and inputs from cache to their working-directory paths.
/// Skips files that already exist at the target path.
pub fn restore_from_cache(
    lock: &RvcLock,
    base_dir: &Path,
    step_filter: &[String],
) -> Result<Vec<String>> {
    let cache_dir = base_dir.join(".rvc").join("cache");
    let mut restored = Vec::new();

    let steps: Vec<(&String, &crate::lock::StepLock)> = if step_filter.is_empty() {
        lock.steps.iter().collect()
    } else {
        lock.steps
            .iter()
            .filter(|(name, _)| step_filter.contains(name))
            .collect()
    };

    for (step_name, step_lock) in steps {
        let wdir = step_lock
            .wdir
            .as_ref()
            .map(|w| base_dir.join(w))
            .unwrap_or_else(|| base_dir.to_path_buf());

        // Restore outputs
        for (name, file_lock) in &step_lock.outputs {
            let target = wdir.join(&file_lock.path);
            if target.exists() {
                continue;
            }
            restore_single(&file_lock.hash, &target, &cache_dir)?;
            restored.push(format!("{}:{} → {}", step_name, name, file_lock.path));
        }

        // Restore inputs
        for (name, file_lock) in &step_lock.inputs {
            let target = wdir.join(&file_lock.path);
            if target.exists() {
                continue;
            }
            restore_single(&file_lock.hash, &target, &cache_dir)?;
            restored.push(format!("{}:{} → {}", step_name, name, file_lock.path));
        }
    }

    Ok(restored)
}

/// Restore a single file or directory hash to a target path from base_dir/.rvc/cache.
pub fn restore_hash_to_path(base_dir: &Path, hash: &str, target: &Path) -> Result<()> {
    let cache_dir = base_dir.join(".rvc").join("cache");
    restore_single(hash, target, &cache_dir)
}

/// Restore a single file or directory from cache to target path.
fn restore_single(hash: &str, target: &Path, cache_dir: &Path) -> Result<()> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| RvcError::FileWrite {
            path: parent.display().to_string(),
            source: e,
        })?;
    }

    let manifest_path = cache_dir.join(cache_rel_manifest(hash));
    if manifest_path.exists() {
        let content = std::fs::read_to_string(&manifest_path).map_err(|e| RvcError::FileRead {
            path: manifest_path.display().to_string(),
            source: e,
        })?;
        restore_directory_from_manifest(target, &content, cache_dir)?;
    } else {
        let cached = cache_dir.join(cache_rel_file(hash));
        if !cached.exists() {
            return Err(RvcError::FileNotFound(format!(
                "cache file missing for hash {}: {}",
                hash,
                cached.display()
            )));
        }
        crate::executor::create_cache_link(&cached, target)?;
    }

    Ok(())
}

fn restore_directory_from_manifest(
    dir: &Path,
    manifest_content: &str,
    cache_dir: &Path,
) -> Result<()> {
    for line in manifest_content.lines() {
        let mut parts = line.splitn(2, '\t');
        let rel_path = parts.next().unwrap_or("");
        let hash = parts.next().unwrap_or("");
        if rel_path.is_empty() || hash.is_empty() {
            continue;
        }

        let file_path = dir.join(rel_path);
        if let Some(parent) = file_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| RvcError::FileWrite {
                path: parent.display().to_string(),
                source: e,
            })?;
        }

        let cached = cache_dir.join(cache_rel_file(hash));
        if !cached.exists() {
            return Err(RvcError::FileNotFound(format!(
                "cache file missing for hash {}: {}",
                hash,
                cached.display()
            )));
        }
        crate::executor::create_cache_link(&cached, &file_path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_s3_url() {
        let (bucket, prefix) = parse_s3_url("s3://my-bucket/some/prefix").unwrap();
        assert_eq!(bucket, "my-bucket");
        assert_eq!(prefix, "some/prefix");

        let (bucket, prefix) = parse_s3_url("s3://my-bucket").unwrap();
        assert_eq!(bucket, "my-bucket");
        assert_eq!(prefix, "");

        let (bucket, prefix) = parse_s3_url("s3://my-bucket/prefix/").unwrap();
        assert_eq!(bucket, "my-bucket");
        assert_eq!(prefix, "prefix");

        assert!(parse_s3_url("https://example.com").is_err());
        assert!(parse_s3_url("s3://").is_err());
    }

    #[test]
    fn test_cache_rel() {
        assert_eq!(cache_rel_file("abc123"), "ab/abc123");
        assert_eq!(cache_rel_manifest("abc123"), "ab/abc123.manifest");
    }

    #[test]
    fn test_s3_key() {
        assert_eq!(s3_key("", "ab/abc123"), "cache/ab/abc123");
        assert_eq!(
            s3_key("project/v1", "ab/abc123"),
            "project/v1/cache/ab/abc123"
        );
    }

    #[test]
    fn test_etag_roundtrip() {
        let dir = tempfile::TempDir::new().unwrap();
        let cache_dir = dir.path();

        let cache_rel = "ab/abc123";
        let s3_uri = "s3://bucket/cache/ab/abc123";
        let etag = "d41d8cd98f00b204e9800998ecf8427e";

        assert!(!has_etag(cache_dir, cache_rel, s3_uri));

        write_etag(cache_dir, cache_rel, s3_uri, etag).unwrap();

        assert!(has_etag(cache_dir, cache_rel, s3_uri));
        assert!(!has_etag(
            cache_dir,
            cache_rel,
            "s3://other/cache/ab/abc123"
        ));

        let (uri, tag) = read_etag(cache_dir, cache_rel).unwrap();
        assert_eq!(uri, s3_uri);
        assert_eq!(tag, etag);
    }
}
