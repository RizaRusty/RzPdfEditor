use lopdf::{Dictionary, Document as LopdfDocument, Object, ObjectId, Stream};

use crate::errors::UserError;

/// A JPEG image ready to embed as a PDF page or stamp.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageData {
    pub jpeg_bytes: Vec<u8>,
    pub width_px: u32,
    pub height_px: u32,
    pub dpi: u32,
}

/// Embed JPEG bytes as an image XObject (DCTDecode, no recompression) and
/// return its object id.
pub fn add_jpeg_xobject(
    doc: &mut LopdfDocument,
    jpeg_bytes: &[u8],
    width_px: u32,
    height_px: u32,
) -> Result<ObjectId, UserError> {
    let mut dict = Dictionary::new();
    dict.set("Type", Object::Name(b"XObject".to_vec()));
    dict.set("Subtype", Object::Name(b"Image".to_vec()));
    dict.set("Width", Object::Integer(width_px as i64));
    dict.set("Height", Object::Integer(height_px as i64));
    dict.set("ColorSpace", Object::Name(b"DeviceRGB".to_vec()));
    dict.set("BitsPerComponent", Object::Integer(8));
    dict.set("Filter", Object::Name(b"DCTDecode".to_vec()));
    let stream = Stream::new(dict, jpeg_bytes.to_vec());
    doc.try_add_object(Object::Stream(stream))
        .map_err(|e| UserError::io(format!("embed image ({e})")))
}

pub fn add_image_xobject(
    doc: &mut LopdfDocument,
    img: &ImageData,
) -> Result<ObjectId, UserError> {
    add_jpeg_xobject(doc, &img.jpeg_bytes, img.width_px, img.height_px)
}

/// Format a point value for a content stream without trailing noise.
pub fn fmt_num(v: f32) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" {
        "0".to_string()
    } else {
        s.to_string()
    }
}
