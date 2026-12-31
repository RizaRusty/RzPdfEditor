use std::path::Path;

use RzPdfEditor::default_app::{PROGID, open_command_for};

#[test]
fn open_command_quotes_exe_and_placeholder() {
    let cmd = open_command_for(Path::new(r"C:\Apps\Rz Pdf Editor\RzPdfEditor.exe"));
    assert_eq!(cmd, r#""C:\Apps\Rz Pdf Editor\RzPdfEditor.exe" "%1""#);
}

#[test]
fn progid_is_stable() {
    assert_eq!(PROGID, "RzPdfEditor.PDF");
}
