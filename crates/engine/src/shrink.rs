//! Pictures too large for an agent that takes them inside of a message are made
//! smaller first.

use agents::Picture;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, GenericImageView, ImageDecoder, ImageReader, Rgb, RgbImage};
use std::io::Read;
use std::path::Path;

/// Bytes an agent takes.
const MOST: u64 = 3_500_000;
/// Dots of the longer side.
const SIDE: u32 = 2_000;
const QUALITY: u8 = 80;

pub fn is_large(path: &str) -> bool {
    Path::new(path).metadata().is_ok_and(|m| m.len() > MOST)
}

/// None: it can't be read as a picture, or it is too large even so.
pub fn small(path: &str) -> Option<Picture> {
    let reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let data = jpeg(reader, SIDE, QUALITY, u64::MAX)?;
    (data.len() as u64 <= MOST).then(|| Picture {
        media: "image/jpeg".into(),
        data: BASE64_STANDARD.encode(data),
    })
}

pub fn original(data: &[u8]) -> Option<Picture> {
    let media = match data.first_chunk::<4>()? {
        [0x89, b'P', b'N', b'G'] => "image/png",
        [0xff, 0xd8, ..] => "image/jpeg",
        b"GIF8" => "image/gif",
        b"RIFF" => "image/webp",
        _ => return None,
    };
    Some(Picture {
        media: media.into(),
        data: BASE64_STANDARD.encode(data),
    })
}

/// Read only the file whose identity was just checked. A concurrent append
/// cannot turn a small inline picture into an unbounded allocation.
pub fn selected(file: &std::fs::File, size: u64) -> Option<Picture> {
    if size > MOST {
        let data = thumbnail(file, SIDE, QUALITY, MOST as usize)?;
        return original(&data);
    }
    let mut data = Vec::with_capacity(size as usize);
    file.take(size).read_to_end(&mut data).ok()?;
    if data.len() as u64 != size {
        return None;
    }
    original(&data)
}

/// The companion has already opened the authorized file. Never reopen it
/// by name. Decline an expensive preview and fall back to bounded parts.
pub fn thumbnail(file: &std::fs::File, side: u32, quality: u8, limit: usize) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(std::io::BufReader::new(file))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    jpeg(reader, side, quality, 64 * 1024 * 1024).filter(|data| data.len() <= limit)
}

fn jpeg(
    reader: ImageReader<impl std::io::BufRead + std::io::Seek>,
    side: u32,
    quality: u8,
    max_bytes: u64,
) -> Option<Vec<u8>> {
    let mut decoder = reader.into_decoder().ok()?;
    if decoder.total_bytes() > max_bytes {
        return None;
    }
    let turned = decoder.orientation().ok();
    let mut picture = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(turned) = turned {
        picture.apply_orientation(turned);
    }
    if picture.width().max(picture.height()) > side {
        picture = picture.thumbnail(side, side);
    }
    let mut data = vec![];
    JpegEncoder::new_with_quality(&mut data, quality)
        .encode_image(&on_white(&picture))
        .ok()?;
    Some(data)
}

/// A JPEG has nothing to be seen through.
fn on_white(picture: &DynamicImage) -> RgbImage {
    if !picture.color().has_alpha() {
        return picture.to_rgb8();
    }
    let (width, height) = picture.dimensions();
    let over = picture.to_rgba8();
    RgbImage::from_fn(width, height, |x, y| {
        let [r, g, b, a] = over.get_pixel(x, y).0;
        let mix = |c: u8| ((c as u32 * a as u32 + 255 * (255 - a as u32)) / 255) as u8;
        Rgb([r, g, b].map(mix))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_picture_becomes_a_small_one_and_no_picture_none() {
        let folder = std::env::temp_dir().join(format!("hn-shrink-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = |name: &str| folder.join(name).to_string_lossy().into_owned();
        // Noise, which no format makes small.
        let mut seed = 7u32;
        let noise = image::RgbaImage::from_fn(2_400, 1_200, |x, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [a, b, c, _] = seed.to_be_bytes();
            image::Rgba([a, b, c, if x < 1_200 { 0 } else { 255 }])
        });
        noise.save(file("a.png")).unwrap();
        std::fs::write(file("b.png"), vec![b'x'; MOST as usize + 1]).unwrap();
        assert!(is_large(&file("a.png")) && is_large(&file("b.png")));
        assert!(!is_large(&file("none.png")));
        let made = small(&file("a.png")).unwrap();
        assert_eq!(made.media, "image/jpeg");
        let data = BASE64_STANDARD.decode(made.data).unwrap();
        let made = image::load_from_memory(&data).unwrap();
        assert_eq!(made.dimensions(), (2_000, 1_000));
        // What could be seen through is white, not black.
        assert!(made.get_pixel(100, 100).0[..3].iter().all(|c| *c > 240));
        assert_eq!(small(&file("b.png")), None);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
