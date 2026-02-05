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
    use tempfile::NamedTempFile;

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
}
