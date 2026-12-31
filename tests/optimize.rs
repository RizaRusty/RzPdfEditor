mod support;

use RzPdfEditor::pdf::document::{self, PdfDoc};
use RzPdfEditor::pdf::optimize::{self, CompressOptions};
use RzPdfEditor::pdf::pages;

fn open_support(pages: usize) -> PdfDoc {
    let path = support::write_temp_pdf(pages);
    document::open_plain(&path).unwrap()
}

#[test]
fn compress_shrinks_noisy_image_document() {
    let mut doc = open_support(1);
    let img = support::noisy_jpeg(800, 600);
    pages::insert_image_pages(&mut doc, 1, &[img]).unwrap();
    assert_eq!(doc.page_count(), 2);
    let input_bytes = document::save_to_bytes(&doc).unwrap();
    let dest = std::env::temp_dir().join("rzp_compressed_test.pdf");
    let report = optimize::compress_pdf(
        &doc,
        &dest,
        CompressOptions {
            quality: 40,
            max_dimension_px: 200,
        },
    )
    .unwrap();
    assert!(report.images_recompressed >= 1, "{report:?}");
    let out_len = std::fs::metadata(&dest).unwrap().len() as usize;
    assert_eq!(report.output_bytes, out_len);
    assert!(
        out_len < input_bytes.len() / 2,
        "expected <50% of {}, got {out_len}",
        input_bytes.len()
    );
    let reopened = document::open_plain(&dest).unwrap();
    assert_eq!(reopened.page_count(), 2);
}

#[test]
fn compress_rejects_invalid_quality() {
    let doc = open_support(1);
    let dest = std::env::temp_dir().join("rzp_compressed_bad.pdf");
    let err = optimize::compress_pdf(
        &doc,
        &dest,
        CompressOptions {
            quality: 0,
            max_dimension_px: 1200,
        },
    )
    .unwrap_err();
    assert!(err.message().to_lowercase().contains("quality"), "{err:?}");
}

#[test]
fn compress_plain_document_still_works() {
    let doc = open_support(2);
    let dest = std::env::temp_dir().join("rzp_compressed_plain.pdf");
    let report = optimize::compress_pdf(
        &doc,
        &dest,
        CompressOptions {
            quality: 75,
            max_dimension_px: 1600,
        },
    )
    .unwrap();
    assert!(report.output_bytes > 0);
    assert_eq!(document::open_plain(&dest).unwrap().page_count(), 2);
}
