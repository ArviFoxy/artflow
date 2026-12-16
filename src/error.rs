use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ArtflowError {
  #[error("IO error at {path}: {source}")]
  Io {
    path: PathBuf,
    #[source]
    source: std::io::Error,
  },

  #[error("YAML parse error in {path}: {message}")]
  YamlParse { path: PathBuf, message: String },

  #[error("Duplicate YAML key `{key}` in {path} (line {line})")]
  DuplicateYamlKey {
    path: PathBuf,
    key: String,
    line: usize,
  },

  #[error("Validation error in {path} (node `{node}`, socket `{socket}`): {message}")]
  Validation {
    path: PathBuf,
    node: String,
    socket: String,
    message: String,
  },

  #[error("Cycle detected in pipeline `{pipeline}` involving nodes: {nodes}")]
  Cycle { pipeline: String, nodes: String },

  #[error("Path `{path}` escapes declared source roots")]
  PathEscape { path: PathBuf },

  #[error("Unresolved Git LFS pointer at {path}: pull LFS objects before running")]
  UnresolvedLfsPointer { path: PathBuf },

  #[error("Node `{node}` ({node_type}) execution failed: {message}")]
  NodeExecution {
    node: String,
    node_type: String,
    message: String,
  },

  #[error("Paid generation blocked: {0}")]
  PaidBlocked(String),

  #[error("Verification failed: {0}")]
  Verification(String),

  #[error("{0}")]
  Other(String),
}

pub type Result<T> = std::result::Result<T, ArtflowError>;

impl ArtflowError {
  pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
    Self::Io {
      path: path.into(),
      source,
    }
  }
}
