use super::*;
use image::{DynamicImage, Rgb, RgbImage};

// The host temp directory can be private or reached through a symlink.
// Exercise actual file admission from a direct, workspace-owned path.
fn fixture_directory() -> tempfile::TempDir {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap();
    tempfile::tempdir_in(checkout).unwrap()
}

fn fixture(format: ImageFormat) -> Vec<u8> {
    encode_fixture(RgbImage::from_pixel(2, 3, Rgb([40, 80, 120])), format)
}

fn encode_fixture(pixels: RgbImage, format: ImageFormat) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(pixels)
        .write_to(&mut bytes, format)
        .unwrap();
    bytes.into_inner()
}

fn decode_attachment(block: &Block, format: ImageFormat) -> DynamicImage {
    block.validate().unwrap();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&block.data)
        .unwrap();
    assert!(bytes.len() <= MAX_IMAGE_BYTES);
    assert_eq!(image::guess_format(&bytes).unwrap(), format);
    let mut decoder = ImageReader::with_format(Cursor::new(bytes), format)
        .into_decoder()
        .unwrap();
    assert_eq!(
        decoder.orientation().unwrap(),
        image::metadata::Orientation::NoTransforms
    );
    DynamicImage::from_decoder(decoder).unwrap()
}

#[test]
fn explicit_png_and_jpeg_are_valid_inline_blocks() {
    for (format, mime) in [
        (ImageFormat::Png, "image/png"),
        (ImageFormat::Jpeg, "image/jpeg"),
    ] {
        let bytes = fixture(format);
        let dir = fixture_directory();
        // Detect by bytes, not a misleading extension.
        let path = dir.path().join("synthetic.data");
        std::fs::write(&path, &bytes).unwrap();
        let block = file(&path, |_| true).unwrap();
        assert_eq!(block.mime_type, mime);
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(&block.data)
                .unwrap(),
            bytes
        );
        block.validate().unwrap();
    }
}

#[test]
fn oversized_files_keep_format_and_fit_the_bounding_box() {
    let dir = fixture_directory();
    let path = dir.path().join("oversized.data");
    for (format, mime, size, expected) in [
        (ImageFormat::Png, "image/png", (4096, 512), (2048, 256)),
        (ImageFormat::Jpeg, "image/jpeg", (512, 4096), (256, 2048)),
        (ImageFormat::Png, "image/png", (1, 4096), (1, 2048)),
    ] {
        let bytes = encode_fixture(RgbImage::new(size.0, size.1), format);
        std::fs::write(&path, bytes).unwrap();
        let block = file(&path, |_| true).unwrap();
        assert_eq!(block.mime_type, mime);
        let decoded = decode_attachment(&block, format);
        assert_eq!((decoded.width(), decoded.height()), expected);
    }
}

#[test]
fn resized_png_and_jpeg_bake_exif_orientation_into_pixels() {
    use image::ImageEncoder as _;

    // Little-endian EXIF IFD0 with orientation 6 (rotate 90° clockwise).
    let exif = b"II\x2a\x00\x08\x00\x00\x00\x01\x00\x12\x01\x03\x00\x01\x00\x00\x00\x06\x00\x00\x00\x00\x00\x00\x00";
    for (width, expected) in [(2048, (2048, 32)), (4096, (16, 2048))] {
        let pixels = DynamicImage::ImageRgb8(RgbImage::from_fn(width, 32, |x, _| {
            if x < width / 2 {
                Rgb([255, 0, 0])
            } else {
                Rgb([0, 0, 255])
            }
        }));
        for format in [ImageFormat::Png, ImageFormat::Jpeg] {
            let mut bytes = Vec::new();
            if format == ImageFormat::Png {
                let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
                encoder.set_exif_metadata(exif.to_vec()).unwrap();
                pixels.write_with_encoder(encoder).unwrap();
            } else {
                let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
                encoder.set_exif_metadata(exif.to_vec()).unwrap();
                pixels.write_with_encoder(encoder).unwrap();
            }
            let block = image_block(&bytes, false).unwrap();
            if width == 2048 {
                assert_eq!(
                    base64::engine::general_purpose::STANDARD
                        .decode(block.data)
                        .unwrap(),
                    bytes
                );
                continue;
            }
            let rgb = decode_attachment(&block, format).into_rgb8();
            assert_eq!(rgb.dimensions(), expected);
            let top = rgb.get_pixel(8, 128);
            let bottom = rgb.get_pixel(8, 1920);
            assert!(top.0[0] > 240 && top.0[2] < 15);
            assert!(bottom.0[0] < 15 && bottom.0[2] > 240);
        }
    }
}

#[test]
fn rejects_empty_text_and_truncated_images() {
    assert!(image_block(b"", false).is_err());
    assert!(image_block(b"/synthetic/image.png", false).is_err());
    let mut bytes = fixture(ImageFormat::Png);
    bytes.truncate(40);
    assert!(image_block(&bytes, false).is_err());
    let mut bytes = fixture(ImageFormat::Jpeg);
    bytes.truncate(bytes.len() / 2);
    assert!(image_block(&bytes, false).is_err());
}

#[test]
fn rejects_unsupported_magic_without_reading_paths() {
    assert!(
        image_block(b"GIF89a", false)
            .unwrap_err()
            .contains("Unsupported")
    );
}

#[test]
fn denied_path_is_rejected_before_open() {
    let dir = fixture_directory();
    let missing = dir.path().join("missing.png");
    let error = file(&missing, |absolute| {
        assert!(absolute.is_absolute());
        assert_eq!(absolute, missing);
        false
    })
    .unwrap_err();
    assert!(error.contains("session policy"));
}

#[test]
fn errors_omit_explicit_path() {
    let dir = fixture_directory();
    let path = dir.path().join("synthetic-private-name.png");
    let error = file(&path, |_| true).unwrap_err();
    assert!(error.contains("not found"));
    assert!(!error.contains("synthetic-private-name"));
    assert!(!error.contains(&*dir.path().to_string_lossy()));
    assert!(file(dir.path(), |_| true).unwrap_err().contains("regular"));
}

#[test]
fn rejects_oversized_files_before_reading() {
    let dir = fixture_directory();
    let input = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    input.as_file().set_len(MAX_IMAGE_BYTES as u64 + 1).unwrap();
    assert!(file(input.path(), |_| true).unwrap_err().contains("5 MiB"));
}

#[test]
fn rejects_excessive_dimensions_and_pixel_count() {
    for (width, height) in [(MAX_EDGE + 1, 1), (4097, 4096)] {
        let pixels = RgbImage::new(width, height);
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(pixels)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        assert!(image_block(bytes.get_ref(), false).is_err());
    }
}

#[cfg(unix)]
#[test]
fn rejects_named_pipe_without_blocking() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt as _;

    let dir = fixture_directory();
    let path = dir.path().join("synthetic-pipe");
    let name = CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: name is a valid nul-terminated path in our synthetic temp dir.
    #[allow(unsafe_code)]
    let result = unsafe { libc::mkfifo(name.as_ptr(), 0o600) };
    assert_eq!(result, 0);
    assert!(file(&path, |_| true).unwrap_err().contains("regular"));
}

#[cfg(target_os = "macos")]
#[test]
fn tiff_is_only_accepted_for_clipboard_and_becomes_png() {
    let bytes = fixture(ImageFormat::Tiff);
    assert!(image_block(&bytes, false).is_err());
    let block = image_block(&bytes, true).unwrap();
    assert_eq!(block.mime_type, "image/png");
    let png = base64::engine::general_purpose::STANDARD
        .decode(block.data)
        .unwrap();
    assert_eq!(image::guess_format(&png).unwrap(), ImageFormat::Png);
    assert_eq!(image::load_from_memory(&png).unwrap().width(), 2);
}

#[cfg(target_os = "macos")]
#[test]
fn oversized_clipboard_png_and_tiff_become_bounded_pngs() {
    for format in [ImageFormat::Png, ImageFormat::Tiff] {
        let bytes = encode_fixture(RgbImage::new(3072, 192), format);
        let block = image_block(&bytes, true).unwrap();
        assert_eq!(block.mime_type, "image/png");
        let decoded = decode_attachment(&block, ImageFormat::Png);
        assert_eq!((decoded.width(), decoded.height()), (2048, 128));
    }
}

#[test]
fn output_writer_refuses_to_grow_past_limit() {
    use std::io::Write as _;

    let mut writer = BoundedOutput(vec![0; MAX_IMAGE_BYTES - 1]);
    assert!(writer.write_all(&[1, 2]).is_err());
    assert_eq!(writer.0.len(), MAX_IMAGE_BYTES - 1);
    writer.write_all(&[1]).unwrap();
    assert_eq!(writer.0.len(), MAX_IMAGE_BYTES);
}

#[cfg(not(target_os = "macos"))]
#[test]
fn unsupported_clipboard_is_actionable_without_accessing_it() {
    assert!(clipboard().unwrap_err().contains("only on macOS"));
}
