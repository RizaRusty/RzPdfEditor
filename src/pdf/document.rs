use std::path::{Path, PathBuf};

use lopdf::{Document as LopdfDocument, Object};

use crate::errors::UserError;
use crate::pdf::geom::PdfRect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignState {
    Unsigned,
    Signed { self_signed: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncryptionState {
    None,
    OwnerLocked,
    UserPasswordOpened,
}

#[derive(Debug)]
pub struct PdfDoc {
    pub path: Option<PathBuf>,
    pub doc: LopdfDocument,
    pub version: u64,
    pub signed: SignState,
    pub encryption: EncryptionState,
    pub dirty: bool,
}

const FALLBACK_MEDIABOX: PdfRect = PdfRect {
    x1: 0.0,
    y1: 0.0,
    x2: 595.0,
    y2: 842.0,
};

impl PdfDoc {
    pub fn title(&self) -> String {
        match &self.path {
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Untitled".to_string()),
            None => "Untitled".to_string(),
        }
    }

    pub fn page_count(&self) -> usize {
        self.doc.get_pages().len()
    }

    /// MediaBox of a 1-based page, walking up the /Parent chain if needed.
    pub fn mediabox(&self, page_1based: u32) -> PdfRect {
        let pages = self.doc.get_pages();
        let Some(page_id) = pages.get(&page_1based).copied() else {
            return FALLBACK_MEDIABOX;
        };
        let mut current = Some(page_id);
        for _ in 0..16 {
            let Some(id) = current else { break };
            let Ok(obj) = self.doc.get_object(id) else {
                break;
            };
            let Ok(dict) = obj.as_dict() else { break };
            if let Ok(mb_obj) = dict.get(b"MediaBox") {
                if let Some(rect) = rect_from_object(&self.doc, mb_obj) {
                    return rect;
                }
            }
            current = dict
                .get(b"Parent")
                .ok()
                .and_then(|o| o.as_reference().ok());
        }
        FALLBACK_MEDIABOX
    }

    /// 1-based page number → lopdf object id.
    pub fn page_id(&self, page_1based: u32) -> Option<lopdf::ObjectId> {
        self.doc.get_pages().get(&page_1based).copied()
    }

    pub fn bump(&mut self) {
        self.version = self.version.wrapping_add(1);
        self.dirty = true;
    }
}

/// Borrow the dictionary of a (possibly stream) object, for callers that
/// only accept lopdf's Dictionary type.
pub fn document_dict<'a>(
    doc: &'a LopdfDocument,
    id: lopdf::ObjectId,
) -> Result<&'a lopdf::Dictionary, lopdf::Error> {
    doc.get_dictionary(id)
}

fn rect_from_object(doc: &LopdfDocument, obj: &Object) -> Option<PdfRect> {
    let resolved;
    let obj = match obj {
        Object::Reference(id) => {
            resolved = doc.get_object(*id).ok()?;
            resolved
        }
        other => other,
    };
    let arr = obj.as_array().ok()?;
    if arr.len() != 4 {
        return None;
    }
    let mut vals = [0f32; 4];
    for (i, v) in arr.iter().enumerate() {
        vals[i] = v.as_float().ok()?;
    }
    Some(PdfRect {
        x1: vals[0],
        y1: vals[1],
        x2: vals[2],
        y2: vals[3],
    })
}

pub fn from_loaded(path: &Path, doc: LopdfDocument, encryption: EncryptionState) -> PdfDoc {
    PdfDoc {
        path: Some(path.to_path_buf()),
        doc,
        version: 0,
        signed: SignState::Unsigned,
        encryption,
        dirty: false,
    }
}

/// Open a PDF without prompting: encrypted files that need a user password
/// surface as `UserError::PasswordRequired` (see `protect::try_open`).
pub fn open_plain(path: &Path) -> Result<PdfDoc, UserError> {
    use crate::pdf::protect::{OpenOutcome, try_open};
    match try_open(path, None)? {
        OpenOutcome::Plain(doc) => Ok(doc),
        OpenOutcome::NeedsUserPassword { .. } => Err(UserError::PasswordRequired),
    }
}

/// Serialize the document to bytes (lopdf 0.48 `save_to` needs `&mut`, so we
/// write from a clone — this keeps the `&PdfDoc` signature from the plan).
pub fn save_to_bytes(doc: &PdfDoc) -> Result<Vec<u8>, UserError> {
    let mut clone = doc.doc.clone();
    let mut buf: Vec<u8> = Vec::new();
    clone
        .save_to(&mut buf)
        .map_err(|e| UserError::save(e.to_string()))?;
    Ok(buf)
}

/// Write bytes via a sibling temp file + rename, so a failure mid-write
/// never truncates the destination file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), UserError> {
    let tmp_name = format!(
        ".{}.rzp-tmp-{}",
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "rzp-out".to_string()),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp_path)?;
        use std::io::Write;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp_path, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    result.map_err(|e| UserError::io(format!("{} ({e})", path.display())))
}

pub fn save_full(doc: &PdfDoc, path: &Path) -> Result<(), UserError> {
    let bytes = save_to_bytes(doc).map_err(|e| match e {
        UserError::SaveFailed { .. } => UserError::save(format!("{}: {e}", path.display())),
        other => other,
    })?;
    write_atomic(path, &bytes).map_err(|e| match e {
        UserError::Io { detail } => UserError::save(format!("{}: {detail}", path.display())),
        other => other,
    })
}
