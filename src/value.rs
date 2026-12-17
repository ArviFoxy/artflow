use crate::error::{ArtflowError, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueType {
  Scalar,
  Text,
  Params,
  #[serde(alias = "bytes")]
  Asset,
  Image,
  List(Box<ValueType>),
  Struct(String),
}

impl std::fmt::Display for ValueType {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      Self::Scalar => write!(f, "scalar"),
      Self::Text => write!(f, "text"),
      Self::Params => write!(f, "params"),
      Self::Asset => write!(f, "asset"),
      Self::Image => write!(f, "image"),
      Self::List(inner) => write!(f, "list<{inner}>"),
      Self::Struct(name) => write!(f, "struct<{name}>"),
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorSpace {
  Srgb,
  Linear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlphaMode {
  Straight,
  Premultiplied,
  Opaque,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetData {
  pub media_type: String,
  pub extension: String,
  pub bytes: Vec<u8>,
  pub metadata: serde_json::Value,
}

impl AssetData {
  pub fn new(
    media_type: impl Into<String>,
    extension: impl Into<String>,
    bytes: Vec<u8>,
  ) -> Self {
    Self {
      media_type: media_type.into(),
      extension: extension.into(),
      bytes,
      metadata: serde_json::Value::Null,
    }
  }

  pub fn with_metadata(mut self, metadata: serde_json::Value) -> Self {
    self.metadata = metadata;
    self
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageData {
  pub width: u32,
  pub height: u32,
  pub color_space: ColorSpace,
  pub alpha: AlphaMode,
  pub rgba: Vec<u8>,
}

impl ImageData {
  pub fn new(
    width: u32,
    height: u32,
    color_space: ColorSpace,
    alpha: AlphaMode,
    rgba: Vec<u8>,
  ) -> Result<Self> {
    let expected = (width as usize)
      .checked_mul(height as usize)
      .and_then(|n| n.checked_mul(4))
      .ok_or_else(|| ArtflowError::Other("Image dimensions overflow".into()))?;
    if rgba.len() != expected {
      return Err(ArtflowError::Other(format!(
        "Image RGBA length {} does not match {}x{}x4 ({})",
        rgba.len(),
        width,
        height,
        expected
      )));
    }
    Ok(Self {
      width,
      height,
      color_space,
      alpha,
      rgba,
    })
  }

  /// Deterministic PNG encoder (fixed compression, no timestamps or variable metadata).
  pub fn encode_png(&self) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    {
      let mut encoder = png::Encoder::new(&mut out, self.width, self.height);
      encoder.set_color(png::ColorType::Rgba);
      encoder.set_depth(png::BitDepth::Eight);
      encoder.set_compression(png::Compression::Fast);
      encoder.set_filter(png::Filter::Sub);
      let mut writer = encoder
        .write_header()
        .map_err(|e| ArtflowError::Other(format!("PNG header error: {e}")))?;
      writer
        .write_image_data(&self.rgba)
        .map_err(|e| ArtflowError::Other(format!("PNG encode error: {e}")))?;
    }
    Ok(out)
  }

  /// Decode any PNG into straight-alpha 8-bit sRGB RGBA.
  pub fn decode_png(bytes: &[u8]) -> Result<Self> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
      .map_err(|e| ArtflowError::Other(format!("PNG decode error: {e}")))?;
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    Self::new(width, height, ColorSpace::Srgb, AlphaMode::Straight, rgba.into_raw())
  }

  pub fn alpha_coverage(&self) -> f64 {
    let total = (self.width as usize) * (self.height as usize);
    if total == 0 {
      return 0.0;
    }
    let non_zero = self.rgba.chunks_exact(4).filter(|px| px[3] > 0).count();
    non_zero as f64 / total as f64
  }
}

#[derive(Debug, Clone)]
pub enum Value {
  Scalar(f64),
  Text(String),
  Params(serde_json::Value),
  Asset(AssetData),
  Image(ImageData),
  List(Vec<Value>),
  Struct {
    type_name: String,
    json: serde_json::Value,
    payload: Vec<u8>,
  },
}

impl Value {
  pub fn value_type(&self) -> ValueType {
    match self {
      Self::Scalar(_) => ValueType::Scalar,
      Self::Text(_) => ValueType::Text,
      Self::Params(_) => ValueType::Params,
      Self::Asset(_) => ValueType::Asset,
      Self::Image(_) => ValueType::Image,
      Self::List(items) => {
        let inner = items
          .first()
          .map(Value::value_type)
          .unwrap_or(ValueType::Asset);
        ValueType::List(Box::new(inner))
      }
      Self::Struct { type_name, .. } => ValueType::Struct(type_name.clone()),
    }
  }

  pub fn as_scalar(&self) -> Result<f64> {
    match self {
      Self::Scalar(v) => Ok(*v),
      other => Err(ArtflowError::Other(format!(
        "Expected scalar, got {}",
        other.value_type()
      ))),
    }
  }

  pub fn as_text(&self) -> Result<&str> {
    match self {
      Self::Text(s) => Ok(s),
      other => Err(ArtflowError::Other(format!(
        "Expected text, got {}",
        other.value_type()
      ))),
    }
  }

  pub fn as_params(&self) -> Result<&serde_json::Value> {
    match self {
      Self::Params(v) => Ok(v),
      Self::Struct {
        type_name, json, ..
      } if type_name == "yaml" => Ok(json),
      other => Err(ArtflowError::Other(format!(
        "Expected params, got {}",
        other.value_type()
      ))),
    }
  }

  pub fn as_asset(&self) -> Result<&AssetData> {
    match self {
      Self::Asset(asset) => Ok(asset),
      other => Err(ArtflowError::Other(format!(
        "Expected asset, got {}",
        other.value_type()
      ))),
    }
  }

  pub fn as_image(&self) -> Result<&ImageData> {
    match self {
      Self::Image(img) => Ok(img),
      other => Err(ArtflowError::Other(format!(
        "Expected image, got {}",
        other.value_type()
      ))),
    }
  }

  pub fn as_list(&self) -> Result<&[Value]> {
    match self {
      Self::List(items) => Ok(items),
      other => Err(ArtflowError::Other(format!(
        "Expected list, got {}",
        other.value_type()
      ))),
    }
  }

  pub fn as_struct(&self, expected: &str) -> Result<(&serde_json::Value, &[u8])> {
    match self {
      Self::Struct {
        type_name,
        json,
        payload,
      } if type_name == expected => Ok((json, payload)),
      other => Err(ArtflowError::Other(format!(
        "Expected struct<{expected}>, got {}",
        other.value_type()
      ))),
    }
  }
}

/// Canonical length-delimited serialization of a serde_json::Value (sorted keys, normalized numbers).
pub fn canonical_json_bytes(val: &serde_json::Value) -> Result<Vec<u8>> {
  let mut buf = Vec::new();
  write_canonical_json(val, &mut buf)?;
  Ok(buf)
}

fn write_len_prefixed(buf: &mut Vec<u8>, bytes: &[u8]) {
  buf.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
  buf.extend_from_slice(bytes);
}

fn write_canonical_json(val: &serde_json::Value, buf: &mut Vec<u8>) -> Result<()> {
  match val {
    serde_json::Value::Null => buf.push(0x00),
    serde_json::Value::Bool(b) => {
      buf.push(0x01);
      buf.push(u8::from(*b));
    }
    serde_json::Value::Number(n) => {
      buf.push(0x02);
      let f = n
        .as_f64()
        .ok_or_else(|| ArtflowError::Other("Non-representable JSON number".into()))?;
      if !f.is_finite() {
        return Err(ArtflowError::Other("Non-finite number rejected".into()));
      }
      let norm = if f == 0.0 { 0.0_f64 } else { f };
      buf.extend_from_slice(&norm.to_bits().to_le_bytes());
    }
    serde_json::Value::String(s) => {
      buf.push(0x03);
      write_len_prefixed(buf, s.as_bytes());
    }
    serde_json::Value::Array(items) => {
      buf.push(0x04);
      buf.extend_from_slice(&(items.len() as u64).to_le_bytes());
      for item in items {
        write_canonical_json(item, buf)?;
      }
    }
    serde_json::Value::Object(map) => {
      buf.push(0x05);
      let mut keys: Vec<&String> = map.keys().collect();
      keys.sort();
      buf.extend_from_slice(&(keys.len() as u64).to_le_bytes());
      for k in keys {
        write_len_prefixed(buf, k.as_bytes());
        write_canonical_json(&map[k], buf)?;
      }
    }
  }
  Ok(())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
  let mut hasher = Sha256::new();
  hasher.update(bytes);
  hex::encode(hasher.finalize())
}

fn default_media_type() -> String {
  "application/octet-stream".into()
}

/// Deterministic envelope encoding for storing any Value in CAS blobs.
/// Images and binary assets store raw bytes directly in CAS so the viewer and
/// export pipeline can serve or publish them without re-encoding.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StoredValueMeta {
  Scalar {
    value: f64,
  },
  Text {
    blob_sha256: String,
    bytes: usize,
  },
  Params {
    json_sha256: String,
  },
  #[serde(alias = "bytes")]
  Asset {
    blob_sha256: String,
    bytes: usize,
    #[serde(default = "default_media_type")]
    media_type: String,
    #[serde(default)]
    extension: String,
    #[serde(default)]
    metadata: serde_json::Value,
  },
  Image {
    png_sha256: String,
    width: u32,
    height: u32,
    color_space: ColorSpace,
    alpha: AlphaMode,
  },
  List {
    items: Vec<StoredValueMeta>,
  },
  Struct {
    type_name: String,
    json_sha256: String,
    payload_sha256: Option<String>,
  },
}

impl StoredValueMeta {
  /// Returns the primary content digest used for downstream work keys.
  pub fn content_digest(&self) -> Result<String> {
    let val = serde_json::to_value(self)
      .map_err(|e| ArtflowError::Other(format!("Failed to serialize StoredValueMeta: {e}")))?;
    let bytes = canonical_json_bytes(&val)?;
    Ok(sha256_hex(&bytes))
  }

  /// Collects all blob SHA-256 digests referenced by this value.
  pub fn referenced_blobs(&self, out: &mut Vec<String>) {
    match self {
      Self::Scalar { .. } => {}
      Self::Text { blob_sha256, .. } | Self::Asset { blob_sha256, .. } => {
        out.push(blob_sha256.clone());
      }
      Self::Params { json_sha256 } => out.push(json_sha256.clone()),
      Self::Image { png_sha256, .. } => out.push(png_sha256.clone()),
      Self::List { items } => {
        for item in items {
          item.referenced_blobs(out);
        }
      }
      Self::Struct {
        json_sha256,
        payload_sha256,
        ..
      } => {
        out.push(json_sha256.clone());
        if let Some(h) = payload_sha256 {
          out.push(h.clone());
        }
      }
    }
  }
}
