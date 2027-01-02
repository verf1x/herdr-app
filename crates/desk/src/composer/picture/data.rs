//! The preview and the copy use the same bytes. In particular, changing the
//! original during editing cannot swap the picture underneath the marks.
use super::ink;
use feed::prints;
use gpui::RenderImage;
use image::{ImageEncoder, ImageFormat, ImageReader};
use std::io::{self, Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const BYTES: u64 = 64 << 20;
const PIXELS: u64 = 24_000_000;
pub(super) struct Picture {
    pub data: Arc<[u8]>,
    pub preview: Arc<RenderImage>,
    pub size: (u32, u32),
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

impl Picture {
    pub fn read(path: &Path) -> io::Result<Self> {
        let metadata = std::fs::metadata(path)?;
        if !metadata.is_file() || metadata.len() > BYTES {
            return Err(invalid());
        }
        let file = std::fs::File::open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.len() > BYTES {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        (&file).take(BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != metadata.len()
            || file.metadata()?.modified().ok() != metadata.modified().ok()
        {
            return Err(invalid());
        }
        Self::decode(bytes)
    }

    fn decode(bytes: Vec<u8>) -> io::Result<Self> {
        let reader = ImageReader::new(Cursor::new(&bytes)).with_guessed_format()?;
        if !matches!(
            reader.format(),
            Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif)
        ) {
            return Err(invalid());
        }
        let (w, h) = reader.into_dimensions().map_err(|_| invalid())?;
        if w == 0 || h == 0 || w.max(h) > 16384 || u64::from(w) * u64::from(h) > PIXELS {
            return Err(invalid());
        }
        let image = prints::pixels(&bytes).ok_or_else(invalid)?;
        let size = (image.width(), image.height());
        let mut small = if size.0 <= 1600 && size.1 <= 1100 {
            image.into_rgba8()
        } else {
            image.thumbnail(1600, 1100).into_rgba8()
        };
        for dot in small.pixels_mut() {
            dot.0.swap(0, 2);
        }
        let preview = prints::bare(small.dimensions(), small.into_raw());
        Ok(Self {
            data: bytes.into(),
            preview,
            size,
        })
    }
}

/// A cancelled dialog (including Escape while encoding) leaves no orphan.
pub(super) struct CopyFile(Option<PathBuf>);
impl Drop for CopyFile {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl CopyFile {
    pub fn write(folder: &Path, source: &[u8], marks: &[ink::Mark]) -> io::Result<Self> {
        let mut image = prints::pixels(source).ok_or_else(invalid)?.into_rgba8();
        ink::apply(&mut image, marks);
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                image.as_raw(),
                image.width(),
                image.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|_| invalid())?;
        if png.len() as u64 > BYTES {
            return Err(invalid());
        }
        #[cfg(windows)]
        client::private::directory(folder)?;
        Ok(Self(Some(crate::pasted::keep(folder, "png", &png)?)))
    }

    pub fn path(&self) -> &Path {
        self.0.as_deref().expect("unclaimed copy")
    }

    pub fn retain(mut self) {
        self.0.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_saves_disappear_and_large_or_invalid_sources_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("shop.png");
        image::RgbaImage::new(60, 40).save(&image).unwrap();
        let picture = Picture::read(&image).unwrap();
        let saved = CopyFile::write(dir.path(), &picture.data, &[]).unwrap();
        let path = saved.path().to_owned();
        assert_ne!(path, image);
        assert!(path.exists());
        drop(saved);
        assert!(!path.exists());
        std::fs::File::create(&image)
            .unwrap()
            .set_len(BYTES + 1)
            .unwrap();
        assert!(Picture::read(&image).is_err());
        std::fs::write(&image, b"broken").unwrap();
        assert!(Picture::read(&image).is_err());
        assert!(Picture::read(dir.path()).is_err());
    }
}
