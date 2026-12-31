#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use pdfium_render::prelude::*;
use slint::{ModelRc, VecModel};

use RzPdfEditor::app::{
    AppState, ConfirmAction, FitMode, GestureOutcome, PendingText, Tool, decode_image_file,
};
use RzPdfEditor::pdf::annotate::{
    AnnotChange, AnnotKind, NewAnnot, create_annotation,
};
use RzPdfEditor::pdf::pages;
use RzPdfEditor::errors::UserError;
use RzPdfEditor::pdf::document::{EncryptionState, SignState};
use RzPdfEditor::pdf::render::RenderedPage;
use RzPdfEditor::recent;

slint::include_modules!();

type SharedState = Rc<RefCell<AppState<'static>>>;

/// Debug-only helper: generate a self-signed RSA test certificate (.pfx,
/// password "testpw") via the openssl CLI. Usage: --make-test-pfx <out.pfx>
#[cfg(debug_assertions)]
fn make_test_pfx_cli(out_path: &str) {
    let openssl = [
        r"C:\Program Files\Git\usr\bin\openssl.exe",
        r"C:\Program Files\Git\mingw64\bin\openssl.exe",
        "openssl",
    ]
    .iter()
    .find(|p| std::path::Path::new(**p).exists())
    .map(|p| p.to_string())
    .unwrap_or_else(|| "openssl".to_string());
    let dir = std::env::temp_dir().join("rzp_make_test_pfx");
    let _ = std::fs::create_dir_all(&dir);
    let key = dir.join("key.pem");
    let cert = dir.join("cert.pem");
    let run = |args: &[&str]| {
        std::process::Command::new(&openssl)
            .args(args)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    };
    let ok = run(&[
        "req", "-x509", "-newkey", "rsa:2048", "-keyout", &key.to_string_lossy(), "-out",
        &cert.to_string_lossy(), "-days", "365", "-nodes", "-subj", "/CN=Test Signer",
    ]) && run(&[
        "pkcs12", "-export", "-inkey", &key.to_string_lossy(), "-in", &cert.to_string_lossy(),
        "-out", out_path, "-passout", "pass:testpw", "-name", "signer",
    ]);
    if ok {
        println!("wrote {out_path} (password: testpw)");
    } else {
        eprintln!("failed to generate test pfx (openssl not found or failed)");
    }
}

fn rgba_to_image(page: &RenderedPage) -> slint::Image {
    let mut buffer =
        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(page.width_px, page.height_px);
    buffer.make_mut_bytes().copy_from_slice(&page.rgba);
    slint::Image::from_rgba8(buffer)
}

fn status_badge(state: &AppState) -> String {
    let Some(doc) = &state.doc else {
        return String::new();
    };
    match doc.signed {
        SignState::Signed { self_signed: true } => "Signed (self-signed)".into(),
        SignState::Signed { self_signed: false } => "Signed".into(),
        SignState::Unsigned => match doc.encryption {
            EncryptionState::None => String::new(),
            _ => "Protected".into(),
        },
    }
}

fn sync(window: &MainWindow, state: &mut AppState) {
    let has = state.has_document();
    window.set_has_document(has);
    window.set_edit_locked(state.edits_locked());
    window.set_current_page(state.page_1based as i32);
    window.set_page_count(state.doc.as_ref().map(|d| d.page_count() as i32).unwrap_or(0));
    let sel_annot = state
        .selected
        .and_then(|id| state.annots.iter().find(|a| a.id == id));
    window.set_has_selection(sel_annot.is_some());
    window.set_sel_is_freetext(
        sel_annot
            .map(|a| a.kind == AnnotKind::FreeText)
            .unwrap_or(false),
    );
    window.set_sel_opacity(
        sel_annot
            .map(|a| (a.opacity * 100.0).round() as i32)
            .unwrap_or(100),
    );
    window.set_can_remove_security(
        state
            .doc
            .as_ref()
            .map(|d| d.encryption != RzPdfEditor::pdf::document::EncryptionState::None)
            .unwrap_or(false),
    );
    window.set_sign_button_label(
        if matches!(
            state.doc.as_ref().map(|d| d.signed),
            Some(RzPdfEditor::pdf::document::SignState::Signed { .. })
        ) {
            "Add Signature".into()
        } else {
            "Sign".into()
        },
    );
    if let Some(doc) = &state.doc {
        let mut title = doc.title();
        if doc.dirty {
            title.push('*');
        }
        window.set_doc_title(title.into());
        window.set_status_badge(status_badge(state).into());
        window.set_page_label(
            format!("Page {} of {}", state.page_1based, doc.page_count()).into(),
        );
    } else {
        window.set_doc_title("RzPdfEditor".into());
        window.set_status_badge("".into());
        window.set_page_label("".into());
    }
    window.set_zoom_percent((state.zoom * 100.0).round() as i32);
    window.set_zoom_value(state.zoom);

    let recents: Vec<slint::SharedString> = recent::load()
        .iter()
        .map(|p| slint::SharedString::from(p.to_string_lossy().into_owned()))
        .collect();
    window.set_recent_files(ModelRc::new(VecModel::from(recents)));

    if state.annots_page != state.page_1based
        || state.annots_version != state.doc.as_ref().map(|d| d.version).unwrap_or(0)
    {
        state.refresh_annotations();
    }

    // Page image.
    match state.render_current_page() {
        Ok(Some(img)) => {
            state.last_rendered_width_px = img.width_px;
            state.last_rendered_height_px = img.height_px;
            state.last_page = Some(img.clone());
            window.set_page_width(img.width_px as f32);
            window.set_page_height(img.height_px as f32);
            let outlined = state.with_selection_outline(img.clone());
            window.set_page_image(rgba_to_image(&outlined));
        }
        Ok(None) => {
            state.last_page = None;
            state.last_rendered_width_px = 0;
            state.last_rendered_height_px = 0;
            window.set_page_image(slint::Image::default());
        }
        Err(e) => {
            e.log_error();
            window.set_error_message(e.message().into());
        }
    }

    // Thumbnails when the document version or page count changed.
    let version = state.doc.as_ref().map(|d| d.version).unwrap_or(0);
    let count = state.doc.as_ref().map(|d| d.page_count()).unwrap_or(0);
    if state.doc_version_seen != version || state.render.is_some() && state.doc_version_seen == 0 {
        let _ = count;
        rebuild_thumbnails(window, state);
        state.doc_version_seen = version;
    }
}

fn rebuild_thumbnails(window: &MainWindow, state: &mut AppState) {
    let Some(doc) = &state.doc else {
        window.set_thumbnails(ModelRc::new(VecModel::<ThumbItem>::default()));
        return;
    };
    let count = doc.page_count() as u32;
    let current = state.page_1based;
    let mut items = Vec::new();
    if let Some(render) = &mut state.render {
        for page in 1..=count {
            let img = match render.thumbnail_rgba(page) {
                Ok(img) => rgba_to_image(&img),
                Err(_) => slint::Image::default(),
            };
            items.push(ThumbItem {
                img,
                no: page as i32,
                selected: page == current,
            });
        }
    }
    window.set_thumbnails(ModelRc::new(VecModel::from(items)));
}

fn refresh_selection(window: &MainWindow, state: &mut AppState) {
    // Cheap: rebuild thumbnail selection state without re-rendering bitmaps by
    // re-setting the model from cached images is not available; rebuild is
    // acceptable at this scale and keeps selection accurate.
    rebuild_thumbnails(window, state);
}

fn show_error(window: &MainWindow, err: &UserError) {
    err.log_error();
    window.set_error_message(err.message().into());
}

fn open_dialog_path() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("PDF files", &["pdf"])
        .add_filter("All files", &["*"])
        .pick_file()
}

fn save_dialog_path(suggested: Option<&str>) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new()
        .add_filter("PDF files", &["pdf"])
        .set_file_name(suggested.unwrap_or("document.pdf"));
    dialog.save_file()
}

fn after_page_op(window: &MainWindow, state: &mut AppState) {
    state.clamp_page();
    match state.refresh_render_from_doc() {
        Ok(()) => sync(window, state),
        Err(e) => show_error(window, &e),
    }
}

fn do_insert_files(window: &MainWindow, state: &mut AppState, files: Vec<PathBuf>) {
    if state.doc.is_none() || state.edits_locked() {
        return;
    }
    let mut cursor = state.page_1based as usize; // 0-based index just after current page
    let first_inserted_1based = (cursor + 1) as u32;
    let mut inserted_any = false;
    let mut first_error: Option<UserError> = None;
    for path in &files {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let result = if ext == "pdf" {
            match std::fs::read(path) {
                Ok(bytes) => match &mut state.doc {
                    Some(doc) => pages::insert_pdf_pages(doc, cursor, &bytes).map_err(|e| e),
                    None => Err(UserError::io("no document open")),
                },
                Err(e) => Err(UserError::open(format!("{} ({e})", path.display()))),
            }
        } else {
            match decode_image_file(path)
                .and_then(|img| match &mut state.doc {
                    Some(doc) => pages::insert_image_pages(doc, cursor, &[img]),
                    None => Err(UserError::io("no document open")),
                }) {
                Ok(n) => Ok(n),
                Err(e) => Err(e),
            }
        };
        match result {
            Ok(n) => {
                cursor += n;
                inserted_any = true;
            }
            Err(e) => {
                if first_error.is_none() {
                    first_error = Some(e);
                }
                break;
            }
        }
    }
    if inserted_any {
        state.set_page(first_inserted_1based);
        after_page_op(window, state);
    }
    if let Some(e) = &first_error {
        show_error(window, e);
    }
}

fn fmt_bytes(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    }
}

fn open_compress_dialog(window: &MainWindow, state: &AppState) {
    let input_size = match &state.doc {
        Some(doc) => match &doc.path {
            Some(p) => std::fs::metadata(p).map(|m| m.len() as usize).unwrap_or(0),
            None => RzPdfEditor::pdf::document::save_to_bytes(doc)
                .map(|b| b.len())
                .unwrap_or(0),
        },
        None => 0,
    };
    window.set_opt_input_text(fmt_bytes(input_size).into());
    window.set_opt_quality(60);
    window.set_opt_maxdim_index(2);
    window.set_compress_error("".into());
    window.set_show_compress_dialog(true);
}

fn create_and_sync(window: &MainWindow, state: &mut AppState, spec: NewAnnot) {
    let page = spec.page_1based;
    let result = match &mut state.doc {
        Some(doc) => create_annotation(doc, spec),
        None => return,
    };
    match result {
        Ok(id) => {
            state.push_undo_create(page, id);
            match state.refresh_render() {
                Ok(()) => sync(window, state),
                Err(e) => show_error(window, &e),
            }
        }
        Err(e) => {
            show_error(window, &e);
            sync(window, state);
        }
    }
}

#[cfg(windows)]
struct DropContext {
    window: slint::Weak<MainWindow>,
    state: SharedState,
}

#[cfg(windows)]
unsafe extern "system" fn drop_subclass_proc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
    _uid_subclass: usize,
    refdata: usize,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::Shell::{DefSubclassProc, DragFinish, HDROP, RemoveWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{WM_DROPFILES, WM_NCDESTROY};

    if msg == WM_DROPFILES {
        let ctx = &*(refdata as *const DropContext);
        let hdrop = HDROP(wparam.0 as *mut _);
        // Parse the DROPFILES structure directly: DragQueryFileW proved
        // unreliable for cross-process handles in this environment, while
        // the in-memory layout (pFiles offset, fWide flag, double-null
        // terminated strings) is stable.
        let mut paths: Vec<PathBuf> = Vec::new();
        unsafe {
            let handle = windows::Win32::Foundation::HGLOBAL(wparam.0 as *mut _);
            let locked = windows::Win32::System::Memory::GlobalLock(handle);
            if !locked.is_null() {
                let base = locked as *const u8;
                let files_offset = *(base as *const u32) as usize;
                let f_wide = *(base.add(16) as *const i32) != 0;
                let mut pos = base.add(files_offset);
                loop {
                    if f_wide {
                        let start = pos as *const u16;
                        let mut len = 0usize;
                        while *start.add(len) != 0 {
                            len += 1;
                        }
                        if len == 0 {
                            break;
                        }
                        let slice = std::slice::from_raw_parts(start, len);
                        paths.push(PathBuf::from(String::from_utf16_lossy(slice)));
                        pos = pos.add((len + 1) * 2);
                    } else {
                        let start = pos;
                        let mut len = 0usize;
                        while *start.add(len) != 0 {
                            len += 1;
                        }
                        if len == 0 {
                            break;
                        }
                        let slice = std::slice::from_raw_parts(start, len);
                        paths.push(PathBuf::from(String::from_utf8_lossy(slice).into_owned()));
                        pos = pos.add(len + 1);
                    }
                }
                let _ = windows::Win32::System::Memory::GlobalUnlock(handle);
            }
        }
        unsafe {
            DragFinish(hdrop);
        }
        if let Some(win) = ctx.window.upgrade() {
            let mut s = ctx.state.borrow_mut();
            handle_dropped_files(&win, &mut s, paths);
        }
        return windows::Win32::Foundation::LRESULT(0);
    }
    if msg == WM_NCDESTROY {
        let _ = unsafe { RemoveWindowSubclass(hwnd, Some(drop_subclass_proc), 1) };
    }
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

#[cfg(windows)]
fn find_rzp_window() -> Option<windows::Win32::Foundation::HWND> {
    let title: Vec<u16> = "RzPdfEditor".encode_utf16().chain([0]).collect();
    let hwnd = unsafe {
        windows::Win32::UI::WindowsAndMessaging::FindWindowW(
            windows::core::PCWSTR::null(),
            windows::core::PCWSTR(title.as_ptr()),
        )
    }
    .ok()?;
    if hwnd.is_invalid() {
        None
    } else {
        Some(hwnd)
    }
}

#[cfg(windows)]
fn install_file_drop(window: &MainWindow, state: &SharedState) {
    use windows::Win32::UI::Shell::{DragAcceptFiles, SetWindowSubclass};

    let ctx: &'static DropContext = Box::leak(Box::new(DropContext {
        window: window.as_weak(),
        state: state.clone(),
    }));

    fn schedule(weak: slint::Weak<MainWindow>, ctx: &'static DropContext, attempts: u32) {
        let timer: &'static mut slint::Timer = Box::leak(Box::new(slint::Timer::default()));
        timer.start(
            slint::TimerMode::SingleShot,
            std::time::Duration::from_millis(200),
            move || {
                unsafe {
                    if let Some(hwnd) = find_rzp_window() {
                        let _ = DragAcceptFiles(hwnd, true);
                        let _ = SetWindowSubclass(
                            hwnd,
                            Some(drop_subclass_proc),
                            1,
                            ctx as *const DropContext as usize,
                        );
                        return;
                    }
                }
                if attempts < 150 {
                    schedule(weak.clone(), ctx, attempts + 1);
                }
            },
        );
    }

    schedule(window.as_weak(), ctx, 0);
}

#[cfg(not(windows))]
fn install_file_drop(_window: &MainWindow, _state: &SharedState) {}

fn handle_dropped_files(window: &MainWindow, state: &mut AppState, paths: Vec<PathBuf>) {
    let Some(path) = RzPdfEditor::app::first_openable_dropped_file(&paths) else {
        window.set_error_message("Drop a PDF or image file to open it.".into());
        return;
    };
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext == "pdf" {
        do_open(window, state, path);
    } else {
        if state.edits_locked() {
            window.set_error_message(
                "This document is signed and cannot be edited. Save a copy to edit it first."
                    .into(),
            );
            return;
        }
        state.ensure_document();
        do_insert_files(window, state, vec![path]);
    }
}

fn do_open(window: &MainWindow, state: &mut AppState, path: PathBuf) {
    match state.open_path(&path) {
        Ok(()) => {
            recent::push(&path);
            sync(window, state);
        }
        Err(UserError::PasswordRequired) => {
            state.pending_open_path = Some(path);
            state.wrong_password_attempts = 0;
            window.set_password_error("".into());
            window.set_password_input("".into());
            window.set_show_password_dialog(true);
        }
        Err(e) => show_error(window, &e),
    }
}

fn do_save_unprotected_as(window: &MainWindow, state: &mut AppState) {
    let suggested = state.doc.as_ref().map(|d| d.title());
    let Some(dest) = save_dialog_path(suggested.as_deref()) else {
        return;
    };
    let Some(doc) = &mut state.doc else { return };
    match RzPdfEditor::pdf::protect::save_unprotected(doc, &dest) {
        Ok(()) => {
            doc.path = Some(dest.clone());
            doc.encryption = RzPdfEditor::pdf::document::EncryptionState::None;
            doc.dirty = false;
            recent::push(&dest);
            sync(window, state);
        }
        Err(e) => show_error(window, &e),
    }
}

fn do_save_as_signed_copy(window: &MainWindow, state: &mut AppState) {
    let suggested = state.doc.as_ref().map(|d| d.title());
    let Some(dest) = save_dialog_path(suggested.as_deref()) else {
        return;
    };
    let Some(doc) = &state.doc else { return };
    if let Err(e) = RzPdfEditor::pdf::document::save_full(doc, &dest) {
        show_error(window, &e);
        return;
    }
    match RzPdfEditor::pdf::protect::try_open(&dest, None) {
        Ok(RzPdfEditor::pdf::protect::OpenOutcome::Plain(mut doc)) => {
            // The copy's signature is intentionally invalidated by the full
            // rewrite; the user was warned, so treat the copy as unsigned.
            doc.signed = RzPdfEditor::pdf::document::SignState::Unsigned;
            match state.set_document(doc) {
                Ok(()) => {
                    if let Some(d) = &mut state.doc {
                        d.signed = RzPdfEditor::pdf::document::SignState::Unsigned;
                        d.dirty = false;
                    }
                    recent::push(&dest);
                    sync(window, state);
                }
                Err(e) => show_error(window, &e),
            }
        }
        Ok(RzPdfEditor::pdf::protect::OpenOutcome::NeedsUserPassword { .. }) => {
            win_set_error(window, "Saved copy could not be reopened (password required).");
        }
        Err(e) => show_error(window, &e),
    }
}

fn win_set_error(window: &MainWindow, msg: &str) {
    window.set_error_message(msg.into());
}

fn do_save(window: &MainWindow, state: &mut AppState) {
    if matches!(
        state.doc.as_ref().map(|d| d.signed),
        Some(RzPdfEditor::pdf::document::SignState::Signed { .. })
    ) {
        state.pending_confirm = Some(ConfirmAction::SaveSignedCopyAs);
        window.set_confirm_message(
            "This document is signed. Saving as a copy will remove the signature's validity."
                .into(),
        );
        return;
    }
    if matches!(
        state.doc.as_ref().map(|d| d.encryption),
        Some(e) if e != RzPdfEditor::pdf::document::EncryptionState::None
    ) {
        state.pending_confirm = Some(ConfirmAction::SaveUnprotectedAs);
        window.set_confirm_message(
            "This document is protected. Saving will create an unencrypted copy.".into(),
        );
        return;
    }
    let Some(doc) = &mut state.doc else { return };
    match &doc.path.clone() {
        Some(path) => {
            let path = path.clone();
            match RzPdfEditor::pdf::document::save_full(doc, &path) {
                Ok(()) => {
                    doc.dirty = false;
                    sync(window, state);
                }
                Err(e) => show_error(window, &e),
            }
        }
        None => do_save_as(window, state),
    }
}

fn do_save_as(window: &MainWindow, state: &mut AppState) {
    if matches!(
        state.doc.as_ref().map(|d| d.signed),
        Some(RzPdfEditor::pdf::document::SignState::Signed { .. })
    ) {
        state.pending_confirm = Some(ConfirmAction::SaveSignedCopyAs);
        window.set_confirm_message(
            "This document is signed. Saving as a copy will remove the signature's validity."
                .into(),
        );
        return;
    }
    if matches!(
        state.doc.as_ref().map(|d| d.encryption),
        Some(e) if e != RzPdfEditor::pdf::document::EncryptionState::None
    ) {
        do_save_unprotected_as(window, state);
        return;
    }
    let suggested = state.doc.as_ref().map(|d| d.title());
    let Some(path) = save_dialog_path(suggested.as_deref()) else {
        return;
    };
    let Some(doc) = &mut state.doc else { return };
    match RzPdfEditor::pdf::document::save_full(doc, &path) {
        Ok(()) => {
            doc.path = Some(path.clone());
            doc.dirty = false;
            recent::push(&path);
            sync(window, state);
        }
        Err(e) => show_error(window, &e),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Be Per-Monitor-V2 DPI aware before any window exists; without this
    // Windows virtualizes the process at 96 DPI and every Slint logical
    // size is scaled wrong on HiDPI displays.
    #[cfg(windows)]
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }

    #[cfg(debug_assertions)]
    {
        let args: Vec<String> = std::env::args().collect();
        if let Some(pos) = args.iter().position(|a| a == "--make-test-pfx") {
            if let Some(out) = args.get(pos + 1) {
                make_test_pfx_cli(out);
                return Ok(());
            }
        }
    }

    let bindings = Pdfium::bind_to_library(RzPdfEditor::pdfium_path())
        .map_err(|e| format!("could not load pdfium.dll: {e}"))?;
    let pdfium = Pdfium::new(bindings);
    let pdfium_ref: &'static Pdfium = Box::leak(Box::new(pdfium));

    // AppState borrows the leaked Pdfium (process-lifetime, like the bindings
    // themselves), which keeps the state free of a self-referential lifetime.
    let state: SharedState = Rc::new(RefCell::new(AppState::new(pdfium_ref)));

    let window = MainWindow::new()?;
    {
        let mut initial = state.borrow_mut();
        sync(&window, &mut initial);
    }

    // ---- callbacks ----
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_open_file(move || {
            let Some(win) = weak.upgrade() else { return };
            if let Some(path) = open_dialog_path() {
                let mut s = st.borrow_mut();
                do_open(&win, &mut s, path);
            }
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_open_recent(move |path| {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            do_open(&win, &mut s, PathBuf::from(path.as_str()));
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_save_file(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            do_save(&win, &mut s);
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_save_file_as(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            do_save_as(&win, &mut s);
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_scan_in(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            let scanner = RzPdfEditor::scanner::create_scanner();
            match scanner.devices() {
                Ok(devices) => {
                    let names: Vec<slint::SharedString> = devices
                        .iter()
                        .map(|d| slint::SharedString::from(d.name.clone()))
                        .collect();
                    s.scan_devices = devices;
                    win.set_scan_devices(ModelRc::new(VecModel::from(names)));
                    win.set_scan_device_index(0);
                    win.set_scan_dpi_index(1);
                    win.set_scan_color(true);
                    win.set_scan_error("".into());
                }
                Err(e) => {
                    e.log_error();
                    s.scan_devices = Vec::new();
                    win.set_scan_devices(ModelRc::new(VecModel::<slint::SharedString>::default()));
                    win.set_scan_error(e.message().into());
                }
            }
            win.set_show_scan_dialog(true);
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_page_changed(move |no| {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            s.set_page(no.max(1) as u32);
            sync(&win, &mut s);
            refresh_selection(&win, &mut s);
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_prev_page(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            s.prev_page();
            sync(&win, &mut s);
            refresh_selection(&win, &mut s);
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_next_page(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            s.next_page();
            sync(&win, &mut s);
            refresh_selection(&win, &mut s);
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_zoom_changed(move |zoom| {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            if (zoom - s.zoom).abs() < 0.001 {
                return;
            }
            s.set_zoom(zoom);
            sync(&win, &mut s);
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_fit_page(move |w, h| {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            s.zoom = s.zoom_for_fit(w, h, true);
            s.fit_mode = FitMode::FitPage;
            sync(&win, &mut s);
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_fit_width(move |w, _h| {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            s.zoom = s.zoom_for_fit(w, 0.0, false);
            s.fit_mode = FitMode::FitWidth;
            sync(&win, &mut s);
        });
    }
    {
        let st = state.clone();
        window.on_tool_changed(move |tool| {
            let mut s = st.borrow_mut();
            s.tool = match tool.as_str() {
                "pan" => Tool::Pan,
                "highlight" => Tool::Highlight,
                "underline" => Tool::Underline,
                "strikeout" => Tool::Strikeout,
                "squiggly" => Tool::Squiggly,
                "note" => Tool::Note,
                "textbox" => Tool::TextBox,
                "ink" => Tool::Ink,
                "square" => Tool::Square,
                "line" => Tool::Line,
                "stamp" => Tool::StampImage,
                "signplace" => Tool::SignPlace,
                _ => Tool::Select,
            };
            s.drag = None;
        });
    }
    {
        let weak = window.as_weak();
        window.on_dismiss_error(move || {
            if let Some(win) = weak.upgrade() {
                win.set_error_message("".into());
            }
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_insert_pages_from_file(move || {
            let Some(win) = weak.upgrade() else { return };
            let files = rfd::FileDialog::new()
                .add_filter("PDF and image files", &["pdf", "png", "jpg", "jpeg", "gif", "bmp", "webp"])
                .pick_files();
            if let Some(files) = files {
                let mut s = st.borrow_mut();
                do_insert_files(&win, &mut s, files);
            }
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_insert_image_file(move || {
            let Some(win) = weak.upgrade() else { return };
            let files = rfd::FileDialog::new()
                .add_filter("Image files", &["png", "jpg", "jpeg", "gif", "bmp", "webp"])
                .pick_files();
            if let Some(files) = files {
                let mut s = st.borrow_mut();
                do_insert_files(&win, &mut s, files);
            }
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_delete_page(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            if s.doc.is_none() || s.edits_locked() {
                return;
            }
            s.pending_confirm = Some(ConfirmAction::DeletePage);
            win.set_confirm_message(format!("Delete page {}?", s.page_1based).into());
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_confirm_ok(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            match s.pending_confirm.take() {
                Some(ConfirmAction::DeletePage) => {
                    let page_0based = (s.page_1based.saturating_sub(1)) as usize;
                    let result = match &mut s.doc {
                        Some(doc) => pages::delete_page(doc, page_0based),
                        None => return,
                    };
                    match result {
                        Ok(()) => after_page_op(&win, &mut s),
                        Err(e) => show_error(&win, &e),
                    }
                }
                Some(ConfirmAction::SaveUnprotectedAs) => {
                    do_save_unprotected_as(&win, &mut s);
                }
                Some(ConfirmAction::SaveSignedCopyAs) => {
                    do_save_as_signed_copy(&win, &mut s);
                }
                Some(ConfirmAction::CloseDocument) => {
                    s.close_document();
                    sync(&win, &mut s);
                }
                Some(
                    ConfirmAction::CompressSigned | ConfirmAction::CompressProtected,
                ) => {
                    open_compress_dialog(&win, &s);
                }
                None => {}
            }
        });
    }
    {
        let st = state.clone();
        window.on_confirm_cancelled(move || {
            st.borrow_mut().pending_confirm = None;
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_rotate_page(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            if s.doc.is_none() || s.edits_locked() {
                return;
            }
            let page_0based = (s.page_1based.saturating_sub(1)) as usize;
            let result = match &mut s.doc {
                Some(doc) => pages::rotate_page(doc, page_0based, 1),
                None => return,
            };
            match result {
                Ok(()) => after_page_op(&win, &mut s),
                Err(e) => show_error(&win, &e),
            }
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_extract_pages(move || {
            let Some(win) = weak.upgrade() else { return };
            let Some(dest) = save_dialog_path(Some("extracted.pdf")) else {
                return;
            };
            let mut s = st.borrow_mut();
            let page = s.page_1based;
            let result = match &s.doc {
                Some(doc) => pages::extract_pages(doc, &[page], &dest),
                None => return,
            };
            match result {
                Ok(()) => win.set_error_message(
                    format!("Extracted page {page} to {}", dest.display()).into(),
                ),
                Err(e) => show_error(&win, &e),
            }
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_thumb_reorder(move |from_no, dy| {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            if s.doc.is_none() || s.edits_locked() {
                return;
            }
            let count = s.doc.as_ref().map(|d| d.page_count() as i32).unwrap_or(0);
            if count == 0 || from_no < 1 || from_no > count {
                return;
            }
            let slots = (dy / 204.0).round() as i32;
            let to_no = (from_no + slots).clamp(1, count);
            if to_no == from_no {
                return;
            }
            let result = match &mut s.doc {
                Some(doc) => pages::move_page(
                    doc,
                    (from_no - 1) as usize,
                    (to_no - 1) as usize,
                ),
                None => return,
            };
            match result {
                Ok(()) => {
                    s.set_page(to_no as u32);
                    after_page_op(&win, &mut s);
                }
                Err(e) => show_error(&win, &e),
            }
        });
    }

    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_canvas_pointer(move |kind, x, y| {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            let Some(pt) = s.screen_to_page_point(x, y) else {
                return;
            };
            match kind {
                0 => {
                    if s.tool == Tool::Select {
                        let d = s.begin_select_drag(pt);
                        win.set_suppress_pan(d.started);
                        if let Some(id) = d.double_click {
                            if let Some(a) =
                                s.annots.iter().find(|a| a.id == id).cloned()
                            {
                                s.pending_text = Some(PendingText::EditAnnot { id });
                                win.set_text_dialog_title("Edit Text".into());
                                win.set_text_input(a.contents.clone().into());
                                win.set_show_text_dialog(true);
                            }
                        }
                    } else {
                        s.begin_drag(pt);
                    }
                }
                1 => {
                    if s.sel_drag.is_some() {
                        s.update_select_drag(pt);
                    } else {
                        s.update_drag(pt);
                    }
                    if let Some(prev) = s.build_preview() {
                        win.set_page_image(rgba_to_image(&prev));
                    }
                }
                2 if s.sel_drag.is_some() => {
                    match s.finish_select_drag() {
                        Some((id, change)) => match s.apply_change(id, change) {
                            Ok(()) => sync(&win, &mut s),
                            Err(e) => {
                                show_error(&win, &e);
                                sync(&win, &mut s);
                            }
                        },
                        None => sync(&win, &mut s),
                    }
                    win.set_suppress_pan(false);
                }
                2 => match s.finish_drag() {
                    GestureOutcome::None => {
                        if s.tool.is_creation() {
                            sync(&win, &mut s);
                        }
                    }
                    GestureOutcome::Create(spec) => create_and_sync(&win, &mut s, spec),
                    GestureOutcome::PromptNote(point) => {
                        s.pending_text = Some(PendingText::Note { point });
                        win.set_text_dialog_title("Sticky Note".into());
                        win.set_text_input("".into());
                        win.set_show_text_dialog(true);
                    }
                    GestureOutcome::PromptTextBox(rect) => {
                        s.pending_text = Some(PendingText::TextBox { rect });
                        win.set_text_dialog_title("Text Box".into());
                        win.set_text_input("".into());
                        win.set_show_text_dialog(true);
                    }
                    GestureOutcome::Stamp(rect) => {
                        let picked = rfd::FileDialog::new()
                            .add_filter(
                                "Image files",
                                &["png", "jpg", "jpeg", "gif", "bmp", "webp"],
                            )
                            .pick_file();
                        match picked {
                            Some(path) => match decode_image_file(&path) {
                                Ok(img) => {
                                    let spec = NewAnnot {
                                        page_1based: s.page_1based,
                                        kind: AnnotKind::Stamp,
                                        rect,
                                        color: [0.0, 0.0, 0.0],
                                        opacity: 1.0,
                                        contents: String::new(),
                                        font_size: 12.0,
                                        quadpoints: vec![],
                                        ink_points: vec![],
                                        image_jpeg: Some(img.jpeg_bytes),
                                    };
                                    create_and_sync(&win, &mut s, spec);
                                }
                                Err(e) => {
                                    show_error(&win, &e);
                                    sync(&win, &mut s);
                                }
                            },
                            None => sync(&win, &mut s),
                        }
                    }
                    GestureOutcome::SignRect(rect) => {
                        s.pending_sign_rect = Some(rect);
                        win.set_sign_signer("".into());
                        win.set_sign_reason("".into());
                        win.set_sign_location("".into());
                        win.set_sign_cert_text("No certificate selected".into());
                        win.set_sign_cert_password("".into());
                        win.set_sign_error("".into());
                        win.set_show_sign_dialog(true);
                    }
                    _ => {}
                },
                _ => {}
            }
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_text_dialog_ok(move || {
            let Some(win) = weak.upgrade() else { return };
            let text = win.get_text_input().to_string();
            let mut s = st.borrow_mut();
            match s.pending_text.take() {
                Some(PendingText::Note { point }) => {
                    let spec = NewAnnot {
                        page_1based: s.page_1based,
                        kind: AnnotKind::TextNote,
                        rect: RzPdfEditor::pdf::geom::PdfRect {
                            x1: point.x,
                            y1: point.y,
                            x2: point.x + 20.0,
                            y2: point.y + 20.0,
                        },
                        color: [1.0, 0.95, 0.55],
                        opacity: 1.0,
                        contents: text,
                        font_size: 12.0,
                        quadpoints: vec![],
                        ink_points: vec![],
                        image_jpeg: None,
                    };
                    create_and_sync(&win, &mut s, spec);
                }
                Some(PendingText::TextBox { rect }) => {
                    let spec = NewAnnot {
                        page_1based: s.page_1based,
                        kind: AnnotKind::FreeText,
                        rect,
                        color: [0.0, 0.0, 0.0],
                        opacity: 1.0,
                        contents: text,
                        font_size: 12.0,
                        quadpoints: vec![],
                        ink_points: vec![],
                        image_jpeg: None,
                    };
                    create_and_sync(&win, &mut s, spec);
                }
                Some(PendingText::EditAnnot { id }) => {
                    match s.apply_change(id, AnnotChange::SetContents(text)) {
                        Ok(()) => sync(&win, &mut s),
                        Err(e) => {
                            show_error(&win, &e);
                            sync(&win, &mut s);
                        }
                    }
                }
                None => {}
            }
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_text_dialog_cancelled(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            s.pending_text = None;
            sync(&win, &mut s);
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_annot_set_color(move |r, g, b| {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            let Some(id) = s.selected else { return };
            match s.apply_change(id, AnnotChange::SetColor([r, g, b])) {
                Ok(()) => sync(&win, &mut s),
                Err(e) => {
                    show_error(&win, &e);
                    sync(&win, &mut s);
                }
            }
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_annot_set_opacity(move |o| {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            let Some(id) = s.selected else { return };
            match s.apply_change(id, AnnotChange::SetOpacity(o)) {
                Ok(()) => sync(&win, &mut s),
                Err(e) => {
                    show_error(&win, &e);
                    sync(&win, &mut s);
                }
            }
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_annot_cycle_font(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            let Some(id) = s.selected else { return };
            let Some(annot) = s.annots.iter().find(|a| a.id == id).cloned() else {
                return;
            };
            let fonts = RzPdfEditor::pdf::annotate::BUILTIN_FONTS;
            let idx = fonts
                .iter()
                .position(|f| *f == annot.font_name)
                .unwrap_or(0);
            let next = fonts[(idx + 1) % fonts.len()].to_string();
            match s.apply_change(
                id,
                AnnotChange::SetFont {
                    name: next,
                    size: annot.font_size,
                },
            ) {
                Ok(()) => sync(&win, &mut s),
                Err(e) => show_error(&win, &e),
            }
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_annot_font_size(move |delta| {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            let Some(id) = s.selected else { return };
            let Some(annot) = s.annots.iter().find(|a| a.id == id).cloned() else {
                return;
            };
            let size = (annot.font_size + delta).clamp(6.0, 72.0);
            match s.apply_change(
                id,
                AnnotChange::SetFont {
                    name: annot.font_name.clone(),
                    size,
                },
            ) {
                Ok(()) => sync(&win, &mut s),
                Err(e) => show_error(&win, &e),
            }
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_annot_edit_text(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            let Some(id) = s.selected else { return };
            let Some(annot) = s.annots.iter().find(|a| a.id == id).cloned() else {
                return;
            };
            s.pending_text = Some(PendingText::EditAnnot { id });
            win.set_text_dialog_title("Edit Text".into());
            win.set_text_input(annot.contents.clone().into());
            win.set_show_text_dialog(true);
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_annot_delete_selected(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            match s.delete_selected() {
                Ok(()) => sync(&win, &mut s),
                Err(e) => {
                    show_error(&win, &e);
                    sync(&win, &mut s);
                }
            }
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_undo_requested(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            match s.undo() {
                Ok(()) => sync(&win, &mut s),
                Err(e) => {
                    show_error(&win, &e);
                    sync(&win, &mut s);
                }
            }
        });
    }

    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_scan_confirm(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            if s.edits_locked() {
                win.set_error_message(
                    "This document is signed. Save a copy to edit it first.".into(),
                );
                return;
            }
            let idx = win.get_scan_device_index().max(0) as usize;
            let Some(device) = s.scan_devices.get(idx).cloned() else {
                return;
            };
            let dpi = match win.get_scan_dpi_index() {
                0 => 100,
                2 => 300,
                _ => 200,
            };
            let color = win.get_scan_color();
            let scanner = RzPdfEditor::scanner::create_scanner();
            match scanner.scan(&device.id, dpi, color) {
                Ok(images) => {
                    s.ensure_document();
                    let cursor = s.page_1based as usize; // after current page
                    let first = (cursor + 1) as u32;
                    let result = match &mut s.doc {
                        Some(doc) => pages::insert_image_pages(doc, cursor, &images),
                        None => return,
                    };
                    match result {
                        Ok(_) => {
                            s.set_page(first);
                            match s.refresh_render() {
                                Ok(()) => sync(&win, &mut s),
                                Err(e) => show_error(&win, &e),
                            }
                        }
                        Err(e) => show_error(&win, &e),
                    }
                }
                Err(e) => show_error(&win, &e),
            }
        });
    }
    {
        window.on_scan_cancelled(|| {});
    }

    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_password_ok(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            let Some(path) = s.pending_open_path.clone() else {
                win.set_show_password_dialog(false);
                return;
            };
            let pw = win.get_password_input().to_string();
            match RzPdfEditor::pdf::protect::try_open(&path, Some(&pw)) {
                Ok(RzPdfEditor::pdf::protect::OpenOutcome::Plain(doc)) => {
                    s.pending_open_path = None;
                    s.wrong_password_attempts = 0;
                    win.set_show_password_dialog(false);
                    match s.set_document(doc) {
                        Ok(()) => {
                            recent::push(&path);
                            sync(&win, &mut s);
                        }
                        Err(e) => show_error(&win, &e),
                    }
                }
                Ok(RzPdfEditor::pdf::protect::OpenOutcome::NeedsUserPassword { .. }) => {
                    // Empty password on a user-locked file counts as a wrong attempt.
                    if !s.note_wrong_password() {
                        s.pending_open_path = None;
                        win.set_show_password_dialog(false);
                        win.set_error_message(
                            "The password you entered is incorrect.".into(),
                        );
                    } else {
                        win.set_password_error(
                            "The password you entered is incorrect.".into(),
                        );
                        win.set_password_input("".into());
                    }
                }
                Err(UserError::WrongPassword) => {
                    if !s.note_wrong_password() {
                        s.pending_open_path = None;
                        win.set_show_password_dialog(false);
                        win.set_error_message(
                            "The password you entered is incorrect.".into(),
                        );
                    } else {
                        win.set_password_error(
                            "The password you entered is incorrect.".into(),
                        );
                        win.set_password_input("".into());
                    }
                }
                Err(e) => {
                    s.pending_open_path = None;
                    win.set_show_password_dialog(false);
                    show_error(&win, &e);
                }
            }
        });
    }
    {
        let st = state.clone();
        window.on_password_cancelled(move || {
            let mut s = st.borrow_mut();
            s.pending_open_path = None;
            s.wrong_password_attempts = 0;
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_remove_security(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            if !matches!(
                s.doc.as_ref().map(|d| d.encryption),
                Some(e) if e != RzPdfEditor::pdf::document::EncryptionState::None
            ) {
                return;
            }
            s.pending_confirm = Some(ConfirmAction::SaveUnprotectedAs);
            win.set_confirm_message(
                "Remove password protection? Saving creates an unencrypted copy.".into(),
            );
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_sign_start(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            let Some(doc) = &s.doc else { return };
            if doc.encryption != RzPdfEditor::pdf::document::EncryptionState::None {
                s.pending_confirm = Some(ConfirmAction::SaveUnprotectedAs);
                win.set_confirm_message(
                    "This document is protected. Save an unencrypted copy before signing."
                        .into(),
                );
                return;
            }
            s.tool = Tool::SignPlace;
            win.set_active_tool("signplace".into());
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_sign_browse_cert(move || {
            let Some(win) = weak.upgrade() else { return };
            let picked = rfd::FileDialog::new()
                .add_filter("Certificate files", &["pfx", "p12"])
                .pick_file();
            let Some(path) = picked else { return };
            let mut s = st.borrow_mut();
            win.set_sign_cert_text(
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string())
                    .into(),
            );
            if win.get_sign_signer().is_empty() {
                if let Ok(bytes) = std::fs::read(&path) {
                    let pw = win.get_sign_cert_password().to_string();
                    if let Some(cn) =
                        RzPdfEditor::pdf::sign::signer_name_from_pfx(&bytes, &pw)
                    {
                        win.set_sign_signer(cn.into());
                    }
                }
            }
            s.pending_cert_path = Some(path);
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_sign_dialog_ok(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            let Some(rect) = s.pending_sign_rect else {
                win.set_show_sign_dialog(false);
                return;
            };
            let Some(cert_path) = s.pending_cert_path.clone() else {
                win.set_sign_error("Choose a certificate file first.".into());
                return;
            };
            let Some(doc) = &s.doc else {
                win.set_show_sign_dialog(false);
                return;
            };
            let pfx_bytes = match std::fs::read(&cert_path) {
                Ok(b) => b,
                Err(e) => {
                    win.set_sign_error(format!("Could not read certificate file ({e}).").into());
                    return;
                }
            };
            let base_bytes = if matches!(
                doc.signed,
                RzPdfEditor::pdf::document::SignState::Signed { .. }
            ) {
                match &doc.path {
                    Some(p) => match std::fs::read(p) {
                        Ok(b) => b,
                        Err(e) => {
                            win.set_sign_error(
                                format!("Could not read document file ({e}).").into(),
                            );
                            return;
                        }
                    },
                    None => {
                        win.set_sign_error(
                            "Save the document before adding a signature.".into(),
                        );
                        return;
                    }
                }
            } else {
                match RzPdfEditor::pdf::document::save_to_bytes(doc) {
                    Ok(b) => b,
                    Err(e) => {
                        win.set_sign_error(e.message().into());
                        return;
                    }
                }
            };
            let field = RzPdfEditor::pdf::sign::SignatureField {
                page_1based: s.page_1based,
                rect,
                signer: win.get_sign_signer().to_string(),
                reason: win.get_sign_reason().to_string(),
                location: win.get_sign_location().to_string(),
            };
            let pw = win.get_sign_cert_password().to_string();
            let signed_bytes =
                match RzPdfEditor::pdf::sign::sign_document(&base_bytes, &pfx_bytes, &pw, None, &field) {
                    Ok(b) => b,
                    Err(RzPdfEditor::pdf::sign::SignError::WrongPfxPassword) => {
                        win.set_sign_error("Incorrect password for this certificate.".into());
                        return;
                    }
                    Err(e) => {
                        win.set_sign_error(e.message().into());
                        return;
                    }
                };
            let dest: PathBuf = match s.doc.as_ref().and_then(|d| d.path.clone()) {
                Some(p) => p,
                None => {
                    let suggested = s.doc.as_ref().map(|d| d.title());
                    match save_dialog_path(suggested.as_deref()) {
                        Some(p) => p,
                        None => return,
                    }
                }
            };
            if let Err(e) =
                RzPdfEditor::pdf::document::write_atomic(&dest, &signed_bytes)
            {
                win.set_sign_error(format!("Could not write signed file ({e}).").into());
                return;
            }
            s.pending_sign_rect = None;
            win.set_show_sign_dialog(false);
            win.set_active_tool("select".into());
            s.tool = Tool::Select;
            match RzPdfEditor::pdf::protect::try_open(&dest, None) {
                Ok(RzPdfEditor::pdf::protect::OpenOutcome::Plain(mut new_doc)) => {
                    new_doc.signed =
                        RzPdfEditor::pdf::sign::detect_signatures(&signed_bytes);
                    match s.set_document(new_doc) {
                        Ok(()) => {
                            if let Some(d) = &mut s.doc {
                                d.signed =
                                    RzPdfEditor::pdf::sign::detect_signatures(&signed_bytes);
                                d.dirty = false;
                            }
                            recent::push(&dest);
                            sync(&win, &mut s);
                        }
                        Err(e) => show_error(&win, &e),
                    }
                }
                _ => sync(&win, &mut s),
            }
        });
    }
    {
        let st = state.clone();
        window.on_sign_dialog_cancelled(move || {
            let mut s = st.borrow_mut();
            s.pending_sign_rect = None;
        });
    }

    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_close_document(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            let dirty = s.doc.as_ref().map(|d| d.dirty).unwrap_or(false);
            if dirty {
                s.pending_confirm = Some(ConfirmAction::CloseDocument);
                win.set_confirm_message("Close without saving changes?".into());
            } else {
                s.close_document();
                sync(&win, &mut s);
            }
        });
    }

    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_compress_start(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            let Some(doc) = &s.doc else { return };
            if matches!(
                doc.signed,
                RzPdfEditor::pdf::document::SignState::Signed { .. }
            ) {
                s.pending_confirm = Some(ConfirmAction::CompressSigned);
                win.set_confirm_message(
                    "This document is signed. Compressing it will remove the signature's validity."
                        .into(),
                );
                return;
            }
            if doc.encryption
                != RzPdfEditor::pdf::document::EncryptionState::None
            {
                s.pending_confirm = Some(ConfirmAction::CompressProtected);
                win.set_confirm_message(
                    "This document is protected. Compression saves an unencrypted copy."
                        .into(),
                );
                return;
            }
            open_compress_dialog(&win, &s);
        });
    }
    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_compress_ok(move || {
            let Some(win) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            let quality = win.get_opt_quality().clamp(1, 100) as u8;
            let max_dimension_px = match win.get_opt_maxdim_index() {
                0 => 0,
                1 => 800,
                3 => 1600,
                4 => 2400,
                _ => 1200,
            };
            let suggested = s.doc.as_ref().map(|d| {
                let title = d.title();
                let base = if title.to_lowercase().ends_with(".pdf") {
                    &title[..title.len() - 4]
                } else {
                    &title
                };
                format!("{base}-compressed.pdf")
            });
            let Some(dest) = save_dialog_path(suggested.as_deref()) else {
                return;
            };
            let Some(doc) = &s.doc else { return };
            let options = RzPdfEditor::pdf::optimize::CompressOptions {
                quality,
                max_dimension_px,
            };
            match RzPdfEditor::pdf::optimize::compress_pdf(doc, &dest, options) {
                Ok(report) => {
                    win.set_show_compress_dialog(false);
                    let pct = if report.input_bytes > 0 {
                        100 - (report.output_bytes * 100 / report.input_bytes)
                    } else {
                        0
                    };
                    win.set_error_message(
                        format!(
                            "Compressed: {} → {} ({}% smaller, {} image(s) recompressed). Saved to {}",
                            fmt_bytes(report.input_bytes),
                            fmt_bytes(report.output_bytes),
                            pct,
                            report.images_recompressed,
                            dest.display()
                        )
                        .into(),
                    );
                    recent::push(&dest);
                }
                Err(e) => {
                    win.set_compress_error(e.message().into());
                }
            }
        });
    }
    {
        window.on_compress_cancelled(|| {});
    }

    {
        let drop_api = window.global::<DropApi>();
        drop_api.on_can_drop(|data| RzPdfEditor::app::transfer_has_files(&data));
        let weak = window.as_weak();
        let st = state.clone();
        drop_api.on_dropped_files(move |data| {
            let Some(win) = weak.upgrade() else { return };
            let paths = RzPdfEditor::app::transfer_file_paths(&data);
            let mut s = st.borrow_mut();
            handle_dropped_files(&win, &mut s, paths);
        });
    }
    install_file_drop(&window, &state);

    // Open a file passed on the command line (e.g. double-click association).
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if let Some(arg) = args
            .iter()
            .find(|a| !a.starts_with("--") && RzPdfEditor::app::is_openable_file(std::path::Path::new(a)))
        {
            let mut s = state.borrow_mut();
            handle_dropped_files(&window, &mut s, vec![PathBuf::from(arg)]);
        }
    }

    {
        let weak = window.as_weak();
        let st = state.clone();
        window.on_clear_recent(move || {
            let Some(win) = weak.upgrade() else { return };
            recent::clear();
            let mut s = st.borrow_mut();
            sync(&win, &mut s);
        });
    }

    {
        let weak = window.as_weak();
        window.on_set_default_pdf(move || {
            let Some(win) = weak.upgrade() else { return };
            let exe = match std::env::current_exe() {
                Ok(p) => p,
                Err(e) => {
                    win.set_error_message(
                        format!("Could not locate RzPdfEditor.exe ({e}).").into(),
                    );
                    return;
                }
            };
            match RzPdfEditor::default_app::set_as_default_pdf_handler(&exe) {
                Ok(()) => {
                    win.set_error_message(
                        "RzPdfEditor is registered for PDF files. In the Windows dialog, choose RzPdfEditor to make it the default PDF app."
                            .into(),
                    );
                }
                Err(e) => show_error(&win, &e),
            }
        });
    }

    window.run()?;
    Ok(())
}
