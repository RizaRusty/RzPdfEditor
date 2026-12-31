mod support;

use RzPdfEditor::pdf::annotate::{self, AnnotKind};
use RzPdfEditor::pdf::document::{self, PdfDoc};
use RzPdfEditor::pdf::geom::{self, PdfPoint, PdfRect, PointF};

fn open_support(pages: usize) -> PdfDoc {
    let path = support::write_temp_pdf(pages);
    document::open_plain(&path).unwrap()
}

fn approx(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

#[test]
fn parses_highlight_and_freetext() {
    let mut doc = open_support(1);
    support::add_highlight(
        &mut doc,
        1,
        PdfRect {
            x1: 50.0,
            y1: 700.0,
            x2: 200.0,
            y2: 720.0,
        },
        [1.0, 1.0, 0.0],
    );
    support::add_freetext(
        &mut doc,
        1,
        PdfRect {
            x1: 50.0,
            y1: 600.0,
            x2: 250.0,
            y2: 650.0,
        },
        "Hello",
    );
    let a = annotate::parse_page_annotations(&doc, 1);
    assert_eq!(a.len(), 2);
    let hl = a.iter().find(|x| x.kind == AnnotKind::Highlight).unwrap();
    assert_eq!(hl.color, Some([1.0, 1.0, 0.0]));
    let ft = a.iter().find(|x| x.kind == AnnotKind::FreeText).unwrap();
    assert_eq!(ft.contents, "Hello");
    assert_eq!(ft.font_size, 12.0);
}

#[test]
fn hit_test_returns_topmost() {
    let mut doc = open_support(1);
    support::add_highlight(
        &mut doc,
        1,
        PdfRect {
            x1: 50.0,
            y1: 700.0,
            x2: 200.0,
            y2: 720.0,
        },
        [1.0, 1.0, 0.0],
    );
    let top = support::add_highlight(
        &mut doc,
        1,
        PdfRect {
            x1: 80.0,
            y1: 705.0,
            x2: 220.0,
            y2: 725.0,
        },
        [0.0, 1.0, 0.0],
    );
    let a = annotate::parse_page_annotations(&doc, 1);
    let hit = annotate::hit_test(&a, PdfPoint { x: 100.0, y: 712.0 }).unwrap();
    assert_eq!(hit, top);
    assert_eq!(
        annotate::hit_test(&a, PdfPoint { x: 500.0, y: 100.0 }),
        None
    );
}

#[test]
fn screen_round_trip() {
    let m = PdfRect {
        x1: 0.0,
        y1: 0.0,
        x2: 595.0,
        y2: 842.0,
    };
    let s = geom::page_to_screen(
        PdfPoint { x: 100.0, y: 800.0 },
        m,
        2.0,
        PointF { x: 10.0, y: 20.0 },
    );
    let back = geom::screen_to_page((s.0, s.1), m, 2.0, PointF { x: 10.0, y: 20.0 });
    assert!(approx(back.x, 100.0) && approx(back.y, 800.0));
}
