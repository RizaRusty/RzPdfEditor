mod support;

use RzPdfEditor::pdf::annotate::{self, AnnotKind, NewAnnot};
use RzPdfEditor::pdf::document::{self, PdfDoc};
use RzPdfEditor::pdf::geom::{PdfPoint, PdfRect};

fn open_support(pages: usize) -> PdfDoc {
    let path = support::write_temp_pdf(pages);
    document::open_plain(&path).unwrap()
}

fn default_spec() -> NewAnnot {
    NewAnnot {
        page_1based: 1,
        kind: AnnotKind::FreeText,
        rect: PdfRect {
            x1: 50.0,
            y1: 600.0,
            x2: 250.0,
            y2: 650.0,
        },
        color: [0.0, 0.0, 0.0],
        opacity: 1.0,
        contents: String::new(),
        font_size: 12.0,
        quadpoints: vec![],
        ink_points: vec![],
        image_jpeg: None,
    }
}

#[test]
fn create_highlight_then_reparse_finds_it() {
    let mut doc = open_support(1);
    let id = annotate::create_annotation(
        &mut doc,
        NewAnnot {
            page_1based: 1,
            kind: AnnotKind::Highlight,
            rect: PdfRect {
                x1: 50.0,
                y1: 700.0,
                x2: 200.0,
                y2: 720.0,
            },
            color: [1.0, 1.0, 0.0],
            opacity: 0.5,
            contents: String::new(),
            font_size: 12.0,
            quadpoints: vec![],
            ink_points: vec![],
            image_jpeg: None,
        },
    )
    .unwrap();
    let a = annotate::parse_page_annotations(&doc, 1);
    assert_eq!(a.len(), 1);
    assert_eq!(a[0].id, id);
    assert!(a[0].opacity > 0.49 && a[0].opacity < 0.51);
    assert_eq!(a[0].color, Some([1.0, 1.0, 0.0]));
}

#[test]
fn create_freetext_gets_appearance_stream() {
    let mut doc = open_support(1);
    let mut spec = default_spec();
    spec.contents = "Meeting at 9".into();
    annotate::create_annotation(&mut doc, spec).unwrap();
    let a = annotate::parse_page_annotations(&doc, 1);
    assert_eq!(a.len(), 1);
    let obj = doc.doc.get_object(a[0].id).unwrap();
    assert!(obj.as_dict().unwrap().get(b"AP").is_ok()); // /AP present after create
    assert_eq!(a[0].contents, "Meeting at 9");
}

#[test]
fn created_stamp_embeds_image_xobject() {
    let mut doc = open_support(1);
    let img = support::tiny_jpeg(60, 30);
    let id = annotate::create_annotation(
        &mut doc,
        NewAnnot {
            page_1based: 1,
            kind: AnnotKind::Stamp,
            rect: PdfRect {
                x1: 100.0,
                y1: 700.0,
                x2: 220.0,
                y2: 760.0,
            },
            color: [0.0, 0.0, 0.0],
            opacity: 1.0,
            contents: String::new(),
            font_size: 12.0,
            quadpoints: vec![],
            ink_points: vec![],
            image_jpeg: Some(img.jpeg_bytes.clone()),
        },
    )
    .unwrap();
    // AP -> N stream dict -> Resources -> XObject must reference an image.
    let annot_obj = doc.doc.get_object(id).unwrap().clone();
    let dict = annot_obj.as_dict().unwrap();
    let ap = dict.get(b"AP").unwrap().clone();
    let ap_dict = match &ap {
        lopdf::Object::Dictionary(d) => d.clone(),
        lopdf::Object::Reference(r) => doc
            .doc
            .get_object(*r)
            .unwrap()
            .as_dict()
            .unwrap()
            .clone(),
        _ => panic!("AP is not a dict/ref"),
    };
    let n_ref = ap_dict.get(b"N").unwrap().as_reference().unwrap();
    let n_obj = doc.doc.get_object(n_ref).unwrap().clone();
    let stream = n_obj.as_stream().unwrap();
    let res_dict = match &stream.dict.get(b"Resources").unwrap().clone() {
        lopdf::Object::Dictionary(d) => d.clone(),
        lopdf::Object::Reference(r) => doc
            .doc
            .get_object(*r)
            .unwrap()
            .as_dict()
            .unwrap()
            .clone(),
        _ => panic!("Resources is not a dict/ref"),
    };
    let xobjects = res_dict.get(b"XObject").unwrap().clone();
    let xdict = match &xobjects {
        lopdf::Object::Dictionary(d) => d.clone(),
        lopdf::Object::Reference(r) => doc
            .doc
            .get_object(*r)
            .unwrap()
            .as_dict()
            .unwrap()
            .clone(),
        _ => panic!("XObject is not a dict/ref"),
    };
    assert!(xdict.get(b"Im0").is_ok(), "stamp AP must reference /Im0 image");
}

#[test]
fn created_highlight_actually_renders() {
    use std::sync::OnceLock;
    use pdfium_render::prelude::*;
    use RzPdfEditor::pdf::render::RenderSession;

    static PDFIUM: OnceLock<Pdfium> = OnceLock::new();
    let pdfium = PDFIUM.get_or_init(|| {
        Pdfium::new(
            Pdfium::bind_to_library(RzPdfEditor::pdfium_path()).expect("bind pdfium"),
        )
    });

    let mut doc = open_support(1);
    annotate::create_annotation(
        &mut doc,
        NewAnnot {
            kind: AnnotKind::Highlight,
            rect: RzPdfEditor::pdf::geom::PdfRect {
                x1: 100.0,
                y1: 700.0,
                x2: 300.0,
                y2: 730.0,
            },
            color: [1.0, 1.0, 0.0],
            opacity: 0.5,
            ..default_spec()
        },
    )
    .unwrap();
    let bytes = RzPdfEditor::pdf::document::save_to_bytes(&doc).unwrap();
    let mut session = RenderSession::open_from_bytes(pdfium, bytes).unwrap();
    // Rendered at 595px wide = 1pt per px; page height 842.
    let img = session.page_rgba(1, 595).unwrap();
    let px = |x: u32, y_from_top: u32| -> [u8; 4] {
        let i = ((y_from_top * img.width_px + x) * 4) as usize;
        [
            img.rgba[i],
            img.rgba[i + 1],
            img.rgba[i + 2],
            img.rgba[i + 3],
        ]
    };
    // Rect y 700..730pt from bottom => from top: 842-730=112 .. 142. Center ~127.
    let inside = px(200, 127);
    assert!(
        inside[0] > 200 && inside[1] > 200 && inside[2] < 200,
        "expected yellowish highlight pixel, got {inside:?}"
    );
    let outside = px(200, 300);
    assert!(
        outside[0] > 250 && outside[1] > 250 && outside[2] > 250,
        "expected white outside highlight, got {outside:?}"
    );
}

#[test]
fn create_ink_round_trips_points() {
    let mut doc = open_support(1);
    let pts = vec![
        PdfPoint { x: 60.0, y: 700.0 },
        PdfPoint { x: 120.0, y: 730.0 },
        PdfPoint { x: 180.0, y: 690.0 },
    ];
    annotate::create_annotation(
        &mut doc,
        NewAnnot {
            kind: AnnotKind::Ink,
            rect: PdfRect {
                x1: 60.0,
                y1: 690.0,
                x2: 180.0,
                y2: 730.0,
            },
            color: [1.0, 0.0, 0.0],
            ink_points: vec![pts.clone()],
            ..default_spec()
        },
    )
    .unwrap();
    let a = annotate::parse_page_annotations(&doc, 1);
    assert_eq!(a[0].kind, AnnotKind::Ink);
    assert_eq!(a[0].ink_points.len(), 1);
    assert_eq!(a[0].ink_points[0].len(), 3);
    assert_eq!(a[0].ink_points[0][1], pts[1]);
}
