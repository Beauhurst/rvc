use thiserror::Error;

#[derive(Error, Debug)]
pub enum RvcError {
    #[error("Failed to read file '{path}': {source}")]
    FileRead {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("Failed to write file '{path}': {source}")]
    FileWrite {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("Failed to parse YAML in '{path}': {source}")]
    YamlParse {
        path: String,
        #[source]
        source: serde_yaml::Error,
    },

    #[error("Step '{name}' not found")]
    StepNotFound { name: String },

    #[error("Circular dependency detected in pipeline")]
    CircularDependency,

    #[error("Command execution failed for step '{step}': {message}")]
    CommandFailed { step: String, message: String },

    #[error("Invalid hash algorithm: {0}")]
    InvalidHashAlgorithm(String),

    #[error("Missing dependency '{dep}' for step '{step}'")]
    MissingDependency { step: String, dep: String },

    #[error("Dependency '{dep}' for step '{step}' is not up to date: {status}")]
    DependencyNotUpToDate {
        step: String,
        dep: String,
        status: String,
    },

    #[error("Configuration file not found: {0}")]
    ConfigNotFound(String),

    #[error("File not found: {0}")]
    FileNotFound(String),

    #[error("Invalid format: {0}")]
    InvalidFormat(String),

    #[error("Step '{step}': name '{name}' used in both {first} and {second}")]
    DuplicateEnvVar {
        step: String,
        name: String,
        first: String,
        second: String,
    },
}

pub type Result<T> = std::result::Result<T, RvcError>;
