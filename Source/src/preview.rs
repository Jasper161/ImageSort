use std::io::Cursor;
use std::sync::{Arc, Mutex, OnceLock};

use eframe::egui::{Color32, ColorImage};
use turbojpeg::{
    Colorspace, DecompressHeader, Decompressor, Image, PixelFormat, ScalingFactor, Subsamp, raw,
};

mod camera_raw;
#[cfg(test)]
pub(crate) use camera_raw::tests::dng_fixture;
pub use camera_raw::{RawImage, decode_raw};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Representation {
    Fit([usize; 2]),
    Thumbnail,
    Detail,
    Region(DetailRequest),
}

impl Representation {
    pub fn is_detail(self) -> bool {
        match self {
            Self::Detail => true,
            Self::Region(_) => true,
            Self::Fit(_) | Self::Thumbnail => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PixelRegion {
    pub origin: [usize; 2],
    pub size: [usize; 2],
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DetailRequest {
    pub region: PixelRegion,
    pub divisor: usize,
}

impl PixelRegion {
    fn fits_within(self, dimensions: [usize; 2]) -> bool {
        !self.size.contains(&0)
            && (0..2).all(|axis| {
                self.origin[axis] <= dimensions[axis]
                    && self.size[axis] <= dimensions[axis] - self.origin[axis]
            })
    }

    pub fn contains(self, other: Self) -> bool {
        (0..2).all(|axis| {
            self.origin[axis] <= other.origin[axis]
                && self.origin[axis] + self.size[axis] >= other.origin[axis] + other.size[axis]
        })
    }
}

pub const MAX_FIT_BYTES: usize = 32 * 1024 * 1024;
const MAX_FIT_EDGE: usize = 4096;
const MAX_SOURCE_PIXELS: usize = 64 * 1024 * 1024;

fn fit_texture_dimensions(bounds: [usize; 2]) -> [usize; 2] {
    // Near-native scaled JPEG textures can be up to 25% larger per axis.
    bounds.map(|axis| axis.saturating_add(axis / 4).min(MAX_FIT_EDGE))
}

pub struct Preview {
    pub image: Arc<ColorImage>,
    pub original: [usize; 2],
    pub oriented: [usize; 2],
    pub region: PixelRegion,
    pub divisor: usize,
    pub metadata: Vec<(&'static str, String)>,
    pub(crate) histogram: OnceLock<Arc<FitHistogram>>,
}

pub struct Histogram {
    pub bins: [[u32; 256]; 4],
    pub peak: u32,
}

impl Histogram {
    pub(crate) const MAX_SAMPLES: usize = 65_536;

    pub(crate) fn from_pixels(pixels: &[Color32]) -> Self {
        let mut bins = [[0; 256]; 4];
        let stride = pixels.len().div_ceil(Self::MAX_SAMPLES).max(1);
        for pixel in pixels.iter().step_by(stride) {
            let [red, green, blue, _] = pixel.to_array().map(u32::from);
            let brightness = (2126 * red + 7152 * green + 722 * blue + 5000) / 10_000;
            for (channel, value) in bins.iter_mut().zip([red, green, blue, brightness]) {
                channel[value as usize] += 1;
            }
        }
        let peak = bins.iter().flatten().copied().max().unwrap_or(0);
        Self { bins, peak }
    }
}

// Each fit texture owns its histogram and shares the original pixels until
// the worker samples them. A late result can only fill that texture's cell.
pub struct FitHistogram {
    image: Mutex<Option<Arc<ColorImage>>>,
    bins: OnceLock<Box<Histogram>>,
}

impl FitHistogram {
    pub fn new(image: Arc<ColorImage>) -> Self {
        Self {
            image: Mutex::new(Some(image)),
            bins: OnceLock::new(),
        }
    }

    pub fn get(&self) -> Option<&Histogram> {
        self.bins.get().map(Box::as_ref)
    }

    pub fn prepare(&self) {
        self.bins.get_or_init(|| {
            let image = self.image.lock().unwrap().take().unwrap();
            Box::new(Histogram::from_pixels(&image.pixels))
        });
    }
}

pub(crate) fn opaque_jpeg_image(dimensions: [usize; 2], rgba: Vec<u8>) -> Arc<ColorImage> {
    // TurboJPEG fills the alpha channel with 255, so its RGBA allocation
    // already has the layout and channel values required by Color32.
    let image = match bytemuck::allocation::try_cast_vec::<_, Color32>(rgba) {
        Ok(pixels) => ColorImage::new(dimensions, pixels),
        Err((_, rgba)) => ColorImage::from_rgba_premultiplied(dimensions, &rgba),
    };
    Arc::new(image)
}

pub fn embedded_thumbnail(prefix: &[u8]) -> Option<Preview> {
    use exif::{In, Tag};

    let exif = exif::Reader::new()
        .read_from_container(&mut Cursor::new(prefix))
        .ok()?;
    let value = |tag, ifd| exif.get_field(tag, ifd)?.value.get_uint(0);
    let start = value(Tag::JPEGInterchangeFormat, In::THUMBNAIL)? as usize;
    let len = value(Tag::JPEGInterchangeFormatLength, In::THUMBNAIL)? as usize;
    let jpeg = exif.buf().get(start..start.checked_add(len)?)?;

    let mut decoder = Decompressor::new().ok()?;
    let full = decoder.read_header(prefix).ok()?;
    let thumb = decoder.read_header(jpeg).ok()?;
    if full.width.min(full.height) == 0
        || full.width.checked_mul(full.height)? > MAX_SOURCE_PIXELS
        || thumb.width.max(thumb.height) > 512
        || thumb.width.min(thumb.height) == 0
    {
        return None;
    }
    let original = [full.width, full.height];
    let primary_orientation = exif_orientation(&exif, In::PRIMARY);
    let oriented = oriented_dimensions(original, primary_orientation);
    let orientation = value(Tag::Orientation, In::THUMBNAIL)
        .filter(|orientation| (1..=8).contains(orientation))
        .unwrap_or(primary_orientation);
    let [w, h] = oriented_dimensions([thumb.width, thumb.height], orientation);
    // Some cameras store a cropped thumbnail. Avoid flashing a different framing.
    let aspect_ratio = (w * oriented[1]) as f64 / (h * oriented[0]) as f64;
    if !(0.92..=1.08).contains(&aspect_ratio) {
        return None;
    }
    let mut image = Image {
        pixels: vec![0; thumb.width * thumb.height * 4],
        width: thumb.width,
        height: thumb.height,
        pitch: thumb.width * 4,
        format: PixelFormat::RGBA,
    };
    decode_bounded(jpeg, &mut image, ScalingFactor::ONE, 8, None).ok()?;
    let (dimensions, rgba) = orient(image.pixels, [thumb.width, thumb.height], orientation);
    let preview = Preview {
        image: opaque_jpeg_image(dimensions, rgba),
        original,
        oriented,
        region: PixelRegion {
            origin: [0, 0],
            size: oriented,
        },
        divisor: 1,
        metadata: Vec::new(),
        histogram: OnceLock::new(),
    };
    Some(if w.max(h) > 256 {
        preview.thumbnail()
    } else {
        preview
    })
}

fn exif_orientation(exif: &exif::Exif, ifd: exif::In) -> u32 {
    exif.get_field(exif::Tag::Orientation, ifd)
        .and_then(|field| field.value.get_uint(0))
        .filter(|value| (1..=8).contains(value))
        .unwrap_or(1)
}

#[cfg(test)]
pub fn decode(jpeg: &[u8], viewport: [usize; 2]) -> Result<Preview, String> {
    decode_representation(jpeg, Representation::Fit(viewport))
}

#[cfg(test)]
pub fn decode_representation(
    jpeg: &[u8],
    representation: Representation,
) -> Result<Preview, String> {
    decode_current(jpeg, representation, false, || true)
}

pub fn decode_current(
    jpeg: &[u8],
    representation: Representation,
    ram_saving: bool,
    current: impl Fn() -> bool,
) -> Result<Preview, String> {
    let mut decoder = Decompressor::new().map_err(|err| err.to_string())?;
    let header = decoder.read_header(jpeg).map_err(|err| err.to_string())?;
    let original = [header.width, header.height];
    if original.contains(&0)
        || header
            .width
            .checked_mul(header.height)
            .is_none_or(|area| area > MAX_SOURCE_PIXELS)
    {
        return Err("JPEG dimensions exceed the preview decode limit".into());
    }

    let metadata = exif::Reader::new()
        .read_from_container(&mut Cursor::new(jpeg))
        .ok();
    let orientation = metadata
        .as_ref()
        .map_or(1, |exif| exif_orientation(exif, exif::In::PRIMARY));
    let oriented = oriented_dimensions(original, orientation);
    let plan = DecodePlan::new(&header, representation, orientation, oriented)?;
    let maximum_mb = plan.decoder_memory_limit(
        &header,
        jpeg.len(),
        representation.is_detail(),
        orientation,
        ram_saving,
    )?;
    let check_current = || {
        current()
            .then_some(())
            .ok_or_else(|| "Preview request changed".to_owned())
    };

    check_current()?;
    let [width, height] = plan.decoded;
    let mut image = Image {
        pixels: vec![0; width * height * 4],
        width,
        height,
        pitch: 4 * width,
        format: PixelFormat::RGBA,
    };
    decode_bounded(
        jpeg,
        &mut image,
        plan.scale,
        maximum_mb,
        plan.crop.as_ref().map(|crop| crop.scaled),
    )?;
    check_current()?;
    let (decoded, pixels) = match plan.resize_to {
        Some(size) => (size, resize_fit(image.pixels, plan.decoded, size)),
        None => (plan.decoded, image.pixels),
    };
    check_current()?;
    let (dimensions, rgba) = orient(pixels, decoded, orientation);
    let (region, divisor) = plan.crop.map_or(
        (
            PixelRegion {
                origin: [0, 0],
                size: oriented,
            },
            1,
        ),
        |crop| {
            (
                orient_region(crop.source, original, orientation),
                crop.divisor,
            )
        },
    );
    let preview = Preview {
        image: opaque_jpeg_image(dimensions, rgba),
        original,
        oriented,
        region,
        divisor,
        metadata: if matches!(representation, Representation::Fit(_)) {
            metadata.as_ref().map(exif_fields).unwrap_or_default()
        } else {
            Vec::new()
        },
        histogram: OnceLock::new(),
    };
    Ok(if dimensions[0].max(dimensions[1]) > plan.edge {
        preview.reduced(plan.edge)
    } else {
        preview
    })
}

struct DecodePlan {
    scale: ScalingFactor,
    decoded: [usize; 2],
    resize_to: Option<[usize; 2]>,
    crop: Option<DecodeCrop>,
    edge: usize,
}

impl DecodePlan {
    fn new(
        header: &DecompressHeader,
        representation: Representation,
        orientation: u32,
        oriented: [usize; 2],
    ) -> Result<Self, String> {
        let original = [header.width, header.height];
        let (viewport, edge) = match representation {
            Representation::Fit(viewport) => (viewport, MAX_FIT_EDGE),
            Representation::Thumbnail => ([256, 256], 256),
            Representation::Detail => (original, usize::MAX),
            Representation::Region(_) => (original, usize::MAX),
        };
        let crop = match representation {
            Representation::Region(request) => {
                DecodeCrop::for_request(header, request, oriented, orientation)?
            }
            _ => None,
        };
        let native = representation.is_detail();
        let required = if native {
            crop.as_ref().map_or(original, |crop| crop.scaled.size)
        } else {
            fit_size(original, oriented_dimensions(viewport, orientation), edge)
        };
        let scale = if let Some(crop) = &crop {
            ScalingFactor::new(1, crop.divisor)
        } else if header.is_lossless || native {
            ScalingFactor::ONE
        } else {
            fit_scale(header, required)
        };
        let scaled = header.scaled(scale);
        let decoded = crop
            .as_ref()
            .map_or([scaled.width, scaled.height], |crop| crop.scaled.size);

        // The viewer can finish small reductions with GPU texture filtering.
        let [max_width, max_height] = fit_texture_dimensions(required);
        let [width, height] = decoded;
        let direct_fit =
            width * height * 4 <= MAX_FIT_BYTES && width <= max_width && height <= max_height;
        let resize_to = (matches!(representation, Representation::Fit(_))
            && required != decoded
            && !direct_fit)
            .then_some(required);
        Ok(Self {
            scale,
            decoded,
            resize_to,
            crop,
            edge,
        })
    }

    fn decoder_memory_limit(
        &self,
        header: &DecompressHeader,
        jpeg_bytes: usize,
        native: bool,
        orientation: u32,
        ram_saving: bool,
    ) -> Result<usize, String> {
        const MIB: usize = 1024 * 1024;
        let (budget, budget_error) = if self.crop.is_some() {
            (
                512 * MIB,
                "Full-resolution region exceeds the 512 MiB decode budget",
            )
        } else if native {
            (256 * MIB, "100% detail exceeds the 256 MiB decode budget")
        } else {
            (384 * MIB, "JPEG exceeds the preview decode budget")
        };
        let (budget, budget_error) = if ram_saving && budget > crate::memory::SAVING_DECODE_BYTES {
            (
                crate::memory::SAVING_DECODE_BYTES,
                "JPEG exceeds the RAM-saving decode budget",
            )
        } else {
            (budget, budget_error)
        };

        let [width, height] = self.decoded;
        let output = width * height * 4;
        let (resize_peak, oriented_output) = match self.resize_to {
            Some([resized_width, resized_height]) => {
                let resized_output = resized_width * resized_height * 4;
                // image's separable resize keeps one floating-point RGBA intermediate.
                let resize_scratch = width * resized_height * 16;
                (output + resize_scratch + resized_output, resized_output)
            }
            None => (0, output),
        };
        let orientation_peak = if orientation == 1 {
            0
        } else {
            2 * oriented_output
        };
        let allowance = if native { 32 } else { 20 } * MIB;
        let overhead = jpeg_bytes + output + allowance;
        if overhead + decoder_scratch(header) > budget
            || jpeg_bytes + allowance + resize_peak.max(orientation_peak) > budget
        {
            return Err(budget_error.into());
        }
        Ok(((budget - overhead) / MIB).max(1))
    }
}

struct DecodeCrop {
    source: PixelRegion,
    scaled: PixelRegion,
    divisor: usize,
}

impl DecodeCrop {
    fn for_request(
        header: &DecompressHeader,
        DetailRequest { region, divisor }: DetailRequest,
        oriented: [usize; 2],
        orientation: u32,
    ) -> Result<Option<Self>, String> {
        if !matches!(divisor, 1 | 2 | 4 | 8) || !region.fits_within(oriented) {
            return Err("Invalid full-resolution region".into());
        }
        if header.is_lossless || header.subsamp == Subsamp::Unknown {
            return Ok(None);
        }

        let inverse = match orientation {
            6 => 8,
            8 => 6,
            value => value,
        };
        let mut source = orient_region(region, oriented, inverse);
        for (axis, alignment) in [header.subsamp.mcu_width(), divisor]
            .into_iter()
            .enumerate()
        {
            let start = source.origin[axis] / alignment * alignment;
            source.size[axis] += source.origin[axis] - start;
            source.origin[axis] = start;
        }
        let scaled = PixelRegion {
            origin: source.origin.map(|start| start / divisor),
            size: source.size.map(|size| size.div_ceil(divisor)),
        };
        Ok(Some(Self {
            source,
            scaled,
            divisor,
        }))
    }
}

fn fit_scale(header: &DecompressHeader, required: [usize; 2]) -> ScalingFactor {
    Decompressor::supported_scaling_factors()
        .into_iter()
        .filter(|scale| {
            scale.num() <= scale.denom()
                && scale.scale(header.width) >= required[0]
                && scale.scale(header.height) >= required[1]
        })
        .min_by_key(|scale| (scale.num() * 1000) / scale.denom())
        .unwrap_or(ScalingFactor::ONE)
}

fn decoder_scratch(header: &DecompressHeader) -> usize {
    // Account for rounded DCT blocks and full progressive coefficient storage.
    let padded = header.width.div_ceil(32) * 32 * (header.height.div_ceil(32) * 32);
    let coefficient_bytes_per_pixel = if header.is_lossless {
        12
    } else if header.is_progressive {
        match (header.colorspace, header.subsamp) {
            (Colorspace::YCbCr, Subsamp::Sub2x2) => 3,
            (Colorspace::YCbCr | Colorspace::RGB, Subsamp::None) => 6,
            (_, Subsamp::Gray) => 2,
            _ => 8,
        }
    } else {
        0
    };
    padded * coefficient_bytes_per_pixel + header.width * 512
}

fn oriented_dimensions([width, height]: [usize; 2], orientation: u32) -> [usize; 2] {
    if orientation >= 5 {
        [height, width]
    } else {
        [width, height]
    }
}

fn orient_region(
    region: PixelRegion,
    [width, height]: [usize; 2],
    orientation: u32,
) -> PixelRegion {
    let [x, y] = region.origin;
    let [w, h] = region.size;
    let (right, bottom) = (width - x - w, height - y - h);
    let origin = match orientation {
        2 => [right, y],
        3 => [right, bottom],
        4 => [x, bottom],
        5 => [y, x],
        6 => [bottom, x],
        7 => [bottom, right],
        8 => [y, right],
        _ => [x, y],
    };
    PixelRegion {
        origin,
        size: if orientation >= 5 { [h, w] } else { [w, h] },
    }
}

fn fit_size(
    [width, height]: [usize; 2],
    [view_width, view_height]: [usize; 2],
    edge: usize,
) -> [usize; 2] {
    let scale = (view_width as f64 / width as f64)
        .min(view_height as f64 / height as f64)
        .min(edge as f64 / width.max(height) as f64)
        .min(((MAX_FIT_BYTES / 4) as f64 / (width * height) as f64).sqrt())
        .min(1.0);
    [
        (width as f64 * scale).floor().max(1.0) as usize,
        (height as f64 * scale).floor().max(1.0) as usize,
    ]
}

fn resize_fit(pixels: Vec<u8>, [width, height]: [usize; 2], [w, h]: [usize; 2]) -> Vec<u8> {
    let source = image::RgbaImage::from_raw(width as u32, height as u32, pixels)
        .expect("decoded RGBA matches its dimensions");
    use image::imageops::FilterType;
    // TurboJPEG has already done most of the scaling in the DCT stage.
    let filter = if width * 2 <= w * 3 && height * 2 <= h * 3 {
        FilterType::Triangle
    } else {
        FilterType::Lanczos3
    };
    image::imageops::resize(&source, w as u32, h as u32, filter).into_raw()
}

fn decode_bounded(
    jpeg: &[u8],
    image: &mut Image<Vec<u8>>,
    scale: ScalingFactor,
    maximum_mb: usize,
    crop: Option<PixelRegion>,
) -> Result<(), String> {
    struct Decoder(raw::tjhandle);
    impl Drop for Decoder {
        fn drop(&mut self) {
            // Owned, non-null TurboJPEG handle.
            unsafe { raw::tj3Destroy(self.0) };
        }
    }
    let handle = unsafe { raw::tj3Init(raw::TJINIT_TJINIT_DECOMPRESS as i32) };
    if handle.is_null() {
        return Err("Could not initialize TurboJPEG".into());
    }
    let decoder = Decoder(handle);
    let check = |result| {
        if result == 0 {
            Ok(())
        } else {
            // TurboJPEG owns this NUL-terminated message while the handle lives.
            let message = unsafe { std::ffi::CStr::from_ptr(raw::tj3GetErrorStr(decoder.0)) };
            Err(message.to_string_lossy().into_owned())
        }
    };
    // Header, scale, stride and allocation were checked above. The input is
    // immutable between the header inspection and the native decoding call.
    unsafe {
        check(raw::tj3Set(
            decoder.0,
            raw::TJPARAM_TJPARAM_MAXMEMORY as i32,
            maximum_mb as i32,
        ))?;
        check(raw::tj3Set(
            decoder.0,
            raw::TJPARAM_TJPARAM_SCANLIMIT as i32,
            64,
        ))?;
        check(raw::tj3SetScalingFactor(
            decoder.0,
            raw::tjscalingfactor {
                num: scale.num() as i32,
                denom: scale.denom() as i32,
            },
        ))?;
        if let Some(region) = crop {
            check(raw::tj3DecompressHeader(
                decoder.0,
                jpeg.as_ptr(),
                jpeg.len() as _,
            ))?;
            check(raw::tj3SetCroppingRegion(
                decoder.0,
                raw::tjregion {
                    x: region.origin[0] as i32,
                    y: region.origin[1] as i32,
                    w: region.size[0] as i32,
                    h: region.size[1] as i32,
                },
            ))?;
        }
        check(raw::tj3Decompress8(
            decoder.0,
            jpeg.as_ptr(),
            jpeg.len() as _,
            image.pixels.as_mut_ptr(),
            image.pitch as i32,
            PixelFormat::RGBA as i32,
        ))
    }
}

pub(crate) const EXIF_FIELDS: [(&str, exif::Tag); 11] = [
    ("ISO", exif::Tag::PhotographicSensitivity),
    ("Aperture", exif::Tag::FNumber),
    ("Focal length", exif::Tag::FocalLength),
    ("Shutter speed", exif::Tag::ExposureTime),
    ("Exposure compensation", exif::Tag::ExposureBiasValue),
    ("Captured", exif::Tag::DateTimeOriginal),
    ("UTC offset", exif::Tag::OffsetTimeOriginal),
    ("Camera make", exif::Tag::Make),
    ("Camera model", exif::Tag::Model),
    ("Lens make", exif::Tag::LensMake),
    ("Lens model", exif::Tag::LensModel),
];

fn exif_fields(exif: &exif::Exif) -> Vec<(&'static str, String)> {
    EXIF_FIELDS
        .into_iter()
        .filter_map(|(name, tag)| {
            let field = exif.get_field(tag, exif::In::PRIMARY)?;
            let value = match &field.value {
                exif::Value::Ascii(values) => {
                    String::from_utf8_lossy(values.first()?).trim().to_owned()
                }
                _ => field.display_value().with_unit(exif).to_string(),
            };
            (!value.is_empty()).then_some((name, value))
        })
        .collect()
}

impl Preview {
    pub fn fit_histogram(&self) -> Arc<FitHistogram> {
        self.histogram
            .get_or_init(|| Arc::new(FitHistogram::new(self.image.clone())))
            .clone()
    }

    pub fn byte_size(&self) -> usize {
        self.image.pixels.len() * size_of::<Color32>()
    }

    pub fn thumbnail(&self) -> Self {
        self.reduced(256)
    }

    fn reduced(&self, edge: usize) -> Self {
        let [width, height] = self.image.size;
        let long = width.max(height);
        let image = if long > edge {
            let [w, h] = [(width * edge / long).max(1), (height * edge / long).max(1)];
            let mut pixels = Vec::with_capacity(w * h);
            for y in 0..h {
                let row = y * height / h * width;
                for x in 0..w {
                    pixels.push(self.image.pixels[row + x * width / w]);
                }
            }
            Arc::new(ColorImage::new([w, h], pixels))
        } else {
            self.image.clone()
        };
        Self {
            image,
            original: self.original,
            oriented: self.oriented,
            region: self.region,
            divisor: self.divisor,
            metadata: if edge == 256 {
                Vec::new()
            } else {
                self.metadata.clone()
            },
            histogram: OnceLock::new(),
        }
    }
}

fn orient(pixels: Vec<u8>, [width, height]: [usize; 2], orientation: u32) -> ([usize; 2], Vec<u8>) {
    if orientation == 1 {
        return ([width, height], pixels);
    }
    let dimensions = if orientation >= 5 {
        [height, width]
    } else {
        [width, height]
    };
    let mut oriented = vec![0; pixels.len()];
    for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (index % width, index / width);
        let (out_x, out_y) = match orientation {
            2 => (width - 1 - x, y),
            3 => (width - 1 - x, height - 1 - y),
            4 => (x, height - 1 - y),
            5 => (y, x),
            6 => (height - 1 - y, x),
            7 => (height - 1 - y, width - 1 - x),
            8 => (y, width - 1 - x),
            _ => unreachable!("orientation is normalized"),
        };
        let start = 4 * (out_y * dimensions[0] + out_x);
        oriented[start..start + 4].copy_from_slice(pixel);
    }
    (dimensions, oriented)
}

#[cfg(test)]
pub(crate) mod tests {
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
}
