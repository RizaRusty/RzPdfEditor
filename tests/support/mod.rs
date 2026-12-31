//! Test fixture builders shared by integration tests.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// Build a minimal valid PDF with `pages` blank A4 pages (MediaBox 595x842).
pub fn make_pdf(pages: usize) -> Vec<u8> {
    // Object layout:
    //   1: Catalog (/Pages 2 0 R)
    //   2: Pages (/Kids [...] /Count n)
    //   3..: one Page object per page
    let mut objects: Vec<String> = Vec::new();
    let kids: Vec<String> = (0..pages).map(|i| format!("{} 0 R", 3 + i)).collect();
    objects.push("<< /Type /Catalog /Pages 2 0 R >>".to_string());
    objects.push(format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        kids.join(" "),
        pages
    ));
    for _ in 0..pages {
        objects.push(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << >> >>"
                .to_string(),
        );
    }

    let mut out: Vec<u8> = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n");
    let mut offsets: Vec<usize> = Vec::new();
    for (idx, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", idx + 1, body).as_bytes());
    }
    let xref_pos = out.len();
    let n = objects.len() + 1;
    out.extend_from_slice(format!("xref\n0 {}\n", n).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for off in &offsets {
        out.extend_from_slice(format!("{:010} 00000 n \n", off).as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
            n, xref_pos
        )
        .as_bytes(),
    );
    out
}

/// A tiny solid-color JPEG of the given pixel size (72 dpi).
pub fn tiny_jpeg(width_px: u32, height_px: u32) -> RzPdfEditor::pdf::images::ImageData {
    use std::io::Cursor;
    let img = image::RgbaImage::from_pixel(
        width_px,
        height_px,
        image::Rgba([200u8, 30, 30, 255]),
    );
    let mut jpeg_bytes = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut jpeg_bytes), image::ImageFormat::Jpeg)
        .expect("encode tiny jpeg");
    RzPdfEditor::pdf::images::ImageData {
        jpeg_bytes,
        width_px,
        height_px,
        dpi: 72,
    }
}

fn append_annot(doc: &mut RzPdfEditor::pdf::document::PdfDoc, page_1based: u32, annot_id: lopdf::ObjectId) {
    let page_id = doc.page_id(page_1based).expect("page exists");
    let existing = doc
        .doc
        .get_dictionary(page_id)
        .and_then(|d| d.get(b"Annots").cloned())
        .ok();
    match existing {
        Some(lopdf::Object::Reference(arr_id)) => {
            if let Ok(obj) = doc.doc.get_object_mut(arr_id) {
                if let Ok(arr) = obj.as_array_mut() {
                    arr.push(lopdf::Object::Reference(annot_id));
                }
            }
        }
        Some(lopdf::Object::Array(_)) => {
            if let Ok(dict) = doc.doc.get_dictionary_mut(page_id) {
                if let Ok(arr) = dict.get_mut(b"Annots").and_then(|o| o.as_array_mut()) {
                    arr.push(lopdf::Object::Reference(annot_id));
                }
            }
        }
        _ => {
            if let Ok(dict) = doc.doc.get_dictionary_mut(page_id) {
                dict.set(
                    b"Annots".to_vec(),
                    lopdf::Object::Array(vec![lopdf::Object::Reference(annot_id)]),
                );
            }
        }
    }
}

fn rect_array(r: RzPdfEditor::pdf::geom::PdfRect) -> lopdf::Object {
    lopdf::Object::Array(vec![
        lopdf::Object::Real(f64::from(r.x1)),
        lopdf::Object::Real(f64::from(r.y1)),
        lopdf::Object::Real(f64::from(r.x2)),
        lopdf::Object::Real(f64::from(r.y2)),
    ])
}

/// Add a highlight annotation dict to a page; returns its object id.
pub fn add_highlight(
    doc: &mut RzPdfEditor::pdf::document::PdfDoc,
    page_1based: u32,
    rect: RzPdfEditor::pdf::geom::PdfRect,
    color: [f32; 3],
) -> lopdf::ObjectId {
    let mut dict = lopdf::Dictionary::new();
    dict.set(b"Type".to_vec(), lopdf::Object::Name(b"Annot".to_vec()));
    dict.set(b"Subtype".to_vec(), lopdf::Object::Name(b"Highlight".to_vec()));
    dict.set(b"Rect".to_vec(), rect_array(rect));
    dict.set(
        b"C".to_vec(),
        lopdf::Object::Array(
            color.iter().map(|c| lopdf::Object::Real(f64::from(*c))).collect(),
        ),
    );
    dict.set(
        b"QuadPoints".to_vec(),
        lopdf::Object::Array(vec![
            lopdf::Object::Real(f64::from(rect.x1)),
            lopdf::Object::Real(f64::from(rect.y2)),
            lopdf::Object::Real(f64::from(rect.x2)),
            lopdf::Object::Real(f64::from(rect.y2)),
            lopdf::Object::Real(f64::from(rect.x1)),
            lopdf::Object::Real(f64::from(rect.y1)),
            lopdf::Object::Real(f64::from(rect.x2)),
            lopdf::Object::Real(f64::from(rect.y1)),
        ]),
    );
    let id = doc.doc.add_object(lopdf::Object::Dictionary(dict));
    append_annot(doc, page_1based, id);
    id
}

/// Add a FreeText annotation dict to a page; returns its object id.
pub fn add_freetext(
    doc: &mut RzPdfEditor::pdf::document::PdfDoc,
    page_1based: u32,
    rect: RzPdfEditor::pdf::geom::PdfRect,
    contents: &str,
) -> lopdf::ObjectId {
    let mut dict = lopdf::Dictionary::new();
    dict.set(b"Type".to_vec(), lopdf::Object::Name(b"Annot".to_vec()));
    dict.set(b"Subtype".to_vec(), lopdf::Object::Name(b"FreeText".to_vec()));
    dict.set(b"Rect".to_vec(), rect_array(rect));
    dict.set(
        b"Contents".to_vec(),
        lopdf::Object::string_literal(contents.as_bytes().to_vec()),
    );
    dict.set(
        b"DA".to_vec(),
        lopdf::Object::string_literal(b"/Helv 12 Tf 0 0 0 rg".to_vec()),
    );
    let id = doc.doc.add_object(lopdf::Object::Dictionary(dict));
    append_annot(doc, page_1based, id);
    id
}

/// A noisy (hard-to-compress) JPEG of the given size at quality 100.
pub fn noisy_jpeg(width_px: u32, height_px: u32) -> RzPdfEditor::pdf::images::ImageData {
    use std::io::Cursor;
    let mut state: u32 = 0x1234_5678;
    let mut next = move || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 24) as u8
    };
    let mut img = image::RgbImage::new(width_px, height_px);
    for px in img.pixels_mut() {
        *px = image::Rgb([next(), next(), next()]);
    }
    let mut jpeg_bytes = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
        Cursor::new(&mut jpeg_bytes),
        100,
    );
    image::DynamicImage::ImageRgb8(img)
        .write_with_encoder(encoder)
        .expect("encode noisy jpeg");
    RzPdfEditor::pdf::images::ImageData {
        jpeg_bytes,
        width_px,
        height_px,
        dpi: 96,
    }
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Write a generated PDF to a unique temp file and return its path.
pub fn write_temp_pdf(pages: usize) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let p = std::env::temp_dir().join(format!(
        "rzp_fixture_{}_{}_{}.pdf",
        std::process::id(),
        nanos,
        n
    ));
    std::fs::write(&p, make_pdf(pages)).expect("write temp pdf fixture");
    p
}
