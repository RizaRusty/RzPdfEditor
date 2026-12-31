mod support;

use lopdf::ObjectId;
use RzPdfEditor::app::AppState;
use RzPdfEditor::pdf::annotate::{self, AnnotChange, AnnotKind, NewAnnot};
use RzPdfEditor::pdf::document::{self, PdfDoc};
use RzPdfEditor::pdf::geom::{PdfPoint, PdfRect};

fn open_support(pages: usize) -> PdfDoc {
    let path = support::write_temp_pdf(pages);
    document::open_plain(&path).unwrap()
}

fn create_highlight(doc: &mut PdfDoc) -> ObjectId {
    annotate::create_annotation(
        doc,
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
    .unwrap()
}

fn create_freetext(doc: &mut PdfDoc, text: &str) -> ObjectId {
    annotate::create_annotation(
        doc,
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
            contents: text.to_string(),
            font_size: 12.0,
            quadpoints: vec![],
            ink_points: vec![],
            image_jpeg: None,
        },
    )
    .unwrap()
}

#[test]
fn recolor_existing_highlight_round_trips() {
    let mut doc = open_support(1);
    let id = create_highlight(&mut doc);
    annotate::update_annotation(&mut doc, id, AnnotChange::SetColor([0.0, 1.0, 0.0])).unwrap();
    let a = annotate::parse_page_annotations(&doc, 1);
    assert_eq!(a[0].color, Some([0.0, 1.0, 0.0]));
}

#[test]
fn edit_freetext_contents_and_font() {
    let mut doc = open_support(1);
    let id = create_freetext(&mut doc, "old");
    annotate::update_annotation(&mut doc, id, AnnotChange::SetContents("new text".into()))
        .unwrap();
    annotate::update_annotation(
        &mut doc,
        id,
        AnnotChange::SetFont {
            name: "Helv".into(),
            size: 16.0,
        },
    )
    .unwrap();
    let a = annotate::parse_page_annotations(&doc, 1);
    assert_eq!(a[0].contents, "new text");
    assert_eq!(a[0].font_size, 16.0);
}

#[test]
fn delete_removes_from_page_annots() {
    let mut doc = open_support(1);
    let id = create_highlight(&mut doc);
    annotate::delete_annotation(&mut doc, id).unwrap();
    assert!(annotate::parse_page_annotations(&doc, 1).is_empty());
}

#[test]
fn move_rect_translates_quadpoints() {
    let mut doc = open_support(1);
    let id = create_highlight(&mut doc);
    annotate::update_annotation(
        &mut doc,
        id,
        AnnotChange::SetRect(PdfRect {
            x1: 150.0,
            y1: 650.0,
            x2: 300.0,
            y2: 670.0,
        }),
    )
    .unwrap();
    let a = annotate::parse_page_annotations(&doc, 1);
    assert_eq!(a[0].rect.x1, 150.0);
    assert_eq!(a[0].rect.y1, 650.0);
    assert!(a[0].quadpoints.iter().all(|p| p.x >= 150.0 && p.x <= 300.0));
    assert!(a[0].quadpoints.iter().all(|p| p.y >= 650.0 && p.y <= 670.0));
}

#[test]
fn undo_restores_deleted_and_created() {
    // AppState-level undo: create via state doc, snapshot, delete, undo -> back;
    // undo of a creation -> gone.
    let mut state = AppState::new_for_test();
    let path = support::write_temp_pdf(1);
    state.open_path(&path).unwrap();
    let id = {
        let doc = state.doc.as_mut().unwrap();
        create_highlight(doc)
    };
    state.refresh_annotations();
    // Undo entry for the creation (before=None), then a snapshot-delete entry.
    state.push_undo_create(1, id);
    state.push_undo_snapshot(id);
    {
        let doc = state.doc.as_mut().unwrap();
        annotate::delete_annotation(doc, id).unwrap();
    }
    state.refresh_annotations();
    assert!(state.annots.is_empty());
    state.undo().unwrap(); // restore deleted
    state.refresh_annotations();
    assert_eq!(state.annots.len(), 1);
    state.undo().unwrap(); // undo creation
    state.refresh_annotations();
    assert!(state.annots.is_empty());
    let _ = PdfPoint { x: 0.0, y: 0.0 };
}
