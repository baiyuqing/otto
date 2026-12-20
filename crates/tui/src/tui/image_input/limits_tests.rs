//! Exact boundaries of the attachment limits documented under "Image input"
//! in docs/manual/interactive-use.md: at most 5 MiB encoded, 8192 pixels per
//! edge and 16 megapixels, scaled to 2048 pixels on the long edge.
use super::*;
use image::{DynamicImage, ImageBuffer, Rgb, RgbImage, Rgba};

// Same reason as the fixture directory in `tests.rs`: the host temp
// directory can be private or reached through a symlink.
fn fixture_directory() -> tempfile::TempDir {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap();
    tempfile::tempdir_in(checkout).unwrap()
}

fn encode(image: DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, format).unwrap();
    bytes.into_inner()
}

fn crc32(parts: &[&[u8]]) -> u32 {
    let table: [u32; 256] = std::array::from_fn(|index| {
        (0..8).fold(index as u32, |crc, _| {
            if crc & 1 == 1 {
                0xEDB8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            }
        })
    });
    let crc = parts
        .iter()
        .flat_map(|part| part.iter())
        .fold(0xFFFF_FFFF_u32, |crc, byte| {
            table[((crc ^ u32::from(*byte)) & 0xFF) as usize] ^ (crc >> 8)
        });
    !crc
}

/// A valid 2x3 PNG grown to exactly `total` bytes by a private ancillary
/// chunk (`prVt`) before `IEND`, which decoders skip.
fn png_of_size(total: usize) -> Vec<u8> {
    let png = encode(
        DynamicImage::ImageRgb8(RgbImage::from_pixel(2, 3, Rgb([40, 80, 120]))),
        ImageFormat::Png,
    );
    let (body, end) = png.split_at(png.len() - 12);
    assert_eq!(&end[4..8], b"IEND");
    let data = vec![0; total - png.len() - 12];
    let mut bytes = body.to_vec();
    bytes.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
    bytes.extend_from_slice(b"prVt");
    bytes.extend_from_slice(&data);
    bytes.extend_from_slice(&crc32(&[b"prVt", &data]).to_be_bytes());
    bytes.extend_from_slice(end);
    assert_eq!(bytes.len(), total);
    bytes
}

fn decoded_size(block: &Block) -> (u32, u32) {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&block.data)
        .unwrap();
    let image = image::load_from_memory(&bytes).unwrap();
    (image.width(), image.height())
}

#[test]
fn a_file_of_exactly_five_mebibytes_is_attached_unchanged() {
    let bytes = png_of_size(5 * 1024 * 1024);
    let dir = fixture_directory();
    let path = dir.path().join("boundary.png");
    std::fs::write(&path, &bytes).unwrap();
    let block = file(&path, |_| true).unwrap();
    assert_eq!(block.mime_type, "image/png");
    let attached = base64::engine::general_purpose::STANDARD
        .decode(&block.data)
        .unwrap();
    assert!(attached == bytes, "attached {} bytes", attached.len());
}

#[test]
fn clipboard_png_data_above_five_mebibytes_is_rejected() {
    let at_limit = png_of_size(5 * 1024 * 1024);
    let above = png_of_size(5 * 1024 * 1024 + 1);
    for allow_tiff in [false, true] {
        let block = image_block(&at_limit, allow_tiff).unwrap();
        assert_eq!(block.mime_type, "image/png");
        assert_eq!(image_block(&above, allow_tiff), Err(TOO_LARGE.to_owned()));
    }
}

#[cfg(unix)]
#[test]
fn an_unreadable_file_is_reported_as_not_readable_without_its_path() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = fixture_directory();
    let path = dir.path().join("synthetic-unreadable.png");
    std::fs::write(&path, png_of_size(200)).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    let error = file(&path, |_| true).unwrap_err();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        error,
        "Image file is not readable. Choose a readable PNG/JPEG file; no additional privileges will be requested."
    );
}

#[test]
fn an_edge_of_exactly_8192_pixels_is_accepted_and_scaled_to_2048() {
    for ((width, height), expected) in [((8192, 1), (2048, 1)), ((1, 8192), (1, 2048))] {
        let bytes = encode(
            DynamicImage::ImageRgb8(RgbImage::new(width, height)),
            ImageFormat::Png,
        );
        let block = image_block(&bytes, false).unwrap();
        assert_eq!(block.mime_type, "image/png");
        assert_eq!(decoded_size(&block), expected, "{width}x{height}");
    }
}

/// 4096 x 4096 pixels is exactly 16 megapixels, and at 16-bit RGBA (8 bytes
/// per pixel) it decodes to exactly the 128 MiB decoded-size limit.
#[test]
fn sixteen_megapixels_at_the_decoded_size_limit_are_accepted_and_scaled() {
    let pixels: ImageBuffer<Rgba<u16>, Vec<u16>> = ImageBuffer::new(4096, 4096);
    let bytes = encode(DynamicImage::ImageRgba16(pixels), ImageFormat::Png);
    let block = image_block(&bytes, false).unwrap();
    assert_eq!(block.mime_type, "image/png");
    assert_eq!(decoded_size(&block), (2048, 2048));
}

/// The pasteboard TIFF is converted to an RGBA8 PNG, whatever its channels.
#[cfg(target_os = "macos")]
#[test]
fn clipboard_rgb_tiff_becomes_an_rgba8_png() {
    let tiff = encode(
        DynamicImage::ImageRgb8(RgbImage::from_pixel(2, 3, Rgb([40, 80, 120]))),
        ImageFormat::Tiff,
    );
    let block = image_block(&tiff, true).unwrap();
    assert_eq!(block.mime_type, "image/png");
    let png = base64::engine::general_purpose::STANDARD
        .decode(&block.data)
        .unwrap();
    let decoded = image::load_from_memory_with_format(&png, ImageFormat::Png).unwrap();
    assert_eq!(decoded.color(), image::ColorType::Rgba8);
    assert_eq!(
        decoded.to_rgba8().get_pixel(1, 2),
        &Rgba([40, 80, 120, 255])
    );
}
