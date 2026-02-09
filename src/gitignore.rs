use crate::config::RvcConfig;
use crate::error::{Result, RvcError};
use std::collections::BTreeSet;
use std::path::Path;

const BEGIN_MARKER: &str = "# BEGIN RVC managed";
const END_MARKER: &str = "# END RVC managed";

/// Collect all output paths that should be git-ignored.
/// Excludes outputs with `persist: true` in the output config.
pub fn ignored_paths(config: &RvcConfig) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();

    paths.insert("/.rvc".to_string());
    paths.insert("/plots".to_string());

    for step in config.steps.values() {
        let wdir_prefix = step
            .wdir
            .as_ref()
            .map(|w| format!("{}/", w.trim_end_matches('/')))
            .unwrap_or_default();

        for (_name, output) in &step.outputs {
            if !output.persist() {
                paths.insert(format!("/{}{}", wdir_prefix, output.path()));
            }
        }
    }

    paths
}

/// Update the `.gitignore` file at `base_dir/.gitignore`, replacing the
/// RVC managed section. Preserves all other content.
///
/// Note: this is intentionally scoped to the directory containing `rvc.yaml`
/// so multiple configs in one repository can each manage their own ignore file.
pub fn update_gitignore(base_dir: &Path, config: &RvcConfig) -> Result<()> {
    let gitignore_path = base_dir.join(".gitignore");
    let paths = ignored_paths(config);

    let managed_block = build_managed_block(&paths);

    let existing = if gitignore_path.exists() {
        std::fs::read_to_string(&gitignore_path).map_err(|e| RvcError::FileRead {
            path: gitignore_path.display().to_string(),
            source: e,
        })?
    } else {
        String::new()
    };

    let new_content = splice_managed_section(&existing, &managed_block);

    std::fs::write(&gitignore_path, new_content).map_err(|e| RvcError::FileWrite {
        path: gitignore_path.display().to_string(),
        source: e,
    })?;

    Ok(())
}

fn build_managed_block(paths: &BTreeSet<String>) -> String {
    if paths.is_empty() {
        return String::new();
    }

    let mut lines = vec![BEGIN_MARKER.to_string()];
    for path in paths {
        lines.push(path.clone());
    }
    lines.push(END_MARKER.to_string());
    lines.join("\n")
}

/// Replace the managed section in existing content, or append it.
fn splice_managed_section(existing: &str, managed_block: &str) -> String {
    let mut result = String::new();
    let mut in_managed = false;
    let mut found_managed = false;

    for line in existing.lines() {
        if line.trim() == BEGIN_MARKER {
            in_managed = true;
            found_managed = true;
            result.push_str(managed_block);
            result.push('\n');
            continue;
        }

        if line.trim() == END_MARKER {
            in_managed = false;
            continue;
        }

        if !in_managed {
            result.push_str(line);
            result.push('\n');
        }
    }

    if !found_managed && !managed_block.is_empty() {
        // Ensure a blank line before the block if there's existing content
        let trimmed = result.trim_end();
        if !trimmed.is_empty() {
            result = trimmed.to_string();
            result.push_str("\n\n");
        }
        result.push_str(managed_block);
        result.push('\n');
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_splice_into_empty() {
        let mut paths = BTreeSet::new();
        paths.insert("/.rvc".to_string());
        paths.insert("/data/output.csv".to_string());

        let block = build_managed_block(&paths);
        let result = splice_managed_section("", &block);

        assert!(result.contains(BEGIN_MARKER));
        assert!(result.contains("/.rvc"));
        assert!(result.contains("/data/output.csv"));
        assert!(result.contains(END_MARKER));
    }

    #[test]
    fn test_splice_preserves_user_content() {
        let existing = "*.log\ntmp/\n";
        let mut paths = BTreeSet::new();
        paths.insert("/.rvc".to_string());

        let block = build_managed_block(&paths);
        let result = splice_managed_section(existing, &block);

        assert!(result.contains("*.log"));
        assert!(result.contains("tmp/"));
        assert!(result.contains(BEGIN_MARKER));
        assert!(result.contains("/.rvc"));
    }

    #[test]
    fn test_splice_replaces_existing_section() {
        let existing = format!(
            "*.log\n{}\n/old/path\n{}\nother_stuff\n",
            BEGIN_MARKER, END_MARKER
        );

        let mut paths = BTreeSet::new();
        paths.insert("/new/path".to_string());

        let block = build_managed_block(&paths);
        let result = splice_managed_section(&existing, &block);

        assert!(result.contains("/new/path"));
        assert!(!result.contains("/old/path"));
        assert!(result.contains("*.log"));
        assert!(result.contains("other_stuff"));
    }
}
