use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat};

use super::blocking;
use super::decode::{decode_first_frame, validate_image_blocking};
use super::storage::{object_path, sha256_hex};
use super::validation::validate_sha256;

pub const PREVIEW_LONG_EDGE: u32 = 1_200;
pub const MAX_PREVIEW_PIXELS: u64 = 1_000_000;
pub const MAX_PREVIEW_BYTES: usize = 5 * 1024 * 1024;
pub const PREVIEW_PROFILE: &str = "v1-edge1200-pixels1000000-png";

pub fn cached_preview_path(blob_dir: &Path, source_hash: &str) -> Result<PathBuf> {
    validate_sha256(source_hash)?;
    Ok(blob_dir
        .join("cache")
        .join("previews")
        .join(PREVIEW_PROFILE)
        .join(format!("{source_hash}.png")))
}

#[cfg(any(test, feature = "test-support"))]
pub async fn ensure_preview(blob_dir: &Path, source_hash: &str) -> Result<PathBuf> {
    let blob_dir = blob_dir.to_path_buf();
    let source_hash = source_hash.to_string();
    blocking::run_preview(move || {
        preview_blocking(&blob_dir, &source_hash)?;
        cached_preview_path(&blob_dir, &source_hash)
    })
    .await
}

pub async fn load_preview_png(
    blob_dir: &Path,
    source_hash: &str,
    preview_quota_bytes: u64,
) -> Result<Vec<u8>> {
    let blob_dir = blob_dir.to_path_buf();
    let source_hash = source_hash.to_string();
    blocking::run_preview(move || {
        let bytes = preview_blocking(&blob_dir, &source_hash)?;
        crate::attachments::lifecycle::prune_preview_cache(&blob_dir, preview_quota_bytes)?;
        Ok(bytes)
    })
    .await
}

/// The cached preview, built first when it is missing or damaged.
fn preview_blocking(blob_dir: &Path, source_hash: &str) -> Result<Vec<u8>> {
    let preview = cached_preview_path(blob_dir, source_hash)?;
    if let Ok(bytes) = read_cached_preview(&preview) {
        return Ok(bytes);
    }

    let source = object_path(blob_dir, source_hash)?;
    let source_bytes = fs::read(&source).context("could not read attachment preview source")?;
    if sha256_hex(&source_bytes) != source_hash {
        bail!("error attachment-preview-source-hash-mismatch");
    }
    let first_frame = decode_first_frame(&source_bytes)?;
    let (target_width, target_height) =
        preview_dimensions(first_frame.width(), first_frame.height());
    let resized = image::imageops::resize(
        &first_frame,
        target_width,
        target_height,
        FilterType::Lanczos3,
    );
    let mut encoded = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(resized).write_to(&mut encoded, ImageFormat::Png)?;
    let encoded = encoded.into_inner();
    if encoded.len() > MAX_PREVIEW_BYTES {
        bail!("error attachment-preview-byte-limit");
    }
    let validated = validate_image_blocking(encoded, Some("image/png"))?;
    if u64::try_from(validated.facts.width).unwrap_or(u64::MAX)
        * u64::try_from(validated.facts.height).unwrap_or(u64::MAX)
        > MAX_PREVIEW_PIXELS
    {
        bail!("error attachment-preview-pixel-limit");
    }

    let parent = preview
        .parent()
        .ok_or_else(|| anyhow::anyhow!("preview path has no parent"))?;
    fs::create_dir_all(parent).context("could not create attachment preview directory")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .context("could not create attachment preview file")?;
    std::io::Write::write_all(&mut temp, &validated.bytes)?;
    aven_core::durable::sync(temp.as_file())?;
    temp.persist(&preview)
        .map_err(|error| error.error)
        .context("could not replace attachment preview")?;
    Ok(validated.bytes)
}

/// Reads a cached preview if it is as it was written. Builds decode what they
/// write, so the checksums in the file are enough here and pixels stay encoded.
fn read_cached_preview(path: &Path) -> Result<Vec<u8>> {
    let bytes = fs::read(path)?;
    if bytes.len() > MAX_PREVIEW_BYTES {
        bail!("error attachment-preview-byte-limit");
    }
    let (width, height) =
        intact_png_dimensions(&bytes).context("error attachment-preview-damaged")?;
    if width == 0
        || height == 0
        || width > PREVIEW_LONG_EDGE
        || height > PREVIEW_LONG_EDGE
        || u64::from(width) * u64::from(height) > MAX_PREVIEW_PIXELS
    {
        bail!("error attachment-preview-dimension-limit");
    }
    Ok(bytes)
}

/// The size of a PNG whose chunks all match their checksums and end the file
/// with `IEND`.
fn intact_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut rest = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    let mut dimensions = None;
    let mut has_pixels = false;
    loop {
        let (length, after) = rest.split_first_chunk::<4>()?;
        let length = usize::try_from(u32::from_be_bytes(*length)).ok()?;
        let (checked, after) = after.split_at_checked(length.checked_add(4)?)?;
        let (checksum, after) = after.split_first_chunk::<4>()?;
        if crc32fast::hash(checked) != u32::from_be_bytes(*checksum) {
            return None;
        }
        let (kind, data) = checked.split_first_chunk::<4>()?;
        match (kind, dimensions) {
            (b"IHDR", None) => {
                let (width, data) = data.split_first_chunk::<4>()?;
                let (height, _) = data.split_first_chunk::<4>()?;
                dimensions = Some((u32::from_be_bytes(*width), u32::from_be_bytes(*height)));
            }
            (b"IHDR", Some(_)) | (_, None) => return None,
            (b"IDAT", _) => has_pixels = true,
            (b"IEND", _) => return dimensions.filter(|_| has_pixels && after.is_empty()),
            _ => {}
        }
        rest = after;
    }
}

fn preview_dimensions(width: u32, height: u32) -> (u32, u32) {
    let long_scale = f64::from(PREVIEW_LONG_EDGE) / f64::from(width.max(height));
    let pixel_scale = (MAX_PREVIEW_PIXELS as f64 / (f64::from(width) * f64::from(height))).sqrt();
    let scale = long_scale.min(pixel_scale).min(1.0);
    let mut target_width = (f64::from(width) * scale).floor().max(1.0) as u32;
    let mut target_height = (f64::from(height) * scale).floor().max(1.0) as u32;
    while u64::from(target_width) * u64::from(target_height) > MAX_PREVIEW_PIXELS {
        if target_width >= target_height {
            target_width -= 1;
        } else {
            target_height -= 1;
        }
    }
    (target_width, target_height)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{DynamicImage, ImageFormat, RgbaImage};

    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(RgbaImage::new(width, height))
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    #[tokio::test]
    async fn creates_repeatable_disposable_preview() {
        let temp = tempfile::tempdir().unwrap();
        let bytes = png(2_000, 1_000);
        let hash = sha256_hex(&bytes);
        let source = object_path(temp.path(), &hash).unwrap();
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, bytes).unwrap();

        let (first, concurrent) = tokio::join!(
            ensure_preview(temp.path(), &hash),
            ensure_preview(temp.path(), &hash)
        );
        let first = first.unwrap();
        assert_eq!(first, concurrent.unwrap());
        let first_bytes = fs::read(&first).unwrap();
        let loaded = load_preview_png(temp.path(), &hash, u64::MAX)
            .await
            .unwrap();
        assert_eq!(loaded, first_bytes);
        assert_ne!(loaded, fs::read(&source).unwrap());
        let decoded = image::load_from_memory_with_format(&loaded, ImageFormat::Png).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (1_200, 600));
        let second = ensure_preview(temp.path(), &hash).await.unwrap();
        assert_eq!(first, second);
        assert_eq!(first_bytes, fs::read(second).unwrap());

        fs::write(&first, b"partial preview").unwrap();
        let regenerated = ensure_preview(temp.path(), &hash).await.unwrap();
        assert_eq!(first_bytes, fs::read(regenerated).unwrap());
    }

    #[tokio::test]
    async fn a_damaged_cached_preview_is_built_again() {
        let temp = tempfile::tempdir().unwrap();
        let source_image = RgbaImage::from_fn(300, 200, |x, y| {
            image::Rgba([(x * 7 + y) as u8, (y * 5) as u8, (x ^ y) as u8, 255])
        });
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(source_image)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let bytes = bytes.into_inner();
        let hash = sha256_hex(&bytes);
        let source = object_path(temp.path(), &hash).unwrap();
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, bytes).unwrap();
        let cached = ensure_preview(temp.path(), &hash).await.unwrap();
        let intact = fs::read(&cached).unwrap();

        let flipped = |at: usize| {
            let mut bytes = intact.clone();
            bytes[at] ^= 1;
            bytes
        };
        let mut damaged = vec![
            Vec::new(),
            intact[..intact.len() / 2].to_vec(),
            // Without the closing `IEND` chunk.
            intact[..intact.len() - 12].to_vec(),
            [&intact[..], b"more"].concat(),
            // Signature, header and closing chunk without pixels.
            [&intact[..33], &intact[intact.len() - 12..]].concat(),
            // Intact, but larger than a preview may be.
            png(PREVIEW_LONG_EDGE + 1, 1),
        ];
        let step = (intact.len() / 40).max(1);
        damaged.extend((0..40).chain((40..intact.len()).step_by(step)).map(flipped));
        for bytes in damaged {
            fs::write(&cached, bytes).unwrap();
            let loaded = load_preview_png(temp.path(), &hash, u64::MAX)
                .await
                .unwrap();
            assert!(loaded == intact);
            assert!(fs::read(&cached).unwrap() == intact);
        }

        // An intact file is used as it is, without its source.
        fs::remove_file(source).unwrap();
        let loaded = load_preview_png(temp.path(), &hash, u64::MAX).await;
        assert!(loaded.unwrap() == intact);
    }

    #[tokio::test]
    async fn materialization_enforces_preview_cache_quota() {
        let temp = tempfile::tempdir().unwrap();
        let bytes = png(2_000, 1_000);
        let hash = sha256_hex(&bytes);
        let source = object_path(temp.path(), &hash).unwrap();
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(source, bytes).unwrap();

        let loaded = load_preview_png(temp.path(), &hash, 0).await.unwrap();
        assert!(!loaded.is_empty());
        assert!(!cached_preview_path(temp.path(), &hash).unwrap().exists());
    }

    #[tokio::test]
    async fn missing_source_fails_without_creating_cache_entry() {
        let temp = tempfile::tempdir().unwrap();
        let hash = "0".repeat(64);

        assert!(
            load_preview_png(temp.path(), &hash, u64::MAX)
                .await
                .is_err()
        );
        assert!(!cached_preview_path(temp.path(), &hash).unwrap().exists());
    }

    #[test]
    fn bounds_preview_dimensions() {
        assert_eq!(preview_dimensions(2_000, 1_000), (1_200, 600));
        let (width, height) = preview_dimensions(16_000, 16_000);
        assert!(u64::from(width) * u64::from(height) <= MAX_PREVIEW_PIXELS);
        assert!(width <= PREVIEW_LONG_EDGE && height <= PREVIEW_LONG_EDGE);
    }
}
