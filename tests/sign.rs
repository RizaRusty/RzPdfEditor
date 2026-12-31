mod support;

use std::path::PathBuf;
use std::process::Command;

use sha2::{Digest, Sha256};

use RzPdfEditor::pdf::document::SignState;
use RzPdfEditor::pdf::geom::PdfRect;
use RzPdfEditor::pdf::sign::{self, SignError, SignatureField};

fn field_on_page1() -> SignatureField {
    SignatureField {
        page_1based: 1,
        rect: PdfRect {
            x1: 100.0,
            y1: 100.0,
            x2: 300.0,
            y2: 150.0,
        },
        signer: "Test Signer".to_string(),
        reason: "Testing".to_string(),
        location: "Testville".to_string(),
    }
}

/// Self-signed RSA pfx via the openssl CLI (also exercises parsing of
/// openssl-produced PBES2/AES-256 PKCS#12 files).
fn make_test_pfx(password: &str) -> (Vec<u8>, bool) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("rzp_pfx_{}_{}", std::process::id(), n));
    std::fs::create_dir_all(&dir).unwrap();
    let key = dir.join("key.pem");
    let cert = dir.join("cert.pem");
    let pfx_path = dir.join("test.pfx");
    let openssl = openssl_path();
    let st = Command::new(&openssl)
        .args([
            "req", "-x509", "-newkey", "rsa:2048", "-keyout",
            &key.to_string_lossy(), "-out", &cert.to_string_lossy(), "-days", "365",
            "-nodes", "-subj", "/CN=Test Signer",
        ])
        .status()
        .expect("run openssl req");
    assert!(st.success(), "openssl req failed");
    let st = Command::new(&openssl)
        .args([
            "pkcs12", "-export", "-inkey", &key.to_string_lossy(), "-in",
            &cert.to_string_lossy(), "-out", &pfx_path.to_string_lossy(), "-passout",
            &format!("pass:{password}"), "-name", "signer",
        ])
        .status()
        .expect("run openssl pkcs12");
    assert!(st.success(), "openssl pkcs12 failed");
    let bytes = std::fs::read(&pfx_path).expect("read generated pfx");
    let _ = std::fs::remove_dir_all(&dir);
    (bytes, true)
}

fn openssl_path() -> String {
    if let Ok(p) = std::env::var("OPENSSL_PATH") {
        return p;
    }
    for cand in [
        r"C:\Program Files\Git\usr\bin\openssl.exe",
        r"C:\Program Files\Git\mingw64\bin\openssl.exe",
    ] {
        if std::path::Path::new(cand).exists() {
            return cand.to_string();
        }
    }
    "openssl".to_string()
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn parse_byte_range(bytes: &[u8], occurrence: usize) -> [i64; 4] {
    let needle = b"/ByteRange";
    let mut pos = 0usize;
    for _ in 0..=occurrence {
        pos = find_subslice(&bytes[pos..], needle).map(|p| p + pos + needle.len()).unwrap();
    }
    let open = bytes[pos..].iter().position(|b| *b == b'[').unwrap() + pos;
    let close = bytes[open..].iter().position(|b| *b == b']').unwrap() + open;
    let text = std::str::from_utf8(&bytes[open + 1..close]).unwrap();
    let nums: Vec<i64> = text
        .split_whitespace()
        .map(|t| t.parse::<i64>().unwrap())
        .collect();
    [nums[0], nums[1], nums[2], nums[3]]
}

fn extract_detached_all(bytes: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut out = Vec::new();
    let mut idx = 0usize;
    while let Some(rel) = find_subslice(&bytes[idx..], b"/ByteRange") {
        let n = out.len();
        let _ = rel;
        // ByteRange [start1 len1 start2 len2]
        let [s1, l1, s2, l2] = parse_byte_range(bytes, n);
        let (s1, l1, s2, l2) = (s1 as usize, l1 as usize, s2 as usize, l2 as usize);
        let mut msg2 = bytes[s1..s1 + l1].to_vec();
        msg2.extend_from_slice(&bytes[s2..s2 + l2]);
        // Contents hex for this signature: search from this ByteRange onward
        // (the /Contents key precedes the excluded '<' range).
        let search_from = idx;
        let cpos = find_subslice(&bytes[search_from..], b"/Contents")
            .map(|p| p + search_from)
            .unwrap();
        let hex_start = bytes[cpos..]
            .iter()
            .position(|ch| *ch == b'<')
            .unwrap()
            + cpos
            + 1;
        let hex_end = bytes[hex_start..]
            .iter()
            .position(|ch| *ch == b'>')
            .unwrap()
            + hex_start;
        let hex: Vec<u8> = bytes[hex_start..hex_end]
            .iter()
            .filter(|ch| ch.is_ascii_hexdigit())
            .copied()
            .collect();
        let mut der = Vec::with_capacity(hex.len() / 2);
        let mut i = 0;
        while i + 1 < hex.len() {
            let byte = u8::from_str_radix(std::str::from_utf8(&hex[i..i + 2]).unwrap(), 16).unwrap();
            der.push(byte);
            i += 2;
        }
        // Trim zero padding via DER length.
        if der.len() >= 2 && der[0] == 0x30 {
            let (len, hdr) = if der[1] & 0x80 == 0 {
                (der[1] as usize, 2)
            } else {
                let nbytes = (der[1] & 0x7f) as usize;
                let mut v = 0usize;
                for k in 0..nbytes {
                    v = (v << 8) | der[2 + k] as usize;
                }
                (v, 2 + nbytes)
            };
            der.truncate(hdr + len);
        }
        out.push((msg2, der));
        idx = s2 + l2;
    }
    out
}

fn byterange_hash_matches_cms(bytes: &[u8]) -> bool {
    let parts = extract_detached_all(bytes);
    let Some((msg, der)) = parts.first() else {
        return false;
    };
    let digest = Sha256::digest(msg);
    // OID messageDigest 1.2.840.113549.1.9.4 then SET -> OCTET STRING value.
    let oid: [u8; 11] = [0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x04];
    let Some(pos) = find_subslice(der, &oid) else {
        return false;
    };
    // After OID: 31 <len> 04 20 <32 bytes>
    let mut i = pos + oid.len();
    if der.get(i) != Some(&0x31) {
        return false;
    }
    i += 1;
    if der.get(i).map(|b| b & 0x80 != 0).unwrap_or(false) {
        i += (der[i] & 0x7f) as usize + 1;
    } else {
        i += 1;
    }
    if der.get(i) != Some(&0x04) {
        return false;
    }
    i += 1;
    if der.get(i) != Some(&32u8) {
        return false;
    }
    i += 1;
    der.get(i..i + 32) == Some(&digest[..])
}

fn verify_with_openssl(msg: &[u8], der: &[u8], tag: &str) -> bool {
    let dir = std::env::temp_dir();
    let msg_path: PathBuf = dir.join(format!("rzp_sign_msg_{}.bin", tag));
    let sig_path: PathBuf = dir.join(format!("rzp_sign_sig_{}.der", tag));
    let out_path: PathBuf = dir.join(format!("rzp_sign_out_{}.bin", tag));
    std::fs::write(&msg_path, msg).unwrap();
    std::fs::write(&sig_path, der).unwrap();
    let status = Command::new(openssl_path())
        .args([
            "cms",
            "-verify",
            "-inform",
            "DER",
            "-in",
            &sig_path.to_string_lossy(),
            "-binary",
            "-content",
            &msg_path.to_string_lossy(),
            "-noverify",
            "-out",
            &out_path.to_string_lossy(),
        ])
        .status();
    match status {
        Ok(s) if s.success() => std::fs::read(&out_path).map(|o| o == msg).unwrap_or(false),
        _ => false,
    }
}

#[test]
fn sign_then_verify_with_openssl() {
    let (pfx, _) = make_test_pfx("testpw");
    let original = support::make_pdf(1);
    let signed = sign::sign_document(&original, &pfx, "testpw", None, &field_on_page1()).unwrap();
    assert!(signed.len() > original.len(), "incremental append grew the file");
    assert!(byterange_hash_matches_cms(&signed));
    let parts = extract_detached_all(&signed);
    assert_eq!(parts.len(), 1);
    assert!(
        verify_with_openssl(&parts[0].0, &parts[0].1, "one"),
        "openssl cms -verify must accept our detached signature"
    );
}

#[test]
fn second_signature_verifies_and_first_survives() {
    let (pfx, _) = make_test_pfx("testpw");
    let once =
        sign::sign_document(&support::make_pdf(1), &pfx, "testpw", None, &field_on_page1()).unwrap();
    let twice = sign::sign_document(&once, &pfx, "testpw", None, &field_on_page1()).unwrap();
    assert_eq!(
        sign::detect_signatures(&twice),
        SignState::Signed { self_signed: true }
    );
    let parts = extract_detached_all(&twice);
    assert_eq!(parts.len(), 2);
    for (i, (msg, der)) in parts.iter().enumerate() {
        assert!(
            verify_with_openssl(msg, der, &format!("two{i}")),
            "signature {i} must verify"
        );
    }
}

#[test]
fn wrong_pfx_password_is_an_error_not_a_panic() {
    let (pfx, _) = make_test_pfx("right");
    let e = sign::sign_document(&support::make_pdf(1), &pfx, "wrong", None, &field_on_page1())
        .unwrap_err();
    assert!(matches!(e, SignError::WrongPfxPassword), "{e:?}");
}

#[test]
fn detect_signatures_on_unsigned_is_unsigned() {
    assert_eq!(
        sign::detect_signatures(&support::make_pdf(1)),
        SignState::Unsigned
    );
}
