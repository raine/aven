//! Images a person attaches: which files count, how they become storable
//! bytes, and the thumbnails that preview them.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use gpui::{
    App, AppContext as _, ClipboardEntry, Context, Entity, ImageCache, ImageCacheError,
    ImageCacheItem, RenderImage, Resource, Task, Window,
};

use crate::adapter::PendingImage;

const IMAGE_EXTENSIONS: [&str; 8] = ["png", "jpg", "jpeg", "gif", "webp", "heic", "tiff", "bmp"];

/// Asks for image files and hands the selection to the requesting view.
pub fn prompt_for_images<V: 'static>(
    cx: &mut Context<V>,
    then: fn(&mut V, &[PathBuf], &mut Context<V>),
) {
    let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: Some("Add Image".into()),
    });
    cx.spawn(async move |this, cx| {
        if let Ok(Ok(Some(paths))) = receiver.await {
            this.update(cx, |this, cx| then(this, &paths, cx)).ok();
        }
    })
    .detach();
}

/// An image from the clipboard: its bytes, or the file it was copied from.
#[derive(Clone)]
pub enum PastedImage {
    Bytes(gpui::Image),
    Path(PathBuf),
}

/// An image the clipboard holds, if any. Other copied files read as nothing,
/// so their names still paste as text.
pub fn clipboard_image(cx: &App) -> Option<PastedImage> {
    let item = cx.read_from_clipboard()?;
    item.entries().iter().find_map(|entry| match entry {
        ClipboardEntry::Image(image) => Some(PastedImage::Bytes(image.clone())),
        ClipboardEntry::ExternalPaths(paths) => paths
            .paths()
            .iter()
            .find(|path| is_image(path))
            .cloned()
            .map(PastedImage::Path),
        ClipboardEntry::String(_) => None,
    })
}

pub fn is_image(path: &Path) -> bool {
    let extension = path.extension().and_then(|extension| extension.to_str());
    extension.is_some_and(|extension| IMAGE_EXTENSIONS.contains(&extension.to_lowercase().as_str()))
}

/// Reads an image from disk, by the name it will keep. Other files read as nothing.
pub fn read_image(path: &Path) -> Option<PendingImage> {
    if !is_image(path) {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let name = path.file_name()?.to_string_lossy().to_string();
    Some(storable(name, bytes))
}

/// The image a paste carries.
pub fn pasted_image(pasted: PastedImage) -> Option<PendingImage> {
    let image = match pasted {
        PastedImage::Path(path) => read_image(&path)?,
        PastedImage::Bytes(image) => storable("pasted.png".to_string(), image.bytes),
    };
    Some(PendingImage {
        pasted: true,
        ..image
    })
}

/// Aven stores PNG, JPEG, GIF and WebP. Other formats that decode here, such
/// as the TIFF many macOS apps copy, become PNG; the rest go through as they
/// are, so the store can say what's wrong with them.
fn storable(name: String, bytes: Vec<u8>) -> PendingImage {
    use image::ImageFormat;
    let stored = matches!(
        image::guess_format(&bytes),
        Ok(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP)
    );
    match (!stored).then(|| as_png(&bytes)).flatten() {
        Some(png) => PendingImage {
            name: Path::new(&name)
                .with_extension("png")
                .to_string_lossy()
                .to_string(),
            bytes: Arc::new(png),
            pasted: false,
        },
        None => PendingImage {
            name,
            bytes: Arc::new(bytes),
            pasted: false,
        },
    }
}

fn as_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let picture = image::load_from_memory(bytes).ok()?;
    let mut png = Vec::new();
    picture
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some(png)
}

/// A picture of an image cropped to fill `width` by `height` pixels, or none
/// when the bytes do not decode.
fn thumbnail(bytes: &[u8], width: u32, height: u32) -> Option<RenderImage> {
    use image::{ImageDecoder as _, metadata::Orientation};
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    // The size limits `image::load_from_memory` sets.
    let mut limits = image::Limits::default();
    limits.reserve(decoder.total_bytes()).ok()?;
    decoder.set_limits(limits).ok()?;
    // A photo whose notes are damaged still has its picture.
    let orientation = (decoder.orientation()).unwrap_or(Orientation::NoTransforms);
    let mut picture = image::DynamicImage::from_decoder(decoder).ok()?;
    picture.apply_orientation(orientation);
    let mut pixels = picture
        .resize_to_fill(width, height, image::imageops::FilterType::Triangle)
        .into_rgba8();
    // GPUI paints BGRA.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(RenderImage::new(vec![image::Frame::new(pixels)]))
}

/// Pixels per point in a thumbnail, sharp on Retina displays.
const THUMB_DENSITY: f32 = 2.;

/// How an attached image looks as a thumbnail.
#[derive(Clone)]
pub enum Picture {
    Decoding,
    Ready(Arc<RenderImage>),
    /// The bytes do not decode.
    Unreadable,
}

struct Thumb {
    bytes: Weak<Vec<u8>>,
    picture: Picture,
    _decoding: Task<()>,
}

/// Thumbnails of the images attached to a draft, decoded once each in the
/// background. GPUI keeps a drawn picture's texture until it is told to drop
/// it, so this does that when an image or the whole draft goes away.
pub struct Thumbs {
    width: f32,
    height: f32,
    held: Vec<Thumb>,
}

impl Thumbs {
    /// Thumbnails that fill `width` by `height` points.
    pub fn new(width: f32, height: f32, cx: &mut App) -> Entity<Self> {
        let thumbs = cx.new(|_| Self {
            width,
            height,
            held: Vec::new(),
        });
        cx.observe_release(&thumbs, |this, cx| release(this.held.drain(..), cx))
            .detach();
        thumbs
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    /// Each image's picture, forgetting images that are no longer attached.
    pub fn show(&mut self, images: &[&PendingImage], cx: &mut Context<Self>) -> Vec<Picture> {
        let mut kept = Vec::with_capacity(images.len());
        for image in images {
            let found = (self.held.iter())
                .position(|thumb| thumb.bytes.as_ptr() == Arc::as_ptr(&image.bytes));
            kept.push(match found {
                Some(ix) => self.held.swap_remove(ix),
                None => self.decode(&image.bytes, cx),
            });
        }
        release(std::mem::replace(&mut self.held, kept), cx);
        (self.held.iter())
            .map(|thumb| thumb.picture.clone())
            .collect()
    }

    fn decode(&self, bytes: &Arc<Vec<u8>>, cx: &mut Context<Self>) -> Thumb {
        let (width, height) = (self.width * THUMB_DENSITY, self.height * THUMB_DENSITY);
        let source = bytes.clone();
        let picture =
            cx.background_spawn(async move { thumbnail(&source, width as u32, height as u32) });
        let bytes = Arc::downgrade(bytes);
        let decoding = cx.spawn({
            let bytes = bytes.clone();
            async move |this, cx| {
                let picture = match picture.await {
                    Some(picture) => Picture::Ready(Arc::new(picture)),
                    None => Picture::Unreadable,
                };
                this.update(cx, |this, cx| {
                    for thumb in &mut this.held {
                        if thumb.bytes.ptr_eq(&bytes) {
                            thumb.picture = picture.clone();
                        }
                    }
                    cx.notify();
                })
                .ok();
            }
        });
        Thumb {
            bytes,
            picture: Picture::Decoding,
            _decoding: decoding,
        }
    }
}

/// Drops the textures of thumbnails that are no longer drawn. A window being
/// updated is out of reach, so this waits until the update is over.
fn release(thumbs: impl IntoIterator<Item = Thumb>, cx: &mut App) {
    for thumb in thumbs {
        if let Picture::Ready(picture) = thumb.picture {
            cx.defer(move |cx| cx.drop_image(picture, None));
        }
    }
}

/// The stored images' previews a window has decoded. GPUI's own cache would
/// keep every one, and its texture, until the app quits.
pub struct Previews(Vec<(Resource, ImageCacheItem)>);

impl Previews {
    pub fn new(cx: &mut App) -> Entity<Self> {
        let previews = cx.new(|_| Self(Vec::new()));
        cx.observe_release(&previews, |this, cx| {
            for (_, item) in this.0.drain(..) {
                if let Some(Ok(image)) = item.get() {
                    cx.drop_image(image, None);
                }
            }
        })
        .detach();
        previews
    }

    /// Lets go of every preview but the `shown` ones.
    pub fn keep(&mut self, shown: &[&PathBuf], window: &mut Window, cx: &mut App) {
        self.0.retain(|(source, item)| {
            let kept = shown
                .iter()
                .any(|path| matches!(source, Resource::Path(held) if **held == ***path));
            if !kept && let Some(Ok(image)) = item.get() {
                cx.drop_image(image, Some(window));
            }
            kept
        });
    }

    /// The decoded preview at `path`, if it is held.
    #[cfg(test)]
    pub fn held(&self, path: &Path) -> Option<Arc<RenderImage>> {
        let source = Resource::Path(path.into());
        let (_, item) = self.0.iter().find(|(held, _)| *held == source)?;
        item.get()?.ok()
    }
}

impl ImageCache for Previews {
    fn load(
        &mut self,
        source: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        if let Some((_, item)) = self.0.iter().find(|(held, _)| held == source) {
            return item.use_image(window);
        }
        let item = ImageCacheItem::new(source, cx);
        let loaded = item.use_image(window);
        self.0.push((source.clone(), item));
        loaded
    }
}

#[cfg(test)]
mod tests {
    use gpui::size;

    use super::*;

    #[test]
    fn a_thumbnail_fills_its_size_and_junk_has_none() {
        let thumb = thumbnail(&encoded(image::ImageFormat::Png), 6, 4).unwrap();
        assert_eq!(thumb.size(0), size(6.into(), 4.into()));
        assert!(thumbnail(b"not an image", 6, 4).is_none());
    }

    /// Phones store a portrait photo as a landscape one with a note to turn it.
    #[test]
    fn a_thumbnail_is_turned_as_its_photo_says() {
        use image::ImageEncoder as _;
        let photo = image::RgbImage::from_fn(32, 32, |_, y| {
            image::Rgb(if y < 16 { [255; 3] } else { [0; 3] })
        });
        let turn = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
        encoder.set_exif_metadata(turn.to_vec()).unwrap();
        encoder
            .write_image(&photo, 32, 32, image::ExtendedColorType::Rgb8)
            .unwrap();
        let thumb = thumbnail(&bytes, 32, 32).unwrap();
        let pixels = thumb.as_bytes(0).unwrap();
        let blue = |x: usize, y: usize| pixels[(y * 32 + x) * 4];
        assert!(blue(28, 4) > 200 && blue(28, 28) > 200, "the top is right");
        assert!(blue(4, 4) < 50 && blue(4, 28) < 50);
    }

    #[test]
    fn a_photo_with_damaged_notes_still_has_a_thumbnail() {
        use image::ImageEncoder as _;
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut bytes);
        encoder.set_exif_metadata(vec![0; 64]).unwrap();
        encoder
            .write_image(&[200; 48], 4, 4, image::ExtendedColorType::Rgb8)
            .unwrap();
        bytes.truncate(bytes.len() - 32);
        assert!(thumbnail(&bytes, 6, 4).is_some());
    }

    fn encoded(format: image::ImageFormat) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::RgbImage::new(4, 4)
            .write_to(&mut std::io::Cursor::new(&mut bytes), format)
            .unwrap();
        bytes
    }

    #[test]
    fn every_format_storable_converts_counts_as_an_image() {
        for name in ["a.TIFF", "b.bmp", "c.png"] {
            assert!(is_image(Path::new(name)), "{name}");
        }
        assert!(!is_image(Path::new("notes.txt")));
    }

    #[test]
    fn a_copied_file_counts_as_pasted_and_a_picked_one_does_not() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("a.png");
        std::fs::write(&path, encoded(image::ImageFormat::Png)).unwrap();
        assert!(!read_image(&path).unwrap().pasted);
        assert!(pasted_image(PastedImage::Path(path)).unwrap().pasted);
        let copied =
            gpui::Image::from_bytes(gpui::ImageFormat::Png, encoded(image::ImageFormat::Png));
        assert!(pasted_image(PastedImage::Bytes(copied)).unwrap().pasted);
    }

    #[test]
    fn a_pasted_tiff_becomes_a_png() {
        let image = storable("pasted.png".to_string(), encoded(image::ImageFormat::Tiff));
        assert_eq!(image.name, "pasted.png");
        assert_eq!(
            image::guess_format(&image.bytes).unwrap(),
            image::ImageFormat::Png
        );
    }

    #[test]
    fn a_tiff_file_keeps_its_name_with_a_png_extension() {
        let image = storable("scan.tiff".to_string(), encoded(image::ImageFormat::Tiff));
        assert_eq!(image.name, "scan.png");
    }

    #[test]
    fn stored_formats_and_undecodable_bytes_pass_through() {
        let png = encoded(image::ImageFormat::Png);
        assert_eq!(*storable("a.png".to_string(), png.clone()).bytes, png);
        let junk = b"not an image".to_vec();
        let image = storable("photo.heic".to_string(), junk.clone());
        assert_eq!((image.name.as_str(), &*image.bytes), ("photo.heic", &junk));
    }
}
