use crate::error::{ArtflowError, Result};
use crate::graph::{
  ExecutionClass, LocalNode, NodeContext, NodeDescriptor, NodeOutput, NodePack, NodeRegistry,
  SocketSpec,
};
use crate::value::{AlphaMode, ColorSpace, ImageData, Value, ValueType};
use image::{RgbaImage, imageops::FilterType};
use serde_json::json;

/// Parses a `#RRGGBB` hex color into RGB bytes.
pub fn parse_hex_rgb(hex_str: &str) -> Result<[u8; 3]> {
  let clean = hex_str.trim().strip_prefix('#').unwrap_or(hex_str.trim());
  if clean.len() != 6 {
    return Err(ArtflowError::Other(format!(
      "Expected `#RRGGBB` hex color, got `{hex_str}`"
    )));
  }
  let bytes = hex::decode(clean)
    .map_err(|_| ArtflowError::Other(format!("Invalid hex color `{hex_str}`")))?;
  Ok([bytes[0], bytes[1], bytes[2]])
}

pub fn parse_filter(name: &str) -> Result<FilterType> {
  match name {
    "lanczos3" => Ok(FilterType::Lanczos3),
    "nearest" => Ok(FilterType::Nearest),
    "triangle" => Ok(FilterType::Triangle),
    "catmull_rom" => Ok(FilterType::CatmullRom),
    other => Err(ArtflowError::Other(format!(
      "Unknown resize filter `{other}` (expected lanczos3, nearest, triangle, catmull_rom)"
    ))),
  }
}

/// Resizes a straight-alpha RGBA image in premultiplied space (avoiding dark edge halos)
/// and restores straight alpha.
pub fn resize_rgba_premultiplied(
  img: &ImageData,
  width: u32,
  height: u32,
  filter: FilterType,
) -> Result<ImageData> {
  if width == 0 || height == 0 {
    return Err(ArtflowError::Other("Resize dimensions must be > 0".into()));
  }
  let mut premul = vec![0u8; img.rgba.len()];
  for (src, dst) in img.rgba.chunks_exact(4).zip(premul.chunks_exact_mut(4)) {
    let a = src[3] as f32 / 255.0;
    dst[0] = (src[0] as f32 * a + 0.5).clamp(0.0, 255.0) as u8;
    dst[1] = (src[1] as f32 * a + 0.5).clamp(0.0, 255.0) as u8;
    dst[2] = (src[2] as f32 * a + 0.5).clamp(0.0, 255.0) as u8;
    dst[3] = src[3];
  }
  let src_buf = RgbaImage::from_raw(img.width, img.height, premul)
    .ok_or_else(|| ArtflowError::Other("Invalid RGBA buffer for resize".into()))?;
  let resized = image::imageops::resize(&src_buf, width, height, filter);
  let mut straight = resized.into_raw();
  for px in straight.chunks_exact_mut(4) {
    let a = px[3];
    if a == 0 {
      px[0] = 0;
      px[1] = 0;
      px[2] = 0;
    } else if a < 255 {
      let inv = 255.0 / (a as f32);
      px[0] = (px[0] as f32 * inv + 0.5).clamp(0.0, 255.0) as u8;
      px[1] = (px[1] as f32 * inv + 0.5).clamp(0.0, 255.0) as u8;
      px[2] = (px[2] as f32 * inv + 0.5).clamp(0.0, 255.0) as u8;
    }
  }
  ImageData::new(width, height, img.color_space, AlphaMode::Straight, straight)
}

pub struct ImageResizeNode;

impl LocalNode for ImageResizeNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "image.resize@1".into(),
      title: "Resize Image".into(),
      category: "Image".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![SocketSpec::required("image", ValueType::Image)],
      outputs: vec![SocketSpec::required("rgba", ValueType::Image)],
    }
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&["width", "height", "filter"])
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let img = ctx.input("image")?.as_image()?;
    let width = ctx.param_u32("width", img.width)?;
    let height = ctx.param_u32("height", width)?;
    let filter_name = ctx
      .param("filter")
      .and_then(serde_json::Value::as_str)
      .unwrap_or("lanczos3");
    let filter = parse_filter(filter_name)?;
    let out_img = resize_rgba_premultiplied(img, width, height, filter)?;
    let cov = out_img.alpha_coverage();
    Ok(
      NodeOutput::single("rgba", Value::Image(out_img))
        .with_metric("width", json!(width))
        .with_metric("height", json!(height))
        .with_metric("filter", json!(filter_name))
        .with_metric("alpha_coverage", json!((cov * 10000.0).round() / 10000.0)),
    )
  }
}

/// Composites `fg` (straight alpha) over `bg` (straight alpha or opaque) at `(ox, oy)`.
pub fn blit_over(
  bg: &mut [u8],
  bg_w: u32,
  bg_h: u32,
  fg: &ImageData,
  ox: i32,
  oy: i32,
) {
  for y in 0..fg.height {
    let dy = oy + y as i32;
    if dy < 0 || dy >= bg_h as i32 {
      continue;
    }
    for x in 0..fg.width {
      let dx = ox + x as i32;
      if dx < 0 || dx >= bg_w as i32 {
        continue;
      }
      let si = ((y * fg.width + x) * 4) as usize;
      let sa = fg.rgba[si + 3] as f32 / 255.0;
      if sa <= 0.0 {
        continue;
      }
      let di = ((dy as u32 * bg_w + dx as u32) * 4) as usize;
      let da = bg[di + 3] as f32 / 255.0;
      let out_a = sa + da * (1.0 - sa);
      if out_a <= 0.0 {
        continue;
      }
      let inv = 1.0 - sa;
      for ch in 0..3 {
        let premul = fg.rgba[si + ch] as f32 * sa + bg[di + ch] as f32 * da * inv;
        bg[di + ch] = (premul / out_a + 0.5).clamp(0.0, 255.0) as u8;
      }
      bg[di + 3] = (out_a * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
    }
  }
}

/// Minimal deterministic 5x7 ASCII bitmap font (zero system font dependencies).
fn glyph_5x7(ch: char) -> [u8; 7] {
  match ch.to_ascii_uppercase() {
    'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
    'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
    'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
    'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
    'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
    'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
    'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
    'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
    'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
    'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
    'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
    'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
    'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
    'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
    'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
    'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
    'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
    'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
    'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
    'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
    'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
    'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
    'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
    'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
    'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
    'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
    '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
    '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
    '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
    '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
    '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
    '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
    '6' => [0x0E, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x0E],
    '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
    '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
    '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x01, 0x0E],
    '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
    ':' => [0x00, 0x04, 0x00, 0x00, 0x00, 0x04, 0x00],
    '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04],
    '%' => [0x19, 0x19, 0x02, 0x04, 0x08, 0x13, 0x13],
    '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
    ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
    '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
    '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
    _ => [0x00; 7],
  }
}

pub fn draw_text(
  buf: &mut [u8],
  w: u32,
  h: u32,
  x: i32,
  y: i32,
  text: &str,
  color: [u8; 3],
  scale: u32,
) {
  let step = (6 * scale) as i32;
  for (idx, ch) in text.chars().enumerate() {
    let rows = glyph_5x7(ch);
    let gx = x + idx as i32 * step;
    for (ry, bits) in rows.iter().enumerate() {
      for rx in 0..5 {
        if (bits >> (4 - rx)) & 1 == 1 {
          for sy in 0..scale {
            for sx in 0..scale {
              let px = gx + (rx as u32 * scale + sx) as i32;
              let py = y + (ry as u32 * scale + sy) as i32;
              if px >= 0 && py >= 0 && px < w as i32 && py < h as i32 {
                let di = ((py as u32 * w + px as u32) * 4) as usize;
                buf[di] = color[0];
                buf[di + 1] = color[1];
                buf[di + 2] = color[2];
                buf[di + 3] = 255;
              }
            }
          }
        }
      }
    }
  }
}

pub fn draw_hline(buf: &mut [u8], w: u32, h: u32, x0: u32, x1: u32, y: u32, color: [u8; 3]) {
  if y >= h {
    return;
  }
  for x in x0..x1.min(w) {
    let di = ((y * w + x) * 4) as usize;
    buf[di] = color[0];
    buf[di + 1] = color[1];
    buf[di + 2] = color[2];
    buf[di + 3] = 255;
  }
}

fn string_list_param(ctx: &NodeContext<'_>, key: &str) -> Vec<String> {
  ctx
    .param(key)
    .and_then(serde_json::Value::as_array)
    .map(|arr| {
      arr
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(str::to_string)
        .collect()
    })
    .unwrap_or_default()
}

/// Generic image grid / labeled contact-sheet node.
/// Supports either:
/// - Row-major grid of `rows * cols` input images, OR
/// - Multi-width contact sheet when `widths: [...]` is specified (one row per input image,
///   one aspect-ratio-preserving resized column per declared width).
/// Transparent RGBA by default unless a `background` socket or param is provided.
pub struct ImageGridNode;

impl LocalNode for ImageGridNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "image.grid@1".into(),
      title: "Image Grid".into(),
      category: "Image".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![
        SocketSpec::required("images", ValueType::List(Box::new(ValueType::Image))),
        SocketSpec::optional("background", ValueType::Params),
      ],
      outputs: vec![SocketSpec::required("rgba", ValueType::Image)],
    }
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&[
      "cols",
      "row_labels",
      "col_labels",
      "corner_label",
      "header_title",
      "widths",
      "filter",
      "background",
      "padding",
      "cell_width",
      "cell_height",
      "text_color",
      "sub_color",
      "divider_color",
    ])
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let items = ctx.input("images")?.as_list()?;
    let row_labels = string_list_param(ctx, "row_labels");
    let mut col_labels = string_list_param(ctx, "col_labels");

    let widths: Option<Vec<u32>> = ctx
      .param("widths")
      .and_then(serde_json::Value::as_array)
      .map(|arr| {
        arr
          .iter()
          .filter_map(|v| v.as_u64().and_then(|n| u32::try_from(n).ok()))
          .collect()
      });

    let (rows, cols, tiles): (usize, usize, Vec<ImageData>) = if let Some(widths) = &widths {
      if widths.is_empty() {
        return Err(ArtflowError::Other(
          "image.grid@1 `widths` must not be empty".into(),
        ));
      }
      let filter_name = ctx
        .param("filter")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("lanczos3");
      let filter = parse_filter(filter_name)?;
      if col_labels.is_empty() {
        col_labels = widths.iter().map(|w| format!("{w} PX")).collect();
      }
      let mut expanded = Vec::with_capacity(items.len() * widths.len());
      for item in items {
        let src = item.as_image()?;
        for &w in widths {
          let h = if src.width == 0 {
            w
          } else {
            ((src.height as u64 * w as u64 + (src.width as u64 / 2)) / src.width as u64).max(1)
              as u32
          };
          expanded.push(resize_rgba_premultiplied(src, w, h, filter)?);
        }
      }
      (items.len(), widths.len(), expanded)
    } else {
      let cols = if !col_labels.is_empty() {
        col_labels.len()
      } else if let Some(explicit_cols) = ctx.param_opt_u32("cols")? {
        explicit_cols.max(1) as usize
      } else if !row_labels.is_empty() {
        items.len().div_ceil(row_labels.len()).max(1)
      } else {
        items.len().max(1)
      };
      let rows = if !row_labels.is_empty() {
        row_labels.len()
      } else {
        items.len().div_ceil(cols.max(1)).max(1)
      };
      if items.len() != rows * cols {
        return Err(ArtflowError::Other(format!(
          "image.grid@1 received {} images for {}x{} grid",
          items.len(),
          rows,
          cols
        )));
      }
      let mut list = Vec::with_capacity(items.len());
      for item in items {
        list.push(item.as_image()?.clone());
      }
      (rows, cols, list)
    };

    let bg_rgb: Option<[u8; 3]> = if let Some(val) = ctx.inputs.get("background") {
      let hex = val
        .as_params()?
        .as_str()
        .ok_or_else(|| ArtflowError::Other("Expected a `#RRGGBB` background color".into()))?;
      Some(parse_hex_rgb(hex)?)
    } else if let Some(hex) = ctx.param("background").and_then(serde_json::Value::as_str) {
      Some(parse_hex_rgb(hex)?)
    } else {
      None
    };

    let padding = ctx.param_u32("padding", 16)?;
    let max_tile_w = tiles.iter().map(|t| t.width).max().unwrap_or(64);
    let max_tile_h = tiles.iter().map(|t| t.height).max().unwrap_or(64);
    let max_col_label_w = col_labels
      .iter()
      .map(|s| s.len() as u32 * 12 + padding)
      .max()
      .unwrap_or(0);
    let cell_w = ctx.param_u32(
      "cell_width",
      (max_tile_w + padding * 2).max(max_col_label_w).max(64),
    )?;
    let cell_h = ctx.param_u32("cell_height", (max_tile_h + padding * 2).max(64))?;

    let corner_label = ctx
      .param("corner_label")
      .or_else(|| ctx.param("header_title"))
      .and_then(serde_json::Value::as_str)
      .unwrap_or("")
      .trim();

    let max_row_label_chars = row_labels
      .iter()
      .map(|s| s.len())
      .chain((!corner_label.is_empty()).then_some(corner_label.len()))
      .max()
      .unwrap_or(0);
    let label_col_w = if max_row_label_chars == 0 {
      padding
    } else {
      (max_row_label_chars as u32 * 12 + 40).max(120)
    };
    let has_header = !col_labels.is_empty() || !corner_label.is_empty();
    let header_h = if has_header { 54 } else { padding };
    let sheet_w = label_col_w + cols as u32 * cell_w + padding;
    let sheet_h = header_h + rows as u32 * cell_h + padding;

    let mut rgba = vec![0u8; (sheet_w * sheet_h * 4) as usize];
    let alpha_mode = if let Some(bg) = bg_rgb {
      for px in rgba.chunks_exact_mut(4) {
        px[0] = bg[0];
        px[1] = bg[1];
        px[2] = bg[2];
        px[3] = 255;
      }
      AlphaMode::Opaque
    } else {
      AlphaMode::Straight
    };

    // Neutral luminance-contrasted labels and dividers (overridable via params).
    let light_bg = bg_rgb.is_some_and(|[r, g, b]| {
      0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32 >= 140.0
    });
    let default_text = if light_bg {
      [0x1A, 0x20, 0x28]
    } else {
      [0xEB, 0xF0, 0xF5]
    };
    let default_sub = if light_bg {
      [0x3B, 0x47, 0x56]
    } else {
      [0xC5, 0xD1, 0xDE]
    };
    let default_divider = if light_bg {
      [0xB4, 0xBE, 0xCA]
    } else {
      [0x58, 0x64, 0x74]
    };
    let text_color = match ctx.param("text_color").and_then(serde_json::Value::as_str) {
      Some(hex) => parse_hex_rgb(hex)?,
      None => default_text,
    };
    let sub_color = match ctx.param("sub_color").and_then(serde_json::Value::as_str) {
      Some(hex) => parse_hex_rgb(hex)?,
      None => default_sub,
    };
    let divider_color = match ctx
      .param("divider_color")
      .and_then(serde_json::Value::as_str)
    {
      Some(hex) => parse_hex_rgb(hex)?,
      None => default_divider,
    };

    if has_header {
      if !corner_label.is_empty() {
        draw_text(&mut rgba, sheet_w, sheet_h, 20, 20, corner_label, text_color, 2);
      }
      for (c, label) in col_labels.iter().enumerate() {
        let cx = label_col_w + c as u32 * cell_w + cell_w / 2;
        let text_w = (label.len() as u32 * 12) as i32;
        draw_text(
          &mut rgba,
          sheet_w,
          sheet_h,
          cx as i32 - text_w / 2,
          20,
          label,
          sub_color,
          2,
        );
      }
    }

    for r in 0..rows {
      let y0 = header_h + r as u32 * cell_h;
      if has_header || r > 0 {
        let x0 = 20u32.min(sheet_w);
        let x1 = sheet_w.saturating_sub(20);
        if x1 > x0 {
          draw_hline(&mut rgba, sheet_w, sheet_h, x0, x1, y0, divider_color);
        }
      }
      if let Some(label) = row_labels.get(r) {
        draw_text(
          &mut rgba,
          sheet_w,
          sheet_h,
          20,
          (y0 + cell_h / 2) as i32 - 7,
          label,
          text_color,
          2,
        );
      }
      for c in 0..cols {
        let img = &tiles[r * cols + c];
        let cx = (label_col_w + c as u32 * cell_w + cell_w / 2) as i32;
        let cy = (y0 + cell_h / 2) as i32;
        blit_over(
          &mut rgba,
          sheet_w,
          sheet_h,
          img,
          cx - (img.width as i32) / 2,
          cy - (img.height as i32) / 2,
        );
      }
    }

    let sheet = ImageData::new(sheet_w, sheet_h, ColorSpace::Srgb, alpha_mode, rgba)?;
    let mut out = NodeOutput::single("rgba", Value::Image(sheet))
      .with_metric("width", json!(sheet_w))
      .with_metric("height", json!(sheet_h))
      .with_metric("rows", json!(rows))
      .with_metric("cols", json!(cols));
    if let Some(w) = widths {
      out = out.with_metric("widths", json!(w));
    }
    Ok(out)
  }
}

#[derive(Debug, Clone)]
pub struct ImageDiffResult {
  pub sheet: ImageData,
  pub max_channel_delta: u8,
  pub mean_abs_delta: f64,
  pub diff_pixel_pct: f64,
  pub identical: bool,
}

/// Computes a side-by-side + 4x amplified pixel-diff composite sheet and metrics.
pub fn compute_image_diff(
  a: &ImageData,
  b: &ImageData,
  label_a: &str,
  label_b: &str,
) -> Result<ImageDiffResult> {
  let w = a.width.max(b.width);
  let h = a.height.max(b.height);
  let mut diff_rgba = vec![0u8; (w * h * 4) as usize];

  let mut max_delta = 0u8;
  let mut sum_delta = 0u64;
  let mut diff_pixels = 0u64;
  let total_pixels = (w as u64) * (h as u64);

  for y in 0..h {
    for x in 0..w {
      let pa = if x < a.width && y < a.height {
        let i = ((y * a.width + x) * 4) as usize;
        [a.rgba[i], a.rgba[i + 1], a.rgba[i + 2], a.rgba[i + 3]]
      } else {
        [0, 0, 0, 0]
      };
      let pb = if x < b.width && y < b.height {
        let i = ((y * b.width + x) * 4) as usize;
        [b.rgba[i], b.rgba[i + 1], b.rgba[i + 2], b.rgba[i + 3]]
      } else {
        [0, 0, 0, 0]
      };
      let dr = pa[0].abs_diff(pb[0]);
      let dg = pa[1].abs_diff(pb[1]);
      let db = pa[2].abs_diff(pb[2]);
      let da = pa[3].abs_diff(pb[3]);
      let px_max = dr.max(dg).max(db).max(da);
      if px_max > 0 {
        diff_pixels += 1;
      }
      max_delta = max_delta.max(px_max);
      sum_delta += dr as u64 + dg as u64 + db as u64 + da as u64;

      let di = ((y * w + x) * 4) as usize;
      if px_max == 0 {
        diff_rgba[di] = 22;
        diff_rgba[di + 1] = 28;
        diff_rgba[di + 2] = 36;
        diff_rgba[di + 3] = 255;
      } else {
        diff_rgba[di] = (px_max as u16 * 4).min(255) as u8;
        diff_rgba[di + 1] = (dg as u16 * 3).min(255) as u8;
        diff_rgba[di + 2] = (da as u16 * 4).min(255) as u8;
        diff_rgba[di + 3] = 255;
      }
    }
  }

  let diff_img = ImageData::new(w, h, ColorSpace::Srgb, AlphaMode::Opaque, diff_rgba)?;
  let pad = 16u32;
  let header = 36u32;
  let sheet_w = pad * 4 + w * 3;
  let sheet_h = header + h + pad;
  let mut sheet = vec![0u8; (sheet_w * sheet_h * 4) as usize];
  for px in sheet.chunks_exact_mut(4) {
    px[0] = 26;
    px[1] = 34;
    px[2] = 44;
    px[3] = 255;
  }

  for panel in 0..2 {
    let px0 = pad + panel * (w + pad);
    for y in 0..h {
      for x in 0..w {
        let check = ((x / 8) + (y / 8)) % 2 == 0;
        let c = if check { 46u8 } else { 36u8 };
        let di = (((header + y) * sheet_w + (px0 + x)) * 4) as usize;
        sheet[di] = c;
        sheet[di + 1] = c + 4;
        sheet[di + 2] = c + 8;
        sheet[di + 3] = 255;
      }
    }
  }

  draw_text(&mut sheet, sheet_w, sheet_h, pad as i32, 12, label_a, [0xE6, 0xF1, 0xF8], 2);
  draw_text(
    &mut sheet,
    sheet_w,
    sheet_h,
    (pad * 2 + w) as i32,
    12,
    label_b,
    [0xE6, 0xF1, 0xF8],
    2,
  );
  draw_text(
    &mut sheet,
    sheet_w,
    sheet_h,
    (pad * 3 + w * 2) as i32,
    12,
    "DIFF 4X",
    [0xFF, 0xB8, 0x6C],
    2,
  );

  blit_over(&mut sheet, sheet_w, sheet_h, a, pad as i32, header as i32);
  blit_over(
    &mut sheet,
    sheet_w,
    sheet_h,
    b,
    (pad * 2 + w) as i32,
    header as i32,
  );
  blit_over(
    &mut sheet,
    sheet_w,
    sheet_h,
    &diff_img,
    (pad * 3 + w * 2) as i32,
    header as i32,
  );

  let mean_abs_delta = if total_pixels == 0 {
    0.0
  } else {
    sum_delta as f64 / (total_pixels as f64 * 4.0)
  };
  let diff_pixel_pct = if total_pixels == 0 {
    0.0
  } else {
    (diff_pixels as f64 / total_pixels as f64) * 100.0
  };
  Ok(ImageDiffResult {
    sheet: ImageData::new(sheet_w, sheet_h, ColorSpace::Srgb, AlphaMode::Opaque, sheet)?,
    max_channel_delta: max_delta,
    mean_abs_delta,
    diff_pixel_pct,
    identical: max_delta == 0 && a.width == b.width && a.height == b.height,
  })
}

pub struct ImageDiffNode;

impl LocalNode for ImageDiffNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "image.diff@1".into(),
      title: "Image Diff".into(),
      category: "Image".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![
        SocketSpec::required("a", ValueType::Image),
        SocketSpec::required("b", ValueType::Image),
      ],
      outputs: vec![SocketSpec::required("sheet", ValueType::Image)],
    }
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&[])
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let a = ctx.input("a")?.as_image()?;
    let b = ctx.input("b")?.as_image()?;
    let res = compute_image_diff(a, b, "A", "B")?;
    Ok(
      NodeOutput::single("sheet", Value::Image(res.sheet))
        .with_metric("identical", json!(res.identical))
        .with_metric("max_channel_delta", json!(res.max_channel_delta))
        .with_metric(
          "mean_abs_delta",
          json!((res.mean_abs_delta * 10000.0).round() / 10000.0),
        )
        .with_metric(
          "diff_pixel_pct",
          json!((res.diff_pixel_pct * 1000.0).round() / 1000.0),
        ),
    )
  }
}

fn opaque_bounds(img: &ImageData, threshold: u8) -> Option<(u32, u32, u32, u32)> {
  let (mut min_x, mut min_y) = (img.width, img.height);
  let (mut max_x, mut max_y) = (0u32, 0u32);
  let mut found = false;
  for y in 0..img.height {
    for x in 0..img.width {
      let a = img.rgba[((y * img.width + x) * 4 + 3) as usize];
      if a > threshold {
        found = true;
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
      }
    }
  }
  found.then_some((min_x, min_y, max_x, max_y))
}

/// Trims transparent borders and pads/centers onto a target canvas size & margin.
pub struct ImageTrimPadNode;

impl LocalNode for ImageTrimPadNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "image.trim_pad@1".into(),
      title: "Trim & Pad".into(),
      category: "Image".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![SocketSpec::required("image", ValueType::Image)],
      outputs: vec![SocketSpec::required("rgba", ValueType::Image)],
    }
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&["alpha_threshold", "margin", "width", "height", "fit", "anchor"])
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let img = ctx.input("image")?.as_image()?;
    let threshold = ctx.param_u32("alpha_threshold", 0)?.min(255) as u8;
    let margin = ctx.param_u32("margin", 0)?;
    let fit = ctx.param_bool("fit", false)?;
    let anchor = ctx
      .param("anchor")
      .and_then(serde_json::Value::as_str)
      .unwrap_or("center");

    let Some((min_x, min_y, max_x, max_y)) = opaque_bounds(img, threshold) else {
      let out_w = ctx.param_u32("width", img.width.max(1))?;
      let out_h = ctx.param_u32("height", img.height.max(1))?;
      let out = ImageData::new(
        out_w,
        out_h,
        img.color_space,
        AlphaMode::Straight,
        vec![0u8; (out_w * out_h * 4) as usize],
      )?;
      return Ok(
        NodeOutput::single("rgba", Value::Image(out))
          .with_metric("empty", json!(true))
          .with_metric("width", json!(out_w))
          .with_metric("height", json!(out_h)),
      );
    };

    let crop_w = max_x - min_x + 1;
    let crop_h = max_y - min_y + 1;
    let mut cropped_rgba = vec![0u8; (crop_w * crop_h * 4) as usize];
    for y in 0..crop_h {
      let src_row = (((min_y + y) * img.width + min_x) * 4) as usize;
      let dst_row = ((y * crop_w) * 4) as usize;
      let row_bytes = (crop_w * 4) as usize;
      cropped_rgba[dst_row..dst_row + row_bytes]
        .copy_from_slice(&img.rgba[src_row..src_row + row_bytes]);
    }
    let mut subject = ImageData::new(
      crop_w,
      crop_h,
      img.color_space,
      AlphaMode::Straight,
      cropped_rgba,
    )?;

    let out_w = ctx.param_u32("width", crop_w + margin * 2)?;
    let out_h = ctx.param_u32("height", crop_h + margin * 2)?;
    if out_w == 0 || out_h == 0 {
      return Err(ArtflowError::Other(
        "image.trim_pad@1 target dimensions must be > 0".into(),
      ));
    }

    if fit {
      let avail_w = out_w.saturating_sub(margin * 2).max(1);
      let avail_h = out_h.saturating_sub(margin * 2).max(1);
      let scale = (avail_w as f64 / subject.width as f64)
        .min(avail_h as f64 / subject.height as f64);
      let new_w = ((subject.width as f64 * scale).round() as u32).max(1);
      let new_h = ((subject.height as f64 * scale).round() as u32).max(1);
      if new_w != subject.width || new_h != subject.height {
        let filter_name = ctx
          .param("filter")
          .and_then(serde_json::Value::as_str)
          .unwrap_or("lanczos3");
        subject = resize_rgba_premultiplied(&subject, new_w, new_h, parse_filter(filter_name)?)?;
      }
    }

    let (ox, oy) = match anchor {
      "top_left" => (margin as i32, margin as i32),
      "bottom_center" => (
        (out_w as i32 - subject.width as i32) / 2,
        out_h as i32 - margin as i32 - subject.height as i32,
      ),
      "center" => (
        (out_w as i32 - subject.width as i32) / 2,
        (out_h as i32 - subject.height as i32) / 2,
      ),
      other => {
        return Err(ArtflowError::Other(format!(
          "Unknown anchor `{other}` (expected center, top_left, bottom_center)"
        )));
      }
    };

    let mut out_rgba = vec![0u8; (out_w * out_h * 4) as usize];
    blit_over(&mut out_rgba, out_w, out_h, &subject, ox, oy);
    let out = ImageData::new(out_w, out_h, img.color_space, AlphaMode::Straight, out_rgba)?;
    Ok(
      NodeOutput::single("rgba", Value::Image(out))
        .with_metric("width", json!(out_w))
        .with_metric("height", json!(out_h))
        .with_metric("trimmed_width", json!(crop_w))
        .with_metric("trimmed_height", json!(crop_h)),
    )
  }
}

/// Layers a foreground image over a background image with blend mode, offset, opacity, and optional mask.
pub struct ImageCompositeNode;

impl LocalNode for ImageCompositeNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "image.composite@1".into(),
      title: "Composite Image".into(),
      category: "Image".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![
        SocketSpec::required("background", ValueType::Image),
        SocketSpec::required("foreground", ValueType::Image),
        SocketSpec::optional("mask", ValueType::Image),
      ],
      outputs: vec![SocketSpec::required("rgba", ValueType::Image)],
    }
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&["blend", "offset_x", "offset_y", "opacity"])
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let bg = ctx.input("background")?.as_image()?;
    let fg = ctx.input("foreground")?.as_image()?;
    let mask = match ctx.inputs.get("mask") {
      Some(v) => Some(v.as_image()?),
      None => None,
    };
    let blend = ctx
      .param("blend")
      .and_then(serde_json::Value::as_str)
      .unwrap_or("over");
    if !matches!(blend, "over" | "multiply" | "add" | "screen") {
      return Err(ArtflowError::Other(format!(
        "Unknown blend mode `{blend}` (expected over, multiply, add, screen)"
      )));
    }
    let ox = ctx
      .param("offset_x")
      .and_then(serde_json::Value::as_i64)
      .unwrap_or(0) as i32;
    let oy = ctx
      .param("offset_y")
      .and_then(serde_json::Value::as_i64)
      .unwrap_or(0) as i32;
    let opacity = ctx.param_f64("opacity", 1.0)?.clamp(0.0, 1.0) as f32;

    let mut out = bg.rgba.clone();
    for y in 0..fg.height {
      let dy = oy + y as i32;
      if dy < 0 || dy >= bg.height as i32 {
        continue;
      }
      for x in 0..fg.width {
        let dx = ox + x as i32;
        if dx < 0 || dx >= bg.width as i32 {
          continue;
        }
        let si = ((y * fg.width + x) * 4) as usize;
        let di = ((dy as u32 * bg.width + dx as u32) * 4) as usize;
        let mask_factor = if let Some(m) = mask {
          if x < m.width && y < m.height {
            let mi = ((y * m.width + x) * 4) as usize;
            let luma = (0.2126 * m.rgba[mi] as f32
              + 0.7152 * m.rgba[mi + 1] as f32
              + 0.0722 * m.rgba[mi + 2] as f32)
              / 255.0;
            luma * (m.rgba[mi + 3] as f32 / 255.0)
          } else {
            0.0
          }
        } else {
          1.0
        };
        let sa = (fg.rgba[si + 3] as f32 / 255.0) * opacity * mask_factor;
        if sa <= 0.0 {
          continue;
        }
        let da = out[di + 3] as f32 / 255.0;
        let out_a = sa + da * (1.0 - sa);
        if out_a <= 0.0 {
          continue;
        }
        for ch in 0..3 {
          let s = fg.rgba[si + ch] as f32 / 255.0;
          let d = out[di + ch] as f32 / 255.0;
          let blended = match blend {
            "over" => s,
            "multiply" => s * d,
            "add" => (s + d).min(1.0),
            "screen" => 1.0 - (1.0 - s) * (1.0 - d),
            other => {
              return Err(ArtflowError::Other(format!(
                "Unknown blend mode `{other}` (expected over, multiply, add, screen)"
              )));
            }
          };
          let premul = sa * ((1.0 - da) * s + da * blended) + (1.0 - sa) * da * d;
          out[di + ch] = ((premul / out_a) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
        out[di + 3] = (out_a * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
      }
    }

    let img = ImageData::new(bg.width, bg.height, bg.color_space, AlphaMode::Straight, out)?;
    Ok(
      NodeOutput::single("rgba", Value::Image(img))
        .with_metric("width", json!(bg.width))
        .with_metric("height", json!(bg.height))
        .with_metric("blend", json!(blend)),
    )
  }
}

/// Dilates visible RGB outward into zero-alpha pixels to eliminate dark mipmap fringes.
pub struct ImageAlphaBleedNode;

impl LocalNode for ImageAlphaBleedNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "image.alpha_bleed@1".into(),
      title: "Alpha Bleed".into(),
      category: "Image".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![SocketSpec::required("image", ValueType::Image)],
      outputs: vec![SocketSpec::required("rgba", ValueType::Image)],
    }
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&["iterations", "alpha_threshold"])
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let img = ctx.input("image")?.as_image()?;
    let iterations = ctx.param_u32("iterations", 8)?;
    let threshold = ctx.param_u32("alpha_threshold", 0)?.min(255) as u8;
    let w = img.width as usize;
    let h = img.height as usize;

    let mut rgba = img.rgba.clone();
    // Seed dilation from opaque pixels above `threshold`, while NEVER modifying RGB of
    // visible semi-transparent edge pixels (`alpha > 0`).
    let mut filled: Vec<bool> = (0..w * h).map(|i| rgba[i * 4 + 3] > threshold).collect();
    let (mut edge_r, mut edge_g, mut edge_b, mut edge_n) = (0u64, 0u64, 0u64, 0u64);
    for i in 0..w * h {
      if filled[i] {
        edge_r += rgba[i * 4] as u64;
        edge_g += rgba[i * 4 + 1] as u64;
        edge_b += rgba[i * 4 + 2] as u64;
        edge_n += 1;
      }
    }

    for _ in 0..iterations {
      let mut next_rgba = rgba.clone();
      let mut next_filled = filled.clone();
      let mut changed = false;
      for y in 0..h {
        for x in 0..w {
          let idx = y * w + x;
          if filled[idx] || rgba[idx * 4 + 3] > 0 {
            continue;
          }
          let (mut sr, mut sg, mut sb, mut count) = (0u32, 0u32, 0u32, 0u32);
          for dy in -1i32..=1 {
            let ny = y as i32 + dy;
            if ny < 0 || ny >= h as i32 {
              continue;
            }
            for dx in -1i32..=1 {
              if dx == 0 && dy == 0 {
                continue;
              }
              let nx = x as i32 + dx;
              if nx < 0 || nx >= w as i32 {
                continue;
              }
              let nidx = ny as usize * w + nx as usize;
              if filled[nidx] {
                sr += rgba[nidx * 4] as u32;
                sg += rgba[nidx * 4 + 1] as u32;
                sb += rgba[nidx * 4 + 2] as u32;
                count += 1;
              }
            }
          }
          if count > 0 {
            next_rgba[idx * 4] = ((sr + count / 2) / count) as u8;
            next_rgba[idx * 4 + 1] = ((sg + count / 2) / count) as u8;
            next_rgba[idx * 4 + 2] = ((sb + count / 2) / count) as u8;
            next_filled[idx] = true;
            changed = true;
          }
        }
      }
      rgba = next_rgba;
      filled = next_filled;
      if !changed {
        break;
      }
    }

    if edge_n > 0 {
      let avg_r = ((edge_r + edge_n / 2) / edge_n) as u8;
      let avg_g = ((edge_g + edge_n / 2) / edge_n) as u8;
      let avg_b = ((edge_b + edge_n / 2) / edge_n) as u8;
      for i in 0..w * h {
        if !filled[i] && rgba[i * 4 + 3] == 0 {
          rgba[i * 4] = avg_r;
          rgba[i * 4 + 1] = avg_g;
          rgba[i * 4 + 2] = avg_b;
        }
      }
    }

    let out = ImageData::new(img.width, img.height, img.color_space, img.alpha, rgba)?;
    Ok(
      NodeOutput::single("rgba", Value::Image(out))
        .with_metric("iterations", json!(iterations)),
    )
  }
}

/// Generic image quality validator asserting dimensions, transparent margins, and alpha coverage.
pub struct ImageValidateNode;

impl LocalNode for ImageValidateNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "image.validate@1".into(),
      title: "Validate Image".into(),
      category: "Image".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![SocketSpec::required("image", ValueType::Image)],
      outputs: vec![SocketSpec::required("rgba", ValueType::Image)],
    }
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&[
      "width",
      "height",
      "min_width",
      "min_height",
      "min_margin",
      "min_alpha_coverage",
      "max_alpha_coverage",
      "fail_on_error",
    ])
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let img = ctx.input("image")?.as_image()?;
    let fail_on_error = ctx.param_bool("fail_on_error", true)?;
    let cov = img.alpha_coverage();
    let bounds = opaque_bounds(img, 0);
    let (m_left, m_top, m_right, m_bottom, min_margin_actual) = match bounds {
      Some((x0, y0, x1, y1)) => {
        let ml = x0;
        let mt = y0;
        let mr = img.width.saturating_sub(x1 + 1);
        let mb = img.height.saturating_sub(y1 + 1);
        (ml, mt, mr, mb, ml.min(mt).min(mr).min(mb))
      }
      None => (img.width, img.height, img.width, img.height, 0),
    };

    let mut failures: Vec<(String, String)> = Vec::new();
    if let Some(w) = ctx.param_opt_u32("width")?
      && img.width != w
    {
      failures.push((
        "WIDTH_MISMATCH".into(),
        format!("Expected width {w}, got {}", img.width),
      ));
    }
    if let Some(h) = ctx.param_opt_u32("height")?
      && img.height != h
    {
      failures.push((
        "HEIGHT_MISMATCH".into(),
        format!("Expected height {h}, got {}", img.height),
      ));
    }
    if let Some(mw) = ctx.param_opt_u32("min_width")?
      && img.width < mw
    {
      failures.push((
        "MIN_WIDTH".into(),
        format!("Width {} is below min_width {mw}", img.width),
      ));
    }
    if let Some(mh) = ctx.param_opt_u32("min_height")?
      && img.height < mh
    {
      failures.push((
        "MIN_HEIGHT".into(),
        format!("Height {} is below min_height {mh}", img.height),
      ));
    }
    if let Some(mm) = ctx.param_opt_u32("min_margin")?
      && (bounds.is_none() || min_margin_actual < mm)
    {
      failures.push((
        "MARGIN_TOO_SMALL".into(),
        format!("Transparent border margin {min_margin_actual}px is below min_margin {mm}px"),
      ));
    }
    if let Some(min_cov) = ctx.param_opt_f64("min_alpha_coverage")?
      && cov < min_cov
    {
      failures.push((
        "ALPHA_COVERAGE_LOW".into(),
        format!("Alpha coverage {cov:.4} is below {min_cov:.4}"),
      ));
    }
    if let Some(max_cov) = ctx.param_opt_f64("max_alpha_coverage")?
      && cov > max_cov
    {
      failures.push((
        "ALPHA_COVERAGE_HIGH".into(),
        format!("Alpha coverage {cov:.4} exceeds {max_cov:.4}"),
      ));
    }

    if fail_on_error && !failures.is_empty() {
      let msg = failures
        .iter()
        .map(|(_, m)| m.as_str())
        .collect::<Vec<_>>()
        .join("; ");
      return Err(ArtflowError::NodeExecution {
        node: ctx.node_id.into(),
        node_type: "image.validate@1".into(),
        message: msg,
      });
    }

    let mut out = NodeOutput::single("rgba", Value::Image(img.clone()))
      .with_metric("width", json!(img.width))
      .with_metric("height", json!(img.height))
      .with_metric("alpha_coverage", json!((cov * 10000.0).round() / 10000.0))
      .with_metric("margin_left", json!(m_left))
      .with_metric("margin_top", json!(m_top))
      .with_metric("margin_right", json!(m_right))
      .with_metric("margin_bottom", json!(m_bottom))
      .with_metric("min_margin", json!(min_margin_actual))
      .with_metric("passed", json!(failures.is_empty()));
    for (code, msg) in failures {
      out = out.with_diagnostic("warning", code, msg);
    }
    Ok(out)
  }
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
  let max = r.max(g).max(b);
  let min = r.min(g).min(b);
  let l = 0.5 * (max + min);
  let d = max - min;
  if d < 1e-6 {
    return (0.0, 0.0, l);
  }
  let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6);
  let mut h = if (max - r).abs() < 1e-6 {
    ((g - b) / d) % 6.0
  } else if (max - g).abs() < 1e-6 {
    (b - r) / d + 2.0
  } else {
    (r - g) / d + 4.0
  };
  h *= 60.0;
  if h < 0.0 {
    h += 360.0;
  }
  (h, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
  let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
  let hp = h.rem_euclid(360.0) / 60.0;
  let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
  let (r1, g1, b1) = if hp < 1.0 {
    (c, x, 0.0)
  } else if hp < 2.0 {
    (x, c, 0.0)
  } else if hp < 3.0 {
    (0.0, c, x)
  } else if hp < 4.0 {
    (0.0, x, c)
  } else if hp < 5.0 {
    (x, 0.0, c)
  } else {
    (c, 0.0, x)
  };
  let m = l - 0.5 * c;
  (
    (r1 + m).clamp(0.0, 1.0),
    (g1 + m).clamp(0.0, 1.0),
    (b1 + m).clamp(0.0, 1.0),
  )
}

/// Alpha-safe hue/saturation/lightness/contrast/tint/opacity color adjustment.
pub struct ImageColorAdjustNode;

impl LocalNode for ImageColorAdjustNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "image.color_adjust@1".into(),
      title: "Color Adjust".into(),
      category: "Image".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![
        SocketSpec::required("image", ValueType::Image),
        SocketSpec::optional("tint", ValueType::Params),
      ],
      outputs: vec![SocketSpec::required("rgba", ValueType::Image)],
    }
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&[
      "hue_shift",
      "saturation",
      "lightness",
      "contrast",
      "tint",
      "tint_strength",
      "opacity",
    ])
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let img = ctx.input("image")?.as_image()?;
    let hue_shift = ctx.param_f64("hue_shift", 0.0)? as f32;
    let sat_mul = ctx.param_f64("saturation", 1.0)?.max(0.0) as f32;
    let light_add = ctx.param_f64("lightness", 0.0)?.clamp(-1.0, 1.0) as f32;
    let contrast = ctx.param_f64("contrast", 1.0)?.max(0.0) as f32;
    let tint_strength = ctx.param_f64("tint_strength", 0.0)?.clamp(0.0, 1.0) as f32;
    let opacity = ctx.param_f64("opacity", 1.0)?.clamp(0.0, 1.0) as f32;

    let tint_rgb = if let Some(v) = ctx.inputs.get("tint") {
      let hex = v
        .as_params()?
        .as_str()
        .ok_or_else(|| ArtflowError::Other("Expected `#RRGGBB` tint color".into()))?;
      Some(parse_hex_rgb(hex)?)
    } else if let Some(hex) = ctx.param("tint").and_then(serde_json::Value::as_str) {
      Some(parse_hex_rgb(hex)?)
    } else {
      None
    };

    let mut rgba = img.rgba.clone();
    for px in rgba.chunks_exact_mut(4) {
      if px[3] == 0 {
        continue;
      }
      let (h, s, l) = rgb_to_hsl(px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0);
      let (mut r, mut g, mut b) = hsl_to_rgb(
        h + hue_shift,
        (s * sat_mul).clamp(0.0, 1.0),
        (l + light_add).clamp(0.0, 1.0),
      );
      r = ((r - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
      g = ((g - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
      b = ((b - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
      if let Some(t) = tint_rgb
        && tint_strength > 0.0
      {
        r = r * (1.0 - tint_strength) + (t[0] as f32 / 255.0) * tint_strength;
        g = g * (1.0 - tint_strength) + (t[1] as f32 / 255.0) * tint_strength;
        b = b * (1.0 - tint_strength) + (t[2] as f32 / 255.0) * tint_strength;
      }
      px[0] = (r * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
      px[1] = (g * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
      px[2] = (b * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
      px[3] = (px[3] as f32 * opacity + 0.5).clamp(0.0, 255.0) as u8;
    }

    let out_alpha = if opacity < 1.0 {
      AlphaMode::Straight
    } else {
      img.alpha
    };
    let out = ImageData::new(img.width, img.height, img.color_space, out_alpha, rgba)?;
    Ok(NodeOutput::single("rgba", Value::Image(out)))
  }
}

fn sample_channel(img: &ImageData, idx: usize, source: &str) -> Result<u8> {
  let base = idx * 4;
  match source {
    "r" => Ok(img.rgba[base]),
    "g" => Ok(img.rgba[base + 1]),
    "b" => Ok(img.rgba[base + 2]),
    "a" => Ok(img.rgba[base + 3]),
    "luma" => {
      let y = 0.2126 * img.rgba[base] as f32
        + 0.7152 * img.rgba[base + 1] as f32
        + 0.0722 * img.rgba[base + 2] as f32;
      Ok((y + 0.5).clamp(0.0, 255.0) as u8)
    }
    other => Err(ArtflowError::Other(format!(
      "Unknown channel source `{other}` (expected r, g, b, a, luma)"
    ))),
  }
}

/// Packs/swizzles R/G/B/A channels from up to four separate input images (e.g. ORM maps, alpha masks).
pub struct ImageChannelPackNode;

impl LocalNode for ImageChannelPackNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "image.channel_pack@1".into(),
      title: "Channel Pack".into(),
      category: "Image".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![
        SocketSpec::optional("r", ValueType::Image),
        SocketSpec::optional("g", ValueType::Image),
        SocketSpec::optional("b", ValueType::Image),
        SocketSpec::optional("a", ValueType::Image),
      ],
      outputs: vec![SocketSpec::required("rgba", ValueType::Image)],
    }
  }

  fn known_params(&self) -> Option<&'static [&'static str]> {
    Some(&[
      "width",
      "height",
      "r_source",
      "g_source",
      "b_source",
      "a_source",
      "r_fill",
      "g_fill",
      "b_fill",
      "a_fill",
      "r_invert",
      "g_invert",
      "b_invert",
      "a_invert",
    ])
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let slots = ["r", "g", "b", "a"];
    let mut imgs: [Option<&ImageData>; 4] = [None; 4];
    let mut dims: Option<(u32, u32)> = None;
    for (i, name) in slots.iter().enumerate() {
      if let Some(v) = ctx.inputs.get(*name) {
        let img = v.as_image()?;
        if let Some((w, h)) = dims {
          if img.width != w || img.height != h {
            return Err(ArtflowError::Other(format!(
              "Channel `{name}` dimensions {}x{} do not match {w}x{h}",
              img.width, img.height
            )));
          }
        } else {
          dims = Some((img.width, img.height));
        }
        imgs[i] = Some(img);
      }
    }
    let (w, h) = match dims {
      Some(d) => d,
      None => (ctx.param_u32("width", 1)?, ctx.param_u32("height", 1)?),
    };
    if w == 0 || h == 0 {
      return Err(ArtflowError::Other(
        "image.channel_pack@1 dimensions must be > 0".into(),
      ));
    }

    let defaults = [0u32, 0, 0, 255];
    let mut sources = ["r", "g", "b", "a"];
    let mut fills = [0u8; 4];
    let mut inverts = [false; 4];
    for (i, name) in slots.iter().enumerate() {
      if let Some(s) = ctx
        .param(&format!("{name}_source"))
        .and_then(serde_json::Value::as_str)
      {
        if !matches!(s, "r" | "g" | "b" | "a" | "luma") {
          return Err(ArtflowError::Other(format!(
            "Unknown channel source `{s}` for `{name}_source` (expected r, g, b, a, luma)"
          )));
        }
        sources[i] = s;
      }
      fills[i] = ctx.param_u32(&format!("{name}_fill"), defaults[i])?.min(255) as u8;
      inverts[i] = ctx.param_bool(&format!("{name}_invert"), false)?;
    }

    let pixels = (w as usize)
      .checked_mul(h as usize)
      .ok_or_else(|| ArtflowError::Other("image.channel_pack@1 dimensions overflow".into()))?;
    let mut rgba = vec![0u8; pixels * 4];
    for idx in 0..pixels {
      for ch in 0..4 {
        let mut val = match imgs[ch] {
          Some(img) => sample_channel(img, idx, sources[ch])?,
          None => fills[ch],
        };
        if inverts[ch] {
          val = 255 - val;
        }
        rgba[idx * 4 + ch] = val;
      }
    }

    let out = ImageData::new(w, h, ColorSpace::Srgb, AlphaMode::Straight, rgba)?;
    Ok(
      NodeOutput::single("rgba", Value::Image(out))
        .with_metric("width", json!(w))
        .with_metric("height", json!(h)),
    )
  }
}

pub struct ImagePack;

impl NodePack for ImagePack {
  fn id(&self) -> &'static str {
    "image"
  }

  fn register(&self, registry: &mut NodeRegistry) {
    registry.register_local(ImageResizeNode);
    registry.register_local(ImageGridNode);
    registry.register_local(ImageDiffNode);
    registry.register_local(ImageTrimPadNode);
    registry.register_local(ImageCompositeNode);
    registry.register_local(ImageAlphaBleedNode);
    registry.register_local(ImageValidateNode);
    registry.register_local(ImageColorAdjustNode);
    registry.register_local(ImageChannelPackNode);
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::collections::BTreeMap;

  fn solid(w: u32, h: u32, px: [u8; 4]) -> ImageData {
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..w * h {
      rgba.extend_from_slice(&px);
    }
    ImageData::new(w, h, ColorSpace::Srgb, AlphaMode::Straight, rgba).unwrap()
  }

  #[test]
  fn trim_pad_alpha_bleed_composite_and_channel_pack_work() {
    // 8x8 with a 2x2 opaque red square at (3,3)
    let mut buf = vec![0u8; 8 * 8 * 4];
    for y in 3..5 {
      for x in 3..5 {
        let i = (y * 8 + x) * 4;
        buf[i..i + 4].copy_from_slice(&[240, 20, 40, 255]);
      }
    }
    let sprite = ImageData::new(8, 8, ColorSpace::Srgb, AlphaMode::Straight, buf).unwrap();

    // Trim & pad to 6x6 with margin 1
    let trimmed = ImageTrimPadNode
      .execute(&NodeContext {
        node_id: "tp",
        inputs: &BTreeMap::from([("image".into(), Value::Image(sprite.clone()))]),
        params: &BTreeMap::from([("margin".into(), json!(1))]),
      })
      .unwrap();
    let trimmed_img = trimmed.values["rgba"].as_image().unwrap();
    assert_eq!((trimmed_img.width, trimmed_img.height), (4, 4));

    // Validate margin=1 passes and margin=2 fails
    assert!(
      ImageValidateNode
        .execute(&NodeContext {
          node_id: "v",
          inputs: &BTreeMap::from([("image".into(), Value::Image(trimmed_img.clone()))]),
          params: &BTreeMap::from([("min_margin".into(), json!(1))]),
        })
        .is_ok()
    );
    assert!(
      ImageValidateNode
        .execute(&NodeContext {
          node_id: "v",
          inputs: &BTreeMap::from([("image".into(), Value::Image(trimmed_img.clone()))]),
          params: &BTreeMap::from([("min_margin".into(), json!(2))]),
        })
        .is_err()
    );

    // Alpha bleed propagates red into transparent border pixels while keeping alpha=0
    let bled = ImageAlphaBleedNode
      .execute(&NodeContext {
        node_id: "ab",
        inputs: &BTreeMap::from([("image".into(), Value::Image(trimmed_img.clone()))]),
        params: &BTreeMap::from([("iterations".into(), json!(2))]),
      })
      .unwrap();
    let bled_img = bled.values["rgba"].as_image().unwrap();
    assert_eq!(&bled_img.rgba[0..4], &[240, 20, 40, 0]);

    // Channel pack R from red image, G constant 128, B inverted from blue image, A=255
    let packed = ImageChannelPackNode
      .execute(&NodeContext {
        node_id: "cp",
        inputs: &BTreeMap::from([
          ("r".into(), Value::Image(solid(2, 2, [200, 0, 0, 255]))),
          ("b".into(), Value::Image(solid(2, 2, [0, 0, 55, 255]))),
        ]),
        params: &BTreeMap::from([
          ("g_fill".into(), json!(128)),
          ("b_invert".into(), json!(true)),
        ]),
      })
      .unwrap();
    let packed_img = packed.values["rgba"].as_image().unwrap();
    assert_eq!(&packed_img.rgba[0..4], &[200, 128, 200, 255]);
  }

  #[test]
  fn image_grid_supports_transparent_default_and_aspect_preserving_widths() {
    let rect = solid(20, 10, [10, 200, 150, 255]);
    let out = ImageGridNode
      .execute(&NodeContext {
        node_id: "grid",
        inputs: &BTreeMap::from([("images".into(), Value::List(vec![Value::Image(rect)]))]),
        params: &BTreeMap::from([("widths".into(), json!([10, 4]))]),
      })
      .unwrap();
    let sheet = out.values["rgba"].as_image().unwrap();
    assert_eq!(sheet.alpha, AlphaMode::Straight);
    assert_eq!(sheet.rgba[3], 0, "default grid background should be transparent");
    assert_eq!(out.metrics["rows"], json!(1));
    assert_eq!(out.metrics["cols"], json!(2));
  }
}
