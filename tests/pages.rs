mod support;

use RzPdfEditor::pdf::document::{self, PdfDoc};
use RzPdfEditor::pdf::pages;

fn open_support(pages: usize) -> PdfDoc {
    let path = support::write_temp_pdf(pages);
    document::open_plain(&path).unwrap()
}

fn rotate_of(doc: &PdfDoc, page_1based: u32) -> i64 {
    let id = doc.page_id(page_1based).expect("page exists");
    doc.doc
        .get_dictionary(id)
        .and_then(|d| d.get(b"Rotate"))
        .and_then(|o| o.as_i64())
        .unwrap_or(0)
}

#[test]
fn insert_pdf_pages_inserts_in_order() {
    let mut doc = open_support(2);
    let src = support::make_pdf(3);
    let n = pages::insert_pdf_pages(&mut doc, 1, &src).unwrap();
    assert_eq!(n, 3);
    assert_eq!(doc.page_count(), 5);
    // Saved output must reopen with the same page count (flat tree is valid).
    let out = std::env::temp_dir().join("rzp_insert_roundtrip.pdf");
    document::save_full(&doc, &out).unwrap();
    assert_eq!(document::open_plain(&out).unwrap().page_count(), 5);
}

#[test]
fn delete_and_move_and_rotate() {
    let mut doc = open_support(3);
    pages::delete_page(&mut doc, 0).unwrap();
    assert_eq!(doc.page_count(), 2);
    pages::move_page(&mut doc, 0, 1).unwrap();
    assert_eq!(doc.page_count(), 2);
    pages::rotate_page(&mut doc, 0, 1).unwrap();
    assert_eq!(rotate_of(&doc, 1), 90);
}

#[test]
fn deleting_the_last_page_is_refused() {
    let mut doc = open_support(1);
    let err = pages::delete_page(&mut doc, 0).unwrap_err();
    assert!(err.message().contains("at least one page"), "{err:?}");
    assert_eq!(doc.page_count(), 1);
}

#[test]
fn image_becomes_a_page_with_image_sized_mediabox() {
    let mut doc = open_support(1);
    let img = support::tiny_jpeg(200, 100);
    pages::insert_image_pages(&mut doc, 1, &[img]).unwrap();
    let mb = doc.mediabox(2);
    assert!((mb.width() - 200.0).abs() < 1.0 && (mb.height() - 100.0).abs() < 1.0);
}

#[test]
fn extract_pages_writes_selected_pages() {
    let doc = open_support(4);
    let dest = std::env::temp_dir().join("rzp_extract_test.pdf");
    pages::extract_pages(&doc, &[2, 4], &dest).unwrap();
    let extracted = document::open_plain(&dest).unwrap();
    assert_eq!(extracted.page_count(), 2);
}

#[test]
fn insert_at_end_and_out_of_range_is_error() {
    let mut doc = open_support(1);
    let src = support::make_pdf(1);
    assert!(pages::insert_pdf_pages(&mut doc, 99, &src).is_err());
    let n = pages::insert_pdf_pages(&mut doc, 1, &src).unwrap();
    assert_eq!(n, 1);
    assert_eq!(doc.page_count(), 2);
}
