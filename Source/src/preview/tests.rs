use super::*;

pub fn jpeg_fixture() -> Vec<u8> {
    let pixels = vec![128; 640 * 320 * 3];
    let image = Image {
        pixels: pixels.as_slice(),
        width: 640,
        pitch: 640 * 3,
        height: 320,
        format: PixelFormat::RGB,
    };
    turbojpeg::compress(image, 90, turbojpeg::Subsamp::Sub2x2)
        .unwrap()
        .to_vec()
}

#[test]
fn opaque_jpeg_pixels_reuse_the_decoder_allocation() {
    let rgba = vec![25, 80, 190, 255, 200, 17, 25, 255];
    let allocation = rgba.as_ptr();
    let image = opaque_jpeg_image([2, 1], rgba);
    assert_eq!(image.pixels.as_ptr().cast::<u8>(), allocation);
    assert_eq!(image.pixels[0].to_array(), [25, 80, 190, 255]);
}

#[test]
fn decodes_at_fit_scale_and_reports_original_dimensions() {
    let preview = decode(&jpeg_fixture(), [160, 100]).unwrap();
    assert_eq!(preview.original, [640, 320]);
    assert_eq!(preview.image.size, [160, 80]);
    assert_eq!(preview.byte_size(), 160 * 80 * 4);
}

#[test]
fn fit_uses_uhd_pixels_within_the_texture_budget() {
    assert_eq!(fit_size([6000, 4000], [3840, 2160], 4096), [3240, 2160]);
    let dimensions = fit_size([6000, 6000], [4096, 4096], 4096);
    assert!(dimensions[0] > 2048 && dimensions[0] * dimensions[1] * 4 <= MAX_FIT_BYTES);
}

#[test]
fn fit_keeps_a_nearby_native_scale_and_resamples_larger_reductions() {
    let jpeg = jpeg_fixture();
    let fit = decode(&jpeg, [350, 200]).unwrap();
    assert_eq!(fit.image.size, [400, 200]);
    assert_eq!(fit.byte_size(), 400 * 200 * 4);

    let small = decode(&jpeg, [40, 30]).unwrap();
    assert_eq!(small.image.size, [40, 20]);
    assert_eq!(small.byte_size(), 40 * 20 * 4);
}

#[test]
fn rejects_invalid_and_truncated_jpegs() {
    assert!(decode(b"not a JPEG", [160, 100]).is_err());
    let bytes = jpeg_fixture();
    assert!(decode(&bytes[..bytes.len() / 2], [160, 100]).is_err());
}

#[test]
fn exif_orientation_and_dimensions_are_consistent_across_tiers() {
    let jpeg = jpeg_fixture();
    let bytes = with_orientation(&jpeg, 6);
    let detail = decode_representation(&bytes, Representation::Detail).unwrap();
    assert_eq!(detail.original, [640, 320]);
    assert_eq!(detail.oriented, [320, 640]);
    assert_eq!(detail.image.size, detail.oriented);
    assert!(detail.metadata.is_empty());
    let thumb = decode_representation(&bytes, Representation::Thumbnail).unwrap();
    assert_eq!(thumb.image.size, [128, 256]);
}

pub fn with_thumbnail(jpeg: &[u8], width: usize, height: usize) -> Vec<u8> {
    let thumbnail = turbojpeg::compress(
        Image {
            pixels: vec![128; width * height * 3].as_slice(),
            width,
            height,
            pitch: width * 3,
            format: PixelFormat::RGB,
        },
        90,
        Subsamp::Sub2x2,
    )
    .unwrap();
    let orientation = exif::Field {
        tag: exif::Tag::Orientation,
        ifd_num: exif::In::PRIMARY,
        value: exif::Value::Short(vec![6]),
    };
    let mut writer = exif::experimental::Writer::new();
    writer.push_field(&orientation);
    let iso = exif::Field {
        tag: exif::Tag::PhotographicSensitivity,
        ifd_num: exif::In::PRIMARY,
        value: exif::Value::Short(vec![400]),
    };
    writer.push_field(&iso);
    writer.set_jpeg(&thumbnail, exif::In::THUMBNAIL);
    let mut tiff = Cursor::new(Vec::new());
    writer.write(&mut tiff, true).unwrap();
    let exif = tiff.into_inner();
    let app1_len = u16::try_from(exif.len() + 8).unwrap();
    let mut output = vec![0xff, 0xd8, 0xff, 0xe1];
    output.extend_from_slice(&app1_len.to_be_bytes());
    output.extend_from_slice(b"Exif\0\0");
    output.extend_from_slice(&exif);
    output.extend_from_slice(&jpeg[2..]);
    output
}

#[test]
fn embedded_thumbnail_works_from_a_prefix_and_preserves_orientation() {
    let jpeg = jpeg_fixture();
    let with_preview = with_thumbnail(&jpeg, 160, 80);
    let prefix = &with_preview[..with_preview.len() - 100];
    let preview = embedded_thumbnail(prefix).unwrap();
    assert_eq!(preview.original, [640, 320]);
    assert_eq!(preview.oriented, [320, 640]);
    assert_eq!(preview.image.size, [80, 160]);
    assert!(decode(prefix, [320, 640]).is_err());
    assert!(embedded_thumbnail(&with_thumbnail(&jpeg, 100, 100)).is_none());
    assert!(embedded_thumbnail(&jpeg).is_none());
}

fn with_orientation(jpeg: &[u8], orientation: u8) -> Vec<u8> {
    let exif = [
        0xff,
        0xe1,
        0,
        34,
        b'E',
        b'x',
        b'i',
        b'f',
        0,
        0,
        b'I',
        b'I',
        42,
        0,
        8,
        0,
        0,
        0,
        1,
        0,
        0x12,
        1,
        3,
        0,
        1,
        0,
        0,
        0,
        orientation,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
    ];
    [&jpeg[..2], &exif, &jpeg[2..]].concat()
}

#[test]
fn native_crop_matches_full_decode_in_every_orientation() {
    let (width, height) = (93, 77);
    let pixels: Vec<_> = (0..width * height)
        .map(|index| (index * 29 % 251) as u8)
        .collect();
    let jpeg = turbojpeg::compress(
        Image {
            pixels: pixels.as_slice(),
            width,
            height,
            pitch: width,
            format: PixelFormat::GRAY,
        },
        90,
        Subsamp::Gray,
    )
    .unwrap();
    let wanted = PixelRegion {
        origin: [19, 27],
        size: [31, 33],
    };
    for orientation in 1..=8 {
        let jpeg = with_orientation(&jpeg, orientation);
        let whole = decode_representation(&jpeg, Representation::Detail).unwrap();
        let crop = decode_representation(
            &jpeg,
            Representation::Region(DetailRequest {
                region: wanted,
                divisor: 1,
            }),
        )
        .unwrap();
        assert!(crop.region.contains(wanted));
        let [w, h] = crop.image.size;
        for y in 0..h {
            let [left, top] = crop.region.origin;
            let offset = (top + y) * whole.image.size[0] + left;
            assert_eq!(
                &crop.image.pixels[y * w..(y + 1) * w],
                &whole.image.pixels[offset..offset + w]
            );
        }
    }
    for divisor in [2, 4, 8] {
        let rotated = with_orientation(&jpeg, 8);
        let crop = decode_representation(
            &rotated,
            Representation::Region(DetailRequest {
                region: wanted,
                divisor,
            }),
        )
        .unwrap();
        assert!(crop.region.contains(wanted));
        assert_eq!(crop.divisor, divisor);
        assert_eq!(
            crop.image.size,
            crop.region.size.map(|size| size.div_ceil(divisor))
        );
    }
}

#[test]
fn large_jpeg_delivers_native_pixels_without_a_full_image_buffer() {
    let (width, height) = (10_000, 6_000);
    let pixels = vec![127; width * height];
    let image = Image {
        pixels: pixels.as_slice(),
        width,
        height,
        pitch: width,
        format: PixelFormat::GRAY,
    };
    let mut compressor = turbojpeg::Compressor::new().unwrap();
    compressor.set_subsamp(Subsamp::Gray).unwrap();
    let region = PixelRegion {
        origin: [4304, 2801],
        size: [1536, 1024],
    };
    for progressive in [false, true] {
        compressor.set_progressive(progressive).unwrap();
        let jpeg = compressor.compress_to_vec(image).unwrap();
        assert!(decode_representation(&jpeg, Representation::Detail).is_err());
        let detail = decode_representation(
            &jpeg,
            Representation::Region(DetailRequest { region, divisor: 1 }),
        )
        .unwrap();
        assert_eq!(detail.region, region);
        assert_eq!(detail.image.size, region.size);
        assert_eq!(detail.byte_size(), 1536 * 1024 * 4);
        assert_eq!(detail.image.pixels[0].to_array(), [127, 127, 127, 255]);
    }
}

#[test]
fn applies_all_exif_orientations() {
    let pixels: Vec<_> = (0..6).flat_map(|v| [v, 0, 0, 255]).collect();
    let orders = [
        [0, 1, 2, 3, 4, 5],
        [2, 1, 0, 5, 4, 3],
        [5, 4, 3, 2, 1, 0],
        [3, 4, 5, 0, 1, 2],
        [0, 3, 1, 4, 2, 5],
        [3, 0, 4, 1, 5, 2],
        [5, 2, 4, 1, 3, 0],
        [2, 5, 1, 4, 0, 3],
    ];
    for (i, expected) in orders.into_iter().enumerate() {
        let (size, output) = orient(pixels.clone(), [3, 2], i as u32 + 1);
        assert_eq!(size, if i < 4 { [3, 2] } else { [2, 3] });
        assert!(
            output
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| pixel[0])
                .eq(expected)
        );
    }
}
