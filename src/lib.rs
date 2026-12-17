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
  Diagnostic, ExecutionClass, LoadedFile, LoadedProject, LoaderContext, LoaderNode, LocalNode,
  NodeContext, NodeDescriptor, NodeOutput, NodePack, NodeRegistry, NodeUiBundle, SocketSpec,
  UiAsset,
};
pub use nodes::{register_builtin_nodes, register_standard_packs};
pub use provider::{ProviderContext, ProviderNode, SecretStore};
pub use value::{AlphaMode, AssetData, ColorSpace, ImageData, Value, ValueType};

/// Builds a fresh registry populated with Artflow's standard library node packs.
pub fn default_registry() -> NodeRegistry {
  let mut registry = NodeRegistry::new();
  register_standard_packs(&mut registry);
  registry
}
