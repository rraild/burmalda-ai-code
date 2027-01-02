use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{
    DynamicImage, ExtendedColorType, ImageEncoder, ImageFormat,
    codecs::jpeg::JpegEncoder,
    codecs::png::{CompressionType, FilterType, PngEncoder},
    codecs::webp::WebPEncoder,
    imageops::FilterType as ResizeFilter,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::Cursor,
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub const MAX_DIMENSION: u32 = 2048;
pub const MAX_SOURCE_BYTES: u64 = 20 * 1024 * 1024;
pub const MAX_PIXELS: u64 = 40_000_000;
const MAX_GIF_BYTES: u64 = 12 * 1024 * 1024;
pub const MAX_PER_MESSAGE: usize = 8;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub media_type: String,
    pub width: u32,
    pub height: u32,
    pub size: u64,
}

#[derive(Debug)]
struct Processed {
    bytes: Vec<u8>,
    media_type: &'static str,
    ext: &'static str,
    width: u32,
    height: u32,
}

pub fn extension(media_type: &str) -> Option<&'static str> {
    match media_type {
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        "image/webp" => Some("webp"),
        "image/gif" => Some("gif"),
        _ => None,
    }
}

pub fn media_type(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

pub fn name_from_path(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .map(clean_name)
        .unwrap_or_else(|| "image".into())
}

pub fn clean_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    let text = if trimmed.is_empty() { "image" } else { trimmed };
    text.chars().take(120).collect()
}

fn format_of(bytes: &[u8]) -> Result<ImageFormat> {
    let format = image::guess_format(bytes)
        .map_err(|_| anyhow!("Поддерживаются изображения PNG, JPEG, WebP и GIF"))?;
    match format {
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif => Ok(format),
        _ => bail!("Поддерживаются изображения PNG, JPEG, WebP и GIF"),
    }
}

fn encode_png(image: &DynamicImage) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut out, CompressionType::Best, FilterType::Adaptive);
    if image.color().has_alpha() {
        let rgba = image.to_rgba8();
        encoder
            .write_image(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
                ExtendedColorType::Rgba8,
            )
            .context("Не удалось сохранить PNG")?;
    } else {
        let rgb = image.to_rgb8();
        encoder
            .write_image(
                rgb.as_raw(),
                rgb.width(),
                rgb.height(),
                ExtendedColorType::Rgb8,
            )
            .context("Не удалось сохранить PNG")?;
    }
    Ok(out)
}

fn encode_jpeg(image: &DynamicImage) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let rgb = image.to_rgb8();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, 86);
    encoder
        .encode_image(&rgb)
        .context("Не удалось сохранить JPEG")?;
    Ok(out)
}

fn encode_webp(image: &DynamicImage) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let encoder = WebPEncoder::new_lossless(&mut out);
    let rgba = image.to_rgba8();
    encoder
        .write_image(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            ExtendedColorType::Rgba8,
        )
        .context("Не удалось сохранить WebP")?;
    Ok(out)
}

// Decodes PNG, JPEG, WebP and GIF, fits images into a 2048 px box and
// recompresses them. Small GIFs are kept byte-for-byte to preserve animation.
fn process(bytes: &[u8]) -> Result<Processed> {
    ensure!(!bytes.is_empty(), "Файл изображения пуст");
    ensure!(bytes.len() as u64 <= MAX_SOURCE_BYTES, "Файл больше 20 МБ");
    let format = format_of(bytes)?;
    let reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let (width, height) = reader
        .into_dimensions()
        .map_err(|_| anyhow!("Не удалось прочитать размеры изображения"))?;
    ensure!(width > 0 && height > 0, "Некорректный размер изображения");
    ensure!(
        u64::from(width) * u64::from(height) <= MAX_PIXELS,
        "Слишком большое изображение: больше 40 мегапикселей"
    );
    if format == ImageFormat::Gif
        && width <= MAX_DIMENSION
        && height <= MAX_DIMENSION
        && bytes.len() as u64 <= MAX_GIF_BYTES
    {
        image::load_from_memory_with_format(bytes, format)
            .map_err(|e| anyhow!("Не удалось декодировать GIF: {e}"))?;
        return Ok(Processed {
            bytes: bytes.to_vec(),
            media_type: "image/gif",
            ext: "gif",
            width,
            height,
        });
    }
    let image = image::load_from_memory_with_format(bytes, format)
        .map_err(|e| anyhow!("Не удалось декодировать изображение: {e}"))?;
    let resized = image.width() > MAX_DIMENSION || image.height() > MAX_DIMENSION;
    let image = if resized {
        image.resize(MAX_DIMENSION, MAX_DIMENSION, ResizeFilter::Lanczos3)
    } else {
        image
    };
    let (out_width, out_height) = (image.width(), image.height());
    // A GIF that had to be resized is stored as a static PNG of its first frame.
    let (data, media_type, ext) = match format {
        ImageFormat::Jpeg => (encode_jpeg(&image)?, "image/jpeg", "jpg"),
        ImageFormat::Png => (encode_png(&image)?, "image/png", "png"),
        ImageFormat::WebP => (encode_webp(&image)?, "image/webp", "webp"),
        ImageFormat::Gif => (encode_png(&image)?, "image/png", "png"),
        _ => unreachable!("format checked in format_of"),
    };
    Ok(Processed {
        bytes: data,
        media_type,
        ext,
        width: out_width,
        height: out_height,
    })
}

pub fn data_url(media_type: &str, bytes: &[u8]) -> String {
    format!("data:{media_type};base64,{}", STANDARD.encode(bytes))
}

// Turns encoded image bytes into model-ready image content. The same limits
// and resizing rules apply as for user attachments, so browser screenshots are
// checked before they reach the model.
pub fn image_content_bytes(bytes: &[u8], display_name: &str) -> Result<(String, String, u32, u32)> {
    let processed = process(bytes).map_err(|e| anyhow!("{display_name}: {e}"))?;
    Ok((
        processed.media_type.to_owned(),
        data_url(processed.media_type, &processed.bytes),
        processed.width,
        processed.height,
    ))
}

// Used by the read tool: turns an image file into model-ready image content.
pub fn image_content(path: &Path, display_name: &str) -> Result<(String, String, u32, u32)> {
    ensure!(
        fs::metadata(path)?.len() <= MAX_SOURCE_BYTES,
        "{display_name}: Файл больше 20 МБ"
    );
    let bytes = fs::read(path).with_context(|| "Не удалось прочитать изображение")?;
    image_content_bytes(&bytes, display_name)
}

pub fn looks_like_image(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    if path
        .extension()
        .and_then(|e| e.to_str())
        .and_then(media_type)
        .is_some()
    {
        return true;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut header = [0u8; 16];
    let read = std::io::Read::read(&mut file, &mut header).unwrap_or(0);
    format_of(&header[..read]).is_ok()
}

fn write_image(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)?
            .write_all(bytes)
    }
    #[cfg(not(unix))]
    fs::write(path, bytes)
}

#[derive(Clone)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    fn path(&self, id: &str, ext: &str) -> Result<PathBuf> {
        ensure!(
            Uuid::parse_str(id).is_ok(),
            "Некорректный идентификатор вложения"
        );
        Ok(self.dir.join(format!("{id}.{ext}")))
    }

    pub fn add(&self, name: &str, bytes: &[u8]) -> Result<Attachment> {
        let processed = process(bytes)?;
        fs::create_dir_all(&self.dir).context("Не удалось создать папку вложений")?;
        let id = Uuid::new_v4().to_string();
        let path = self.path(&id, processed.ext)?;
        write_image(&path, &processed.bytes).context("Не удалось сохранить изображение")?;
        Ok(Attachment {
            id,
            name: clean_name(name),
            media_type: processed.media_type.to_owned(),
            width: processed.width,
            height: processed.height,
            size: processed.bytes.len() as u64,
        })
    }

    pub fn exists(&self, id: &str, media_type: &str) -> bool {
        extension(media_type)
            .and_then(|ext| self.path(id, ext).ok())
            .is_some_and(|p| p.is_file())
    }

    pub fn read_data_url(&self, id: &str) -> Result<String> {
        ensure!(
            Uuid::parse_str(id).is_ok(),
            "Некорректный идентификатор вложения"
        );
        for (ext, media) in [
            ("png", "image/png"),
            ("jpg", "image/jpeg"),
            ("webp", "image/webp"),
            ("gif", "image/gif"),
        ] {
            let path = self.dir.join(format!("{id}.{ext}"));
            if path.is_file() {
                let bytes = fs::read(&path).context("Не удалось прочитать вложение")?;
                return Ok(data_url(media, &bytes));
            }
        }
        Err(anyhow!("Вложение не найдено"))
    }

    pub fn remove_id(&self, id: &str) {
        if Uuid::parse_str(id).is_err() {
            return;
        }
        for ext in ["png", "jpg", "webp", "gif"] {
            let _ = fs::remove_file(self.dir.join(format!("{id}.{ext}")));
        }
    }

    pub fn remove_file(&self, file: &str) {
        let path = Path::new(file);
        let (Some(stem), Some(ext)) = (
            path.file_stem().and_then(|s| s.to_str()),
            path.extension().and_then(|s| s.to_str()),
        ) else {
            return;
        };
        if Uuid::parse_str(stem).is_ok()
            && media_type(ext).is_some()
            && path.file_name() == Some(path.as_os_str())
        {
            let _ = fs::remove_file(self.dir.join(file));
        }
    }

    // Copies an existing attachment file under a fresh id. Forked chats own
    // their files independently, so deleting one chat never breaks the other.
    pub fn copy_file(&self, source_file: &str, new_id: &str, media_type: &str) -> Result<String> {
        let source = Path::new(source_file);
        ensure!(
            source.file_name() == Some(source.as_os_str()),
            "Некорректное имя файла вложения"
        );
        let (Some(stem), Some(ext)) = (
            source.file_stem().and_then(|s| s.to_str()),
            source.extension().and_then(|s| s.to_str()),
        ) else {
            bail!("Некорректное имя файла вложения");
        };
        ensure!(
            Uuid::parse_str(stem).is_ok() && self::media_type(ext).is_some(),
            "Некорректное имя файла вложения"
        );
        let ext =
            extension(media_type).ok_or_else(|| anyhow!("Неподдерживаемый формат изображения"))?;
        let bytes =
            fs::read(self.dir.join(source_file)).context("Не удалось прочитать вложение")?;
        fs::create_dir_all(&self.dir).context("Не удалось создать папку вложений")?;
        let target = self.path(new_id, ext)?;
        write_image(&target, &bytes).context("Не удалось сохранить изображение")?;
        Ok(format!("{new_id}.{ext}"))
    }

    // Removes files that are not referenced by any message. Pending uploads only
    // exist during one app session, so anything unreferenced at startup is orphaned.
    pub fn cleanup(&self, referenced: &HashSet<String>) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !referenced.contains(&name) {
                self.remove_file(&name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage, Rgba, RgbaImage};

    fn rgb_png(w: u32, h: u32) -> Vec<u8> {
        let mut img = RgbImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8]);
        }
        let mut out = Vec::new();
        DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    fn rgba_png(w: u32, h: u32) -> Vec<u8> {
        let mut img = RgbaImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = Rgba([200, 80, 40, if x < w / 2 { 0 } else { 255 }]);
            let _ = y;
        }
        let mut out = Vec::new();
        DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn resizes_and_recompresses_large_png() {
        let source = rgb_png(3000, 1500);
        let out = process(&source).unwrap();
        assert_eq!((out.width, out.height), (2048, 1024));
        assert_eq!(out.media_type, "image/png");
        assert_eq!(out.ext, "png");
        assert!(out.bytes.len() < source.len());
        let decoded = image::load_from_memory(&out.bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2048, 1024));
    }

    #[test]
    fn keeps_alpha_for_png_and_preserves_jpeg() {
        let out = process(&rgba_png(40, 30)).unwrap();
        assert_eq!(out.media_type, "image/png");
        let decoded = image::load_from_memory(&out.bytes).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0)[3], 0);
        assert_eq!(decoded.get_pixel(39, 0)[3], 255);

        let mut jpeg = Vec::new();
        let img = DynamicImage::ImageRgb8(RgbImage::from_pixel(120, 80, Rgb([30, 120, 200])));
        img.write_to(&mut Cursor::new(&mut jpeg), ImageFormat::Jpeg)
            .unwrap();
        let out = process(&jpeg).unwrap();
        assert_eq!(out.media_type, "image/jpeg");
        assert_eq!(out.ext, "jpg");
        assert_eq!((out.width, out.height), (120, 80));
        let decoded = image::load_from_memory(&out.bytes).unwrap();
        assert_eq!(decoded.width(), 120);
    }

    #[test]
    fn accepts_webp_and_gif_and_rejects_other_formats() {
        let mut webp = Vec::new();
        DynamicImage::ImageRgb8(RgbImage::from_pixel(64, 48, Rgb([10, 20, 30])))
            .write_to(&mut Cursor::new(&mut webp), ImageFormat::WebP)
            .unwrap();
        let out = process(&webp).unwrap();
        assert_eq!(out.media_type, "image/webp");
        assert_eq!((out.width, out.height), (64, 48));

        let mut gif = Vec::new();
        DynamicImage::ImageRgb8(RgbImage::from_pixel(16, 16, Rgb([220, 20, 20])))
            .write_to(&mut Cursor::new(&mut gif), ImageFormat::Gif)
            .unwrap();
        let out = process(&gif).unwrap();
        assert_eq!(out.media_type, "image/gif");
        assert_eq!(out.bytes, gif);

        let err = process(b"not an image").unwrap_err().to_string();
        assert!(err.contains("PNG, JPEG, WebP и GIF"), "{err}");
        assert!(process(&[]).is_err());
    }

    #[test]
    fn store_roundtrip_and_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("attachments"));
        let source = rgba_png(32, 32);
        let a = store.add("  photo.png\n", &source).unwrap();
        assert_eq!(a.name, "photo.png");
        assert_eq!(a.media_type, "image/png");
        assert_eq!(a.size as usize, {
            let p = store.path(&a.id, "png").unwrap();
            let file = fs::metadata(p).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(file.permissions().mode() & 0o777, 0o600);
            }
            file.len() as usize
        });
        assert!(store.exists(&a.id, "image/png"));
        assert!(!store.exists(&a.id, "image/jpeg"));
        let url = store.read_data_url(&a.id).unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
        assert!(store.read_data_url("../x").is_err());
        // Unreferenced files are removed on cleanup.
        let orphan = store.add("orphan.png", &source).unwrap();
        let unrelated = store.dir.join("keep.png");
        fs::write(&unrelated, &source).unwrap();
        let referenced: HashSet<String> = [format!("{}.png", a.id)].into_iter().collect();
        store.cleanup(&referenced);
        assert!(store.exists(&a.id, "image/png"));
        assert!(!store.exists(&orphan.id, "image/png"));
        assert!(unrelated.exists());
        store.remove_id(&a.id);
        assert!(!store.exists(&a.id, "image/png"));
        assert!(store.read_data_url(&a.id).is_err());
    }
}
