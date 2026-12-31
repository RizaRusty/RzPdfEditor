use std::path::{Path, PathBuf};

use RzPdfEditor::pdf::document::EncryptionState;
use RzPdfEditor::pdf::protect::{self, OpenOutcome};

fn temp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("rzp_protect_{}_{}", std::process::id(), name))
}

#[test]
fn owner_locked_opens_with_empty_password() {
    let out = protect::try_open(Path::new("tests/fixtures/owner_locked.pdf"), None).unwrap();
    assert!(matches!(out, OpenOutcome::Plain(d) if d.encryption == EncryptionState::OwnerLocked));
}

#[test]
fn user_locked_needs_password_then_opens() {
    let p = Path::new("tests/fixtures/user_locked.pdf");
    assert!(matches!(
        protect::try_open(p, None).unwrap(),
        OpenOutcome::NeedsUserPassword { .. }
    ));
    let out = protect::try_open(p, Some("secret")).unwrap();
    assert!(matches!(out, OpenOutcome::Plain(d) if d.encryption == EncryptionState::UserPasswordOpened));
    let err = protect::try_open(p, Some("wrong")).unwrap_err();
    assert!(
        matches!(err, RzPdfEditor::errors::UserError::WrongPassword),
        "{err:?}"
    );
}

#[test]
fn save_unprotected_output_opens_without_password() {
    let doc = match protect::try_open(Path::new("tests/fixtures/owner_locked.pdf"), None).unwrap() {
        OpenOutcome::Plain(d) => d,
        _ => panic!("expected Plain"),
    };
    let dest = temp_path("rzp_unprotected.pdf");
    protect::save_unprotected(&doc, &dest).unwrap();
    let again = protect::try_open(&dest, None).unwrap();
    assert!(matches!(again, OpenOutcome::Plain(d) if d.encryption == EncryptionState::None));
}
