use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use image::{DynamicImage, imageops::FilterType};
use rawler::decoders::{RawDecodeParams, RawMetadata};
use rawler::imgop::develop::RawDevelop;
use rawler::rawsource::RawSource;

use super::{
    MAX_FIT_EDGE, MAX_SOURCE_PIXELS, PixelRegion, Preview, Representation, fit_size,
    opaque_jpeg_image, orient, orient_region, oriented_dimensions,
};

#[test]
fn bmff_keeps_extended_headers_and_final_boxes_with_implicit_size() {
    use rawler::formats::bmff::parse_buffer;

    let mut file = Vec::new();
    file.extend_from_slice(&1u32.to_be_bytes());
    file.extend_from_slice(b"ftyp");
    file.extend_from_slice(&28u64.to_be_bytes());
    file.extend_from_slice(b"crx \0\0\0\0crx ");
    file.extend_from_slice(&36u32.to_be_bytes());
    file.extend_from_slice(b"moov");
    file.extend_from_slice(&28u32.to_be_bytes());
    file.extend_from_slice(b"mvhd");
    file.extend_from_slice(&[0; 20]);
    file.extend_from_slice(&0u32.to_be_bytes());
    file.extend_from_slice(b"mdat");
    file.extend_from_slice(&[0; 12]);

    let parsed = parse_buffer(&file).unwrap();
    assert_eq!(parsed.ftyp.compatible_brands, [parsed.ftyp.major_brand]);
    assert_eq!(parsed.mdat.header.size, 20);
    assert!(parse_buffer(&file[..60]).is_err());
}

pub struct RawImage {
    image: image::RgbImage,
    orientation: u32,
    metadata: Vec<(&'static str, String)>,
}

pub fn decode_raw(
    bytes: Arc<Vec<u8>>,
    path: &Path,
    representation: Representation,
    current: impl Fn() -> bool,
) -> Result<Preview, String> {
    RawImage::load(bytes, path, !representation.is_detail(), &current)?
        .render(representation, &current)
}

impl RawImage {
    pub fn load(
        bytes: Arc<Vec<u8>>,
        path: &Path,
        use_embedded_preview: bool,
        current: &impl Fn() -> bool,
    ) -> Result<Self, String> {
        let source = RawSource::new_from_shared_vec(bytes).with_path(path);
        check_current(current)?;
        // Some malformed camera files can cause a parser panic.
        let (image, orientation, metadata) = catch_unwind(AssertUnwindSafe(|| {
            read_image(&source, use_embedded_preview, current)
        }))
        .map_err(|_| "RAW decoder could not read this file".to_owned())??;
        check_current(current)?;
        let width = image.width() as usize;
        let height = image.height() as usize;
        if width == 0 || height == 0 || width.saturating_mul(height) > MAX_SOURCE_PIXELS {
            return Err("RAW image dimensions exceed the decode limit".into());
        }
        Ok(Self {
            image: image.into_rgb8(),
            orientation,
            metadata: metadata.map(preview_metadata).unwrap_or_default(),
        })
    }

    pub fn render(
        &self,
        representation: Representation,
        current: &impl Fn() -> bool,
    ) -> Result<Preview, String> {
        check_current(current)?;
        let original = [self.image.width() as usize, self.image.height() as usize];
        let oriented = oriented_dimensions(original, self.orientation);
        let whole = PixelRegion {
            origin: [0, 0],
            size: oriented,
        };
        let (image, region, divisor) = match representation {
            Representation::Fit(viewport) => {
                let bounds = oriented_dimensions(viewport, self.orientation);
                (
                    self.scaled_image(fit_size(original, bounds, MAX_FIT_EDGE)),
                    whole,
                    1,
                )
            }
            Representation::Thumbnail => (
                self.scaled_image(fit_size(original, [256, 256], 256)),
                whole,
                1,
            ),
            // Establish the sensor image dimensions and a backing texture before requesting tiles.
            Representation::Detail => {
                let size = fit_size(original, original, MAX_FIT_EDGE);
                let image = if size == original {
                    self.image.clone()
                } else {
                    image::imageops::thumbnail(&self.image, size[0] as u32, size[1] as u32)
                };
                (image, whole, 1)
            }
            Representation::Region(request) => {
                let region = request.region;
                let divisor = request.divisor;
                if !matches!(divisor, 1 | 2 | 4 | 8) || !region.fits_within(oriented) {
                    return Err("Invalid full-resolution region".into());
                }
                let inverse = match self.orientation {
                    6 => 8,
                    8 => 6,
                    value => value,
                };
                let crop = orient_region(region, oriented, inverse);
                let size = crop.size.map(|axis| axis.div_ceil(divisor));
                if size[0] * size[1] > crate::viewer::DETAIL_TEXTURE_BYTES / 4 {
                    return Err("RAW detail region exceeds the texture budget".into());
                }
                let cropped = image::imageops::crop_imm(
                    &self.image,
                    crop.origin[0] as u32,
                    crop.origin[1] as u32,
                    crop.size[0] as u32,
                    crop.size[1] as u32,
                );
                let scaled = if divisor == 1 {
                    cropped.to_image()
                } else {
                    image::imageops::resize(
                        &*cropped,
                        size[0] as u32,
                        size[1] as u32,
                        FilterType::Triangle,
                    )
                };
                (scaled, region, divisor)
            }
        };
        check_current(current)?;
        let size = [image.width() as usize, image.height() as usize];
        let rgba = DynamicImage::ImageRgb8(image).into_rgba8().into_raw();
        let (dimensions, rgba) = orient(rgba, size, self.orientation);
        Ok(Preview {
            image: opaque_jpeg_image(dimensions, rgba),
            original,
            oriented,
            region,
            divisor,
            metadata: if matches!(
                representation,
                Representation::Fit(_) | Representation::Detail
            ) {
                self.metadata.clone()
            } else {
                Vec::new()
            },
            histogram: OnceLock::new(),
        })
    }

    fn scaled_image(&self, [width, height]: [usize; 2]) -> image::RgbImage {
        if self.image.dimensions() == (width as u32, height as u32) {
            self.image.clone()
        } else {
            image::imageops::resize(
                &self.image,
                width as u32,
                height as u32,
                FilterType::Triangle,
            )
        }
    }
}

fn check_current(current: &impl Fn() -> bool) -> Result<(), String> {
    current()
        .then_some(())
        .ok_or_else(|| "Preview request changed".to_owned())
}

fn read_image(
    source: &RawSource,
    use_embedded_preview: bool,
    current: &impl Fn() -> bool,
) -> Result<(DynamicImage, u32, Option<RawMetadata>), String> {
    let decoder = rawler::get_decoder(source).map_err(|error| error.to_string())?;
    let params = RawDecodeParams::default();
    let metadata = decoder.raw_metadata(source, &params).ok();
    let orientation = metadata
        .as_ref()
        .and_then(|metadata| metadata.exif.orientation)
        .filter(|value| (1..=8).contains(value));
    check_current(current)?;
    if use_embedded_preview && let Ok(Some(preview)) = decoder.preview_image(source, &params) {
        return Ok((preview, u32::from(orientation.unwrap_or(1)), metadata));
    }

    // Developing sensor data uses several full-image buffers. Inspect the dimensions first.
    let header = decoder
        .raw_image(source, &params, true)
        .map_err(|error| error.to_string())?;
    if header.width == 0
        || header.height == 0
        || header.width.saturating_mul(header.height) > MAX_SOURCE_PIXELS
    {
        return Err("RAW image exceeds the development limit".into());
    }
    drop(header);
    check_current(current)?;
    let raw = decoder
        .raw_image(source, &params, false)
        .map_err(|error| error.to_string())?;
    let orientation = orientation.unwrap_or(raw.orientation.to_u16().max(1));
    check_current(current)?;
    let developed = RawDevelop::default()
        .develop_intermediate(&raw)
        .map_err(|error| error.to_string())?;
    drop(raw);
    check_current(current)?;
    let image = developed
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
pub(crate) mod tests {
    use std::io::Cursor;

    use rawler::formats::tiff::{TiffWriter, Value};
    use rawler::tags::{DngTag, TiffCommonTag as Tag};

    use super::*;
    use crate::preview::DetailRequest;

    pub(crate) fn dng_fixture(embedded_preview: bool) -> Vec<u8> {
        dng_with_preview(embedded_preview.then_some(EmbeddedPreview::Uncompressed))
    }

    enum EmbeddedPreview<'a> {
        Uncompressed,
        Jpeg(&'a [u8]),
    }

    fn dng_with_preview(embedded_preview: Option<EmbeddedPreview<'_>>) -> Vec<u8> {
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
        if let Some(embedded_preview) = embedded_preview {
            let width = 8_u32;
            let height = 6_u32;
            let (offset, bytes, precision, compression, photometric, components) =
                match embedded_preview {
                    EmbeddedPreview::Uncompressed => (
                        tiff.write_data_u16_le(&[16_384; 48]).unwrap(),
                        width * height * 2,
                        16_u16,
                        1_u16,
                        1_u16,
                        1_u16,
                    ),
                    EmbeddedPreview::Jpeg(jpeg) => (
                        tiff.write_data(jpeg).unwrap(),
                        jpeg.len() as u32,
                        8_u16,
                        7_u16,
                        6_u16,
                        3_u16,
                    ),
                };
            let mut preview = tiff.new_directory();
            preview.add_tag(Tag::NewSubFileType, 1_u32);
            preview.add_tag(Tag::ImageWidth, width);
            preview.add_tag(Tag::ImageLength, height);
            preview.add_tag(Tag::BitsPerSample, precision);
            preview.add_tag(Tag::Compression, compression);
            preview.add_tag(Tag::PhotometricInt, photometric);
            preview.add_tag(Tag::SamplesPerPixel, components);
            preview.add_tag(Tag::StripOffsets, offset);
            preview.add_tag(Tag::RowsPerStrip, height);
            preview.add_tag(Tag::StripByteCounts, bytes);
            ifd.add_tag(Tag::SubIFDs, preview.build(&mut tiff).unwrap());
        }
        tiff.build(ifd).unwrap();
        output.into_inner()
    }

    #[test]
    fn embedded_baseline_and_progressive_jpegs_keep_their_pixels_and_orientation() {
        let rgb: Vec<_> = (0..48)
            .flat_map(|pixel| [5 * pixel, 64, 239 - 3 * pixel])
            .collect();
        for progressive in [false, true] {
            let mut compressor = turbojpeg::Compressor::new().unwrap();
            compressor.set_progressive(progressive).unwrap();
            let jpeg = compressor
                .compress_to_vec(turbojpeg::Image {
                    pixels: &rgb,
                    width: 8,
                    pitch: 24,
                    height: 6,
                    format: turbojpeg::PixelFormat::RGB,
                })
                .unwrap();
            let expected = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg)
                .unwrap()
                .into_rgba8();
            let expected = image::imageops::rotate90(&expected);
            let bytes = Arc::new(dng_with_preview(Some(EmbeddedPreview::Jpeg(&jpeg))));
            let fit = decode_raw(
                bytes,
                Path::new("embedded.dng"),
                Representation::Fit([64, 64]),
                || true,
            )
            .unwrap();
            assert_eq!(fit.original, [8, 6]);
            assert_eq!(fit.oriented, [6, 8]);
            assert_eq!(
                fit.image.pixels.as_slice(),
                bytemuck::cast_slice::<_, eframe::egui::Color32>(expected.as_raw())
            );
        }
    }

    #[test]
    fn develops_a_dng_without_a_preview_and_crops_in_oriented_coordinates() {
        let bytes = Arc::new(dng_fixture(false));
        let decode = |representation| {
            decode_raw(
                bytes.clone(),
                Path::new("fixture.dng"),
                representation,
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

    #[test]
    fn embedded_preview_is_used_for_fit_and_sensor_pixels_for_zoom() {
        let source = Arc::new(dng_fixture(true));
        let path = Path::new("with_preview.dng");
        let fit = decode_raw(source.clone(), path, Representation::Fit([64, 64]), || true).unwrap();
        assert_eq!(fit.oriented, [6, 8]);
        assert_eq!(fit.image.pixels.first(), fit.image.pixels.last());

        let sensor = RawImage::load(source, path, false, &|| true).unwrap();
        let full = sensor.render(Representation::Detail, &|| true).unwrap();
        assert_eq!(full.oriented, [24, 32]);
        let region = PixelRegion {
            origin: [10, 13],
            size: [6, 8],
        };
        let tile = sensor
            .render(
                Representation::Region(DetailRequest { region, divisor: 1 }),
                &|| true,
            )
            .unwrap();
        assert_eq!(tile.oriented, full.oriented);
        assert_eq!(tile.region, region);
        assert_eq!(tile.image.size, region.size);
        let first = region.origin[1] * full.oriented[0] + region.origin[0];
        assert_eq!(tile.image.pixels[0], full.image.pixels[first]);
        assert_ne!(tile.image.pixels.first(), tile.image.pixels.last());
    }
}
