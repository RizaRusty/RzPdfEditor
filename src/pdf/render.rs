use std::path::Path;

use pdfium_render::prelude::*;

use crate::errors::UserError;

pub const MAX_RENDER_WIDTH_PX: u32 = 4096;
pub const MAX_RENDER_HEIGHT_PX: u32 = 4096;
pub const THUMBNAIL_WIDTH_PX: u32 = 168;

#[derive(Debug, Clone)]
pub struct RenderedPage {
    pub width_px: u32,
    pub height_px: u32,
    pub rgba: Vec<u8>,
}

/// A PDFium document opened for display. PDFium owns the byte buffer for
/// `open_from_bytes` (loaded via `load_pdf_from_byte_vec`), so the session
/// does not need to keep a second copy alive.
pub struct RenderSession<'a> {
    doc: PdfDocument<'a>,
}

impl<'a> RenderSession<'a> {
    pub fn open_from_path(pdfium: &'a Pdfium, path: &Path) -> Result<Self, UserError> {
        let doc = pdfium
            .load_pdf_from_file(path, None)
            .map_err(|e| UserError::open(format!("{} ({e})", path.display())))?;
        Ok(RenderSession { doc })
    }

    pub fn open_from_bytes(pdfium: &'a Pdfium, bytes: Vec<u8>) -> Result<Self, UserError> {
        let doc = pdfium
            .load_pdf_from_byte_vec(bytes, None)
            .map_err(|e| UserError::open(format!("document bytes ({e})")))?;
        Ok(RenderSession { doc })
    }

    pub fn page_count(&self) -> u16 {
        self.doc.pages().len().try_into().unwrap_or(u16::MAX)
    }

    pub fn page_rgba(
        &mut self,
        page_1based: u32,
        target_width_px: u32,
    ) -> Result<RenderedPage, UserError> {
        self.render_width(page_1based, target_width_px)
    }

    pub fn thumbnail_rgba(&mut self, page_1based: u32) -> Result<RenderedPage, UserError> {
        self.render_width(page_1based, THUMBNAIL_WIDTH_PX)
    }

    fn render_width(
        &mut self,
        page_1based: u32,
        target_width_px: u32,
    ) -> Result<RenderedPage, UserError> {
        if page_1based == 0 {
            return Err(UserError::open("page 0 does not exist (pages are 1-based)"));
        }
        let index = (page_1based - 1) as PdfPageIndex;
        let page = self
            .doc
            .pages()
            .get(index)
            .map_err(|e| UserError::open(format!("page {page_1based} ({e})")))?;

        let width = target_width_px.clamp(1, MAX_RENDER_WIDTH_PX) as Pixels;
        let config = PdfRenderConfig::new()
            .set_target_width(width)
            .set_maximum_width(MAX_RENDER_WIDTH_PX as Pixels)
            .set_maximum_height(MAX_RENDER_HEIGHT_PX as Pixels);

        let bitmap = page
            .render_with_config(&config)
            .map_err(|e| UserError::open(format!("render page {page_1based} ({e})")))?;

        let width_px = bitmap.width().max(0) as u32;
        let height_px = bitmap.height().max(0) as u32;
        let raw = bitmap.as_rgba_bytes();
        let rgba = normalize_to_rgba(raw, width_px, height_px);
        Ok(RenderedPage {
            width_px,
            height_px,
            rgba,
        })
    }
}

/// `as_rgba_bytes` already normalizes BGRA/BGR, but Gray bitmaps come back
/// as single-channel bytes; expand those (and any 3-channel surprise) to RGBA.
fn normalize_to_rgba(raw: Vec<u8>, width_px: u32, height_px: u32) -> Vec<u8> {
    let px = width_px as usize * height_px as usize;
    if raw.len() == px * 4 || px == 0 {
        return raw;
    }
    if raw.len() == px {
        let mut out = Vec::with_capacity(px * 4);
        for g in raw {
            out.extend_from_slice(&[g, g, g, 255]);
        }
        return out;
    }
    if raw.len() == px * 3 {
        let mut out = Vec::with_capacity(px * 4);
        for c in raw.chunks_exact(3) {
            out.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
        return out;
    }
    // Unknown layout: pad/truncate to the expected RGBA size rather than
    // handing the UI a buffer its size cannot match.
    let mut out = raw;
    out.resize(px * 4, 255);
    out
}
