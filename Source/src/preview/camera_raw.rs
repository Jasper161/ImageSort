use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use image::{DynamicImage, imageops::FilterType};
use rawler::decoders::{RawDecodeParams, RawMetadata};
use rawler::imgop::develop::RawDevelop;
use rawler::rawsource::RawSource;

use super::{
    MAX_FIT_BYTES, MAX_FIT_EDGE, MAX_SOURCE_PIXELS, PixelRegion, Preview, Representation, fit_size,
    opaque_jpeg_image, orient, orient_region, oriented_dimensions,
};

pub fn decode_raw(
    bytes: Arc<Vec<u8>>,
    path: &Path,
    representation: Representation,
    ram_saving: bool,
    current: impl Fn() -> bool,
) -> Result<Preview, String> {
    let source = RawSource::new_from_shared_vec(bytes).with_path(path);
    let check_current = || {
        current()
            .then_some(())
            .ok_or_else(|| "Preview request changed".to_owned())
    };
    check_current()?;
    // Some malformed camera files can cause a parser panic. Keep the worker alive for the next photo.
    let (image, orientation, metadata) = catch_unwind(AssertUnwindSafe(|| {
        read_image(&source, ram_saving, &check_current)
    }))
    .map_err(|_| "RAW decoder could not read this file".to_owned())??;
    check_current()?;
    let original = [image.width() as usize, image.height() as usize];
    if original.contains(&0) || original[0].saturating_mul(original[1]) > MAX_SOURCE_PIXELS {
        return Err("RAW preview dimensions exceed the decode limit".into());
    }
    let oriented = oriented_dimensions(original, orientation);
    let whole = PixelRegion {
        origin: [0, 0],
        size: oriented,
    };
    let (image, size, region, divisor) = match representation {
        Representation::Fit(viewport) => {
            let size = fit_size(
                original,
                oriented_dimensions(viewport, orientation),
                MAX_FIT_EDGE,
            );
            (image, size, whole, 1)
        }
        Representation::Thumbnail => {
            let size = fit_size(original, [256, 256], 256);
            (image, size, whole, 1)
        }
        Representation::Region(request) => {
            let region = request.region;
            let divisor = request.divisor;
            if !matches!(divisor, 1 | 2 | 4 | 8) || !region.fits_within(oriented) {
                return Err("Invalid full-resolution region".into());
            }
            let inverse = match orientation {
                6 => 8,
                8 => 6,
                value => value,
            };
            let crop = orient_region(region, oriented, inverse);
            let size = crop.size.map(|axis| axis.div_ceil(divisor));
            if size[0] * size[1] > MAX_FIT_BYTES / 4 {
                return Err("RAW detail region exceeds the texture budget".into());
            }
            let cropped = image.crop_imm(
                crop.origin[0] as u32,
                crop.origin[1] as u32,
                crop.size[0] as u32,
                crop.size[1] as u32,
            );
            (cropped, size, region, divisor)
        }
        Representation::Detail => {
            let size = fit_size(original, original, MAX_FIT_EDGE);
            (image, size, whole, 1)
        }
    };
    let image = if [image.width() as usize, image.height() as usize] == size {
        image
    } else {
        image.resize_exact(size[0] as u32, size[1] as u32, FilterType::Triangle)
    };
    check_current()?;
    let (dimensions, rgba) = orient(image.into_rgba8().into_raw(), size, orientation);
    Ok(Preview {
        image: opaque_jpeg_image(dimensions, rgba),
        original,
        oriented,
        region,
        divisor,
        metadata: if matches!(representation, Representation::Fit(_)) {
            metadata.map(preview_metadata).unwrap_or_default()
        } else {
            Vec::new()
        },
        histogram: OnceLock::new(),
    })
}

fn read_image(
    source: &RawSource,
    ram_saving: bool,
    check_current: &impl Fn() -> Result<(), String>,
) -> Result<(DynamicImage, u32, Option<RawMetadata>), String> {
    let decoder = rawler::get_decoder(source).map_err(|error| error.to_string())?;
    let params = RawDecodeParams::default();
    let metadata = decoder.raw_metadata(source, &params).ok();
    let orientation = metadata
        .as_ref()
        .and_then(|metadata| metadata.exif.orientation)
        .filter(|value| (1..=8).contains(value));
    check_current()?;
    if let Ok(Some(preview)) = decoder.preview_image(source, &params) {
        return Ok((preview, u32::from(orientation.unwrap_or(1)), metadata));
    }

    // Developing sensor data uses several full-image buffers. Inspect the dimensions first.
    check_current()?;
    let header = decoder
        .raw_image(source, &params, true)
        .map_err(|error| error.to_string())?;
    let max_pixels = if ram_saving {
        26_000_000
    } else {
        MAX_SOURCE_PIXELS
    };
    if header.width == 0
        || header.height == 0
        || header.width.saturating_mul(header.height) > max_pixels
    {
        return Err("RAW without an embedded preview exceeds the development limit".into());
    }
    check_current()?;
    let raw = decoder
        .raw_image(source, &params, false)
        .map_err(|error| error.to_string())?;
    let orientation = orientation.unwrap_or(raw.orientation.to_u16().max(1));
    check_current()?;
    let image = RawDevelop::default()
        .develop_intermediate(&raw)
        .map_err(|error| error.to_string())?
        .to_dynamic_image()
        .ok_or_else(|| "RAW development produced no image".to_owned())?;
    Ok((image, u32::from(orientation), metadata))
}

fn preview_metadata(metadata: RawMetadata) -> Vec<(&'static str, String)> {
    let exif = metadata.exif;
    [
        ("Camera make", Some(metadata.make)),
        ("Camera model", Some(metadata.model)),
        ("Lens make", exif.lens_make),
        ("Lens model", exif.lens_model),
        ("Captured", exif.date_time_original),
        ("UTC offset", exif.offset_time_original),
        (
            "Exposure compensation",
            exif.exposure_bias
                .filter(|value| value.d != 0)
                .map(|value| format!("{:+.1} EV", f64::from(value.n) / f64::from(value.d))),
        ),
        (
            "ISO",
            exif.iso_speed
                .or(exif.iso_speed_ratings.map(u32::from))
                .map(|iso| iso.to_string()),
        ),
        (
            "Shutter speed",
            exif.exposure_time
                .filter(|value| value.d != 0)
                .map(|value| format!("{value} s")),
        ),
        (
            "Aperture",
            exif.fnumber
                .filter(|value| value.d != 0)
                .map(|value| format!("f/{:.1}", f64::from(value.n) / f64::from(value.d))),
        ),
        (
            "Focal length",
            exif.focal_length
                .filter(|value| value.d != 0)
                .map(|value| format!("{:.1} mm", f64::from(value.n) / f64::from(value.d))),
        ),
    ]
    .into_iter()
    .filter_map(|(name, value)| {
        value
            .filter(|value| !value.trim().is_empty())
            .map(|value| (name, value))
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use rawler::formats::tiff::{TiffWriter, Value};
    use rawler::tags::{DngTag, TiffCommonTag as Tag};

    use super::*;
    use crate::preview::DetailRequest;

    fn dng_fixture() -> Vec<u8> {
        let mut output = Cursor::new(Vec::new());
        let mut tiff = TiffWriter::new(&mut output).unwrap();
        let width = 32_u32;
        let height = 24_u32;
        let samples: Vec<_> = (0..width * height)
            .map(|i| ((i % width) * 1800) as u16)
            .collect();
        let offset = tiff.write_data_u16_le(&samples).unwrap();
        let mut ifd = tiff.new_directory();
        ifd.add_tag(DngTag::DNGVersion, Value::Byte(vec![1, 4, 0, 0]));
        ifd.add_tag(DngTag::DNGBackwardVersion, Value::Byte(vec![1, 1, 0, 0]));
        ifd.add_tag(Tag::Orientation, 6_u16);
        ifd.add_tag(Tag::ImageWidth, width);
        ifd.add_tag(Tag::ImageLength, height);
        ifd.add_tag(Tag::BitsPerSample, 16_u16);
        ifd.add_tag(Tag::Compression, 1_u16);
        ifd.add_tag(Tag::PhotometricInt, 32803_u16);
        ifd.add_tag(Tag::CFAPattern, Value::Byte(vec![0, 1, 1, 2]));
        ifd.add_tag(Tag::SamplesPerPixel, 1_u16);
        ifd.add_tag(Tag::StripOffsets, offset);
        ifd.add_tag(Tag::RowsPerStrip, height);
        ifd.add_tag(Tag::StripByteCounts, width * height * 2);
        tiff.build(ifd).unwrap();
        output.into_inner()
    }

    #[test]
    fn develops_a_dng_without_a_preview_and_crops_in_oriented_coordinates() {
        let bytes = Arc::new(dng_fixture());
        let decode = |representation| {
            decode_raw(
                bytes.clone(),
                Path::new("fixture.dng"),
                representation,
                false,
                || true,
            )
            .unwrap()
        };
        let full = decode(Representation::Fit([64, 64]));
        assert_eq!(full.original, [32, 24]);
        assert_eq!(full.oriented, [24, 32]);
        assert_eq!(full.image.size, full.oriented);
        assert_ne!(full.image.pixels.first(), full.image.pixels.last());
        let region = PixelRegion {
            origin: [3, 10],
            size: [8, 12],
        };
        let detail = decode(Representation::Region(DetailRequest { region, divisor: 1 }));
        assert_eq!(detail.region, region);
        assert_eq!(detail.image.size, [8, 12]);
        for y in 0..12 {
            let start = (10 + y) * 24 + 3;
            assert_eq!(
                detail.image.pixels[y * 8..(y + 1) * 8],
                full.image.pixels[start..start + 8]
            );
        }
    }
}
