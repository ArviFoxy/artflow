pub mod cli;
mod editor;
pub mod engine;
pub mod error;
pub mod graph;
pub mod lockfile;
pub mod nodes;
pub mod provider;
pub mod store;
pub mod value;
pub mod viewer;
mod watch;

pub use cli::run_cli;
pub use error::{ArtflowError, Result};
pub use graph::{
  Diagnostic, ExecutionClass, LoadedProject, LocalNode, NodeContext, NodeDescriptor, NodeOutput,
  NodeRegistry, SocketSpec,
};
pub use nodes::register_builtin_nodes;
pub use value::{AlphaMode, ColorSpace, ImageData, Value, ValueType};

/// Builds a fresh registry pre-populated with all built-in framework nodes.
pub fn default_registry() -> NodeRegistry {
  let mut registry = NodeRegistry::new();
  register_builtin_nodes(&mut registry);
  registry
}
