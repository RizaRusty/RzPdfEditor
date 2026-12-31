mod support;

use RzPdfEditor::pdf::document;
use RzPdfEditor::pdf::geom::PdfRect;

#[test]
fn open_generated_pdf_reports_pages_and_title() {
    let path = support::write_temp_pdf(3);
    let doc = document::open_plain(&path).unwrap();
    assert_eq!(doc.page_count(), 3);
    assert_eq!(
        doc.title(),
        path.file_name().unwrap().to_str().unwrap()
    );
    assert_eq!(
        doc.mediabox(1),
        PdfRect {
            x1: 0.0,
            y1: 0.0,
            x2: 595.0,
            y2: 842.0
        }
    );
}

#[test]
fn open_corrupt_file_is_a_user_error_not_a_panic() {
    let p = std::env::temp_dir().join("rzp_not_a_pdf.bin");
    std::fs::write(&p, b"not a pdf at all").unwrap();
    let err = document::open_plain(&p).unwrap_err();
    assert!(err.message().contains("open")); // plain-English, no unwrap/panic
}

#[test]
fn write_atomic_overwrites_and_preserves_on_bad_parent() {
    let dest = std::env::temp_dir().join("rzp_atomic_test.bin");
    std::fs::write(&dest, b"original").unwrap();
    document::write_atomic(&dest, b"new content").unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"new content");
    // Failure (parent does not exist) must not clobber anything.
    let bad = std::env::temp_dir().join("rzp_no_such_dir_xyz/file.bin");
    assert!(document::write_atomic(&bad, b"x").is_err());
    assert_eq!(std::fs::read(&dest).unwrap(), b"new content");
}

#[test]
fn save_full_round_trips_page_count() {
    let src = support::write_temp_pdf(2);
    let doc = document::open_plain(&src).unwrap();
    let out = std::env::temp_dir().join("rzp_roundtrip.pdf");
    document::save_full(&doc, &out).unwrap();
    assert_eq!(document::open_plain(&out).unwrap().page_count(), 2);
}
