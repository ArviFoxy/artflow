pub mod direction;
pub mod format;
pub mod image_ops;
pub mod loaders;

use crate::graph::NodeRegistry;
use crate::provider::register_provider_descriptors;

/// Registers all built-in framework nodes (loaders, text ops, image ops, provider descriptors).
pub fn register_builtin_nodes(registry: &mut NodeRegistry) {
  loaders::register_loader_descriptors(registry);
  registry.register_local(loaders::TextConcatNode);
  registry.register_local(format::FormatString);
  registry.register_local(direction::Direction3);
  registry.register_local(image_ops::ImageResizeNode);
  registry.register_local(image_ops::ImageGridNode);
  registry.register_local(image_ops::ImageScaleSheetNode);
  registry.register_local(image_ops::ImageDiffNode);
  register_provider_descriptors(registry);
}
