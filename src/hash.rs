use crate::error::{Result, RvcError};
use blake2::{Blake2b512, Digest as Blake2Digest};
use md5::{Digest as Md5Digest, Md5};
use sha2::{Digest as Sha2Digest, Sha256};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HashAlgorithm {
    #[default]
    Md5,
    Sha256,
    Blake2b,
}

impl HashAlgorithm {
    pub fn from_str(s: &str) -> Result<Self> {
        match s.to_lowercase().as_str() {
            "md5" => Ok(HashAlgorithm::Md5),
            "sha256" => Ok(HashAlgorithm::Sha256),
            "blake2b" | "blake2" => Ok(HashAlgorithm::Blake2b),
            _ => Err(RvcError::InvalidHashAlgorithm(s.to_string())),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            HashAlgorithm::Md5 => "md5",
            HashAlgorithm::Sha256 => "sha256",
            HashAlgorithm::Blake2b => "blake2b",
        }
    }
}

/// Entry for a single file within a directory.
#[derive(Debug, Clone)]
pub struct DirEntry {
    pub relative_path: String,
    pub hash: String,
}

/// Hash a path — works for both files and directories.
/// For directories, recursively hashes all files sorted by relative path
/// and combines into a single deterministic hash.
pub fn hash_path(path: &Path, algorithm: HashAlgorithm) -> Result<String> {
    if path.is_dir() {
        hash_directory(path, algorithm)
    } else {
        hash_file(path, algorithm)
    }
}

/// Get total size of a path — works for both files and directories.
pub fn get_path_size(path: &Path) -> Result<u64> {
    if path.is_dir() {
        dir_size(path)
    } else {
        get_file_size(path)
    }
}

/// Collect all files in a directory with their individual hashes,
/// sorted by relative path for determinism.
pub fn collect_directory_entries(base: &Path, algorithm: HashAlgorithm) -> Result<Vec<DirEntry>> {
    let mut entries = Vec::new();
    walk_dir(base, base, algorithm, &mut entries)?;
    entries.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(entries)
}

fn walk_dir(
    base: &Path,
    dir: &Path,
    algorithm: HashAlgorithm,
    entries: &mut Vec<DirEntry>,
) -> Result<()> {
    let read_dir = std::fs::read_dir(dir).map_err(|e| RvcError::FileRead {
        path: dir.display().to_string(),
        source: e,
    })?;

    for entry in read_dir {
        let entry = entry.map_err(|e| RvcError::FileRead {
            path: dir.display().to_string(),
            source: e,
        })?;

        let path = entry.path();
        let file_type = entry.file_type().map_err(|e| RvcError::FileRead {
            path: path.display().to_string(),
            source: e,
        })?;

        if file_type.is_dir() {
            walk_dir(base, &path, algorithm, entries)?;
        } else {
            let rel = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();
            let hash = hash_file(&path, algorithm)?;
            entries.push(DirEntry {
                relative_path: rel,
                hash,
            });
        }
    }

    Ok(())
}

fn hash_directory(path: &Path, algorithm: HashAlgorithm) -> Result<String> {
    let entries = collect_directory_entries(path, algorithm)?;

    let combined = entries
        .iter()
        .map(|e| format!("{}\t{}", e.relative_path, e.hash))
        .collect::<Vec<_>>()
        .join("\n");

    hash_bytes(combined.as_bytes(), algorithm)
}

fn dir_size(path: &Path) -> Result<u64> {
    let mut total = 0u64;
    dir_size_recursive(path, &mut total)?;
    Ok(total)
}

fn dir_size_recursive(dir: &Path, total: &mut u64) -> Result<()> {
    let read_dir = std::fs::read_dir(dir).map_err(|e| RvcError::FileRead {
        path: dir.display().to_string(),
        source: e,
    })?;

    for entry in read_dir {
        let entry = entry.map_err(|e| RvcError::FileRead {
            path: dir.display().to_string(),
            source: e,
        })?;

        let path = entry.path();
        let file_type = entry.file_type().map_err(|e| RvcError::FileRead {
            path: path.display().to_string(),
            source: e,
        })?;

        if file_type.is_dir() {
            dir_size_recursive(&path, total)?;
        } else {
            let meta = std::fs::metadata(&path).map_err(|e| RvcError::FileRead {
                path: path.display().to_string(),
                source: e,
            })?;
            *total += meta.len();
        }
    }

    Ok(())
}

/// Hash an in-memory byte slice using the selected algorithm.
pub fn hash_bytes(data: &[u8], algorithm: HashAlgorithm) -> Result<String> {
    match algorithm {
        HashAlgorithm::Md5 => {
            let mut hasher = Md5::new();
            Md5Digest::update(&mut hasher, data);
            Ok(format!("{:x}", Md5Digest::finalize(hasher)))
        }
        HashAlgorithm::Sha256 => {
            let mut hasher = Sha256::new();
            Sha2Digest::update(&mut hasher, data);
            Ok(format!("{:x}", Sha2Digest::finalize(hasher)))
        }
        HashAlgorithm::Blake2b => {
            let mut hasher = Blake2b512::new();
            Blake2Digest::update(&mut hasher, data);
            Ok(format!("{:x}", Blake2Digest::finalize(hasher)))
        }
    }
}

/// Hash a file using the selected algorithm.
pub fn hash_file(path: &Path, algorithm: HashAlgorithm) -> Result<String> {
    let file = File::open(path).map_err(|e| RvcError::FileRead {
        path: path.display().to_string(),
        source: e,
    })?;

    let mut reader = BufReader::new(file);
    let mut buffer = [0u8; 8192];

    match algorithm {
        HashAlgorithm::Md5 => {
            let mut hasher = Md5::new();
            loop {
                let bytes_read = reader.read(&mut buffer).map_err(|e| RvcError::FileRead {
                    path: path.display().to_string(),
                    source: e,
                })?;
                if bytes_read == 0 {
                    break;
                }
                Md5Digest::update(&mut hasher, &buffer[..bytes_read]);
            }
            Ok(format!("{:x}", Md5Digest::finalize(hasher)))
        }
        HashAlgorithm::Sha256 => {
            let mut hasher = Sha256::new();
            loop {
                let bytes_read = reader.read(&mut buffer).map_err(|e| RvcError::FileRead {
                    path: path.display().to_string(),
                    source: e,
                })?;
                if bytes_read == 0 {
                    break;
                }
                Sha2Digest::update(&mut hasher, &buffer[..bytes_read]);
            }
            Ok(format!("{:x}", Sha2Digest::finalize(hasher)))
        }
        HashAlgorithm::Blake2b => {
            let mut hasher = Blake2b512::new();
            loop {
                let bytes_read = reader.read(&mut buffer).map_err(|e| RvcError::FileRead {
                    path: path.display().to_string(),
                    source: e,
                })?;
                if bytes_read == 0 {
                    break;
                }
                Blake2Digest::update(&mut hasher, &buffer[..bytes_read]);
            }
            Ok(format!("{:x}", Blake2Digest::finalize(hasher)))
        }
    }
}

/// Return the size (bytes) of a regular file.
pub fn get_file_size(path: &Path) -> Result<u64> {
    let metadata = std::fs::metadata(path).map_err(|e| RvcError::FileRead {
        path: path.display().to_string(),
        source: e,
    })?;
    Ok(metadata.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::{NamedTempFile, TempDir};

    #[test]
    fn test_hash_algorithms() {
        let mut file = NamedTempFile::new().unwrap();
        writeln!(file, "test content").unwrap();

        let path = file.path();

        let md5_hash = hash_file(path, HashAlgorithm::Md5).unwrap();
        assert!(!md5_hash.is_empty());
        assert_eq!(md5_hash.len(), 32);

        let sha256_hash = hash_file(path, HashAlgorithm::Sha256).unwrap();
        assert!(!sha256_hash.is_empty());
        assert_eq!(sha256_hash.len(), 64);

        let blake2_hash = hash_file(path, HashAlgorithm::Blake2b).unwrap();
        assert!(!blake2_hash.is_empty());
    }

    #[test]
    fn test_hash_path_file() {
        let mut file = NamedTempFile::new().unwrap();
        writeln!(file, "test content").unwrap();

        let file_hash = hash_file(file.path(), HashAlgorithm::Sha256).unwrap();
        let path_hash = hash_path(file.path(), HashAlgorithm::Sha256).unwrap();
        assert_eq!(file_hash, path_hash);
    }

    #[test]
    fn test_hash_path_directory() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("a.txt"), "aaa").unwrap();
        std::fs::write(dir.path().join("b.txt"), "bbb").unwrap();

        let hash1 = hash_path(dir.path(), HashAlgorithm::Sha256).unwrap();
        assert!(!hash1.is_empty());

        // Same content = same hash
        let dir2 = TempDir::new().unwrap();
        std::fs::write(dir2.path().join("a.txt"), "aaa").unwrap();
        std::fs::write(dir2.path().join("b.txt"), "bbb").unwrap();

        let hash2 = hash_path(dir2.path(), HashAlgorithm::Sha256).unwrap();
        assert_eq!(hash1, hash2);

        // Different content = different hash
        std::fs::write(dir2.path().join("b.txt"), "ccc").unwrap();
        let hash3 = hash_path(dir2.path(), HashAlgorithm::Sha256).unwrap();
        assert_ne!(hash1, hash3);
    }

    #[test]
    fn test_hash_path_nested_directory() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("sub/deep")).unwrap();
        std::fs::write(dir.path().join("top.txt"), "top").unwrap();
        std::fs::write(dir.path().join("sub/mid.txt"), "mid").unwrap();
        std::fs::write(dir.path().join("sub/deep/bottom.txt"), "bottom").unwrap();

        let hash = hash_path(dir.path(), HashAlgorithm::Sha256).unwrap();
        assert!(!hash.is_empty());

        let entries = collect_directory_entries(dir.path(), HashAlgorithm::Sha256).unwrap();
        assert_eq!(entries.len(), 3);
        // Should be sorted
        assert_eq!(entries[0].relative_path, "sub/deep/bottom.txt");
        assert_eq!(entries[1].relative_path, "sub/mid.txt");
        assert_eq!(entries[2].relative_path, "top.txt");
    }

    #[test]
    fn test_get_path_size_directory() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("a.txt"), "aaaa").unwrap(); // 4 bytes
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/b.txt"), "bb").unwrap(); // 2 bytes

        let size = get_path_size(dir.path()).unwrap();
        assert_eq!(size, 6);
    }
}
