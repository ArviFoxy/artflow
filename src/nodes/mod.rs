pub mod color;
pub mod direction;
pub mod format;
pub mod image_ops;
pub mod loaders;
pub mod params;

use crate::graph::NodeRegistry;
use crate::provider::StandardProviderPack;

/// Registers all standard library node packs through the unified `NodeRegistry::register_pack` API.
pub fn register_standard_packs(registry: &mut NodeRegistry) {
  registry.register_pack(loaders::CoreLoaderPack);
  registry.register_pack(format::TextPack);
  registry.register_pack(params::ParamsPack);
  registry.register_pack(color::ColorPack);
  registry.register_pack(direction::MathPack);
  registry.register_pack(image_ops::ImagePack);
  registry.register_pack(StandardProviderPack);
}

/// Alias kept for callers upgrading from earlier versions.
pub fn register_builtin_nodes(registry: &mut NodeRegistry) {
  register_standard_packs(registry);
}
