// Modified from Rawler 0.8.0 for ImageSort on 2026-11-25.
//! Lossy JPEG decompressor for 8-bit RGB image strips and tiles.

use crate::decompressors::{DECODE_MEMORY, DecodeBudget, Decompressor, LineIteratorMut};
use image::{DynamicImage, ImageBuffer};
use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
use zune_jpeg::JpegDecoder;

const MAX_PIXELS: u64 = 64 * 1024 * 1024;
static HEADER_MEMORY: DecodeBudget = DecodeBudget::new(512 * 1024 * 1024);

pub(crate) fn decode_image(src: &[u8]) -> Result<DynamicImage, String> {
  with_image(src, |image| image)
}

fn with_image<T>(src: &[u8], use_image: impl FnOnce(DynamicImage) -> T) -> Result<T, String> {
  // Zune collects marker metadata while reading the headers. A separate pool
  // keeps parallel strips bounded before their decoded dimensions are known.
  let _headers = HEADER_MEMORY.reserve((src.len() as u64).saturating_mul(2))?;
  let options = DecoderOptions::default()
    .set_strict_mode(false)
    .set_max_width(u16::MAX as usize)
    .set_max_height(u16::MAX as usize);
  let mut decoder = JpegDecoder::new_with_options(ZCursor::new(src), options);
  decoder.decode_headers().map_err(|error| error.to_string())?;
  let (width, height) = decoder.dimensions().ok_or("Missing embedded JPEG dimensions")?;
  let pixels = width as u64 * height as u64;
  if pixels == 0 || pixels > MAX_PIXELS {
    return Err("Embedded JPEG exceeds the pixel limit".into());
  }
  let input = decoder.input_colorspace().ok_or("Missing embedded JPEG color space")?;
  let output = match input {
    ColorSpace::RGB | ColorSpace::RGBA | ColorSpace::Luma | ColorSpace::LumaA => input,
    _ => ColorSpace::RGB,
  };
  let output_bytes = pixels * output.num_components() as u64;
  // Allow for the largest supported MCU and a full coefficient plane per component.
  // Charging the progressive upper bound on every decode avoids copying JPEG metadata.
  let width_padded = width as u64 + 31;
  let height_padded = height as u64 + 31;
  let coefficients = width_padded * height_padded * input.num_components() as u64 * 2;
  let row_buffers = width_padded * 1024;
  let _memory = DECODE_MEMORY.reserve(output_bytes + coefficients + row_buffers)?;

  let options = options.jpeg_set_out_colorspace(output);
  if output == ColorSpace::RGBA {
    // The conversion function is selected when the decoder first reads the headers.
    decoder = JpegDecoder::new_with_options(ZCursor::new(src), options);
  } else {
    decoder.set_options(options);
  }
  let output_bytes = usize::try_from(output_bytes).map_err(|_| "Embedded JPEG exceeds the address space")?;
  let mut bytes = Vec::new();
  bytes.try_reserve_exact(output_bytes).map_err(|error| error.to_string())?;
  bytes.resize(output_bytes, 0);
  decoder.decode_into(&mut bytes).map_err(|error| error.to_string())?;

  let width = width as u32;
  let height = height as u32;
  let image = match output {
    ColorSpace::Luma => ImageBuffer::from_raw(width, height, bytes).map(DynamicImage::ImageLuma8),
    ColorSpace::LumaA => ImageBuffer::from_raw(width, height, bytes).map(DynamicImage::ImageLumaA8),
    ColorSpace::RGBA => ImageBuffer::from_raw(width, height, bytes).map(DynamicImage::ImageRgba8),
    _ => ImageBuffer::from_raw(width, height, bytes).map(DynamicImage::ImageRgb8),
  }
  .ok_or("Invalid embedded JPEG dimensions")?;
  Ok(use_image(image))
}

/// Decompressor for lossy JPEG-compressed image data.
pub struct JpegDecompressor {}

impl JpegDecompressor {
  pub fn new() -> Self {
    Self {}
  }
}

impl<'a> Decompressor<'a, u16> for JpegDecompressor {
  /// Decodes a lossy JPEG buffer into `u16` pixel lines.
  ///
  /// The JPEG is decoded to an 8-bit RGB image; each `u8` sample is
  /// zero-extended to `u16` without scaling. Only `ImageRgb8` output is
  /// accepted; any other format returns `Err`.
  ///
  /// # Errors
  /// Returns `Err` if JPEG decoding fails or the decoded image is not RGB-8.
  fn decompress(&self, src: &[u8], skip_rows: usize, lines: impl LineIteratorMut<'a, u16>, line_width: usize) -> std::result::Result<(), String> {
    with_image(src, |img| match img {
      image::DynamicImage::ImageRgb8(image_buffer) => {
        for (dst, src) in lines.zip(image_buffer.chunks_exact(line_width).skip(skip_rows)) {
          for (dst, src) in dst.iter_mut().zip(src.iter()) {
            *dst = *src as u16; // Only change storage format, you MUST NOT scale up!
          }
        }
        Ok(())
      }
      _ => Err(format!("JpegDecompressor: expected RGB-8 image")),
    })?
  }

  fn can_skip_rows(&self) -> bool {
    false
  }
}
