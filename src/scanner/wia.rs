//! WIA (Windows Image Acquisition) scanner implementation.
//!
//! Flow: CoCreate WiaDevMgr -> EnumDeviceInfo -> CreateDevice (IWiaItem2) ->
//! first child item -> set intent/resolution properties -> IWiaTransfer
//! Download with an IWiaTransferCallback that supplies a fresh memory stream
//! per page -> decode + re-encode JPEG.

use std::cell::RefCell;
use std::io::Cursor;
use std::rc::Rc;

use windows::core::{BSTR, Interface, PROPVARIANT};
use windows::Win32::Devices::ImageAcquisition::{
    IWiaDevMgr, IWiaDevMgr2, IWiaItem2, IWiaPropertyStorage, IWiaTransfer, IWiaTransferCallback,
    IWiaTransferCallback_Impl, WIA_DIP_DEV_ID, WIA_DIP_DEV_NAME, WIA_INTENT_IMAGE_TYPE_COLOR,
    WIA_INTENT_IMAGE_TYPE_GRAYSCALE, WIA_IPS_CUR_INTENT, WIA_IPS_XPOS, WIA_IPS_XRES,
    WIA_IPS_YPOS, WIA_IPS_YRES, WiaDevMgr, WiaDevMgr2, WiaTransferParams, IEnumWiaItem2,
};
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::System::Com::StructuredStorage::{
    CreateStreamOnHGlobal, PROPSPEC, PROPSPEC_0, PRSPEC_PROPID,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    STREAM_SEEK, IStream,
};

use crate::errors::UserError;
use crate::pdf::images::ImageData;
use crate::scanner::{Scanner, ScannerDevice};

const NO_SCANNER_MSG: &str = "No scanner found — connect a scanner/printer and try again.";
const SCAN_FAILED_MSG: &str = "Scanning was cancelled or failed.";

fn no_scanner() -> UserError {
    UserError::io(NO_SCANNER_MSG)
}
fn scan_failed(detail: impl std::fmt::Display) -> UserError {
    UserError::io(format!("{SCAN_FAILED_MSG} ({detail})"))
}

struct ComGuard {
    initialized: bool,
}

impl ComGuard {
    fn new() -> ComGuard {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        // S_OK (0) / S_FALSE (1) mean we initialized and must uninitialize.
        ComGuard {
            initialized: hr.0 == 0 || hr.0 == 1,
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.initialized {
            unsafe { CoUninitialize() };
        }
    }
}

fn devmgr() -> Result<IWiaDevMgr2, UserError> {
    // Prefer the WIA 2.0 manager coclass; older Windows builds may only
    // register the legacy WiaDevMgr CLSID.
    let mgr2: windows::core::Result<IWiaDevMgr2> =
        unsafe { CoCreateInstance(&WiaDevMgr2, None, CLSCTX_ALL) };
    match mgr2 {
        Ok(mgr) => Ok(mgr),
        Err(_) => {
            let mgr: IWiaDevMgr =
                unsafe { CoCreateInstance(&WiaDevMgr, None, CLSCTX_ALL) }
                    .map_err(|e| UserError::io(format!("{NO_SCANNER_MSG} ({e})")))?;
            mgr.cast::<IWiaDevMgr2>()
                .map_err(|e| UserError::io(format!("WIA device manager ({e})")))
        }
    }
}

fn propspec(propid: u32) -> PROPSPEC {
    PROPSPEC {
        ulKind: PRSPEC_PROPID,
        Anonymous: PROPSPEC_0 { propid },
    }
}

fn read_string_prop(storage: &IWiaPropertyStorage, propid: u32) -> Option<String> {
    let spec = propspec(propid);
    let mut values = vec![PROPVARIANT::new()];
    unsafe {
        storage
            .ReadMultiple(1, &spec, values.as_mut_ptr())
            .ok()?;
    }
    let bstr = BSTR::try_from(&values[0]).ok()?;
    Some(bstr.to_string())
}

fn write_i32_prop(storage: &IWiaPropertyStorage, propid: u32, value: i32) {
    // Best effort: drivers reject unsupported values individually.
    let spec = propspec(propid);
    let values = [PROPVARIANT::from(value)];
    unsafe {
        let _ = storage.WriteMultiple(1, &spec, values.as_ptr(), 1);
    }
}

#[windows::core::implement(IWiaTransferCallback)]
struct TransferSink {
    streams: Rc<RefCell<Vec<IStream>>>,
}

impl IWiaTransferCallback_Impl for TransferSink_Impl {
    fn TransferCallback(
        &self,
        _lflags: i32,
        _params: *const WiaTransferParams,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn GetNextStream(
        &self,
        _lflags: i32,
        _itemname: &BSTR,
        _fullitemname: &BSTR,
    ) -> windows::core::Result<IStream> {
        let stream = unsafe { CreateStreamOnHGlobal(HGLOBAL::default(), true)? };
        self.streams.borrow_mut().push(stream.clone());
        Ok(stream)
    }
}

fn read_stream(stream: &IStream) -> Result<Vec<u8>, UserError> {
    unsafe {
        let mut pos: u64 = 0;
        stream
            .Seek(0, STREAM_SEEK(2), Some(&mut pos)) // STREAM_SEEK_END
            .map_err(|e| scan_failed(format!("stream seek ({e})")))?;
        let len = pos as usize;
        stream
            .Seek(0, STREAM_SEEK(0), Some(&mut pos)) // STREAM_SEEK_SET
            .map_err(|e| scan_failed(format!("stream seek ({e})")))?;
        let mut buf = vec![0u8; len];
        let mut read: u32 = 0;
        if len > 0 {
            stream
                .Read(buf.as_mut_ptr() as *mut _, len as u32, Some(&mut read))
                .ok()
                .map_err(|e| scan_failed(format!("stream read ({e})")))?;
            buf.truncate(read as usize);
        }
        Ok(buf)
    }
}

fn first_child(root: &IWiaItem2) -> Result<IWiaItem2, UserError> {
    let enum_items: IEnumWiaItem2 = unsafe { root.EnumChildItems(None) }
        .map_err(|e| scan_failed(format!("find scan item ({e})")))?;
    let mut slot: [Option<IWiaItem2>; 1] = [None];
    let mut fetched: u32 = 0;
    unsafe {
        let _ = enum_items.Next(1, slot.as_mut_ptr(), &mut fetched);
    }
    slot[0]
        .take()
        .ok_or_else(|| scan_failed("the scanner exposed no scan item"))
}

#[derive(Debug, Default)]
pub struct WiaScanner;

impl Scanner for WiaScanner {
    fn devices(&self) -> Result<Vec<ScannerDevice>, UserError> {
        let _com = ComGuard::new();
        let mgr = devmgr()?;
        let enumerator = unsafe { mgr.EnumDeviceInfo(1) } // WIA_DEV_INFO_ENUM_LOCAL
            .map_err(|e| UserError::io(format!("{NO_SCANNER_MSG} ({e})")))?;
        let mut devices = Vec::new();
        loop {
            let mut slot: [Option<IWiaPropertyStorage>; 1] = [None];
            let mut fetched: u32 = 0;
            let hr = unsafe { enumerator.Next(1, slot.as_mut_ptr(), &mut fetched) };
            if hr.is_err() || fetched == 0 {
                break;
            }
            let Some(storage) = &slot[0] else { break };
            let id = read_string_prop(storage, WIA_DIP_DEV_ID).unwrap_or_default();
            if id.is_empty() {
                continue;
            }
            let name = read_string_prop(storage, WIA_DIP_DEV_NAME)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Scanner".to_string());
            devices.push(ScannerDevice { id, name });
        }
        if devices.is_empty() {
            Err(no_scanner())
        } else {
            Ok(devices)
        }
    }

    fn scan(
        &self,
        device_id: &str,
        dpi: u32,
        color: bool,
    ) -> Result<Vec<ImageData>, UserError> {
        let _com = ComGuard::new();
        let mgr = devmgr()?;
        let bstr_id = BSTR::from(device_id);
        let root: IWiaItem2 = unsafe { mgr.CreateDevice(0, &bstr_id) }
            .map_err(|e| scan_failed(format!("open scanner ({e})")))?;
        let child = first_child(&root)?;
        let storage: IWiaPropertyStorage = child
            .cast()
            .map_err(|e| scan_failed(format!("scanner properties ({e})")))?;
        let intent = if color {
            WIA_INTENT_IMAGE_TYPE_COLOR as i32
        } else {
            WIA_INTENT_IMAGE_TYPE_GRAYSCALE as i32
        };
        write_i32_prop(&storage, WIA_IPS_CUR_INTENT, intent);
        write_i32_prop(&storage, WIA_IPS_XRES, dpi as i32);
        write_i32_prop(&storage, WIA_IPS_YRES, dpi as i32);
        write_i32_prop(&storage, WIA_IPS_XPOS, 0);
        write_i32_prop(&storage, WIA_IPS_YPOS, 0);

        let transfer: IWiaTransfer = child
            .cast()
            .map_err(|e| scan_failed(format!("scanner transfer ({e})")))?;
        let streams: Rc<RefCell<Vec<IStream>>> = Rc::new(RefCell::new(Vec::new()));
        let callback: IWiaTransferCallback = TransferSink {
            streams: streams.clone(),
        }
        .into();
        unsafe { transfer.Download(0, &callback) }
            .map_err(|e| scan_failed(format!("transfer ({e})")))?;

        let collected = streams.borrow();
        if collected.is_empty() {
            return Err(scan_failed("no image data received"));
        }
        let mut pages = Vec::new();
        for stream in collected.iter() {
            let bytes = read_stream(stream)?;
            if bytes.is_empty() {
                continue;
            }
            let decoded = image::load_from_memory(&bytes)
                .map_err(|e| scan_failed(format!("decode scanned image ({e})")))?;
            let (width_px, height_px) = (decoded.width(), decoded.height());
            let mut jpeg_bytes = Vec::new();
            decoded
                .write_to(&mut Cursor::new(&mut jpeg_bytes), image::ImageFormat::Jpeg)
                .map_err(|e| scan_failed(format!("encode scanned image ({e})")))?;
            pages.push(ImageData {
                jpeg_bytes,
                width_px,
                height_px,
                dpi,
            });
        }
        if pages.is_empty() {
            Err(scan_failed("no image data received"))
        } else {
            Ok(pages)
        }
    }
}
