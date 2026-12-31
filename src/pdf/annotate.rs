use std::io::Cursor;

use lopdf::{Dictionary, Document as LopdfDocument, Object, ObjectId};

use crate::errors::UserError;
use crate::pdf::document::{PdfDoc, document_dict};
use crate::pdf::geom::{PdfPoint, PdfRect};
use crate::pdf::images::{add_jpeg_xobject, fmt_num};

fn io_err(detail: impl std::fmt::Display) -> UserError {
    UserError::Io {
        detail: detail.to_string(),
    }
}

#[derive(Debug, Clone)]
pub struct NewAnnot {
    pub page_1based: u32,
    pub kind: AnnotKind,
    pub rect: PdfRect,
    pub color: [f32; 3],
    pub opacity: f32,
    pub contents: String,
    pub font_size: f32,
    pub quadpoints: Vec<PdfPoint>,
    pub ink_points: Vec<Vec<PdfPoint>>,
    pub image_jpeg: Option<Vec<u8>>,
}

fn subtype_name(kind: AnnotKind) -> &'static [u8] {
    match kind {
        AnnotKind::Highlight => b"Highlight",
        AnnotKind::Underline => b"Underline",
        AnnotKind::Strikeout => b"Strikeout",
        AnnotKind::Squiggly => b"Squiggly",
        AnnotKind::TextNote => b"Text",
        AnnotKind::FreeText => b"FreeText",
        AnnotKind::Ink => b"Ink",
        AnnotKind::Square => b"Square",
        AnnotKind::Circle => b"Circle",
        AnnotKind::Line => b"Line",
        AnnotKind::Stamp => b"Stamp",
    }
}

fn encode_pdf_string(s: &str) -> Object {
    if s.is_ascii() {
        Object::string_literal(s.as_bytes().to_vec())
    } else {
        let mut bytes = vec![0xFE, 0xFF];
        for u in s.encode_utf16() {
            bytes.extend_from_slice(&u.to_be_bytes());
        }
        Object::String(bytes, lopdf::StringFormat::Hexadecimal)
    }
}

fn append_annot_ref(doc: &mut LopdfDocument, page_id: ObjectId, annot_ref: ObjectId) {
    let existing = doc
        .get_dictionary(page_id)
        .and_then(|d| d.get(b"Annots").cloned())
        .ok();
    match existing {
        Some(Object::Reference(arr_id)) => {
            if let Ok(obj) = doc.get_object_mut(arr_id) {
                if let Ok(arr) = obj.as_array_mut() {
                    arr.push(Object::Reference(annot_ref));
                }
            }
        }
        Some(Object::Array(_)) => {
            if let Ok(dict) = doc.get_dictionary_mut(page_id) {
                if let Ok(arr) = dict.get_mut(b"Annots").and_then(|o| o.as_array_mut()) {
                    arr.push(Object::Reference(annot_ref));
                }
            }
        }
        _ => {
            if let Ok(dict) = doc.get_dictionary_mut(page_id) {
                dict.set(
                    b"Annots".to_vec(),
                    Object::Array(vec![Object::Reference(annot_ref)]),
                );
            }
        }
    }
}

/// Helvetica AFM widths (units of 1/1000 em) for ASCII 32..=126.
const HELVETICA_WIDTHS: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667,
    611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 278, 278, 278, 469, 556, 222, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500,
    222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];

pub trait TextMetrics {
    fn text_width(&self, text: &str, font_size: f32) -> f32;
}

pub struct HelveticaMetrics;

impl TextMetrics for HelveticaMetrics {
    fn text_width(&self, text: &str, font_size: f32) -> f32 {
        let units: u32 = text
            .chars()
            .map(|c| {
                if (' '..='~').contains(&c) {
                    u32::from(HELVETICA_WIDTHS[c as usize - 32])
                } else {
                    556
                }
            })
            .sum();
        units as f32 * font_size / 1000.0
    }
}

pub fn wrap_text(text: &str, metrics: &dyn TextMetrics, max_width: f32, font_size: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        if paragraph.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if current.is_empty() {
                word.to_string()
            } else {
                format!("{current} {word}")
            };
            if metrics.text_width(&candidate, font_size) <= max_width || current.is_empty() {
                if metrics.text_width(&candidate, font_size) <= max_width {
                    current = candidate;
                    continue;
                }
                // Single word wider than the box: hard-break it.
                current = candidate;
            }
            if metrics.text_width(&current, font_size) > max_width {
                let mut chunk = String::new();
                for ch in current.chars() {
                    let trial = format!("{chunk}{ch}");
                    if metrics.text_width(&trial, font_size) > max_width && !chunk.is_empty() {
                        lines.push(chunk);
                        chunk = String::new();
                    }
                    chunk.push(ch);
                }
                current = chunk;
            } else {
                lines.push(current);
                current = word.to_string();
                // A fresh word that alone exceeds the width gets hard-broken next rounds via loop end.
                if metrics.text_width(&current, font_size) > max_width {
                    let mut chunk = String::new();
                    for ch in current.clone().chars() {
                        let trial = format!("{chunk}{ch}");
                        if metrics.text_width(&trial, font_size) > max_width && !chunk.is_empty() {
                            lines.push(chunk);
                            chunk = String::new();
                        }
                        chunk.push(ch);
                    }
                    current = chunk;
                }
            }
        }
        lines.push(current);
    }
    lines
}

fn escape_pdf_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            _ => out.push(c),
        }
    }
    out
}

fn add_extgstate(doc: &mut LopdfDocument, opacity: f32) -> Result<ObjectId, UserError> {
    let mut dict = Dictionary::new();
    dict.set(b"Type".to_vec(), Object::Name(b"ExtGState".to_vec()));
    dict.set(b"CA".to_vec(), Object::Real(f64::from(opacity)));
    dict.set(b"ca".to_vec(), Object::Real(f64::from(opacity)));
    doc.try_add_object(Object::Dictionary(dict))
        .map_err(|e| io_err(format!("ExtGState ({e})")))
}

pub fn sanitize_font_name(name: &str) -> String {
    if BUILTIN_FONTS.contains(&name) {
        name.to_string()
    } else {
        "Helv".to_string()
    }
}

pub const BUILTIN_FONTS: [&str; 12] = [
    "Helv",
    "Helv-Bold",
    "Helv-Oblique",
    "Helv-BoldOblique",
    "TiRo",
    "TiRo-Bold",
    "TiRo-Italic",
    "TiRo-BoldItalic",
    "Cour",
    "Cour-Bold",
    "Cour-Oblique",
    "Cour-BoldOblique",
];

fn basefont_for(da_name: &str) -> &'static [u8] {
    match da_name {
        "Helv" => b"Helvetica",
        "Helv-Bold" => b"Helvetica-Bold",
        "Helv-Oblique" => b"Helvetica-Oblique",
        "Helv-BoldOblique" => b"Helvetica-BoldOblique",
        "TiRo" => b"Times-Roman",
        "TiRo-Bold" => b"Times-Bold",
        "TiRo-Italic" => b"Times-Italic",
        "TiRo-BoldItalic" => b"Times-BoldItalic",
        "Cour" => b"Courier",
        "Cour-Bold" => b"Courier-Bold",
        "Cour-Oblique" => b"Courier-Oblique",
        "Cour-BoldOblique" => b"Courier-BoldOblique",
        _ => b"Helvetica",
    }
}

fn add_font(doc: &mut LopdfDocument, da_name: &str) -> Result<ObjectId, UserError> {
    let mut dict = Dictionary::new();
    dict.set(b"Type".to_vec(), Object::Name(b"Font".to_vec()));
    dict.set(b"Subtype".to_vec(), Object::Name(b"Type1".to_vec()));
    dict.set(
        b"BaseFont".to_vec(),
        Object::Name(basefont_for(da_name).to_vec()),
    );
    dict.set(
        b"Encoding".to_vec(),
        Object::Name(b"WinAnsiEncoding".to_vec()),
    );
    doc.try_add_object(Object::Dictionary(dict))
        .map_err(|e| io_err(format!("font ({e})")))
}

fn quad_boxes(annot: &Annot) -> Vec<PdfRect> {
    if annot.quadpoints.len() >= 4 && annot.quadpoints.len() % 4 == 0 {
        annot
            .quadpoints
            .chunks_exact(4)
            .filter_map(|q| bbox_of(q))
            .collect()
    } else {
        vec![annot.rect.normalized()]
    }
}

fn find_stamp_image(doc: &LopdfDocument, annot_id: ObjectId) -> Option<ObjectId> {
    let dict = doc.get_dictionary(annot_id).ok()?;
    let ap = resolve(doc, dict.get(b"AP").ok()?);
    let ap_dict = ap.as_dict().ok()?;
    let n = resolve(doc, ap_dict.get(b"N").ok()?);
    let stream = n.as_stream().ok()?;
    let resources = resolve(doc, stream.dict.get(b"Resources").ok()?);
    let res_dict = resources.as_dict().ok()?;
    let xobjects = resolve(doc, res_dict.get(b"XObject").ok()?);
    let xdict = xobjects.as_dict().ok()?;
    let im0 = xdict.get(b"Im0").ok()?;
    match im0 {
        Object::Reference(id) => Some(*id),
        _ => None,
    }
}

fn appearance_body(
    annot: &Annot,
    stamp_image: Option<ObjectId>,
) -> (String, bool, bool) {
    // Returns (content, needs_gs, needs_font).
    let r = annot.rect.normalized();
    let color = annot.color.unwrap_or([0.0, 0.0, 0.0]);
    let (cr, cg, cb) = (color[0], color[1], color[2]);
    let mut s = String::new();
    let mut needs_font = false;
    match annot.kind {
        AnnotKind::Highlight => {
            for q in quad_boxes(annot) {
                s.push_str(&format!(
                    "{cr} {cg} {cb} rg {} {} {} {} re f\n",
                    fmt_num(q.x1),
                    fmt_num(q.y1),
                    fmt_num(q.width()),
                    fmt_num(q.height())
                ));
            }
        }
        AnnotKind::Underline | AnnotKind::Strikeout | AnnotKind::Squiggly => {
            s.push_str(&format!("q {cr} {cg} {cb} RG 1 w\n"));
            for q in quad_boxes(annot) {
                match annot.kind {
                    AnnotKind::Underline => {
                        let y = q.y1 + 1.2;
                        s.push_str(&format!(
                            "{} {} m {} {} l S\n",
                            fmt_num(q.x1),
                            fmt_num(y),
                            fmt_num(q.x2),
                            fmt_num(y)
                        ));
                    }
                    AnnotKind::Strikeout => {
                        let y = (q.y1 + q.y2) / 2.0;
                        s.push_str(&format!(
                            "{} {} m {} {} l S\n",
                            fmt_num(q.x1),
                            fmt_num(y),
                            fmt_num(q.x2),
                            fmt_num(y)
                        ));
                    }
                    _ => {
                        // Squiggly along the bottom edge.
                        let y0 = q.y1 + 1.5;
                        let mut first = true;
                        let mut x = q.x1;
                        let mut i = 0u32;
                        while x <= q.x2 {
                            let y = y0 + ((i % 2) as f32) * 1.6 - 0.8;
                            if first {
                                s.push_str(&format!("{} {} m ", fmt_num(x), fmt_num(y)));
                                first = false;
                            } else {
                                s.push_str(&format!("{} {} l ", fmt_num(x), fmt_num(y)));
                            }
                            x += 6.0;
                            i += 1;
                        }
                        if x > q.x1 {
                            s.push_str(&format!("{} {} l S\n", fmt_num(q.x2), fmt_num(y0)));
                        }
                    }
                }
            }
            s.push_str("Q\n");
        }
        AnnotKind::TextNote => {
            s.push_str(&format!(
                "1 0.95 0.55 rg {} {} {} {} re f\n0.4 0.4 0.4 RG 0.6 w {} {} {} {} re S\n",
                fmt_num(r.x1),
                fmt_num(r.y1),
                fmt_num(r.width()),
                fmt_num(r.height()),
                fmt_num(r.x1),
                fmt_num(r.y1),
                fmt_num(r.width()),
                fmt_num(r.height())
            ));
            // Folded corner.
            let fx = r.x2 - r.width().min(8.0);
            let fy = r.y2 - r.height().min(8.0);
            s.push_str(&format!(
                "0.4 0.4 0.4 RG 0.6 w {} {} m {} {} l {} {} l S\n",
                fmt_num(fx),
                fmt_num(r.y2),
                fmt_num(fx),
                fmt_num(fy),
                fmt_num(r.x2),
                fmt_num(fy)
            ));
        }
        AnnotKind::FreeText => {
            needs_font = true;
            s.push_str(&format!(
                "1 1 1 rg {} {} {} {} re f\n{cr} {cg} {cb} RG 1 w {} {} {} {} re S\n",
                fmt_num(r.x1),
                fmt_num(r.y1),
                fmt_num(r.width()),
                fmt_num(r.height()),
                fmt_num(r.x1),
                fmt_num(r.y1),
                fmt_num(r.width()),
                fmt_num(r.height())
            ));
            let size = if annot.font_size > 0.0 {
                annot.font_size
            } else {
                12.0
            };
            let lines = wrap_text(
                &annot.contents,
                &HelveticaMetrics,
                (r.width() - 10.0).max(10.0),
                size,
            );
            let mut y = r.y2 - 5.0 - size;
            for line in &lines {
                if line.is_empty() {
                    y -= size * 1.3;
                    continue;
                }
                s.push_str(&format!(
                    "BT /{} {} Tf {cr} {cg} {cb} rg {} {} Td ({}) Tj ET\n",
                    sanitize_font_name(&annot.font_name),
                    fmt_num(size),
                    fmt_num(r.x1 + 5.0),
                    fmt_num(y),
                    escape_pdf_literal(line)
                ));
                y -= size * 1.3;
            }
        }
        AnnotKind::Ink => {
            s.push_str(&format!("q {cr} {cg} {cb} RG 1.2 w 1 J 1 j\n"));
            for stroke in &annot.ink_points {
                for (i, p) in stroke.iter().enumerate() {
                    if i == 0 {
                        s.push_str(&format!("{} {} m ", fmt_num(p.x), fmt_num(p.y)));
                    } else {
                        s.push_str(&format!("{} {} l ", fmt_num(p.x), fmt_num(p.y)));
                    }
                }
                s.push_str("S\n");
            }
            s.push_str("Q\n");
        }
        AnnotKind::Square => {
            s.push_str(&format!(
                "{cr} {cg} {cb} RG 1.2 w {} {} {} {} re S\n",
                fmt_num(r.x1),
                fmt_num(r.y1),
                fmt_num(r.width()),
                fmt_num(r.height())
            ));
        }
        AnnotKind::Circle => {
            let (cx, cy) = ((r.x1 + r.x2) / 2.0, (r.y1 + r.y2) / 2.0);
            let (rx, ry) = (r.width() / 2.0, r.height() / 2.0);
            let k = 0.5523;
            s.push_str(&format!(
                "{cr} {cg} {cb} RG 1.2 w {} {} m {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c S\n",
                fmt_num(cx + rx), fmt_num(cy),
                fmt_num(cx + rx), fmt_num(cy + k * ry), fmt_num(cx + k * rx), fmt_num(cy + ry), fmt_num(cx), fmt_num(cy + ry),
                fmt_num(cx - k * rx), fmt_num(cy + ry), fmt_num(cx - rx), fmt_num(cy + k * ry), fmt_num(cx - rx), fmt_num(cy),
                fmt_num(cx - rx), fmt_num(cy - k * ry), fmt_num(cx - k * rx), fmt_num(cy - ry), fmt_num(cx), fmt_num(cy - ry),
                fmt_num(cx + k * rx), fmt_num(cy - ry), fmt_num(cx + rx), fmt_num(cy - k * ry), fmt_num(cx + rx), fmt_num(cy),
            ));
        }
        AnnotKind::Line => {
            let (a, b) = if annot.vertices.len() >= 2 {
                (annot.vertices[0], annot.vertices[1])
            } else {
                (
                    PdfPoint { x: r.x1, y: r.y1 },
                    PdfPoint { x: r.x2, y: r.y2 },
                )
            };
            s.push_str(&format!(
                "{cr} {cg} {cb} RG 1.2 w {} {} m {} {} l S\n",
                fmt_num(a.x),
                fmt_num(a.y),
                fmt_num(b.x),
                fmt_num(b.y)
            ));
        }
        AnnotKind::Stamp => {
            if stamp_image.is_some() {
                s.push_str(&format!(
                    "q {} {} {} {} 0 0 cm /Im0 Do Q\n",
                    fmt_num(r.x1),
                    fmt_num(r.y1),
                    fmt_num(r.width()),
                    fmt_num(r.height())
                ));
            } else {
                s.push_str(&format!(
                    "{cr} {cg} {cb} RG 1.2 w {} {} {} {} re S\n",
                    fmt_num(r.x1),
                    fmt_num(r.y1),
                    fmt_num(r.width()),
                    fmt_num(r.height())
                ));
            }
        }
    }
    (s, annot.opacity < 0.999, needs_font)
}

fn write_appearance_inner(
    doc: &mut LopdfDocument,
    annot: &Annot,
    stamp_image: Option<ObjectId>,
) -> Result<(), UserError> {
    let r = annot.rect.normalized();
    let (body, needs_gs, needs_font) = appearance_body(annot, stamp_image);
    let gs_id = if needs_gs {
        Some(add_extgstate(doc, annot.opacity.clamp(0.0, 1.0))?)
    } else {
        None
    };
    let font_id = if needs_font {
        Some(add_font(doc, &sanitize_font_name(&annot.font_name))?)
    } else {
        None
    };
    let mut content = format!(
        "q 1 0 0 1 {} {} cm\n",
        fmt_num(-r.x1),
        fmt_num(-r.y1)
    );
    if let Some(gs) = gs_id {
        let _ = gs;
        content.push_str("/Gs0 gs\n");
    }
    content.push_str(&body);
    content.push_str("Q\n");

    let mut resources = Dictionary::new();
    let mut has_resources = false;
    if let Some(gs) = gs_id {
        resources.set(b"Gs0".to_vec(), Object::Reference(gs));
        has_resources = true;
    }
    if let Some(font) = font_id {
        let mut fonts = Dictionary::new();
        fonts.set(
            sanitize_font_name(&annot.font_name).into_bytes(),
            Object::Reference(font),
        );
        resources.set(b"Font".to_vec(), Object::Dictionary(fonts));
        has_resources = true;
    }
    if let Some(img) = stamp_image {
        let mut xobjects = Dictionary::new();
        xobjects.set(b"Im0".to_vec(), Object::Reference(img));
        resources.set(b"XObject".to_vec(), Object::Dictionary(xobjects));
        has_resources = true;
    }

    let mut stream_dict = Dictionary::new();
    stream_dict.set(b"Type".to_vec(), Object::Name(b"XObject".to_vec()));
    stream_dict.set(b"Subtype".to_vec(), Object::Name(b"Form".to_vec()));
    stream_dict.set(
        b"BBox".to_vec(),
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Real(f64::from(r.width())),
            Object::Real(f64::from(r.height())),
        ]),
    );
    if has_resources {
        stream_dict.set(b"Resources".to_vec(), Object::Dictionary(resources));
    }
    let ap_id = doc
        .try_add_object(Object::Stream(lopdf::Stream::new(
            stream_dict,
            content.into_bytes(),
        )))
        .map_err(|e| io_err(format!("appearance stream ({e})")))?;

    let mut ap = Dictionary::new();
    ap.set(b"N".to_vec(), Object::Reference(ap_id));
    let dict = doc
        .get_dictionary_mut(annot.id)
        .map_err(|e| io_err(format!("annotation dict ({e})")))?;
    dict.set(b"AP".to_vec(), Object::Dictionary(ap));
    Ok(())
}

/// (Re)build the `/AP/N` appearance stream of an annotation.
pub fn write_appearance(doc: &mut LopdfDocument, annot: &Annot) -> Result<(), UserError> {
    let stamp_image = if annot.kind == AnnotKind::Stamp {
        find_stamp_image(doc, annot.id)
    } else {
        None
    };
    write_appearance_inner(doc, annot, stamp_image)
}

pub fn create_annotation(doc: &mut PdfDoc, spec: NewAnnot) -> Result<ObjectId, UserError> {
    let page_id = doc
        .page_id(spec.page_1based)
        .ok_or_else(|| io_err(format!("Page {} does not exist.", spec.page_1based)))?;
    let rect = spec.rect.normalized();
    let opacity = spec.opacity.clamp(0.0, 1.0);
    let font_size = if spec.font_size > 0.0 {
        spec.font_size
    } else {
        12.0
    };
    let is_markup = matches!(
        spec.kind,
        AnnotKind::Highlight
            | AnnotKind::Underline
            | AnnotKind::Strikeout
            | AnnotKind::Squiggly
    );
    let quadpoints = if is_markup {
        if spec.quadpoints.len() >= 4 {
            spec.quadpoints.clone()
        } else {
            vec![
                PdfPoint { x: rect.x1, y: rect.y2 },
                PdfPoint { x: rect.x2, y: rect.y2 },
                PdfPoint { x: rect.x1, y: rect.y1 },
                PdfPoint { x: rect.x2, y: rect.y1 },
            ]
        }
    } else {
        spec.quadpoints.clone()
    };
    let vertices = match spec.kind {
        AnnotKind::Line => {
            if spec.quadpoints.len() >= 2 {
                spec.quadpoints.clone()
            } else {
                // Reuse quadpoints slot for the two endpoints if the caller
                // put them there; otherwise fall back to rect corners.
                vec![
                    PdfPoint { x: rect.x1, y: rect.y1 },
                    PdfPoint { x: rect.x2, y: rect.y2 },
                ]
            }
        }
        _ => Vec::new(),
    };

    // Embed stamp image first (AP generation needs the XObject id).
    let stamp_image_id = match (&spec.kind, &spec.image_jpeg) {
        (AnnotKind::Stamp, Some(bytes)) => {
            let (w, h) = image::ImageReader::new(Cursor::new(bytes.clone()))
                .with_guessed_format()
                .map_err(|e| io_err(format!("decode stamp image ({e})")))?
                .into_dimensions()
                .map_err(|e| io_err(format!("stamp image size ({e})")))?;
            Some(add_jpeg_xobject(&mut doc.doc, bytes, w, h)?)
        }
        _ => None,
    };

    let mut dict = Dictionary::new();
    dict.set(b"Type".to_vec(), Object::Name(b"Annot".to_vec()));
    dict.set(
        b"Subtype".to_vec(),
        Object::Name(subtype_name(spec.kind).to_vec()),
    );
    dict.set(
        b"Rect".to_vec(),
        Object::Array(vec![
            Object::Real(f64::from(rect.x1)),
            Object::Real(f64::from(rect.y1)),
            Object::Real(f64::from(rect.x2)),
            Object::Real(f64::from(rect.y2)),
        ]),
    );
    dict.set(
        b"C".to_vec(),
        Object::Array(
            spec.color
                .iter()
                .map(|c| Object::Real(f64::from(*c)))
                .collect(),
        ),
    );
    dict.set(b"CA".to_vec(), Object::Real(f64::from(opacity)));
    if !spec.contents.is_empty() {
        dict.set(b"Contents".to_vec(), encode_pdf_string(&spec.contents));
    }
    dict.set(b"F".to_vec(), Object::Integer(4));
    dict.set(b"P".to_vec(), Object::Reference(page_id));
    if is_markup && !quadpoints.is_empty() {
        let mut nums = Vec::with_capacity(quadpoints.len() * 2);
        for p in &quadpoints {
            nums.push(Object::Real(f64::from(p.x)));
            nums.push(Object::Real(f64::from(p.y)));
        }
        dict.set(b"QuadPoints".to_vec(), Object::Array(nums));
    }
    if spec.kind == AnnotKind::Ink && !spec.ink_points.is_empty() {
        let strokes: Vec<Object> = spec
            .ink_points
            .iter()
            .map(|stroke| {
                let mut nums = Vec::with_capacity(stroke.len() * 2);
                for p in stroke {
                    nums.push(Object::Real(f64::from(p.x)));
                    nums.push(Object::Real(f64::from(p.y)));
                }
                Object::Array(nums)
            })
            .collect();
        dict.set(b"InkList".to_vec(), Object::Array(strokes));
    }
    if spec.kind == AnnotKind::Line && vertices.len() >= 2 {
        dict.set(
            b"Vertices".to_vec(),
            Object::Array(vec![
                Object::Real(f64::from(vertices[0].x)),
                Object::Real(f64::from(vertices[0].y)),
                Object::Real(f64::from(vertices[1].x)),
                Object::Real(f64::from(vertices[1].y)),
            ]),
        );
    }
    if spec.kind == AnnotKind::FreeText {
        let da = format!(
            "/Helv {} Tf {} {} {} rg",
            fmt_num(font_size),
            fmt_num(spec.color[0]),
            fmt_num(spec.color[1]),
            fmt_num(spec.color[2])
        );
        dict.set(b"DA".to_vec(), Object::string_literal(da.into_bytes()));
    }

    let id = doc
        .doc
        .try_add_object(Object::Dictionary(dict))
        .map_err(|e| io_err(format!("annotation ({e})")))?;
    append_annot_ref(&mut doc.doc, page_id, id);

    let annot = Annot {
        id,
        page_1based: spec.page_1based,
        kind: spec.kind,
        rect,
        color: Some(spec.color),
        opacity,
        contents: spec.contents.clone(),
        font_name: "Helv".to_string(),
        font_size,
        quadpoints: quadpoints.clone(),
        ink_points: spec.ink_points.clone(),
        vertices: vertices.clone(),
    };
    write_appearance_inner(&mut doc.doc, &annot, stamp_image_id)?;
    doc.bump();
    Ok(id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnotKind {
    Highlight,
    Underline,
    Strikeout,
    Squiggly,
    TextNote,
    FreeText,
    Ink,
    Square,
    Circle,
    Line,
    Stamp,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Annot {
    pub id: ObjectId,
    pub page_1based: u32,
    pub kind: AnnotKind,
    pub rect: PdfRect,
    pub color: Option<[f32; 3]>,
    pub opacity: f32,
    pub contents: String,
    pub font_name: String,
    pub font_size: f32,
    pub quadpoints: Vec<PdfPoint>,
    pub ink_points: Vec<Vec<PdfPoint>>,
    pub vertices: Vec<PdfPoint>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AnnotChange {
    SetRect(PdfRect),
    SetColor([f32; 3]),
    SetOpacity(f32),
    SetContents(String),
    SetFont { name: String, size: f32 },
    SetInk(Vec<Vec<PdfPoint>>),
}

/// Clone of an annotation object plus its appearance stream object, for undo.
#[derive(Debug, Clone)]
pub struct AnnotSnapshot {
    pub dict_object: Object,
    pub ap_object: Option<Object>,
    pub page_1based: u32,
    pub annots_index: usize,
}

pub fn annot_by_id(doc: &PdfDoc, id: ObjectId) -> Option<Annot> {
    for page in 1..=(doc.page_count() as u32) {
        if let Some(a) = parse_page_annotations(doc, page)
            .into_iter()
            .find(|a| a.id == id)
        {
            return Some(a);
        }
    }
    None
}

pub fn snapshot_annotation(doc: &PdfDoc, id: ObjectId) -> Option<AnnotSnapshot> {
    let dict_object = doc.doc.get_object(id).ok()?.clone();
    let annot = annot_by_id(doc, id)?;
    // Position within the page /Annots array (for exact restore).
    let annots_index = annots_refs(doc, annot.page_1based)
        .iter()
        .position(|r| *r == id)
        .unwrap_or(usize::MAX);
    let mut ap_object = None;
    if let Ok(dict) = dict_object.as_dict() {
        if let Ok(ap) = dict.get(b"AP") {
            let ap_resolved = resolve(&doc.doc, ap);
            if let Ok(ap_dict) = ap_resolved.as_dict() {
                if let Ok(n) = ap_dict.get(b"N") {
                    if let Ok(nid) = n.as_reference() {
                        if let Ok(obj) = doc.doc.get_object(nid) {
                            ap_object = Some(obj.clone());
                        }
                    }
                }
            }
        }
    }
    Some(AnnotSnapshot {
        dict_object,
        ap_object,
        page_1based: annot.page_1based,
        annots_index,
    })
}

fn annots_refs(doc: &PdfDoc, page_1based: u32) -> Vec<ObjectId> {
    let Some(page_id) = doc.page_id(page_1based) else {
        return Vec::new();
    };
    let annots = match document_dict(&doc.doc, page_id).and_then(|d| d.get(b"Annots")) {
        Ok(o) => resolve(&doc.doc, o),
        Err(_) => return Vec::new(),
    };
    match annots.as_array() {
        Ok(items) => items
            .iter()
            .filter_map(|o| o.as_reference().ok())
            .collect(),
        Err(_) => Vec::new(),
    }
}

fn insert_annot_ref(
    doc: &mut LopdfDocument,
    page_id: ObjectId,
    annot_ref: ObjectId,
    index: usize,
) {
    let existing = doc
        .get_dictionary(page_id)
        .and_then(|d| d.get(b"Annots").cloned())
        .ok();
    match existing {
        Some(Object::Reference(arr_id)) => {
            if let Ok(obj) = doc.get_object_mut(arr_id) {
                if let Ok(arr) = obj.as_array_mut() {
                    if !arr.iter().any(|o| o.as_reference().ok() == Some(annot_ref)) {
                        let pos = index.min(arr.len());
                        arr.insert(pos, Object::Reference(annot_ref));
                    }
                }
            }
        }
        Some(Object::Array(_)) => {
            if let Ok(dict) = doc.get_dictionary_mut(page_id) {
                if let Ok(arr) = dict.get_mut(b"Annots").and_then(|o| o.as_array_mut()) {
                    if !arr.iter().any(|o| o.as_reference().ok() == Some(annot_ref)) {
                        let pos = index.min(arr.len());
                        arr.insert(pos, Object::Reference(annot_ref));
                    }
                }
            }
        }
        _ => {
            if let Ok(dict) = doc.get_dictionary_mut(page_id) {
                dict.set(
                    b"Annots".to_vec(),
                    Object::Array(vec![Object::Reference(annot_ref)]),
                );
            }
        }
    }
}

pub fn restore_snapshot(doc: &mut PdfDoc, id: ObjectId, snap: &AnnotSnapshot) {
    doc.doc.set_object(id, snap.dict_object.clone());
    if let Some(ap) = &snap.ap_object {
        if let Ok(dict) = snap.dict_object.as_dict() {
            if let Ok(ap_obj) = dict.get(b"AP") {
                let ap_resolved = resolve(&doc.doc, ap_obj);
                if let Ok(ap_dict) = ap_resolved.as_dict() {
                    if let Ok(n) = ap_dict.get(b"N") {
                        if let Ok(nid) = n.as_reference() {
                            doc.doc.set_object(nid, ap.clone());
                        }
                    }
                }
            }
        }
    }
    if let Some(page_id) = doc.page_id(snap.page_1based) {
        insert_annot_ref(&mut doc.doc, page_id, id, snap.annots_index);
    }
    doc.bump();
}

pub fn delete_annotation(doc: &mut PdfDoc, id: ObjectId) -> Result<(), UserError> {
    let annot = annot_by_id(doc, id)
        .ok_or_else(|| io_err(format!("annotation {id:?} not found")))?;
    let page_id = doc
        .page_id(annot.page_1based)
        .ok_or_else(|| io_err("page not found"))?;
    let existing = doc
        .doc
        .get_dictionary(page_id)
        .and_then(|d| d.get(b"Annots").cloned())
        .map_err(|e| io_err(format!("annots ({e})")))?;
    match existing {
        Object::Reference(arr_id) => {
            let arr = doc
                .doc
                .get_object_mut(arr_id)
                .and_then(|o| o.as_array_mut())
                .map_err(|e| io_err(format!("annots array ({e})")))?;
            arr.retain(|o| o.as_reference().ok() != Some(id));
        }
        Object::Array(_) => {
            let dict = doc
                .doc
                .get_dictionary_mut(page_id)
                .map_err(|e| io_err(format!("page dict ({e})")))?;
            if let Ok(arr) = dict.get_mut(b"Annots").and_then(|o| o.as_array_mut()) {
                arr.retain(|o| o.as_reference().ok() != Some(id));
            }
        }
        _ => {}
    }
    let _ = doc.doc.remove_object(&id);
    doc.bump();
    Ok(())
}

fn scale_points(points: &[PdfPoint], old: PdfRect, new: PdfRect) -> Vec<PdfPoint> {
    let sx = if old.width() > f32::EPSILON {
        new.width() / old.width()
    } else {
        1.0
    };
    let sy = if old.height() > f32::EPSILON {
        new.height() / old.height()
    } else {
        1.0
    };
    points
        .iter()
        .map(|p| PdfPoint {
            x: new.x1 + (p.x - old.x1) * sx,
            y: new.y1 + (p.y - old.y1) * sy,
        })
        .collect()
}

fn numbers_object(points: &[PdfPoint]) -> Object {
    let mut nums = Vec::with_capacity(points.len() * 2);
    for p in points {
        nums.push(Object::Real(f64::from(p.x)));
        nums.push(Object::Real(f64::from(p.y)));
    }
    Object::Array(nums)
}

fn rect_object(r: PdfRect) -> Object {
    Object::Array(vec![
        Object::Real(f64::from(r.x1)),
        Object::Real(f64::from(r.y1)),
        Object::Real(f64::from(r.x2)),
        Object::Real(f64::from(r.y2)),
    ])
}

pub fn update_annotation(
    doc: &mut PdfDoc,
    id: ObjectId,
    change: AnnotChange,
) -> Result<(), UserError> {
    let mut annot = annot_by_id(doc, id)
        .ok_or_else(|| io_err(format!("annotation {id:?} not found")))?;
    let font_name;
    {
        let dict = doc
            .doc
            .get_dictionary_mut(id)
            .map_err(|e| io_err(format!("annotation dict ({e})")))?;
        match &change {
            AnnotChange::SetRect(new_rect) => {
                let new_rect = new_rect.normalized();
                let old = annot.rect.normalized();
                annot.quadpoints = scale_points(&annot.quadpoints, old, new_rect);
                annot.vertices = scale_points(&annot.vertices, old, new_rect);
                for stroke in annot.ink_points.iter_mut() {
                    *stroke = scale_points(stroke, old, new_rect);
                }
                annot.rect = new_rect;
                dict.set(b"Rect".to_vec(), rect_object(new_rect));
                if !annot.quadpoints.is_empty() {
                    dict.set(b"QuadPoints".to_vec(), numbers_object(&annot.quadpoints));
                }
                if annot.kind == AnnotKind::Line && annot.vertices.len() >= 2 {
                    dict.set(b"Vertices".to_vec(), numbers_object(&annot.vertices));
                }
                if !annot.ink_points.is_empty() {
                    let strokes: Vec<Object> = annot
                        .ink_points
                        .iter()
                        .map(|s| numbers_object(s))
                        .collect();
                    dict.set(b"InkList".to_vec(), Object::Array(strokes));
                }
            }
            AnnotChange::SetColor(c) => {
                annot.color = Some(*c);
                dict.set(
                    b"C".to_vec(),
                    Object::Array(
                        c.iter().map(|v| Object::Real(f64::from(*v))).collect(),
                    ),
                );
            }
            AnnotChange::SetOpacity(o) => {
                let o = o.clamp(0.0, 1.0);
                annot.opacity = o;
                dict.set(b"CA".to_vec(), Object::Real(f64::from(o)));
            }
            AnnotChange::SetContents(s) => {
                annot.contents = s.clone();
                dict.set(b"Contents".to_vec(), encode_pdf_string(s));
            }
            AnnotChange::SetFont { name, size } => {
                let clean = sanitize_font_name(name);
                let sz = if *size > 0.0 && size.is_finite() {
                    *size
                } else {
                    12.0
                };
                annot.font_name = clean.clone();
                annot.font_size = sz;
                let color = annot.color.unwrap_or([0.0, 0.0, 0.0]);
                let da = format!(
                    "/{} {} Tf {} {} {} rg",
                    clean,
                    fmt_num(sz),
                    fmt_num(color[0]),
                    fmt_num(color[1]),
                    fmt_num(color[2])
                );
                dict.set(b"DA".to_vec(), Object::string_literal(da.into_bytes()));
            }
            AnnotChange::SetInk(strokes) => {
                annot.ink_points = strokes.clone();
                let all: Vec<PdfPoint> = strokes.iter().flatten().copied().collect();
                if let Some(bb) = bbox_of(&all) {
                    annot.rect = bb;
                    dict.set(b"Rect".to_vec(), rect_object(bb));
                }
                let ink: Vec<Object> = strokes.iter().map(|s| numbers_object(s)).collect();
                dict.set(b"InkList".to_vec(), Object::Array(ink));
            }
        }
        font_name = annot.font_name.clone();
    }
    let _ = font_name;
    write_appearance(&mut doc.doc, &annot)?;
    doc.bump();
    Ok(())
}

fn kind_from_subtype(subtype: &[u8]) -> Option<AnnotKind> {
    Some(match subtype {
        b"Highlight" => AnnotKind::Highlight,
        b"Underline" => AnnotKind::Underline,
        b"Strikeout" => AnnotKind::Strikeout,
        b"Squiggly" => AnnotKind::Squiggly,
        b"Text" => AnnotKind::TextNote,
        b"FreeText" => AnnotKind::FreeText,
        b"Ink" => AnnotKind::Ink,
        b"Square" => AnnotKind::Square,
        b"Circle" => AnnotKind::Circle,
        b"Line" => AnnotKind::Line,
        b"Stamp" => AnnotKind::Stamp,
        _ => return None,
    })
}

fn resolve(doc: &LopdfDocument, obj: &Object) -> Object {
    match obj {
        Object::Reference(id) => doc.get_object(*id).cloned().unwrap_or(Object::Null),
        other => other.clone(),
    }
}

fn numbers(doc: &LopdfDocument, obj: &Object) -> Vec<f32> {
    match resolve(doc, obj).as_array() {
        Ok(items) => items
            .iter()
            .filter_map(|o| resolve(doc, o).as_float().ok())
            .collect(),
        Err(_) => Vec::new(),
    }
}

fn points_from_numbers(nums: &[f32]) -> Vec<PdfPoint> {
    nums.chunks_exact(2)
        .map(|c| PdfPoint { x: c[0], y: c[1] })
        .collect()
}

fn rect_from_numbers(nums: &[f32]) -> Option<PdfRect> {
    if nums.len() < 4 {
        return None;
    }
    Some(PdfRect {
        x1: nums[0],
        y1: nums[1],
        x2: nums[2],
        y2: nums[3],
    })
}

fn decode_pdf_string(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        // UTF-16BE with BOM.
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        // Latin-1-ish fallback for PDFDocEncoding bytes >= 0x80.
        Err(_) => bytes.iter().map(|b| *b as char).collect(),
    }
}

/// Parse a default-appearance string like "/Helv 12 Tf 0 0 0 rg".
/// Returns (font_name, font_size, color).
fn parse_da(da: &str) -> (String, f32, Option<[f32; 3]>) {
    let mut font_name = "Helv".to_string();
    let mut font_size = 12.0f32;
    let mut color: Option<[f32; 3]> = None;
    let tokens: Vec<&str> = da.split_whitespace().collect();
    let mut i = 0;
    let mut pending_numbers: Vec<f32> = Vec::new();
    while i < tokens.len() {
        let tok = tokens[i];
        if let Some(name) = tok.strip_prefix('/') {
            font_name = name.to_string();
        } else if tok == "Tf" {
            if let Some(sz) = pending_numbers.last() {
                font_size = *sz;
            }
            pending_numbers.clear();
        } else if tok == "rg" || tok == "RG" {
            if pending_numbers.len() >= 3 {
                let n = pending_numbers.len();
                color = Some([
                    pending_numbers[n - 3],
                    pending_numbers[n - 2],
                    pending_numbers[n - 1],
                ]);
            }
            pending_numbers.clear();
        } else if tok == "g" || tok == "G" {
            if let Some(g) = pending_numbers.last() {
                color = Some([*g, *g, *g]);
            }
            pending_numbers.clear();
        } else if let Ok(v) = tok.parse::<f32>() {
            pending_numbers.push(v);
        } else {
            pending_numbers.clear();
        }
        i += 1;
    }
    (font_name, font_size, color)
}

fn parse_color(nums: &[f32]) -> Option<[f32; 3]> {
    match nums.len() {
        1 => Some([nums[0], nums[0], nums[0]]),
        3 => Some([nums[0], nums[1], nums[2]]),
        4 => {
            // CMYK -> RGB approximation.
            let (c, m, y, k) = (nums[0], nums[1], nums[2], nums[3]);
            Some([
                (1.0 - c) * (1.0 - k),
                (1.0 - m) * (1.0 - k),
                (1.0 - y) * (1.0 - k),
            ])
        }
        _ => None,
    }
}

/// All supported annotations on a page, in /Annots order. Malformed entries
/// and unsupported subtypes are skipped, never panicked on.
pub fn parse_page_annotations(doc: &PdfDoc, page_1based: u32) -> Vec<Annot> {
    let lop = &doc.doc;
    let Some(page_id) = doc.page_id(page_1based) else {
        return Vec::new();
    };
    let annots_obj = match document_dict(lop, page_id).and_then(|d| d.get(b"Annots")) {
        Ok(o) => resolve(lop, o),
        Err(_) => return Vec::new(),
    };
    let Ok(items) = annots_obj.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items.clone() {
        let resolved = resolve(lop, &item);
        let Ok(dict) = resolved.as_dict() else { continue };
        let subtype = dict
            .get(b"Subtype")
            .map(|o| resolve(lop, o))
            .and_then(|o| o.as_name().map(|n| n.to_vec()))
            .unwrap_or_default();
        let Some(kind) = kind_from_subtype(&subtype) else {
            continue;
        };
        let Some(rect) = dict
            .get(b"Rect")
            .map(|o| numbers(lop, o))
            .ok()
            .and_then(|n| rect_from_numbers(&n))
        else {
            continue;
        };
        let id = match &item {
            Object::Reference(id) => *id,
            _ => continue,
        };
        let opacity = dict
            .get(b"CA")
            .map(|o| resolve(lop, o).as_float().unwrap_or(1.0))
            .unwrap_or(1.0);
        let contents = dict
            .get(b"Contents")
            .map(|o| resolve(lop, o).as_str().map(decode_pdf_string))
            .ok()
            .and_then(|c| c.ok())
            .unwrap_or_default();
        let color = dict
            .get(b"C")
            .map(|o| parse_color(&numbers(lop, o)))
            .ok()
            .flatten();
        let (mut font_name, mut font_size, da_color) = dict
            .get(b"DA")
            .map(|o| {
                resolve(lop, o)
                    .as_str()
                    .map(|b| parse_da(&decode_pdf_string(b)))
                    .unwrap_or_else(|_| parse_da(""))
            })
            .unwrap_or_else(|_| parse_da(""));
        if font_name.is_empty() {
            font_name = "Helv".to_string();
        }
        if font_size <= 0.0 || !font_size.is_finite() {
            font_size = 12.0;
        }
        let quadpoints = dict
            .get(b"QuadPoints")
            .map(|o| points_from_numbers(&numbers(lop, o)))
            .unwrap_or_default();
        let vertices = dict
            .get(b"Vertices")
            .map(|o| points_from_numbers(&numbers(lop, o)))
            .unwrap_or_default();
        let ink_points = match dict.get(b"InkList") {
            Ok(o) => match resolve(lop, o).as_array() {
                Ok(strokes) => strokes
                    .iter()
                    .map(|s| points_from_numbers(&numbers(lop, s)))
                    .filter(|pts| !pts.is_empty())
                    .collect(),
                Err(_) => Vec::new(),
            },
            Err(_) => Vec::new(),
        };
        out.push(Annot {
            id,
            page_1based,
            kind,
            rect,
            color: color.or(da_color),
            opacity,
            contents,
            font_name,
            font_size,
            quadpoints,
            ink_points,
            vertices,
        });
    }
    out
}

fn expanded_contains(r: PdfRect, p: PdfPoint, tol: f32) -> bool {
    let (x1, x2) = (r.x1.min(r.x2) - tol, r.x1.max(r.x2) + tol);
    let (y1, y2) = (r.y1.min(r.y2) - tol, r.y1.max(r.y2) + tol);
    p.x >= x1 && p.x <= x2 && p.y >= y1 && p.y <= y2
}

fn bbox_of(points: &[PdfPoint]) -> Option<PdfRect> {
    let first = points.first()?;
    let mut r = PdfRect {
        x1: first.x,
        y1: first.y,
        x2: first.x,
        y2: first.y,
    };
    for p in points {
        r.x1 = r.x1.min(p.x);
        r.y1 = r.y1.min(p.y);
        r.x2 = r.x2.max(p.x);
        r.y2 = r.y2.max(p.y);
    }
    Some(r)
}

fn dist_point_segment(p: PdfPoint, a: PdfPoint, b: PdfPoint) -> f32 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len2 = dx * dx + dy * dy;
    let t = if len2 <= f32::EPSILON {
        0.0
    } else {
        (((p.x - a.x) * dx + (p.y - a.y) * dy) / len2).clamp(0.0, 1.0)
    };
    let (qx, qy) = (a.x + t * dx, a.y + t * dy);
    ((p.x - qx).powi(2) + (p.y - qy).powi(2)).sqrt()
}

/// Topmost (last in /Annots order) annotation hit by `p`, 4pt tolerance.
pub fn hit_test(annots: &[Annot], p: PdfPoint) -> Option<ObjectId> {
    const TOL: f32 = 4.0;
    for annot in annots.iter().rev() {
        let hit = match annot.kind {
            AnnotKind::Highlight
            | AnnotKind::Underline
            | AnnotKind::Strikeout
            | AnnotKind::Squiggly => {
                let in_quad = if annot.quadpoints.len() >= 4 && annot.quadpoints.len() % 4 == 0 {
                    annot
                        .quadpoints
                        .chunks_exact(4)
                        .any(|q| expanded_contains(bbox_of(q).unwrap_or(annot.rect), p, TOL))
                } else {
                    false
                };
                in_quad || expanded_contains(annot.rect, p, TOL)
            }
            AnnotKind::Ink => match bbox_of(
                &annot
                    .ink_points
                    .iter()
                    .flatten()
                    .copied()
                    .collect::<Vec<PdfPoint>>(),
            ) {
                // bbox check first (plan), with per-segment precision inside.
                Some(bb) if expanded_contains(bb, p, TOL) => {
                    annot.ink_points.iter().any(|stroke| {
                        stroke
                            .windows(2)
                            .any(|w| dist_point_segment(p, w[0], w[1]) <= TOL)
                            || stroke
                                .first()
                                .map(|s| (p.x - s.x).powi(2) + (p.y - s.y).powi(2) <= TOL * TOL)
                                .unwrap_or(false)
                    })
                }
                _ => false,
            },
            AnnotKind::Line => {
                let a = annot.vertices.first().copied();
                let b = annot.vertices.get(1).copied();
                match (a, b) {
                    (Some(a), Some(b)) => dist_point_segment(p, a, b) <= TOL,
                    _ => expanded_contains(annot.rect, p, TOL),
                }
            }
            _ => expanded_contains(annot.rect, p, TOL),
        };
        if hit {
            return Some(annot.id);
        }
    }
    None
}
