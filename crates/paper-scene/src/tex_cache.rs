//! GPU-compressed (BC7) texture cache for scene textures.
//!
//! Scene textures are decoded as RGBA8. Encoding them to BC7 cuts their GPU
//! footprint 4x (8 bits per pixel instead of 32) with visually near-lossless
//! quality. Encoding is CPU work, so results are cached on disk keyed by the
//! source pixels and encoder settings.

use crate::tex::{MipLevel, PixelFormat, Pixels};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use texture_compressor::{AlphaPolicy, Effort, Format, ImageView, Settings};

const MAGIC: &[u8; 8] = b"SKWDBC7\0";
const CACHE_VERSION: u32 = 1;
const MIN_COMPRESS_BYTES: usize = 16 * 1024;
const MAX_CACHE_BYTES: u64 = 512 * 1024 * 1024;
const EFFORT_ENV: &str = "SKWD_PAPER_BC7_EFFORT";
const ENABLE_ENV: &str = "SKWD_PAPER_BC7";
const HEX: &[u8; 16] = b"0123456789abcdef";

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

pub struct CompressedTexture {
    pub pixels: Pixels,
    pub cache_hit: bool,
}

#[must_use]
pub fn enabled() -> bool {
    !matches!(std::env::var(ENABLE_ENV).as_deref(), Ok("0" | "off" | "false" | "no"))
}

fn effort() -> Effort {
    match std::env::var(EFFORT_ENV).as_deref() {
        Ok("fast" | "Fast" | "FAST") => Effort::Fast,
        Ok("quality" | "Quality" | "QUALITY") => Effort::Quality,
        _ => Effort::Balanced,
    }
}

const fn effort_tag(effort: Effort) -> &'static str {
    match effort {
        Effort::Fast => "fast",
        Effort::Quality => "quality",
        _ => "balanced",
    }
}

#[must_use]
pub fn cache_dir() -> PathBuf {
    let base = std::env::var("XDG_CACHE_HOME").map_or_else(
        |_| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".cache"),
        PathBuf::from,
    );
    base.join("skwd-wall/scene-textures")
}

/// Compress RGBA8 pixels to BC7, using the on-disk cache in `cache_dir` when given.
///
/// Returns `None` when the texture is not eligible (not RGBA8, empty, or too
/// small to matter) or when encoding fails; callers should then upload the
/// original pixels.
pub fn compress(pixels: &Pixels, cache_dir: Option<&Path>) -> Option<CompressedTexture> {
    if pixels.format != PixelFormat::Rgba8
        || pixels.levels.is_empty()
        || pixels.bytes() < MIN_COMPRESS_BYTES
    {
        return None;
    }
    let raw_levels = raw_levels(pixels)?;
    let effort = effort();
    let key = cache_key(pixels, &raw_levels, effort);
    if let Some(dir) = cache_dir
        && let Some(cached) = read_cache(dir, &key, pixels)
    {
        return Some(CompressedTexture { pixels: cached, cache_hit: true });
    }
    let encoded = encode(pixels, &raw_levels, effort)?;
    if let Some(dir) = cache_dir {
        write_cache(dir, &key, &encoded);
    }
    Some(CompressedTexture { pixels: encoded, cache_hit: false })
}

fn raw_levels(pixels: &Pixels) -> Option<Vec<&[u8]>> {
    pixels
        .levels
        .iter()
        .map(|level| {
            let expected = PixelFormat::Rgba8.level_bytes(level.width, level.height)?;
            level.data.get(..expected)
        })
        .collect()
}

fn cache_key(pixels: &Pixels, raw_levels: &[&[u8]], effort: Effort) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("skwd-bc7-v{CACHE_VERSION}:{}", effort_tag(effort)).as_bytes());
    for (level, data) in pixels.levels.iter().zip(raw_levels) {
        hasher.update(level.width.to_le_bytes());
        hasher.update(level.height.to_le_bytes());
        hasher.update((data.len() as u64).to_le_bytes());
        hasher.update(data);
    }
    let digest = hasher.finalize();
    let mut name = String::with_capacity(64);
    for byte in digest {
        name.push(char::from(HEX[usize::from(byte >> 4)]));
        name.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    name
}

fn encode(pixels: &Pixels, raw_levels: &[&[u8]], effort: Effort) -> Option<Pixels> {
    let settings = Settings::new(Format::Bc7, effort).with_alpha(AlphaPolicy::Opaque);
    let mut levels = Vec::with_capacity(pixels.levels.len());
    for (level, data) in pixels.levels.iter().zip(raw_levels) {
        let stride = usize::try_from(level.width).ok()?.checked_mul(4)?;
        let view = ImageView::rgba8(data, level.width, level.height, stride).ok()?;
        let blocks = texture_compressor::encode_parallel(view, &settings).ok()?;
        if blocks.len() != PixelFormat::Bc7.level_bytes(level.width, level.height)? {
            return None;
        }
        levels.push(MipLevel { width: level.width, height: level.height, data: blocks });
    }
    Some(Pixels { format: PixelFormat::Bc7, levels })
}

fn serialize_cache(pixels: &Pixels) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + pixels.levels.len() * 12 + pixels.bytes());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(pixels.levels.len() as u32).to_le_bytes());
    for level in &pixels.levels {
        out.extend_from_slice(&level.width.to_le_bytes());
        out.extend_from_slice(&level.height.to_le_bytes());
        out.extend_from_slice(&(level.data.len() as u32).to_le_bytes());
        out.extend_from_slice(&level.data);
    }
    out
}

fn read_cache(dir: &Path, key: &str, source: &Pixels) -> Option<Pixels> {
    let bytes = std::fs::read(dir.join(format!("{key}.bc7"))).ok()?;
    if bytes.len() < 12 || bytes.get(..8) != Some(MAGIC.as_slice()) {
        return None;
    }
    let count = u32::from_le_bytes(bytes.get(8..12)?.try_into().ok()?) as usize;
    if count != source.levels.len() {
        return None;
    }
    let mut offset = 12usize;
    let mut levels = Vec::with_capacity(count);
    for expected in &source.levels {
        let header = bytes.get(offset..offset + 12)?;
        let width = u32::from_le_bytes(header[0..4].try_into().ok()?);
        let height = u32::from_le_bytes(header[4..8].try_into().ok()?);
        let length = u32::from_le_bytes(header[8..12].try_into().ok()?) as usize;
        if width != expected.width || height != expected.height {
            return None;
        }
        if length != PixelFormat::Bc7.level_bytes(width, height)? {
            return None;
        }
        offset += 12;
        let data = bytes.get(offset..offset.checked_add(length)?)?.to_vec();
        offset += length;
        levels.push(MipLevel { width, height, data });
    }
    if offset != bytes.len() {
        return None;
    }
    Some(Pixels { format: PixelFormat::Bc7, levels })
}

fn write_cache(dir: &Path, key: &str, pixels: &Pixels) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let path = dir.join(format!("{key}.bc7"));
    if path.is_file() {
        return;
    }
    let temp = dir.join(format!(
        ".{key}.{}.{}.tmp",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let data = serialize_cache(pixels);
    let written = write_temp(&temp, &data);
    if !written || std::fs::rename(&temp, &path).is_err() {
        let _ = std::fs::remove_file(&temp);
        return;
    }
    prune_cache(dir, MAX_CACHE_BYTES, &path);
}

fn write_temp(path: &Path, data: &[u8]) -> bool {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let Ok(mut file) = options.open(path) else { return false };
    file.write_all(data).is_ok() && file.flush().is_ok()
}

fn prune_cache(dir: &Path, max_bytes: u64, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files = Vec::new();
    let mut total = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("bc7") {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let len = meta.len();
        total = total.saturating_add(len);
        let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        files.push((modified, len, path));
    }
    if total <= max_bytes {
        return;
    }
    files.sort_by_key(|(modified, _, _)| *modified);
    for (_, len, path) in files {
        if total <= max_bytes {
            break;
        }
        if path == keep {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(width: u32, height: u32) -> Pixels {
        let mut data = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                data.push(((x * 7 + y * 3) % 256) as u8);
                data.push(((x * 3 + y * 5) % 256) as u8);
                data.push(((x + y * 2) % 256) as u8);
                data.push(if (x + y) % 11 == 0 { 128 } else { 255 });
            }
        }
        Pixels::rgba(width, height, data)
    }

    fn distortion_db(original: &Pixels, decoded: &Pixels) -> f64 {
        let a = &original.levels[0].data;
        let b = &decoded.levels[0].data;
        let mut mse = 0.0f64;
        for (x, y) in a.iter().zip(b) {
            let d = f64::from(*x) - f64::from(*y);
            mse += d * d;
        }
        mse /= a.len().max(1) as f64;
        10.0 * (255.0f64 * 255.0 / mse.max(1e-9)).log10()
    }

    #[test]
    fn compresses_rgba8_to_bc7_and_round_trips() {
        let pixels = gradient(128, 96);
        let temp = tempfile::tempdir().unwrap();
        let first = compress(&pixels, Some(temp.path())).expect("compressed");
        assert!(!first.cache_hit);
        assert_eq!(first.pixels.format, PixelFormat::Bc7);
        assert_eq!(first.pixels.width(), 128);
        assert_eq!(first.pixels.height(), 96);
        assert!(first.pixels.bytes() < pixels.bytes() / 3);
        let decoded = first.pixels.decompressed().expect("decode bc7");
        assert!(distortion_db(&pixels, &decoded) > 30.0);

        let second = compress(&pixels, Some(temp.path())).expect("cached");
        assert!(second.cache_hit);
        assert_eq!(second.pixels, first.pixels);
    }

    #[test]
    fn keeps_mip_levels() {
        let base = gradient(64, 64);
        let pixels = Pixels {
            format: PixelFormat::Rgba8,
            levels: vec![
                base.levels[0].clone(),
                MipLevel { width: 32, height: 32, data: gradient(32, 32).levels[0].data.clone() },
            ],
        };
        let compressed = compress(&pixels, None).expect("compressed");
        assert_eq!(compressed.pixels.levels.len(), 2);
        assert_eq!(compressed.pixels.levels[1].width, 32);
        assert_eq!(
            compressed.pixels.levels[1].data.len(),
            PixelFormat::Bc7.level_bytes(32, 32).unwrap()
        );
    }

    #[test]
    fn skips_small_and_foreign_formats() {
        assert!(compress(&gradient(8, 8), None).is_none());
        let bc1 = Pixels { format: PixelFormat::Bc1, levels: gradient(128, 128).levels };
        assert!(compress(&bc1, None).is_none());
    }

    #[test]
    fn corrupt_cache_is_reencoded() {
        let pixels = gradient(64, 64);
        let temp = tempfile::tempdir().unwrap();
        let first = compress(&pixels, Some(temp.path())).expect("compressed");
        let entry = std::fs::read_dir(temp.path()).unwrap().flatten().next().unwrap().path();
        std::fs::write(&entry, b"truncated").unwrap();
        let second = compress(&pixels, Some(temp.path())).expect("recompressed");
        assert!(!second.cache_hit);
        assert_eq!(second.pixels, first.pixels);
    }
}
