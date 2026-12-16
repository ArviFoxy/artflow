use crate::error::{ArtflowError, Result};
use crate::graph::{ExecutionClass, LocalNode, NodeContext, NodeDescriptor, NodeOutput, SocketSpec};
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

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let img = ctx.input("image")?.as_image()?;
    let width = ctx.param_u32("width", img.width)?;
    let height = ctx.param_u32("height", width)?;
    let filter_name = ctx
      .param("filter")
      .and_then(serde_json::Value::as_str)
      .unwrap_or("lanczos3");
    let filter = match filter_name {
      "lanczos3" => FilterType::Lanczos3,
      "nearest" => FilterType::Nearest,
      "triangle" => FilterType::Triangle,
      "catmull_rom" => FilterType::CatmullRom,
      other => {
        return Err(ArtflowError::Other(format!(
          "Unknown resize filter `{other}` (expected lanczos3, nearest, triangle, catmull_rom)"
        )));
      }
    };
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

/// Composites `fg` (straight alpha) over `bg` (opaque or straight alpha) at `(ox, oy)`.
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
      let inv = 1.0 - sa;
      bg[di] = (fg.rgba[si] as f32 * sa + bg[di] as f32 * inv + 0.5).clamp(0.0, 255.0) as u8;
      bg[di + 1] =
        (fg.rgba[si + 1] as f32 * sa + bg[di + 1] as f32 * inv + 0.5).clamp(0.0, 255.0) as u8;
      bg[di + 2] =
        (fg.rgba[si + 2] as f32 * sa + bg[di + 2] as f32 * inv + 0.5).clamp(0.0, 255.0) as u8;
      bg[di + 3] = 255;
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

pub struct ImageGridNode;

impl LocalNode for ImageGridNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "image.grid@1".into(),
      title: "Comparison Grid".into(),
      category: "Image".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![SocketSpec::required(
        "images",
        ValueType::List(Box::new(ValueType::Image)),
      )],
      outputs: vec![SocketSpec::required("rgba", ValueType::Image)],
    }
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let items = ctx.input("images")?.as_list()?;
    let row_labels: Vec<String> = ctx
      .param("row_labels")
      .and_then(serde_json::Value::as_array)
      .map(|arr| {
        arr
          .iter()
          .filter_map(serde_json::Value::as_str)
          .map(str::to_string)
          .collect()
      })
      .unwrap_or_default();
    let col_labels: Vec<String> = ctx
      .param("col_labels")
      .and_then(serde_json::Value::as_array)
      .map(|arr| {
        arr
          .iter()
          .filter_map(serde_json::Value::as_str)
          .map(str::to_string)
          .collect()
      })
      .unwrap_or_default();

    let cols = if !col_labels.is_empty() {
      col_labels.len()
    } else {
      ctx.param_u32("cols", items.len().max(1) as u32)? as usize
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

    let bg_hex = ctx
      .param("background")
      .and_then(serde_json::Value::as_str)
      .unwrap_or("#325467");
    let bg = parse_hex_rgb(bg_hex)?;
    let cell_w = ctx.param_u32("cell_width", 150)?;
    let cell_h = ctx.param_u32("cell_height", 116)?;
    let label_col_w = if row_labels.is_empty() { 20 } else { 156 };
    let header_h = if col_labels.is_empty() { 20 } else { 54 };
    let sheet_w = label_col_w + cols as u32 * cell_w + 20;
    let sheet_h = header_h + rows as u32 * cell_h + 10;

    let mut rgba = vec![0u8; (sheet_w * sheet_h * 4) as usize];
    for px in rgba.chunks_exact_mut(4) {
      px[0] = bg[0];
      px[1] = bg[1];
      px[2] = bg[2];
      px[3] = 255;
    }

    if !col_labels.is_empty() {
      let header_title = ctx
        .param("header_title")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("ITEM");
      draw_text(&mut rgba, sheet_w, sheet_h, 20, 20, header_title, [0xF5, 0xFA, 0xFC], 2);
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
          [0xB5, 0xE8, 0xD5],
          2,
        );
      }
    }

    for r in 0..rows {
      let y0 = header_h + r as u32 * cell_h;
      draw_hline(&mut rgba, sheet_w, sheet_h, 20, sheet_w - 20, y0, [0x54, 0x71, 0x83]);
      if let Some(label) = row_labels.get(r) {
        draw_text(
          &mut rgba,
          sheet_w,
          sheet_h,
          20,
          (y0 + cell_h / 2) as i32 - 7,
          label,
          [0xD9, 0xF7, 0xF3],
          2,
        );
      }
      for c in 0..cols {
        let img = items[r * cols + c].as_image()?;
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

    let sheet = ImageData::new(sheet_w, sheet_h, ColorSpace::Srgb, AlphaMode::Opaque, rgba)?;
    Ok(
      NodeOutput::single("rgba", Value::Image(sheet))
        .with_metric("width", json!(sheet_w))
        .with_metric("height", json!(sheet_h))
        .with_metric("rows", json!(rows))
        .with_metric("cols", json!(cols)),
    )
  }
}

/// Renders one row per input image across a list of declared display widths in a single node.
pub struct ImageScaleSheetNode;

impl LocalNode for ImageScaleSheetNode {
  fn descriptor(&self) -> NodeDescriptor {
    NodeDescriptor {
      type_id: "image.scale_sheet@1".into(),
      title: "Scale Sheet".into(),
      category: "Image".into(),
      execution_class: ExecutionClass::Local,
      inputs: vec![
        SocketSpec::required("images", ValueType::List(Box::new(ValueType::Image))),
        SocketSpec::optional("background", ValueType::Struct("yaml".into())),
      ],
      outputs: vec![SocketSpec::required("rgba", ValueType::Image)],
    }
  }

  fn execute(&self, ctx: &NodeContext<'_>) -> Result<NodeOutput> {
    let items = ctx.input("images")?.as_list()?;
    let widths: Vec<u32> = ctx
      .param("widths")
      .and_then(serde_json::Value::as_array)
      .map(|arr| {
        arr
          .iter()
          .filter_map(|v| v.as_u64().and_then(|n| u32::try_from(n).ok()))
          .collect()
      })
      .unwrap_or_else(|| vec![96, 40, 18]);
    if widths.is_empty() {
      return Err(ArtflowError::Other(
        "image.scale_sheet@1 requires at least one width".into(),
      ));
    }
    let filter_name = ctx
      .param("filter")
      .and_then(serde_json::Value::as_str)
      .unwrap_or("lanczos3");
    let filter = match filter_name {
      "lanczos3" => FilterType::Lanczos3,
      "nearest" => FilterType::Nearest,
      "triangle" => FilterType::Triangle,
      "catmull_rom" => FilterType::CatmullRom,
      other => {
        return Err(ArtflowError::Other(format!(
          "Unknown resize filter `{other}`"
        )));
      }
    };
    let row_labels: Vec<String> = ctx
      .param("row_labels")
      .and_then(serde_json::Value::as_array)
      .map(|arr| {
        arr
          .iter()
          .filter_map(serde_json::Value::as_str)
          .map(str::to_string)
          .collect()
      })
      .unwrap_or_default();

    let bg_hex = if let Some(value) = ctx.inputs.get("background") {
      value.as_struct("yaml")?.0.as_str()
        .ok_or_else(|| ArtflowError::Other("Expected a hex background color".into()))?
    } else {
      ctx.param("background").and_then(serde_json::Value::as_str).unwrap_or("#325467")
    };
    let bg = parse_hex_rgb(bg_hex)?;
    let max_w = widths.iter().copied().max().unwrap_or(96);
    let cell_w = ctx.param_u32("cell_width", (max_w + 54).max(140))?;
    let cell_h = ctx.param_u32("cell_height", (max_w + 20).max(116))?;
    let label_col_w = if row_labels.is_empty() { 20 } else { 148 };
    let header_h = 54u32;
    let rows = items.len();
    let cols = widths.len();
    let sheet_w = label_col_w + cols as u32 * cell_w + 20;
    let sheet_h = header_h + rows as u32 * cell_h + 10;

    let mut rgba = vec![0u8; (sheet_w * sheet_h * 4) as usize];
    for px in rgba.chunks_exact_mut(4) {
      px[0] = bg[0];
      px[1] = bg[1];
      px[2] = bg[2];
      px[3] = 255;
    }

    let header_title = ctx
      .param("header_title")
      .and_then(serde_json::Value::as_str)
      .unwrap_or("MOLECULE");
    draw_text(
      &mut rgba,
      sheet_w,
      sheet_h,
      20,
      20,
      header_title,
      [0xF5, 0xFA, 0xFC],
      2,
    );
    for (c, &w) in widths.iter().enumerate() {
      let label = format!("{w} PX");
      let cx = label_col_w + c as u32 * cell_w + cell_w / 2;
      let text_w = (label.len() as u32 * 12) as i32;
      draw_text(
        &mut rgba,
        sheet_w,
        sheet_h,
        cx as i32 - text_w / 2,
        20,
        &label,
        [0xB5, 0xE8, 0xD5],
        2,
      );
    }

    for (r, item) in items.iter().enumerate() {
      let src_img = item.as_image()?;
      let y0 = header_h + r as u32 * cell_h;
      draw_hline(&mut rgba, sheet_w, sheet_h, 20, sheet_w - 20, y0, [0x54, 0x71, 0x83]);
      if let Some(label) = row_labels.get(r) {
        draw_text(
          &mut rgba,
          sheet_w,
          sheet_h,
          20,
          (y0 + cell_h / 2) as i32 - 7,
          label,
          [0xD9, 0xF7, 0xF3],
          2,
        );
      }
      for (c, &w) in widths.iter().enumerate() {
        let tile = resize_rgba_premultiplied(src_img, w, w, filter)?;
        let cx = (label_col_w + c as u32 * cell_w + cell_w / 2) as i32;
        let cy = (y0 + cell_h / 2) as i32;
        blit_over(
          &mut rgba,
          sheet_w,
          sheet_h,
          &tile,
          cx - (tile.width as i32) / 2,
          cy - (tile.height as i32) / 2,
        );
      }
    }

    let sheet = ImageData::new(sheet_w, sheet_h, ColorSpace::Srgb, AlphaMode::Opaque, rgba)?;
    Ok(
      NodeOutput::single("rgba", Value::Image(sheet))
        .with_metric("width", json!(sheet_w))
        .with_metric("height", json!(sheet_h))
        .with_metric("widths", json!(widths))
        .with_metric("rows", json!(rows))
        .with_metric("cols", json!(cols)),
    )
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
pub fn compute_image_diff(a: &ImageData, b: &ImageData, label_a: &str, label_b: &str) -> Result<ImageDiffResult> {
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
        // Subtle dark slate for identical pixels.
        diff_rgba[di] = 22;
        diff_rgba[di + 1] = 28;
        diff_rgba[di + 2] = 36;
        diff_rgba[di + 3] = 255;
      } else {
        // 4x amplified heat highlight (magenta/amber).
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

  // Draw dark checkerboard behind A and B so alpha differences are clearly visible.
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
