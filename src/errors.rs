use std::io::Write;
use std::path::PathBuf;

/// Errors shown to the user as plain English; technical detail goes to the log.
#[derive(Debug, thiserror::Error)]
pub enum UserError {
    #[error("Could not open the file: {detail}")]
    OpenFailed { detail: String },
    #[error("Could not save the file: {detail}")]
    SaveFailed { detail: String },
    #[error("A file problem occurred: {detail}")]
    Io { detail: String },
    #[error("This file needs a password to open it.")]
    PasswordRequired,
    #[error("The password you entered is incorrect.")]
    WrongPassword,
}

impl UserError {
    pub fn open(detail: impl std::fmt::Display) -> Self {
        UserError::OpenFailed {
            detail: detail.to_string(),
        }
    }
    pub fn save(detail: impl std::fmt::Display) -> Self {
        UserError::SaveFailed {
            detail: detail.to_string(),
        }
    }
    pub fn io(detail: impl std::fmt::Display) -> Self {
        UserError::Io {
            detail: detail.to_string(),
        }
    }

    /// The sentence shown in a dialog.
    pub fn message(&self) -> String {
        self.to_string()
    }

    /// Append `timestamp + detail` to `%APPDATA%\RzPdfEditor\log.txt`.
    pub fn log_error(&self) {
        let Some(path) = log_path() else { return };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let _ = writeln!(f, "[{secs}] {self:?}");
        }
    }
}

pub fn log_path() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("RzPdfEditor").join("log.txt"))
}
