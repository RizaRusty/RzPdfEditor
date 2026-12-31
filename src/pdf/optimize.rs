use std::io::Cursor;
use std::path::Path;

use lopdf::{Document as LopdfDocument, Object};

use crate::errors::UserError;
use crate::pdf::document::{PdfDoc, save_to_bytes, write_atomic};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompressOptions {
    /// JPEG quality for recompressed images, 1..=100.
    pub quality: u8,
    /// Longest edge (px) images are downscaled to; 0 = keep original size.
    pub max_dimension_px: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompressReport {
    pub input_bytes: usize,
    pub output_bytes: usize,
    pub images_recompressed: usize,
}

fn resolve(doc: &LopdfDocument, obj: &Object) -> Object {
    match obj {
        Object::Reference(id) => doc.get_object(*id).cloned().unwrap_or(Object::Null),
        other => other.clone(),
    }
}

fn dict_int(dict: &lopdf::Dictionary, key: &[u8]) -> Option<i64> {
    dict.get(key).and_then(|o| o.as_i64()).ok()
}

fn filter_names(doc: &LopdfDocument, dict: &lopdf::Dictionary) -> Vec<Vec<u8>> {
    match dict.get(b"Filter") {
        Ok(f) => match resolve(doc, f) {
            Object::Name(n) => vec![n],
            Object::Array(items) => items
                .iter()
                .filter_map(|o| resolve(doc, o).as_name().ok().map(|n| n.to_vec()))
                .collect(),
            _ => Vec::new(),
        },
        Err(_) => Vec::new(),
    }
}

fn color_space_name(doc: &LopdfDocument, dict: &lopdf::Dictionary) -> Option<String> {
    let cs = resolve(doc, dict.get(b"ColorSpace").ok()?);
    match &cs {
        Object::Name(n) => Some(String::from_utf8_lossy(n).into_owned()),
        Object::Array(items) => items.first().and_then(|o| {
            resolve(doc, o)
                .as_name()
                .ok()
                .map(|n| String::from_utf8_lossy(n).into_owned())
        }),
        _ => None,
    }
}

fn decode_image_stream(
    doc: &LopdfDocument,
    dict: &lopdf::Dictionary,
    stream: &lopdf::Stream,
    width: u32,
    height: u32,
) -> Option<image::DynamicImage> {
    let filters = filter_names(doc, dict);
    let is_jpeg = filters.len() == 1 && filters[0] == b"DCTDecode";
    if is_jpeg {
        return image::load_from_memory(&stream.content).ok();
    }
    let is_raw_or_flate =
        filters.is_empty() || (filters.len() == 1 && filters[0] == b"FlateDecode");
    if !is_raw_or_flate {
        return None;
    }
    if dict_int(dict, b"BitsPerComponent") != Some(8) {
        return None;
    }
    let raw = stream
        .decompressed_content_with_limit(256 * 1024 * 1024)
        .ok()?;
    let cs = color_space_name(doc, dict)?;
    let (w, h) = (width as usize, height as usize);
    let img = match cs.as_str() {
        "DeviceGray" | "G" => {
            if raw.len() < w * h {
                return None;
            }
            image::DynamicImage::ImageLuma8(
                image::ImageBuffer::from_raw(width, height, raw[..w * h].to_vec())?,
            )
        }
        "DeviceRGB" | "RGB" => {
            if raw.len() < w * h * 3 {
                return None;
            }
            image::DynamicImage::ImageRgb8(
                image::ImageBuffer::from_raw(width, height, raw[..w * h * 3].to_vec())?,
            )
        }
        "DeviceCMYK" | "CMYK" => {
            if raw.len() < w * h * 4 {
                return None;
            }
            let mut rgb = image::RgbImage::new(width, height);
            for (px, c) in rgb.pixels_mut().zip(raw[..w * h * 4].chunks_exact(4)) {
                let (cc, mm, yy, kk) = (
                    c[0] as f32 / 255.0,
                    c[1] as f32 / 255.0,
                    c[2] as f32 / 255.0,
                    c[3] as f32 / 255.0,
                );
                *px = image::Rgb([
                    (255.0 * (1.0 - cc) * (1.0 - kk)) as u8,
                    (255.0 * (1.0 - mm) * (1.0 - kk)) as u8,
                    (255.0 * (1.0 - yy) * (1.0 - kk)) as u8,
                ]);
            }
            image::DynamicImage::ImageRgb8(rgb)
        }
        _ => return None,
    };
    Some(img)
}

/// Compress a document into a new file: recompress/downscale raster images,
/// prune unused objects, and Flate-compress remaining streams.
/// The source document (in memory and on disk) is not modified.
pub fn compress_pdf(
    doc: &PdfDoc,
    dest: &Path,
    options: CompressOptions,
) -> Result<CompressReport, UserError> {
    if options.quality == 0 || options.quality > 100 {
        return Err(UserError::io(format!(
            "Invalid JPEG quality {} (must be 1-100).",
            options.quality
        )));
    }
    let input = save_to_bytes(doc)?;
    let mut lop = doc.doc.clone();

    // Collect image XObjects worth recompressing (skip images with an
    // SMask: recompressing the base would desync its alpha mask).
    let image_ids: Vec<lopdf::ObjectId> = lop
        .objects
        .iter()
        .filter_map(|(id, obj)| {
            let stream = obj.as_stream().ok()?;
            let subtype = stream.dict.get(b"Subtype").ok()?;
            let resolved = resolve(&lop, subtype);
            if resolved.as_name().ok()? == b"Image" && !stream.dict.has(b"SMask") {
                Some(*id)
            } else {
                None
            }
        })
        .collect();

    let mut recompressed = 0usize;
    for id in &image_ids {
        let Some(stream) = lop.get_object(*id).ok().and_then(|o| o.as_stream().ok()) else {
            continue;
        };
        let (Some(w), Some(h)) = (dict_int(&stream.dict, b"Width"), dict_int(&stream.dict, b"Height")) else {
            continue;
        };
        if w <= 0 || h <= 0 {
            continue;
        }
        let (w, h) = (w as u32, h as u32);
        let Some(decoded) = decode_image_stream(&lop, &stream.dict, stream, w, h) else {
            continue;
        };
        let resized;
        let img = if options.max_dimension_px > 0 && w.max(h) > options.max_dimension_px {
            let scale =
                options.max_dimension_px as f32 / w.max(h) as f32;
            let nw = ((w as f32 * scale).round() as u32).max(1);
            let nh = ((h as f32 * scale).round() as u32).max(1);
            resized = decoded.resize_exact(nw, nh, image::imageops::FilterType::Triangle);
            &resized
        } else {
            &decoded
        };
        let mut jpeg_bytes: Vec<u8> = Vec::new();
        let encoder =
            image::codecs::jpeg::JpegEncoder::new_with_quality(Cursor::new(&mut jpeg_bytes), options.quality);
        if img.write_with_encoder(encoder).is_err() {
            continue;
        }
        let dims_changed = img.width() != w || img.height() != h;
        if !dims_changed && jpeg_bytes.len() >= stream.content.len() {
            continue;
        }
        if let Ok(obj) = lop.get_object_mut(*id) {
            if let Ok(stream) = obj.as_stream_mut() {
                stream.dict.set(b"Width".to_vec(), Object::Integer(img.width() as i64));
                stream.dict.set(b"Height".to_vec(), Object::Integer(img.height() as i64));
                stream.dict.set(
                    b"ColorSpace".to_vec(),
                    Object::Name(b"DeviceRGB".to_vec()),
                );
                stream.dict.set(b"BitsPerComponent".to_vec(), Object::Integer(8));
                stream.dict.set(
                    b"Filter".to_vec(),
                    Object::Name(b"DCTDecode".to_vec()),
                );
                let _ = stream.dict.remove(b"DecodeParms");
                let _ = stream.dict.remove(b"FFilter");
                let _ = stream.dict.remove(b"FDecodeParms");
                stream.set_content(jpeg_bytes);
                recompressed += 1;
            }
        }
    }

    lop.prune_objects();
    lop.compress();

    let mut out_bytes: Vec<u8> = Vec::new();
    lop.save_to(&mut out_bytes)
        .map_err(|e| UserError::save(format!("{} ({e})", dest.display())))?;
    let output_bytes = out_bytes.len();
    write_atomic(dest, &out_bytes).map_err(|e| match e {
        UserError::Io { detail } => UserError::save(format!("{}: {detail}", dest.display())),
        other => other,
    })?;

    Ok(CompressReport {
        input_bytes: input.len(),
        output_bytes,
        images_recompressed: recompressed,
    })
}
