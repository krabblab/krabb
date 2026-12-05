//! Decodes the first frame of an inbound image within fixed memory and size bounds.

use std::io::Cursor;

use image::{DynamicImage, ImageFormat, ImageReader, Limits};

// The WebP decoder allocates canvases outside `Limits`, so the header size check bounds them too.
const SIDE: u32 = 2048;
const MEMORY: u64 = 64 * 1024 * 1024;

// Longest sides tried in turn when shrinking: models read screenshot text well at the first.
const SIDES: [u32; 3] = [1568, 1024, 768];
const LARGEST: u32 = 8192;

/// Re-encodes an image as a PNG whose longest side is small enough for it to fit LIMIT.
pub(crate) fn shrink(bytes: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut image = decode(bytes, LARGEST)?;

    for (step, side) in SIDES.into_iter().enumerate() {
        // Thumbnails step down from the last one, which keeps each pass small and integer-only;
        // an image already this small would only be encoded again unchanged.
        if side < image.width().max(image.height()) {
            image = image.thumbnail(side, side);
        } else if step > 0 {
            break;
        }

        let output = png(&image)?;

        if output.len() <= limit {
            return Some(output);
        }
    }

    None
}

pub(crate) fn first(bytes: &[u8], limit: usize) -> Option<Vec<u8>> {
    let output = png(&decode(bytes, SIDE)?)?;

    (output.len() <= limit).then_some(output)
}

/// Decodes an image no wider or taller than SIDE within the shared memory bound.
fn decode(bytes: &[u8], side: u32) -> Option<DynamicImage> {
    let (width, height) =
        ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()?;

    if width > side || height > side || u64::from(width) * u64::from(height) * 4 > MEMORY {
        return None;
    }

    let mut limits = Limits::default();

    limits.max_image_width = Some(side);
    limits.max_image_height = Some(side);
    limits.max_alloc = Some(MEMORY);

    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    reader.limits(limits);

    reader.decode().ok()
}

fn png(image: &DynamicImage) -> Option<Vec<u8>> {
    let mut output = Cursor::new(Vec::new());

    image.write_to(&mut output, ImageFormat::Png).ok()?;
    Some(output.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba([200, 30, 30, 255]));
        let mut output = Cursor::new(Vec::new());

        image::DynamicImage::ImageRgba8(image).write_to(&mut output, format).unwrap();
        output.into_inner()
    }

    #[test]
    fn shrinks_large_images_to_fit_and_leaves_out_what_cannot() {
        let noise = image::RgbaImage::from_fn(2400, 1600, |x, y| {
            let value = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)) as u8;
            image::Rgba([value, value.rotate_left(3), value.rotate_left(5), 255])
        });

        let mut png = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(noise).write_to(&mut png, ImageFormat::Png).unwrap();
        let png = png.into_inner();
        let limit = png.len() / 2;

        let smaller = shrink(&png, limit).unwrap();
        let decoded = image::load_from_memory(&smaller).unwrap();

        assert!(smaller.len() <= limit);
        assert_eq!(decoded.width(), 1568);

        assert!(shrink(&png, 1024).is_none());
        assert!(shrink(b"not an image", usize::MAX).is_none());
    }

    #[test]
    fn converts_the_first_frame_to_png() {
        let png = first(&encode(3, 2, ImageFormat::Gif), 1024 * 1024).unwrap();
        let decoded = image::load_from_memory(&png).unwrap();

        assert!(png.starts_with(b"\x89PNG"));
        assert_eq!((decoded.width(), decoded.height()), (3, 2));
    }

    #[test]
    fn converts_webp_to_png() {
        let png = first(&encode(2, 5, ImageFormat::WebP), 1024 * 1024).unwrap();

        assert_eq!(image::load_from_memory(&png).unwrap().height(), 5);
    }

    #[test]
    fn rejects_oversized_or_invalid_images() {
        assert!(first(&encode(SIDE + 1, 1, ImageFormat::Gif), usize::MAX).is_none());
        assert!(first(&encode(64, 64, ImageFormat::Gif), 16).is_none());
        assert!(first(&encode(1, SIDE + 1, ImageFormat::WebP), usize::MAX).is_none());
        assert!(first(b"GIF89a broken", usize::MAX).is_none());
    }
}
