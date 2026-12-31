use std::path::{Path, PathBuf};

use lopdf::Document as LopdfDocument;

use crate::errors::UserError;
use crate::pdf::document::{EncryptionState, PdfDoc, from_loaded, save_full};

#[derive(Debug)]
pub enum OpenOutcome {
    Plain(PdfDoc),
    NeedsUserPassword { path: PathBuf },
}

fn load_lopdf(path: &Path) -> Result<LopdfDocument, UserError> {
    LopdfDocument::load(path).map_err(|e| UserError::open(format!("{} ({e})", path.display())))
}

/// Single open entry point: plain files open directly; owner-locked files
/// open with the empty password; user-locked files require a password.
pub fn try_open(path: &Path, user_password: Option<&str>) -> Result<OpenOutcome, UserError> {
    let mut lop = load_lopdf(path)?;
    if lop.trailer.get(b"Encrypt").is_err() {
        // lopdf's loader auto-decrypts with the empty password and strips
        // /Encrypt; `encryption_state` records that the file was encrypted.
        let state = if lop.encryption_state.is_some() {
            EncryptionState::OwnerLocked
        } else {
            EncryptionState::None
        };
        return Ok(OpenOutcome::Plain(from_loaded(path, lop, state)));
    }

    // Attempt 1: empty password (owner-locked files open this way).
    let mut attempt = lop.clone();
    if attempt.decrypt("").is_ok() {
        return Ok(OpenOutcome::Plain(from_loaded(
            path,
            attempt,
            EncryptionState::OwnerLocked,
        )));
    }

    // Attempt 2: supplied user password.
    if let Some(pw) = user_password {
        match lop.decrypt(pw) {
            Ok(()) => {
                return Ok(OpenOutcome::Plain(from_loaded(
                    path,
                    lop,
                    EncryptionState::UserPasswordOpened,
                )));
            }
            Err(_) => return Err(UserError::WrongPassword),
        }
    }

    Ok(OpenOutcome::NeedsUserPassword {
        path: path.to_path_buf(),
    })
}

/// Save a copy without encryption. The in-memory document was already
/// decrypted by `try_open` (lopdf strips `/Encrypt` on decrypt), so this is
/// a normal full save of the decrypted objects.
pub fn save_unprotected(doc: &PdfDoc, dest: &Path) -> Result<(), UserError> {
    save_full(doc, dest)
}
