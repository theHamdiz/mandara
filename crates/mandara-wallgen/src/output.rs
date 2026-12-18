//! Encoding: lossless WebP, PNG and JPEG, and "lossless, smallest", which
//! encodes WebP and PNG side by side and keeps the smaller.

use image::RgbImage;
use mandara_i18n::tf;
use mandara_wallgen_model::Format;

/// Where a generated wallpaper repeats: the dither tile and its half and
/// double, searched for WebP back references.
const WEBP_REPEATS: [usize; 3] = [crate::dither::TILE / 2, crate::dither::TILE, crate::dither::TILE * 2];

/// Encodes an image.
pub fn encode(img: &RgbImage, format: Format) -> Result<Vec<u8>, String> {
    encode_resolved(img, format).map(|(bytes, _)| bytes)
}

/// Encodes an image and says which concrete format it is in: the format
/// asked for, or for [`Format::Lossless`] whichever of lossless WebP and
/// PNG came out smaller (both encode at once, on two threads; a tie keeps
/// WebP).
pub fn encode_resolved(img: &RgbImage, format: Format) -> Result<(Vec<u8>, Format), String> {
    if format != Format::Lossless {
        return encode_one(img, format).map(|bytes| (bytes, format));
    }
    let (webp, png) = std::thread::scope(|s| {
        let png = s.spawn(|| encode_one(img, Format::Png));
        let webp = encode_one(img, Format::WebpLossless);
        (webp, png.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
    });
    match (webp, png) {
        (Ok(w), Ok(p)) if p.len() < w.len() => Ok((p, Format::Png)),
        (Ok(w), _) => Ok((w, Format::WebpLossless)),
        (Err(_), Ok(p)) => Ok((p, Format::Png)),
        (Err(e), Err(_)) => Err(e),
    }
}

/// Encodes in one concrete format.
fn encode_one(img: &RgbImage, format: Format) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let err = |e: image::ImageError| tf("Could not encode the wallpaper: {error}", &[("error", &e.to_string())]);
    match format {
        Format::Lossless => return encode_resolved(img, format).map(|(bytes, _)| bytes),
        Format::WebpLossless => {
            out = mandara_webp::encode_rgb(img.as_raw(), img.width(), img.height(), &WEBP_REPEATS).map_err(|_| mandara_i18n::t("WebP images must be 1 to 16384 pixels on each side").to_string())?;
        }
        Format::Png => {
            use image::ImageEncoder;
            image::codecs::png::PngEncoder::new_with_quality(&mut out, image::codecs::png::CompressionType::Best, image::codecs::png::FilterType::Adaptive)
                .write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgb8)
                .map_err(err)?;
        }
        Format::Jpeg { quality } => {
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100)).encode_image(img).map_err(err)?;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lossless_keeps_the_smaller_exact_file() {
        // Two pictures that favour different codecs: a smooth gradient and
        // hashed noise.
        let smooth = RgbImage::from_fn(96, 64, |x, y| image::Rgb([(x * 2) as u8, (y * 3) as u8, 128]));
        let noisy = RgbImage::from_fn(96, 64, |x, y| {
            let h = crate::noise::hash3(x as i32, y as i32, 0, 7);
            image::Rgb([h as u8, (h >> 8) as u8, (h >> 16) as u8])
        });
        for img in [smooth, noisy] {
            let (bytes, chosen) = encode_resolved(&img, Format::Lossless).unwrap();
            let webp = encode(&img, Format::WebpLossless).unwrap();
            let png = encode(&img, Format::Png).unwrap();
            assert_eq!(bytes.len(), webp.len().min(png.len()), "not the smaller of the two");
            assert_eq!(chosen, if png.len() < webp.len() { Format::Png } else { Format::WebpLossless });
            assert_eq!(bytes, encode(&img, Format::Lossless).unwrap());
            assert_eq!(image::load_from_memory(&bytes).unwrap().to_rgb8(), img, "not exact");
        }
    }
}
