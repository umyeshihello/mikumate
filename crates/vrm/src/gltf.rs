//! Minimal glTF 2.0 / GLB reader: the parts of three.js' `GLTFLoader` the VRM port needs.
//!
//! The JSON stays a [`serde_json::Value`] so loader plugins can read (and, like
//! three-vrm's `VRMMaterialsV0CompatPlugin`, rewrite) extension data freely.

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use serde_json::Value;

const GLB_MAGIC: u32 = 0x4654_6C67; // "glTF"
const CHUNK_JSON: u32 = 0x4E4F_534A;
const CHUNK_BIN: u32 = 0x004E_4942;

/// A parsed glTF asset: JSON document plus resolved buffers.
pub struct Gltf {
    pub json: Value,
    pub buffers: Vec<Vec<u8>>,
}

fn read_u32(b: &[u8], at: usize) -> Result<u32> {
    let s = b.get(at..at + 4).ok_or_else(|| anyhow!("truncated GLB"))?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// `value[key]` as an index, if present and non-negative.
#[must_use]
pub fn index(v: &Value) -> Option<usize> {
    v.as_u64().and_then(|n| usize::try_from(n).ok())
}

/// `value` as f32 with a default.
#[must_use]
pub fn f32_or(v: &Value, default: f32) -> f32 {
    #[allow(clippy::cast_possible_truncation)]
    v.as_f64().map_or(default, |x| x as f32)
}

/// A JSON number array as `[f32; N]`, if it has exactly (at least) N numbers.
#[must_use]
pub fn f32_array<const N: usize>(v: &Value) -> Option<[f32; N]> {
    let a = v.as_array()?;
    if a.len() < N {
        return None;
    }
    let mut out = [0.0; N];
    for (o, x) in out.iter_mut().zip(a) {
        #[allow(clippy::cast_possible_truncation)]
        {
            *o = x.as_f64()? as f32;
        }
    }
    Some(out)
}

impl Gltf {
    /// Parse a `.glb` / `.vrm` / `.vrma` (binary) or a `.gltf` with embedded data URIs.
    pub fn from_slice(bytes: &[u8]) -> Result<Self> {
        let (json, bin) = if bytes.len() >= 12 && read_u32(bytes, 0)? == GLB_MAGIC {
            let total = read_u32(bytes, 8)? as usize;
            let mut at = 12;
            let (mut json, mut bin) = (None, None);
            while at + 8 <= total.min(bytes.len()) {
                let len = read_u32(bytes, at)? as usize;
                let kind = read_u32(bytes, at + 4)?;
                let data = bytes.get(at + 8..at + 8 + len).ok_or_else(|| anyhow!("truncated GLB chunk"))?;
                match kind {
                    CHUNK_JSON => json = Some(serde_json::from_slice::<Value>(data).context("GLB JSON chunk")?),
                    CHUNK_BIN if bin.is_none() => bin = Some(data.to_vec()),
                    _ => {}
                }
                at += 8 + len;
            }
            (json.ok_or_else(|| anyhow!("GLB has no JSON chunk"))?, bin)
        } else {
            (serde_json::from_slice::<Value>(bytes).context("not a GLB and not glTF JSON")?, None)
        };
        let mut buffers = Vec::new();
        for (i, b) in json["buffers"].as_array().into_iter().flatten().enumerate() {
            let data = match b["uri"].as_str() {
                None if i == 0 => bin.clone().ok_or_else(|| anyhow!("buffer 0 has no GLB BIN chunk"))?,
                None => bail!("buffer {i} has no data"),
                Some(uri) => decode_data_uri(uri).with_context(|| format!("buffer {i}: only embedded data URIs are supported"))?,
            };
            buffers.push(data);
        }
        Ok(Self { json, buffers })
    }

    /// The bytes of a buffer view.
    pub fn buffer_view(&self, view: usize) -> Result<&[u8]> {
        let v = &self.json["bufferViews"][view];
        let buffer = index(&v["buffer"]).ok_or_else(|| anyhow!("bufferView {view} has no buffer"))?;
        let offset = index(&v["byteOffset"]).unwrap_or(0);
        let len = index(&v["byteLength"]).ok_or_else(|| anyhow!("bufferView {view} has no byteLength"))?;
        self.buffers.get(buffer).and_then(|b| b.get(offset..offset + len)).ok_or_else(|| anyhow!("bufferView {view} out of range"))
    }

    /// Read an accessor as f32 components (normalized integers are mapped to [0,1] / [-1,1],
    /// other integers converted as-is). Returns the flat values and the component count.
    pub fn read_f32(&self, accessor: usize) -> Result<(Vec<f32>, usize)> {
        self.read_accessor(accessor, true)
    }

    fn read_accessor(&self, accessor: usize, honour_normalized: bool) -> Result<(Vec<f32>, usize)> {
        let a = &self.json["accessors"][accessor];
        let count = index(&a["count"]).ok_or_else(|| anyhow!("accessor {accessor} has no count"))?;
        let comps = components(a["type"].as_str().unwrap_or("SCALAR"))?;
        let ctype = a["componentType"].as_u64().unwrap_or(5126);
        let normalized = honour_normalized && a["normalized"].as_bool().unwrap_or(false);
        let mut out = vec![0.0f32; count * comps];
        if let Some(view) = index(&a["bufferView"]) {
            let data = self.buffer_view(view)?;
            let size = component_size(ctype)?;
            let stride = index(&self.json["bufferViews"][view]["byteStride"]).filter(|s| *s > 0).unwrap_or(size * comps);
            let base = index(&a["byteOffset"]).unwrap_or(0);
            for i in 0..count {
                for c in 0..comps {
                    let at = base + i * stride + c * size;
                    out[i * comps + c] = read_component(data, at, ctype, normalized)?;
                }
            }
        }
        if let Some(sparse) = a.get("sparse") {
            let n = index(&sparse["count"]).unwrap_or(0);
            let idx = self.read_indices_raw(&sparse["indices"], n)?;
            let vals_view = index(&sparse["values"]["bufferView"]).ok_or_else(|| anyhow!("sparse values without bufferView"))?;
            let vals = self.buffer_view(vals_view)?;
            let voff = index(&sparse["values"]["byteOffset"]).unwrap_or(0);
            let size = component_size(ctype)?;
            for (k, &target) in idx.iter().enumerate() {
                let target = target as usize;
                if target >= count {
                    bail!("sparse index out of range");
                }
                for c in 0..comps {
                    out[target * comps + c] = read_component(vals, voff + (k * comps + c) * size, ctype, normalized)?;
                }
            }
        }
        Ok((out, comps))
    }

    /// Read an accessor as unsigned integers (indices, joints).
    pub fn read_u32(&self, accessor: usize) -> Result<(Vec<u32>, usize)> {
        // Same path as floats, ignoring `normalized`: indices and joints stay below 2^24,
        // so f32 holds them exactly (float-typed joints are rounded).
        let (f, comps) = self.read_accessor(accessor, false)?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Ok((f.into_iter().map(|x| x.max(0.0).round() as u32).collect(), comps))
    }

    fn read_indices_raw(&self, def: &Value, n: usize) -> Result<Vec<u32>> {
        let view = index(&def["bufferView"]).ok_or_else(|| anyhow!("sparse indices without bufferView"))?;
        let data = self.buffer_view(view)?;
        let off = index(&def["byteOffset"]).unwrap_or(0);
        let ctype = def["componentType"].as_u64().unwrap_or(5125);
        let size = component_size(ctype)?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        (0..n).map(|i| read_component(data, off + i * size, ctype, false).map(|x| x as u32)).collect()
    }

    /// Decode the image of a glTF `images[i]` into RGBA8.
    pub fn decode_image(&self, image: usize) -> Result<(u32, u32, Vec<u8>)> {
        let def = &self.json["images"][image];
        let bytes: Vec<u8> = if let Some(view) = index(&def["bufferView"]) {
            self.buffer_view(view)?.to_vec()
        } else if let Some(uri) = def["uri"].as_str() {
            decode_data_uri(uri).with_context(|| format!("image {image}: only embedded images are supported"))?
        } else {
            bail!("image {image} has no data");
        };
        let img = image::load_from_memory(&bytes).with_context(|| format!("decoding image {image}"))?.into_rgba8();
        Ok((img.width(), img.height(), img.into_raw()))
    }
}

fn components(kind: &str) -> Result<usize> {
    Ok(match kind {
        "SCALAR" => 1,
        "VEC2" => 2,
        "VEC3" => 3,
        "VEC4" | "MAT2" => 4,
        "MAT3" => 9,
        "MAT4" => 16,
        other => bail!("unknown accessor type {other}"),
    })
}

fn component_size(ctype: u64) -> Result<usize> {
    Ok(match ctype {
        5120 | 5121 => 1,
        5122 | 5123 => 2,
        5125 | 5126 => 4,
        other => bail!("unknown componentType {other}"),
    })
}

fn read_component(data: &[u8], at: usize, ctype: u64, normalized: bool) -> Result<f32> {
    let b = |n: usize| data.get(at..at + n).ok_or_else(|| anyhow!("accessor reads past its buffer view"));
    #[allow(clippy::cast_precision_loss)]
    Ok(match ctype {
        5120 => {
            let v = f32::from(i8::from_le_bytes([b(1)?[0]]));
            if normalized { (v / 127.0).max(-1.0) } else { v }
        }
        5121 => {
            let v = f32::from(b(1)?[0]);
            if normalized { v / 255.0 } else { v }
        }
        5122 => {
            let s = b(2)?;
            let v = f32::from(i16::from_le_bytes([s[0], s[1]]));
            if normalized { (v / 32767.0).max(-1.0) } else { v }
        }
        5123 => {
            let s = b(2)?;
            let v = f32::from(u16::from_le_bytes([s[0], s[1]]));
            if normalized { v / 65535.0 } else { v }
        }
        5125 => {
            let s = b(4)?;
            u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32
        }
        5126 => {
            let s = b(4)?;
            f32::from_le_bytes([s[0], s[1], s[2], s[3]])
        }
        other => bail!("unknown componentType {other}"),
    })
}

fn decode_data_uri(uri: &str) -> Result<Vec<u8>> {
    let rest = uri.strip_prefix("data:").ok_or_else(|| anyhow!("external URI {uri:.40}"))?;
    let (_, data) = rest.split_once(";base64,").ok_or_else(|| anyhow!("data URI is not base64"))?;
    Ok(base64::engine::general_purpose::STANDARD.decode(data)?)
}

/// Build a minimal GLB from JSON and one binary buffer (tests and tools).
#[must_use]
pub fn write_glb(json: &Value, bin: &[u8]) -> Vec<u8> {
    let mut j = serde_json::to_vec(json).unwrap_or_default();
    while !j.len().is_multiple_of(4) {
        j.push(b' ');
    }
    let mut b = bin.to_vec();
    while !b.len().is_multiple_of(4) {
        b.push(0);
    }
    let total = 12 + 8 + j.len() + if b.is_empty() { 0 } else { 8 + b.len() };
    let mut out = Vec::with_capacity(total);
    let u = |v: usize| u32::try_from(v).unwrap_or(u32::MAX).to_le_bytes();
    out.extend_from_slice(&GLB_MAGIC.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&u(total));
    out.extend_from_slice(&u(j.len()));
    out.extend_from_slice(&CHUNK_JSON.to_le_bytes());
    out.extend_from_slice(&j);
    if !b.is_empty() {
        out.extend_from_slice(&u(b.len()));
        out.extend_from_slice(&CHUNK_BIN.to_le_bytes());
        out.extend_from_slice(&b);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_strided_normalized_and_sparse_accessors() {
        // 3 x u16 normalized VEC2 with stride 8, then 2 sparse float overrides for VEC2.
        let mut bin = Vec::new();
        for (x, y) in [(0u16, 65535u16), (32768, 0), (65535, 65535)] {
            bin.extend_from_slice(&x.to_le_bytes());
            bin.extend_from_slice(&y.to_le_bytes());
            bin.extend_from_slice(&[0; 4]);
        }
        let sparse_at = bin.len();
        bin.extend_from_slice(&2u8.to_le_bytes());
        bin.extend_from_slice(&[0; 3]);
        let vals_at = bin.len();
        for v in [0.25f32, 0.75] {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let doc = json!({
            "buffers": [{ "byteLength": bin.len() }],
            "bufferViews": [
                { "buffer": 0, "byteOffset": 0, "byteLength": 24, "byteStride": 8 },
                { "buffer": 0, "byteOffset": sparse_at, "byteLength": 1 },
                { "buffer": 0, "byteOffset": vals_at, "byteLength": 8 }
            ],
            "accessors": [
                { "bufferView": 0, "componentType": 5123, "normalized": true, "count": 3, "type": "VEC2" },
                { "componentType": 5126, "count": 3, "type": "VEC2",
                  "sparse": { "count": 1, "indices": { "bufferView": 1, "componentType": 5121 },
                              "values": { "bufferView": 2 } } }
            ]
        });
        let g = Gltf::from_slice(&write_glb(&doc, &bin)).unwrap();
        let (v, c) = g.read_f32(0).unwrap();
        assert_eq!(c, 2);
        assert!((v[1] - 1.0).abs() < 1e-6 && (v[2] - 0.500_007_6).abs() < 1e-4 && (v[4] - 1.0).abs() < 1e-6);
        let (s, _) = g.read_f32(1).unwrap();
        assert_eq!(s, vec![0.0, 0.0, 0.0, 0.0, 0.25, 0.75]);
    }
}
