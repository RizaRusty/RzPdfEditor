use std::path::Path;

use pdfium_render::prelude::Pdfium;

use std::io::Cursor;

use crate::errors::UserError;
use crate::pdf::document::{self, PdfDoc, SignState};
use crate::pdf::images::ImageData;
use crate::pdf::annotate::{Annot, NewAnnot, parse_page_annotations};
use crate::pdf::geom::{PdfPoint, PdfRect};
use crate::pdf::render::{RenderedPage, RenderSession};
use lopdf::ObjectId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmAction {
    DeletePage,
    SaveUnprotectedAs,
    SaveSignedCopyAs,
    CloseDocument,
    CompressSigned,
    CompressProtected,
}

pub fn is_openable_file(path: &Path) -> bool {
    match path.extension().map(|e| e.to_string_lossy().to_lowercase()) {
        Some(ext) => matches!(
            ext.as_str(),
            "pdf" | "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp"
        ),
        None => false,
    }
}

/// First dropped/opened file we know how to handle (PDF or image).
pub fn first_openable_dropped_file(paths: &[std::path::PathBuf]) -> Option<std::path::PathBuf> {
    paths.iter().find(|p| is_openable_file(p)).cloned()
}

/// Whether a drag transfer advertises file paths. Used for the hover
/// (can-drop) decision, where materializing the path list can fail on
/// some platforms — checking the advertised format only is reliable.
pub fn transfer_has_files(data: &slint::DataTransfer) -> bool {
    data.has_file_paths()
}

/// Materialize dropped file paths; falls back to plain-text lines for
/// platforms/sources that only provide the path list as text.
pub fn transfer_file_paths(data: &slint::DataTransfer) -> Vec<std::path::PathBuf> {
    if let Ok(paths) = data.file_paths() {
        return paths.map(|p| p.to_path_buf()).collect();
    }
    if let Ok(text) = data.plain_text() {
        return text
            .lines()
            .map(|l| l.trim().trim_matches('"'))
            .filter(|l| !l.is_empty())
            .map(std::path::PathBuf::from)
            .collect();
    }
    Vec::new()
}

/// Decode an image file (png/jpeg/...) to JPEG bytes + dimensions at 96 dpi.
pub fn decode_image_file(path: &Path) -> Result<ImageData, UserError> {
    let img = image::open(path).map_err(|e| UserError::open(format!("{} ({e})", path.display())))?;
    let (width_px, height_px) = (img.width(), img.height());
    let mut jpeg_bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut jpeg_bytes), image::ImageFormat::Jpeg)
        .map_err(|e| UserError::open(format!("encode {} ({e})", path.display())))?;
    Ok(ImageData {
        jpeg_bytes,
        width_px,
        height_px,
        dpi: 96,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Select,
    Pan,
    Highlight,
    Underline,
    Strikeout,
    Squiggly,
    Note,
    TextBox,
    Ink,
    Square,
    Line,
    StampImage,
    SignPlace,
}

impl Tool {
    pub fn is_creation(self) -> bool {
        !matches!(self, Tool::Select | Tool::Pan)
    }
}

#[derive(Debug, Clone)]
pub struct DragState {
    pub start: PdfPoint,
    pub current: PdfPoint,
    pub ink_points: Vec<PdfPoint>,
}

#[derive(Debug, Clone, Copy)]
pub enum PendingText {
    Note { point: PdfPoint },
    TextBox { rect: PdfRect },
    EditAnnot { id: ObjectId },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelMode {
    Move,
    ResizeNW,
    ResizeNE,
    ResizeSW,
    ResizeSE,
    ResizeN,
    ResizeS,
    ResizeE,
    ResizeW,
}

#[derive(Debug, Clone)]
pub struct SelDrag {
    pub annot_id: ObjectId,
    pub orig: crate::pdf::annotate::Annot,
    pub start: PdfPoint,
    pub current: PdfPoint,
    pub mode: SelMode,
}

pub struct SelectDown {
    pub started: bool,
    pub double_click: Option<ObjectId>,
}

#[derive(Debug, Clone)]
pub struct UndoEntry {
    pub page_1based: u32,
    pub annot_id: ObjectId,
    pub before: Option<crate::pdf::annotate::AnnotSnapshot>,
}

#[derive(Debug, Clone)]
pub enum GestureOutcome {
    None,
    Create(NewAnnot),
    PromptNote(PdfPoint),
    PromptTextBox(PdfRect),
    Stamp(PdfRect),
    SignRect(PdfRect),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FitMode {
    None,
    FitPage,
    FitWidth,
}

/// Application state owned by `main.rs` (plan Task 4 interface).
/// `pdfium` is borrowed from `main` where the single `Pdfium` instance lives.
pub struct AppState<'a> {
    pub pdfium: &'a Pdfium,
    pub doc: Option<PdfDoc>,
    pub render: Option<RenderSession<'a>>,
    pub page_1based: u32,
    pub zoom: f32,
    pub tool: Tool,
    pub doc_version_seen: u64,
    pub fit_mode: FitMode,
    pub pan_x: f32,
    pub pan_y: f32,
    pub wrong_password_attempts: u32,
    pub pending_confirm: Option<ConfirmAction>,
    pub annots: Vec<Annot>,
    pub annots_page: u32,
    pub annots_version: u64,
    pub selected: Option<ObjectId>,
    pub drag: Option<DragState>,
    pub pending_text: Option<PendingText>,
    pub last_page: Option<RenderedPage>,
    pub last_rendered_width_px: u32,
    pub last_rendered_height_px: u32,
    pub scan_devices: Vec<crate::scanner::ScannerDevice>,
    pub pending_open_path: Option<std::path::PathBuf>,
    pub pending_sign_rect: Option<PdfRect>,
    pub pending_cert_path: Option<std::path::PathBuf>,
    pub undo_stack: Vec<UndoEntry>,
    pub sel_drag: Option<SelDrag>,
    pub last_click: Option<(std::time::Instant, PdfPoint, ObjectId)>,
}

impl<'a> AppState<'a> {
    pub fn new(pdfium: &'a Pdfium) -> Self {
        AppState {
            pdfium,
            doc: None,
            render: None,
            page_1based: 1,
            zoom: 1.0,
            tool: Tool::Select,
            doc_version_seen: 0,
            fit_mode: FitMode::None,
            pan_x: 0.0,
            pan_y: 0.0,
            wrong_password_attempts: 0,
            pending_confirm: None,
            annots: Vec::new(),
            annots_page: 0,
            annots_version: 0,
            selected: None,
            drag: None,
            pending_text: None,
            last_page: None,
            last_rendered_width_px: 0,
            last_rendered_height_px: 0,
            scan_devices: Vec::new(),
            pending_open_path: None,
            pending_sign_rect: None,
            pending_cert_path: None,
            undo_stack: Vec::new(),
            sel_drag: None,
            last_click: None,
        }
    }

    #[cfg(any(test, debug_assertions))]
    pub fn new_for_test() -> Self {
        let pdfium: &'static Pdfium = Box::leak(Box::new(
            Pdfium::new(
                Pdfium::bind_to_library(crate::pdfium_path())
                    .expect("bind pdfium for test AppState"),
            ),
        ));
        AppState::new(pdfium)
    }

    pub fn has_document(&self) -> bool {
        self.doc.is_some()
    }

    pub fn close_document(&mut self) {
        self.doc = None;
        self.render = None;
        self.page_1based = 1;
        self.selected = None;
        self.sel_drag = None;
        self.drag = None;
        self.annots.clear();
        self.annots_page = 0;
        self.annots_version = 0;
        self.pending_confirm = None;
        self.pending_text = None;
        self.pending_sign_rect = None;
        self.last_page = None;
        self.last_rendered_width_px = 0;
        self.last_rendered_height_px = 0;
    }

    /// Create a blank one-page document in memory if none is open (used by
    /// Scan IN with no document open, so scanned pages have somewhere to go).
    pub fn ensure_document(&mut self) {
        if self.doc.is_some() {
            return;
        }
        use lopdf::{Dictionary, Object};
        let mut lop = lopdf::Document::new();
        lop.version = "1.4".to_string();
        let mut pages = Dictionary::new();
        pages.set(b"Type".to_vec(), Object::Name(b"Pages".to_vec()));
        pages.set(b"Kids".to_vec(), Object::Array(vec![]));
        pages.set(b"Count".to_vec(), Object::Integer(0));
        let pages_id = lop.add_object(Object::Dictionary(pages));
        let mut catalog = Dictionary::new();
        catalog.set(b"Type".to_vec(), Object::Name(b"Catalog".to_vec()));
        catalog.set(b"Pages".to_vec(), Object::Reference(pages_id));
        let catalog_id = lop.add_object(Object::Dictionary(catalog));
        lop.trailer
            .set(b"Root".to_vec(), Object::Reference(catalog_id));
        let mut page = Dictionary::new();
        page.set(b"Type".to_vec(), Object::Name(b"Page".to_vec()));
        page.set(b"Parent".to_vec(), Object::Reference(pages_id));
        page.set(
            b"MediaBox".to_vec(),
            Object::Array(vec![
                Object::Integer(0),
                Object::Integer(0),
                Object::Integer(595),
                Object::Integer(842),
            ]),
        );
        page.set(b"Resources".to_vec(), Object::Dictionary(Dictionary::new()));
        let page_id = lop.add_object(Object::Dictionary(page));
        if let Ok(pages_dict) = lop.get_dictionary_mut(pages_id) {
            pages_dict.set(
                b"Kids".to_vec(),
                Object::Array(vec![Object::Reference(page_id)]),
            );
            pages_dict.set(b"Count".to_vec(), Object::Integer(1));
        }
        self.doc = Some(PdfDoc {
            path: None,
            doc: lop,
            version: 0,
            signed: crate::pdf::document::SignState::Unsigned,
            encryption: crate::pdf::document::EncryptionState::None,
            dirty: false,
        });
        self.page_1based = 1;
        self.annots_page = 0;
        self.annots_version = 0;
    }

    /// Record a wrong password attempt; returns false when the prompt
    /// should give up (3 attempts).
    pub fn note_wrong_password(&mut self) -> bool {
        self.wrong_password_attempts += 1;
        self.wrong_password_attempts < 3
    }

    pub fn set_document(&mut self, mut doc: PdfDoc) -> Result<(), UserError> {
        let bytes = document::save_to_bytes(&doc)?;
        doc.signed = crate::pdf::sign::detect_signatures(&bytes);
        let pdfium = self.pdfium;
        let render = RenderSession::open_from_bytes(pdfium, bytes)?;
        self.page_1based = 1;
        self.fit_mode = FitMode::None;
        self.zoom = 1.0;
        self.doc_version_seen = doc.version;
        self.annots = Vec::new();
        self.annots_page = 0;
        self.annots_version = 0;
        self.selected = None;
        self.sel_drag = None;
        self.drag = None;
        self.pending_text = None;
        self.undo_stack.clear();
        self.last_page = None;
        self.doc = Some(doc);
        self.render = Some(render);
        Ok(())
    }

    pub fn open_path(&mut self, path: &Path) -> Result<(), UserError> {
        use crate::pdf::protect::{OpenOutcome, try_open};
        match try_open(path, None)? {
            OpenOutcome::Plain(doc) => self.set_document(doc),
            OpenOutcome::NeedsUserPassword { .. } => Err(UserError::PasswordRequired),
        }
    }

    pub fn set_page(&mut self, page_1based: u32) {
        let Some(doc) = &self.doc else { return };
        let count = doc.page_count() as u32;
        if count == 0 {
            return;
        }
        self.page_1based = page_1based.clamp(1, count);
    }

    pub fn next_page(&mut self) {
        self.set_page(self.page_1based.saturating_add(1));
    }

    pub fn prev_page(&mut self) {
        self.set_page(self.page_1based.saturating_sub(1));
    }

    pub fn set_zoom(&mut self, zoom: f32) {
        self.zoom = zoom.clamp(0.1, 8.0);
        self.fit_mode = FitMode::None;
    }

    /// Pixel width to render the current page at: mediabox width at 96 dpi × zoom.
    pub fn current_target_width(&self) -> u32 {
        let Some(doc) = &self.doc else { return 1 };
        let w = doc.mediabox(self.page_1based).width() * (96.0 / 72.0) * self.zoom;
        (w.round() as i64).clamp(1, 4096) as u32
    }

    pub fn render_current_page(&mut self) -> Result<Option<RenderedPage>, UserError> {
        if self.render.is_none() {
            return Ok(None);
        }
        let width = self.current_target_width();
        let page = self.page_1based;
        let render = self.render.as_mut().expect("checked above");
        let img = render.page_rgba(page, width)?;
        Ok(Some(img))
    }

    pub fn refresh_annotations(&mut self) {
        self.annots_page = self.page_1based;
        self.annots_version = self.doc.as_ref().map(|d| d.version).unwrap_or(0);
        self.annots = match &self.doc {
            Some(doc) => parse_page_annotations(doc, self.page_1based),
            None => Vec::new(),
        };
        if let Some(sel) = self.selected {
            if !self.annots.iter().any(|a| a.id == sel) {
                self.selected = None;
            }
        }
    }

    /// Re-render from the mutated in-memory document and re-parse annotations.
    pub fn refresh_render(&mut self) -> Result<(), UserError> {
        self.refresh_render_from_doc()?;
        self.refresh_annotations();
        Ok(())
    }

    pub fn screen_to_page_point(&self, x: f32, y: f32) -> Option<PdfPoint> {
        let doc = self.doc.as_ref()?;
        if self.last_rendered_width_px == 0 || self.last_rendered_height_px == 0 {
            return None;
        }
        let mb = doc.mediabox(self.page_1based);
        if mb.width() <= 0.0 || mb.height() <= 0.0 {
            return None;
        }
        Some(PdfPoint {
            x: mb.x1 + x * mb.width() / self.last_rendered_width_px as f32,
            y: mb.y2 - y * mb.height() / self.last_rendered_height_px as f32,
        })
    }

    pub fn page_to_screen_px(&self, p: PdfPoint) -> Option<(f32, f32)> {
        let doc = self.doc.as_ref()?;
        if self.last_rendered_width_px == 0 || self.last_rendered_height_px == 0 {
            return None;
        }
        let mb = doc.mediabox(self.page_1based);
        if mb.width() <= 0.0 || mb.height() <= 0.0 {
            return None;
        }
        Some((
            (p.x - mb.x1) * self.last_rendered_width_px as f32 / mb.width(),
            (mb.y2 - p.y) * self.last_rendered_height_px as f32 / mb.height(),
        ))
    }

    pub fn begin_drag(&mut self, pt: PdfPoint) {
        if self.doc.is_none() || self.edits_locked() || !self.tool.is_creation() {
            self.drag = None;
            return;
        }
        self.drag = Some(DragState {
            start: pt,
            current: pt,
            ink_points: vec![pt],
        });
    }

    pub fn update_drag(&mut self, pt: PdfPoint) {
        if let Some(drag) = &mut self.drag {
            drag.current = pt;
            if self.tool == Tool::Ink {
                let far_enough = drag
                    .ink_points
                    .last()
                    .map(|last| (pt.x - last.x).powi(2) + (pt.y - last.y).powi(2) > 2.25)
                    .unwrap_or(true);
                if far_enough {
                    drag.ink_points.push(pt);
                }
            }
        }
    }

    pub fn finish_drag(&mut self) -> GestureOutcome {
        let Some(drag) = self.drag.take() else {
            return GestureOutcome::None;
        };
        let rect = PdfRect {
            x1: drag.start.x.min(drag.current.x),
            y1: drag.start.y.min(drag.current.y),
            x2: drag.start.x.max(drag.current.x),
            y2: drag.start.y.max(drag.current.y),
        };
        let tiny = rect.width() < 2.0 && rect.height() < 2.0;
        let base = |kind, color: [f32; 3], opacity: f32| NewAnnot {
            page_1based: self.page_1based,
            kind,
            rect,
            color,
            opacity,
            contents: String::new(),
            font_size: 12.0,
            quadpoints: vec![],
            ink_points: vec![],
            image_jpeg: None,
        };
        match self.tool {
            Tool::Note => GestureOutcome::PromptNote(drag.start),
            Tool::TextBox => {
                if tiny {
                    GestureOutcome::None
                } else {
                    GestureOutcome::PromptTextBox(rect)
                }
            }
            Tool::StampImage => {
                if tiny {
                    GestureOutcome::None
                } else {
                    GestureOutcome::Stamp(rect)
                }
            }
            Tool::Highlight | Tool::Underline | Tool::Strikeout | Tool::Squiggly => {
                if tiny {
                    return GestureOutcome::None;
                }
                let kind = match self.tool {
                    Tool::Highlight => crate::pdf::annotate::AnnotKind::Highlight,
                    Tool::Underline => crate::pdf::annotate::AnnotKind::Underline,
                    Tool::Strikeout => crate::pdf::annotate::AnnotKind::Strikeout,
                    _ => crate::pdf::annotate::AnnotKind::Squiggly,
                };
                let (color, opacity) = if self.tool == Tool::Highlight {
                    ([1.0, 1.0, 0.0], 0.5)
                } else {
                    ([1.0, 0.0, 0.0], 1.0)
                };
                GestureOutcome::Create(base(kind, color, opacity))
            }
            Tool::Ink => {
                if drag.ink_points.len() < 2 {
                    return GestureOutcome::None;
                }
                let mut spec = base(crate::pdf::annotate::AnnotKind::Ink, [0.0, 0.0, 0.0], 1.0);
                let xs = drag.ink_points.iter().map(|p| p.x);
                let ys = drag.ink_points.iter().map(|p| p.y);
                spec.rect = PdfRect {
                    x1: xs.clone().fold(f32::INFINITY, f32::min),
                    y1: ys.clone().fold(f32::INFINITY, f32::min),
                    x2: xs.fold(f32::NEG_INFINITY, f32::max),
                    y2: ys.fold(f32::NEG_INFINITY, f32::max),
                };
                spec.ink_points = vec![drag.ink_points];
                GestureOutcome::Create(spec)
            }
            Tool::Square => {
                if tiny {
                    GestureOutcome::None
                } else {
                    GestureOutcome::Create(base(
                        crate::pdf::annotate::AnnotKind::Square,
                        [1.0, 0.0, 0.0],
                        1.0,
                    ))
                }
            }
            Tool::Line => {
                if rect.width() < 1.0 && rect.height() < 1.0 {
                    GestureOutcome::None
                } else {
                    let mut spec = base(crate::pdf::annotate::AnnotKind::Line, [1.0, 0.0, 0.0], 1.0);
                    spec.quadpoints = vec![drag.start, drag.current];
                    GestureOutcome::Create(spec)
                }
            }
            Tool::SignPlace => {
                if tiny {
                    GestureOutcome::None
                } else {
                    GestureOutcome::SignRect(rect)
                }
            }
            Tool::Select | Tool::Pan => GestureOutcome::None,
        }
    }

    /// Draw the selection outline + handles of the selected annotation onto
    /// a baseline page image.
    pub fn with_selection_outline(&self, base: RenderedPage) -> RenderedPage {
        let mut img = base;
        let Some(sel_id) = self.selected else {
            return img;
        };
        let Some(annot) = self.annots.iter().find(|a| a.id == sel_id) else {
            return img;
        };
        let rect = annot.rect.normalized();
        if let (Some(a), Some(b)) = (
            self.page_to_screen_px(PdfPoint { x: rect.x1, y: rect.y1 }),
            self.page_to_screen_px(PdfPoint { x: rect.x2, y: rect.y2 }),
        ) {
            let srect = (a.0.min(b.0), b.1.min(a.1), a.0.max(b.0), b.1.max(a.1));
            stroke_rect_px(&mut img, srect, [47, 111, 237], 1.0, 2);
            for (_, hp) in Self::sel_handles(rect) {
                if let Some((hx, hy)) = self.page_to_screen_px(hp) {
                    fill_rect_px(&mut img, (hx - 4.0, hy - 4.0, hx + 4.0, hy + 4.0), [47, 111, 237], 1.0);
                }
            }
        }
        img
    }

    /// Composite a simple preview of the active drag onto the baseline page.
    pub fn build_preview(&self) -> Option<RenderedPage> {
        let mut img = self.last_page.clone()?;
        if let Some(sd) = &self.sel_drag {
            let rect = Self::sel_current_rect(sd);
            if let (Some(a), Some(b)) = (
                self.page_to_screen_px(PdfPoint { x: rect.x1, y: rect.y1 }),
                self.page_to_screen_px(PdfPoint { x: rect.x2, y: rect.y2 }),
            ) {
                // page_to_screen_px returns (x, y_from_top) per corner:
                // y1 is bottom (larger screen y), y2 is top (smaller screen y).
                let srect = (a.0.min(b.0), b.1.min(a.1), a.0.max(b.0), b.1.max(a.1));
                stroke_rect_px(&mut img, srect, [47, 111, 237], 1.0, 2);
                for (_, hp) in Self::sel_handles(rect) {
                    if let Some((hx, hy)) = self.page_to_screen_px(hp) {
                        fill_rect_px(
                            &mut img,
                            (hx - 4.0, hy - 4.0, hx + 4.0, hy + 4.0),
                            [47, 111, 237],
                            1.0,
                        );
                    }
                }
            }
            return Some(img);
        }
        let drag = self.drag.as_ref()?;
        let start = self.page_to_screen_px(drag.start)?;
        let current = self.page_to_screen_px(drag.current)?;
        let srect = (
            start.0.min(current.0),
            start.1.min(current.1),
            start.0.max(current.0),
            start.1.max(current.1),
        );
        match self.tool {
            Tool::Highlight => fill_rect_px(&mut img, srect, [255, 235, 0], 0.5),
            Tool::Underline => draw_line_px(&mut img, (srect.0, srect.3), (srect.2, srect.3), [255, 0, 0], 2),
            Tool::Strikeout => {
                let y = (srect.1 + srect.3) / 2.0;
                draw_line_px(&mut img, (srect.0, y), (srect.2, y), [255, 0, 0], 2);
            }
            Tool::Squiggly => draw_line_px(&mut img, (srect.0, srect.3), (srect.2, srect.3), [255, 0, 0], 2),
            Tool::TextBox => stroke_rect_px(&mut img, srect, [0, 0, 0], 0.9, 2),
            Tool::Square => stroke_rect_px(&mut img, srect, [255, 0, 0], 1.0, 2),
            Tool::Line => draw_line_px(&mut img, start, current, [255, 0, 0], 2),
            Tool::StampImage | Tool::SignPlace => {
                stroke_rect_px(&mut img, srect, [47, 111, 237], 1.0, 2)
            }
            Tool::Ink => {
                let pts: Vec<(f32, f32)> = drag
                    .ink_points
                    .iter()
                    .filter_map(|p| self.page_to_screen_px(*p))
                    .collect();
                for w in pts.windows(2) {
                    draw_line_px(&mut img, w[0], w[1], [0, 0, 0], 2);
                }
            }
            Tool::Note | Tool::Select | Tool::Pan => {}
        }
        Some(img)
    }

    pub fn push_undo_create(&mut self, page_1based: u32, annot_id: ObjectId) {
        self.undo_stack.push(UndoEntry {
            page_1based,
            annot_id,
            before: None,
        });
    }

    pub fn push_undo_snapshot(&mut self, annot_id: ObjectId) {
        let Some(doc) = &self.doc else { return };
        let Some(annot) = crate::pdf::annotate::annot_by_id(doc, annot_id) else {
            return;
        };
        if let Some(snap) = crate::pdf::annotate::snapshot_annotation(doc, annot_id) {
            self.undo_stack.push(UndoEntry {
                page_1based: annot.page_1based,
                annot_id,
                before: Some(snap),
            });
        }
    }

    pub fn undo(&mut self) -> Result<(), UserError> {
        let Some(entry) = self.undo_stack.pop() else {
            return Ok(());
        };
        let result = match (&mut self.doc, &entry.before) {
            (Some(doc), None) => crate::pdf::annotate::delete_annotation(doc, entry.annot_id),
            (Some(doc), Some(snap)) => {
                crate::pdf::annotate::restore_snapshot(doc, entry.annot_id, snap);
                Ok(())
            }
            (None, _) => Ok(()),
        };
        if self.selected == Some(entry.annot_id) && entry.before.is_none() {
            self.selected = None;
        }
        self.set_page(entry.page_1based);
        result?;
        self.refresh_render()
    }

    /// Apply an annotation change with an undo snapshot taken first.
    pub fn apply_change(
        &mut self,
        annot_id: ObjectId,
        change: crate::pdf::annotate::AnnotChange,
    ) -> Result<(), UserError> {
        self.push_undo_snapshot(annot_id);
        let doc = self.doc.as_mut().ok_or_else(|| UserError::io("no document open"))?;
        crate::pdf::annotate::update_annotation(doc, annot_id, change)?;
        self.refresh_render()
    }

    pub fn delete_selected(&mut self) -> Result<(), UserError> {
        let Some(id) = self.selected else {
            return Ok(());
        };
        if self.edits_locked() {
            return Ok(());
        }
        self.push_undo_snapshot(id);
        let doc = self.doc.as_mut().ok_or_else(|| UserError::io("no document open"))?;
        crate::pdf::annotate::delete_annotation(doc, id)?;
        self.selected = None;
        self.refresh_render()
    }

    fn sel_handles(rect: PdfRect) -> Vec<(SelMode, PdfPoint)> {
        let r = rect.normalized();
        let cx = (r.x1 + r.x2) / 2.0;
        let cy = (r.y1 + r.y2) / 2.0;
        vec![
            (SelMode::ResizeNW, PdfPoint { x: r.x1, y: r.y2 }),
            (SelMode::ResizeN, PdfPoint { x: cx, y: r.y2 }),
            (SelMode::ResizeNE, PdfPoint { x: r.x2, y: r.y2 }),
            (SelMode::ResizeE, PdfPoint { x: r.x2, y: cy }),
            (SelMode::ResizeSE, PdfPoint { x: r.x2, y: r.y1 }),
            (SelMode::ResizeS, PdfPoint { x: cx, y: r.y1 }),
            (SelMode::ResizeSW, PdfPoint { x: r.x1, y: r.y1 }),
            (SelMode::ResizeW, PdfPoint { x: r.x1, y: cy }),
        ]
    }

    pub fn begin_select_drag(&mut self, pt: PdfPoint) -> SelectDown {
        let mut out = SelectDown {
            started: false,
            double_click: None,
        };
        if self.doc.is_none() || self.edits_locked() {
            return out;
        }
        let tol_pt = if self.last_rendered_width_px > 0 {
            match self.doc.as_ref().map(|d| d.mediabox(self.page_1based).width()) {
                Some(w) if w > 0.0 => 6.0 * w / self.last_rendered_width_px as f32,
                _ => 4.0,
            }
        } else {
            4.0
        };
        // Handles of the currently selected annotation win over hit-testing.
        if let Some(sel_id) = self.selected {
            if let Some(annot) = self.annots.iter().find(|a| a.id == sel_id).cloned() {
                for (mode, hp) in Self::sel_handles(annot.rect) {
                    if (pt.x - hp.x).abs() <= tol_pt && (pt.y - hp.y).abs() <= tol_pt {
                        self.sel_drag = Some(SelDrag {
                            annot_id: sel_id,
                            orig: annot,
                            start: pt,
                            current: pt,
                            mode,
                        });
                        out.started = true;
                        return out;
                    }
                }
            }
        }
        match crate::pdf::annotate::hit_test(&self.annots, pt) {
            Some(id) => {
                let Some(annot) = self.annots.iter().find(|a| a.id == id).cloned() else {
                    return out;
                };
                // Double-click detection for text annotations.
                let now = std::time::Instant::now();
                if let Some((t, prev_pt, prev_id)) = self.last_click {
                    let near = (pt.x - prev_pt.x).powi(2) + (pt.y - prev_pt.y).powi(2) <= 144.0;
                    if prev_id == id
                        && near
                        && now.duration_since(t) < std::time::Duration::from_millis(450)
                        && matches!(
                            annot.kind,
                            crate::pdf::annotate::AnnotKind::FreeText
                                | crate::pdf::annotate::AnnotKind::TextNote
                        )
                    {
                        out.double_click = Some(id);
                    }
                }
                self.last_click = Some((now, pt, id));
                self.selected = Some(id);
                self.sel_drag = Some(SelDrag {
                    annot_id: id,
                    orig: annot,
                    start: pt,
                    current: pt,
                    mode: SelMode::Move,
                });
                out.started = true;
                out
            }
            None => {
                self.selected = None;
                self.last_click = None;
                out
            }
        }
    }

    pub fn update_select_drag(&mut self, pt: PdfPoint) {
        if let Some(d) = &mut self.sel_drag {
            d.current = pt;
        }
    }

    fn sel_current_rect(drag: &SelDrag) -> PdfRect {
        let o = drag.orig.rect.normalized();
        let c = drag.current;
        let raw = match drag.mode {
            SelMode::Move => {
                let dx = c.x - drag.start.x;
                let dy = c.y - drag.start.y;
                PdfRect {
                    x1: o.x1 + dx,
                    y1: o.y1 + dy,
                    x2: o.x2 + dx,
                    y2: o.y2 + dy,
                }
            }
            SelMode::ResizeNW => PdfRect { x1: c.x, y1: o.y1, x2: o.x2, y2: c.y },
            SelMode::ResizeNE => PdfRect { x1: o.x1, y1: o.y1, x2: c.x, y2: c.y },
            SelMode::ResizeSW => PdfRect { x1: c.x, y1: c.y, x2: o.x2, y2: o.y2 },
            SelMode::ResizeSE => PdfRect { x1: o.x1, y1: c.y, x2: c.x, y2: o.y2 },
            SelMode::ResizeN => PdfRect { x1: o.x1, y1: o.y1, x2: o.x2, y2: c.y },
            SelMode::ResizeS => PdfRect { x1: o.x1, y1: c.y, x2: o.x2, y2: o.y2 },
            SelMode::ResizeE => PdfRect { x1: o.x1, y1: o.y1, x2: c.x, y2: o.y2 },
            SelMode::ResizeW => PdfRect { x1: c.x, y1: o.y1, x2: o.x2, y2: o.y2 },
        };
        raw.normalized()
    }

    pub fn finish_select_drag(
        &mut self,
    ) -> Option<(ObjectId, crate::pdf::annotate::AnnotChange)> {
        let drag = self.sel_drag.take()?;
        let new_rect = Self::sel_current_rect(&drag);
        if new_rect.width() < 2.0 || new_rect.height() < 2.0 {
            return None;
        }
        let old = drag.orig.rect.normalized();
        if (new_rect.x1 - old.x1).abs() < 0.01
            && (new_rect.y1 - old.y1).abs() < 0.01
            && (new_rect.x2 - old.x2).abs() < 0.01
            && (new_rect.y2 - old.y2).abs() < 0.01
        {
            return None;
        }
        Some((
            drag.annot_id,
            crate::pdf::annotate::AnnotChange::SetRect(new_rect),
        ))
    }

    /// Signed documents are locked against ordinary edits (Task 15 fills in
    /// the Save-As escape hatch; the lock itself is wired now).
    pub fn edits_locked(&self) -> bool {
        matches!(self.doc.as_ref().map(|d| d.signed), Some(SignState::Signed { .. }))
    }

    pub fn clamp_page(&mut self) {
        if let Some(doc) = &self.doc {
            let count = doc.page_count() as u32;
            if count > 0 {
                self.page_1based = self.page_1based.clamp(1, count);
            }
        }
    }

    /// Re-open the render session from the in-memory (mutated) document so
    /// the canvas and thumbnails reflect lopdf changes, not the file on disk.
    pub fn refresh_render_from_doc(&mut self) -> Result<(), UserError> {
        let Some(doc) = &self.doc else {
            self.render = None;
            return Ok(());
        };
        let bytes = document::save_to_bytes(doc)?;
        let pdfium = self.pdfium;
        self.render = Some(RenderSession::open_from_bytes(pdfium, bytes)?);
        Ok(())
    }

    /// Fit zoom for a viewport of the given size (logical px). Padding 24px.
    pub fn zoom_for_fit(&self, viewport_w: f32, viewport_h: f32, fit_page: bool) -> f32 {
        let Some(doc) = &self.doc else { return self.zoom };
        let mb = doc.mediabox(self.page_1based);
        let w_pt = mb.width().max(1.0);
        let h_pt = mb.height().max(1.0);
        let zw = ((viewport_w - 24.0).max(10.0)) / (w_pt * 96.0 / 72.0);
        if !fit_page {
            return zw.clamp(0.1, 8.0);
        }
        let zh = ((viewport_h - 24.0).max(10.0)) / (h_pt * 96.0 / 72.0);
        zw.min(zh).clamp(0.1, 8.0)
    }
}

fn blend_px(img: &mut RenderedPage, x: i32, y: i32, rgb: [u8; 3], alpha: f32) {
    if x < 0 || y < 0 || x as u32 >= img.width_px || y as u32 >= img.height_px {
        return;
    }
    let idx = ((y as u32 * img.width_px + x as u32) * 4) as usize;
    if idx + 3 >= img.rgba.len() {
        return;
    }
    let a = alpha.clamp(0.0, 1.0);
    for c in 0..3 {
        let dst = img.rgba[idx + c] as f32;
        img.rgba[idx + c] = (rgb[c] as f32 * a + dst * (1.0 - a)).round() as u8;
    }
    img.rgba[idx + 3] = 255;
}

fn fill_rect_px(img: &mut RenderedPage, r: (f32, f32, f32, f32), rgb: [u8; 3], alpha: f32) {
    let x1 = r.0.floor() as i32;
    let y1 = r.1.floor() as i32;
    let x2 = r.2.ceil() as i32;
    let y2 = r.3.ceil() as i32;
    for y in y1..=y2 {
        for x in x1..=x2 {
            blend_px(img, x, y, rgb, alpha);
        }
    }
}

fn stroke_rect_px(img: &mut RenderedPage, r: (f32, f32, f32, f32), rgb: [u8; 3], alpha: f32, t: i32) {
    let x1 = r.0.round() as i32;
    let y1 = r.1.round() as i32;
    let x2 = r.2.round() as i32;
    let y2 = r.3.round() as i32;
    for dx in 0..t {
        for x in x1..=x2 {
            blend_px(img, x, y1 + dx, rgb, alpha);
            blend_px(img, x, y2 - dx, rgb, alpha);
        }
        for y in y1..=y2 {
            blend_px(img, x1 + dx, y, rgb, alpha);
            blend_px(img, x2 - dx, y, rgb, alpha);
        }
    }
}

fn draw_line_px(img: &mut RenderedPage, a: (f32, f32), b: (f32, f32), rgb: [u8; 3], thickness: i32) {
    let steps = (((b.0 - a.0).abs()).max((b.1 - a.1).abs()) * 2.0) as i32;
    let steps = steps.max(1);
    let t = thickness.max(1);
    let off = t / 2;
    for i in 0..=steps {
        let f = i as f32 / steps as f32;
        let x = (a.0 + (b.0 - a.0) * f).round() as i32 - off;
        let y = (a.1 + (b.1 - a.1) * f).round() as i32 - off;
        for dy in 0..t {
            for dx in 0..t {
                blend_px(img, x + dx, y + dy, rgb, 1.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_gives_up_after_three_wrong_attempts() {
        let mut a = AppState::new_for_test();
        assert!(a.note_wrong_password()); // attempt 1 -> retry allowed
        assert!(a.note_wrong_password()); // attempt 2 -> true
        assert!(!a.note_wrong_password()); // attempt 3 -> false (abort)
    }

    #[test]
    fn dropped_file_picks_first_openable() {
        use std::path::PathBuf;
        assert_eq!(
            first_openable_dropped_file(&[
                PathBuf::from("notes.txt"),
                PathBuf::from("doc.PDF"),
                PathBuf::from("other.pdf"),
            ]),
            Some(PathBuf::from("doc.PDF"))
        );
        assert_eq!(
            first_openable_dropped_file(&[PathBuf::from("photo.png")]),
            Some(PathBuf::from("photo.png"))
        );
        assert_eq!(
            first_openable_dropped_file(&[PathBuf::from("notes.txt")]),
            None
        );
        assert_eq!(first_openable_dropped_file(&[]), None);
    }

    #[test]
    fn transfer_accepts_advertised_file_paths() {
        let mut data = slint::DataTransfer::default();
        data.set_file_paths(["C:\\docs\\a.pdf"]);
        assert!(transfer_has_files(&data));
        let empty = slint::DataTransfer::default();
        assert!(!transfer_has_files(&empty));
    }

    #[test]
    fn transfer_file_paths_roundtrip() {
        let mut data = slint::DataTransfer::default();
        data.set_file_paths(["C:\\docs\\a.pdf", "C:\\docs\\b.png"]);
        let paths = transfer_file_paths(&data);
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0].extension().unwrap(), "pdf");
    }

    #[test]
    fn set_page_clamps_to_document() {
        // No document: must be a no-op, not a panic.
        let mut a = AppState::new_for_test();
        a.set_page(5);
        assert_eq!(a.page_1based, 1);
    }
}
