//! Scanner abstraction: device enumeration + page acquisition.
//! The WIA implementation lives behind [`Scanner`] so tests can use a mock.

use crate::errors::UserError;
use crate::pdf::images::ImageData;

#[derive(Debug, Clone, PartialEq)]
pub struct ScannerDevice {
    pub id: String,
    pub name: String,
}

pub trait Scanner {
    fn devices(&self) -> Result<Vec<ScannerDevice>, UserError>;
    fn scan(
        &self,
        device_id: &str,
        dpi: u32,
        color: bool,
    ) -> Result<Vec<ImageData>, UserError>;
}

#[cfg(any(test, debug_assertions))]
pub struct MockScanner {
    pub pages: Vec<ImageData>,
}

#[cfg(any(test, debug_assertions))]
impl MockScanner {
    pub fn empty() -> Self {
        MockScanner { pages: Vec::new() }
    }
}

#[cfg(any(test, debug_assertions))]
impl Scanner for MockScanner {
    fn devices(&self) -> Result<Vec<ScannerDevice>, UserError> {
        if self.pages.is_empty() {
            Err(UserError::io(
                "No scanner found — connect a scanner/printer and try again.",
            ))
        } else {
            Ok(vec![ScannerDevice {
                id: "mock0".to_string(),
                name: "Mock Scanner".to_string(),
            }])
        }
    }

    fn scan(
        &self,
        _device_id: &str,
        _dpi: u32,
        _color: bool,
    ) -> Result<Vec<ImageData>, UserError> {
        if self.pages.is_empty() {
            Err(UserError::io(
                "No scanner found — connect a scanner/printer and try again.",
            ))
        } else {
            Ok(self.pages.clone())
        }
    }
}

pub mod wia;

pub use wia::WiaScanner;

/// The production scanner: WIA on Windows.
pub fn create_scanner() -> Box<dyn Scanner> {
    Box::new(WiaScanner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::images::ImageData;

    fn tiny_image_data() -> ImageData {
        ImageData {
            jpeg_bytes: vec![0xFF, 0xD8, 0xFF, 0xD9],
            width_px: 200,
            height_px: 100,
            dpi: 96,
        }
    }

    #[test]
    fn mock_scanner_returns_configured_pages() {
        let m = MockScanner {
            pages: vec![tiny_image_data()],
        };
        let got = m.scan("mock0", 200, true).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].width_px, 200);
    }

    #[test]
    fn no_devices_is_a_friendly_error() {
        let err = MockScanner::empty().devices().unwrap_err();
        assert!(err.message().to_lowercase().contains("scanner"));
    }
}
