mod support;

use std::sync::OnceLock;

use pdfium_render::prelude::*;
use RzPdfEditor::pdf::render::RenderSession;

fn test_pdfium() -> &'static Pdfium {
    static PDFIUM: OnceLock<Pdfium> = OnceLock::new();
    PDFIUM.get_or_init(|| {
        let path = RzPdfEditor::pdfium_path();
        let bindings = Pdfium::bind_to_library(&path)
            .unwrap_or_else(|e| panic!("bind pdfium at {}: {e}", path.display()));
        Pdfium::new(bindings)
    })
}

#[test]
fn renders_first_page_rgba_with_expected_size() {
    let pdfium = test_pdfium();
    let path = support::write_temp_pdf(2);
    let mut s = RenderSession::open_from_path(pdfium, &path).unwrap();
    let img = s.page_rgba(1, 248).unwrap(); // ~100 dpi A4 width
    assert_eq!(img.width_px, 248);
    assert!(img.height_px > 340 && img.height_px < 360); // A4 aspect
    assert_eq!(img.rgba.len(), (img.width_px * img.height_px * 4) as usize);
}

#[test]
fn oversized_request_is_clamped() {
    let pdfium = test_pdfium();
    let path = support::write_temp_pdf(1);
    let mut s = RenderSession::open_from_path(pdfium, &path).unwrap();
    let img = s.page_rgba(1, 100_000).unwrap();
    assert!(img.width_px <= 4096 && img.height_px <= 4096);
}

#[test]
fn renders_from_bytes() {
    let pdfium = test_pdfium();
    let bytes = support::make_pdf(1);
    let mut s = RenderSession::open_from_bytes(pdfium, bytes).unwrap();
    let img = s.thumbnail_rgba(1).unwrap();
    assert_eq!(img.width_px, 168);
    assert_eq!(img.rgba.len(), (img.width_px * img.height_px * 4) as usize);
}
