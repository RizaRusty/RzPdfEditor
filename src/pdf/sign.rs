use std::time::{SystemTime, UNIX_EPOCH};

use lopdf::{Dictionary, Document as LopdfDocument, IncrementalDocument, Object};
use p12_keystore::{KeyStore, Pkcs12ImportPolicy};
use rsa::pkcs1v15::Pkcs1v15Sign;
use rsa::pkcs8::DecodePrivateKey;
use rsa::RsaPrivateKey;
use sha2::{Digest, Sha256};

use crate::pdf::document::SignState;
use crate::pdf::geom::PdfRect;
use crate::pdf::images::fmt_num;

pub const SIGNATURE_PLACEHOLDER_BYTES: usize = 8192;

#[derive(Debug, Clone, PartialEq)]
pub struct SignatureField {
    pub page_1based: u32,
    pub rect: PdfRect,
    pub signer: String,
    pub reason: String,
    pub location: String,
}

#[derive(Debug, thiserror::Error)]
pub enum SignError {
    #[error("The password for this certificate is incorrect.")]
    WrongPfxPassword,
    #[error("Could not read the certificate file: {0}")]
    BadPfx(String),
    #[error("This certificate's signature is too large for the reserved placeholder.")]
    SignatureTooLarge,
    #[error("This document cannot be signed: {0}")]
    InvalidDocument(String),
    #[error("Only RSA certificates are supported for signing: {0}")]
    UnsupportedKey(String),
}

impl SignError {
    pub fn message(&self) -> String {
        self.to_string()
    }
}

// ---------------------------------------------------------------- DER helpers

fn der_len(len: usize) -> Vec<u8> {
    if len < 0x80 {
        vec![len as u8]
    } else {
        let mut bytes = Vec::new();
        let mut v = len;
        while v > 0 {
            bytes.push((v & 0xFF) as u8);
            v >>= 8;
        }
        bytes.reverse();
        let mut out = vec![0x80 | bytes.len() as u8];
        out.extend_from_slice(&bytes);
        out
    }
}

fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    out.extend_from_slice(&der_len(content.len()));
    out.extend_from_slice(content);
    out
}

fn seq(parts: &[Vec<u8>]) -> Vec<u8> {
    tlv(0x30, &concat(parts))
}

fn set_of(mut parts: Vec<Vec<u8>>) -> Vec<u8> {
    parts.sort();
    tlv(0x31, &concat(&parts))
}

fn concat(parts: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for p in parts {
        out.extend_from_slice(p);
    }
    out
}

fn oid(components: &[u32]) -> Vec<u8> {
    let mut content = vec![(components[0] * 40 + components[1]) as u8];
    for &c in &components[2..] {
        if c == 0 {
            content.push(0);
            continue;
        }
        let mut stack = Vec::new();
        let mut v = c;
        while v > 0 {
            stack.push((v & 0x7F) as u8);
            v >>= 7;
        }
        stack.reverse();
        let n = stack.len();
        for (i, b) in stack.iter_mut().enumerate() {
            if i + 1 < n {
                *b |= 0x80;
            }
        }
        content.extend_from_slice(&stack);
    }
    tlv(0x06, &content)
}

fn integer_content(bytes: &[u8]) -> Vec<u8> {
    // Minimal two's-complement: strip redundant leading zeros, sign-pad.
    let mut start = 0;
    while start + 1 < bytes.len() && bytes[start] == 0 && bytes[start + 1] & 0x80 == 0 {
        start += 1;
    }
    let mut out = bytes[start..].to_vec();
    if out.is_empty() {
        out.push(0);
    }
    if out[0] & 0x80 != 0 {
        let mut padded = vec![0u8];
        padded.extend_from_slice(&out);
        out = padded;
    }
    out
}

fn der_integer_from_content(bytes: &[u8]) -> Vec<u8> {
    tlv(0x02, &integer_content(bytes))
}

fn der_integer_i64(v: i64) -> Vec<u8> {
    der_integer_from_content(&v.to_be_bytes())
}

fn der_octet_string(bytes: &[u8]) -> Vec<u8> {
    tlv(0x04, bytes)
}

fn der_null() -> Vec<u8> {
    vec![0x05, 0x00]
}

fn sha256_alg_id() -> Vec<u8> {
    seq(&[oid(&[2, 16, 840, 1, 101, 3, 4, 2, 1]), der_null()])
}

fn rsa_alg_id() -> Vec<u8> {
    seq(&[oid(&[1, 2, 840, 113549, 1, 1, 1]), der_null()])
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    // Howard Hinnant's civil-from-days algorithm.
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn now_utc() -> (i64, u32, u32, u32, u32, u32) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    (
        y,
        mo,
        d,
        (tod / 3600) as u32,
        ((tod % 3600) / 60) as u32,
        (tod % 60) as u32,
    )
}

fn utc_time_der() -> Vec<u8> {
    let (y, mo, d, h, mi, s) = now_utc();
    let text = format!(
        "{:02}{:02}{:02}{:02}{:02}{:02}Z",
        y.rem_euclid(100),
        mo,
        d,
        h,
        mi,
        s
    );
    tlv(0x17, text.as_bytes())
}

fn pdf_date_string() -> String {
    let (y, mo, d, h, mi, s) = now_utc();
    format!("D:{y:04}{mo:02}{d:02}{h:02}{mi:02}{s:02}+00'00'")
}

// ------------------------------------------------------------- DER reading

struct TlvInfo {
    tag: u8,
    start: usize,
    content_start: usize,
    content_len: usize,
    total_len: usize,
}

fn read_tlv(bytes: &[u8], offset: usize) -> Option<TlvInfo> {
    let tag = *bytes.get(offset)?;
    let first_len = *bytes.get(offset + 1)? as usize;
    let (len, header_len) = if first_len & 0x80 == 0 {
        (first_len, 2usize)
    } else {
        let n = first_len & 0x7F;
        if n == 0 || n > 4 {
            return None;
        }
        let mut v = 0usize;
        for i in 0..n {
            v = (v << 8) | *bytes.get(offset + 2 + i)? as usize;
        }
        (v, 2 + n)
    };
    Some(TlvInfo {
        tag,
        start: offset,
        content_start: offset + header_len,
        content_len: len,
        total_len: header_len + len,
    })
}

fn children_of(bytes: &[u8], content_start: usize, content_len: usize) -> Vec<TlvInfo> {
    let mut out = Vec::new();
    let mut pos = content_start;
    let end = content_start + content_len;
    while pos < end {
        let Some(info) = read_tlv(bytes, pos) else { break };
        if info.total_len == 0 {
            break;
        }
        pos += info.total_len;
        out.push(info);
    }
    out
}

struct ParsedCert {
    serial_content: Vec<u8>,
    issuer_der: Vec<u8>,
    subject_der: Vec<u8>,
}

fn parse_cert(der: &[u8]) -> Option<ParsedCert> {
    let outer = read_tlv(der, 0)?;
    let outer_children = children_of(der, outer.content_start, outer.content_len);
    let tbs = outer_children.first()?;
    let tbs_children = children_of(der, tbs.content_start, tbs.content_len);
    let mut idx = 0;
    if tbs_children.first().map(|c| c.tag) == Some(0xA0) {
        idx = 1;
    }
    let serial = tbs_children.get(idx)?;
    let issuer = tbs_children.get(idx + 2)?;
    let subject = tbs_children.get(idx + 4)?;
    Some(ParsedCert {
        serial_content: der[serial.content_start..serial.content_start + serial.content_len]
            .to_vec(),
        issuer_der: der[issuer.start..issuer.start + issuer.total_len].to_vec(),
        subject_der: der[subject.start..subject.start + subject.total_len].to_vec(),
    })
}

fn first_cert_from_cms(der: &[u8]) -> Option<Vec<u8>> {
    let outer = read_tlv(der, 0)?;
    let outer_children = children_of(der, outer.content_start, outer.content_len);
    let explicit = outer_children.iter().find(|c| c.tag == 0xA0)?;
    let sd = read_tlv(der, explicit.content_start)?;
    let sd_children = children_of(der, sd.content_start, sd.content_len);
    // version, digestAlgorithms, contentInfo, [0] certificates, ...
    let certs = sd_children.iter().find(|c| c.tag == 0xA0)?;
    let cert = read_tlv(der, certs.content_start)?;
    Some(der[cert.start..cert.start + cert.total_len].to_vec())
}

// --------------------------------------------------------------- PKCS#12 load

fn load_signer(
    pfx_bytes: &[u8],
    password: &str,
) -> Result<(Vec<u8>, RsaPrivateKey), SignError> {
    let store = KeyStore::from_pkcs12(pfx_bytes, password, Pkcs12ImportPolicy::Strict)
        .map_err(|e| match e {
            p12_keystore::error::Error::MacError(_) | p12_keystore::error::Error::UnpadError => {
                SignError::WrongPfxPassword
            }
            other => SignError::BadPfx(other.to_string()),
        })?;
    let (_, chain) = store
        .private_key_chain()
        .ok_or_else(|| SignError::BadPfx("no private key found in the certificate file".into()))?;
    let cert_der = chain
        .certs()
        .first()
        .ok_or_else(|| SignError::BadPfx("no certificate found in the certificate file".into()))?
        .as_der()
        .to_vec();
    let key = chain.key();
    if key.oid().to_string() != "1.2.840.113549.1.1.1" {
        return Err(SignError::UnsupportedKey(format!(
            "key algorithm {}",
            key.oid()
        )));
    }
    let rsa_key = RsaPrivateKey::from_pkcs8_der(key.as_der())
        .map_err(|e| SignError::BadPfx(format!("private key ({e})")))?;
    Ok((cert_der, rsa_key))
}

/// Best-effort CN extraction from the leaf certificate in a PFX (for
/// pre-filling the signer name field). Returns None on any failure.
pub fn signer_name_from_pfx(pfx_bytes: &[u8], password: &str) -> Option<String> {
    let store = KeyStore::from_pkcs12(pfx_bytes, password, Pkcs12ImportPolicy::Strict).ok()?;
    let (_, chain) = store.private_key_chain()?;
    let subject = chain.certs().first()?.subject().to_string();
    for part in subject.split(',') {
        let part = part.trim();
        if let Some(cn) = part.strip_prefix("CN=") {
            let cn = cn.trim().trim_matches('"');
            if !cn.is_empty() {
                return Some(cn.to_string());
            }
        }
    }
    None
}

// ----------------------------------------------------------------- CMS build

fn build_cms_detached(
    digest: &[u8; 32],
    cert_der: &[u8],
    key: &RsaPrivateKey,
) -> Result<Vec<u8>, SignError> {
    let parsed =
        parse_cert(cert_der).ok_or_else(|| SignError::BadPfx("certificate parse".into()))?;
    let attr_content_type = seq(&[
        oid(&[1, 2, 840, 113549, 1, 9, 3]),
        set_of(vec![oid(&[1, 2, 840, 113549, 1, 7, 1])]),
    ]);
    let attr_signing_time = seq(&[
        oid(&[1, 2, 840, 113549, 1, 9, 5]),
        set_of(vec![utc_time_der()]),
    ]);
    let attr_message_digest = seq(&[
        oid(&[1, 2, 840, 113549, 1, 9, 4]),
        set_of(vec![der_octet_string(digest)]),
    ]);
    let mut attrs = vec![attr_content_type, attr_signing_time, attr_message_digest];
    attrs.sort();
    let attrs_content = concat(&attrs);
    let signed_attrs_set_der = tlv(0x31, &attrs_content);
    let signed_attrs_digest = Sha256::digest(&signed_attrs_set_der);
    let signature = key
        .sign(
            Pkcs1v15Sign::new::<Sha256>(),
            &signed_attrs_digest,
        )
        .map_err(|e| SignError::BadPfx(format!("RSA signing ({e})")))?;

    let issuer_and_serial = seq(&[
        parsed.issuer_der.clone(),
        der_integer_from_content(&parsed.serial_content),
    ]);
    let signer_info = seq(&[
        der_integer_i64(1),
        issuer_and_serial,
        sha256_alg_id(),
        tlv(0xA0, &attrs_content),
        rsa_alg_id(),
        der_octet_string(&signature),
    ]);
    let signed_data = seq(&[
        der_integer_i64(1),
        set_of(vec![sha256_alg_id()]),
        seq(&[oid(&[1, 2, 840, 113549, 1, 7, 1])]),
        tlv(0xA0, cert_der),
        set_of(vec![signer_info]),
    ]);
    Ok(seq(&[
        oid(&[1, 2, 840, 113549, 1, 7, 2]),
        tlv(0xA0, &signed_data),
    ]))
}

// ----------------------------------------------------------- detection

fn resolve(doc: &LopdfDocument, obj: &Object) -> Object {
    match obj {
        Object::Reference(id) => doc.get_object(*id).cloned().unwrap_or(Object::Null),
        other => other.clone(),
    }
}

fn signature_dicts(doc: &LopdfDocument) -> Vec<Dictionary> {
    let mut out = Vec::new();
    for obj in doc.objects.values() {
        let Ok(dict) = obj.as_dict() else { continue };
        let is_sig_type = match dict.get(b"Type") {
            Ok(o) => {
                let resolved = resolve(doc, o);
                matches!(resolved.as_name(), Ok(n) if n == b"Sig")
            }
            Err(_) => false,
        };
        let has_range = dict.has(b"ByteRange") && dict.has(b"Contents");
        if is_sig_type || has_range {
            out.push(dict.clone());
        }
    }
    out
}

pub fn signature_count(bytes: &[u8]) -> usize {
    match LopdfDocument::load_mem(bytes) {
        Ok(doc) => signature_dicts(&doc).len(),
        Err(_) => 0,
    }
}

pub fn detect_signatures(bytes: &[u8]) -> SignState {
    let Ok(doc) = LopdfDocument::load_mem(bytes) else {
        return SignState::Unsigned;
    };
    let sigs = signature_dicts(&doc);
    if sigs.is_empty() {
        return SignState::Unsigned;
    }
    let self_signed = sigs.first().and_then(|dict| {
        let contents = resolve(&doc, dict.get(b"Contents").ok()?);
        let der = contents.as_str().ok()?;
        let cert = first_cert_from_cms(der)?;
        let parsed = parse_cert(&cert)?;
        Some(parsed.issuer_der == parsed.subject_der)
    });
    SignState::Signed {
        self_signed: self_signed.unwrap_or(false),
    }
}

// ------------------------------------------------------------------ signing

fn escape_literal(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            _ => out.push(c),
        }
    }
    out
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

pub fn sign_document(
    original: &[u8],
    pfx_bytes: &[u8],
    pfx_password: &str,
    _cert_is_self_signed_hint: Option<bool>,
    field: &SignatureField,
) -> Result<Vec<u8>, SignError> {
    let (cert_der, key) = load_signer(pfx_bytes, pfx_password)?;
    let prev = LopdfDocument::load_mem(original)
        .map_err(|e| SignError::InvalidDocument(format!("load ({e})")))?;
    let page_id = prev
        .get_pages()
        .get(&field.page_1based)
        .copied()
        .ok_or_else(|| {
            SignError::InvalidDocument(format!("page {} does not exist", field.page_1based))
        })?;
    // Existing annot refs on the page (preserved in the updated page object).
    let existing_annots: Vec<Object> = prev
        .get_dictionary(page_id)
        .and_then(|d| d.get(b"Annots"))
        .map(|o| resolve(&prev, o))
        .and_then(|o| o.as_array().cloned())
        .unwrap_or_default();
    let sig_number = signature_dicts(&prev).len() + 1;
    let field_name = format!("Signature{sig_number}");
    let rect = field.rect.normalized();
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return Err(SignError::InvalidDocument(
            "signature field has no area".into(),
        ));
    }

    let mut inc = IncrementalDocument::create_from(original.to_vec(), prev);
    let nd = &mut inc.new_document;

    // Font for the appearance stream.
    let mut font = Dictionary::new();
    font.set(b"Type".to_vec(), Object::Name(b"Font".to_vec()));
    font.set(b"Subtype".to_vec(), Object::Name(b"Type1".to_vec()));
    font.set(b"BaseFont".to_vec(), Object::Name(b"Helvetica".to_vec()));
    font.set(
        b"Encoding".to_vec(),
        Object::Name(b"WinAnsiEncoding".to_vec()),
    );
    let font_id = nd
        .try_add_object(Object::Dictionary(font))
        .map_err(|e| SignError::InvalidDocument(format!("font ({e})")))?;

    // Appearance stream with signer/date text.
    let (y, mo, d, h, mi, _s) = now_utc();
    let mut lines: Vec<String> = Vec::new();
    if !field.signer.is_empty() {
        lines.push(field.signer.clone());
    }
    lines.push(format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02} UTC"));
    if !field.reason.is_empty() {
        lines.push(field.reason.clone());
    }
    if !field.location.is_empty() {
        lines.push(field.location.clone());
    }
    let mut appearance = String::new();
    let mut ty = rect.height() - 16.0;
    for (i, line) in lines.iter().enumerate() {
        if i == 0 {
            appearance.push_str(&format!(
                "BT /Helv 10 Tf 0 0 0 rg {} {} Td ({}) Tj ET\n",
                fmt_num(4.0),
                fmt_num(ty),
                escape_literal(line)
            ));
        } else {
            ty -= 13.0;
            appearance.push_str(&format!(
                "BT /Helv 10 Tf 0 0 0 rg {} {} Td ({}) Tj ET\n",
                fmt_num(4.0),
                fmt_num(ty),
                escape_literal(line)
            ));
        }
    }
    let mut ap_dict = Dictionary::new();
    ap_dict.set(b"Type".to_vec(), Object::Name(b"XObject".to_vec()));
    ap_dict.set(b"Subtype".to_vec(), Object::Name(b"Form".to_vec()));
    ap_dict.set(
        b"BBox".to_vec(),
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Real(f64::from(rect.width())),
            Object::Real(f64::from(rect.height())),
        ]),
    );
    let mut fonts = Dictionary::new();
    fonts.set(b"Helv".to_vec(), Object::Reference(font_id));
    let mut resources = Dictionary::new();
    resources.set(b"Font".to_vec(), Object::Dictionary(fonts));
    ap_dict.set(b"Resources".to_vec(), Object::Dictionary(resources));
    let ap_id = nd
        .try_add_object(Object::Stream(lopdf::Stream::new(
            ap_dict,
            appearance.into_bytes(),
        )))
        .map_err(|e| SignError::InvalidDocument(format!("appearance ({e})")))?;

    // Signature dictionary with placeholder ByteRange + Contents.
    let placeholder_br = Object::Array(vec![
        Object::Integer(0),
        Object::Integer(1_000_000_000),
        Object::Integer(1_000_000_000),
        Object::Integer(1_000_000_000),
    ]);
    let mut sig = Dictionary::new();
    sig.set(b"Type".to_vec(), Object::Name(b"Sig".to_vec()));
    sig.set(b"Filter".to_vec(), Object::Name(b"Adobe.PPKMS".to_vec()));
    sig.set(
        b"SubFilter".to_vec(),
        Object::Name(b"adbe.pkcs7.detached".to_vec()),
    );
    sig.set(b"ByteRange".to_vec(), placeholder_br);
    sig.set(
        b"Contents".to_vec(),
        Object::String(
            vec![0u8; SIGNATURE_PLACEHOLDER_BYTES],
            lopdf::StringFormat::Hexadecimal,
        ),
    );
    if !field.signer.is_empty() {
        sig.set(b"Name".to_vec(), Object::string_literal(field.signer.clone()));
    }
    if !field.reason.is_empty() {
        sig.set(b"Reason".to_vec(), Object::string_literal(field.reason.clone()));
    }
    if !field.location.is_empty() {
        sig.set(
            b"Location".to_vec(),
            Object::string_literal(field.location.clone()),
        );
    }
    sig.set(
        b"M".to_vec(),
        Object::string_literal(pdf_date_string().into_bytes()),
    );
    let sig_id = nd
        .try_add_object(Object::Dictionary(sig))
        .map_err(|e| SignError::InvalidDocument(format!("signature dict ({e})")))?;

    // Widget annotation.
    let mut widget = Dictionary::new();
    widget.set(b"Type".to_vec(), Object::Name(b"Annot".to_vec()));
    widget.set(b"Subtype".to_vec(), Object::Name(b"Widget".to_vec()));
    widget.set(b"FT".to_vec(), Object::Name(b"Sig".to_vec()));
    widget.set(b"T".to_vec(), Object::string_literal(field_name.clone()));
    widget.set(
        b"Rect".to_vec(),
        Object::Array(vec![
            Object::Real(f64::from(rect.x1)),
            Object::Real(f64::from(rect.y1)),
            Object::Real(f64::from(rect.x2)),
            Object::Real(f64::from(rect.y2)),
        ]),
    );
    widget.set(b"P".to_vec(), Object::Reference(page_id));
    widget.set(b"F".to_vec(), Object::Integer(4));
    widget.set(b"V".to_vec(), Object::Reference(sig_id));
    widget.set(b"DA".to_vec(), Object::string_literal(b"/Helv 0 Tf 0 g".to_vec()));
    let mut ap_ref = Dictionary::new();
    ap_ref.set(b"N".to_vec(), Object::Reference(ap_id));
    widget.set(b"AP".to_vec(), Object::Dictionary(ap_ref));
    let widget_id = nd
        .try_add_object(Object::Dictionary(widget))
        .map_err(|e| SignError::InvalidDocument(format!("widget ({e})")))?;

    // Updated page object carrying the extra widget.
    inc.opt_clone_object_to_new_document(page_id)
        .map_err(|e| SignError::InvalidDocument(format!("clone page ({e})")))?;
    {
        let page = inc
            .new_document
            .get_dictionary_mut(page_id)
            .map_err(|e| SignError::InvalidDocument(format!("page dict ({e})")))?;
        let mut annots = existing_annots;
        annots.push(Object::Reference(widget_id));
        page.set(b"Annots".to_vec(), Object::Array(annots));
    }

    let mut buf: Vec<u8> = Vec::new();
    inc.save_to(&mut buf)
        .map_err(|e| SignError::InvalidDocument(format!("incremental save ({e})")))?;

    // Locate the placeholder ByteRange array (unique digit pattern) and the
    // Contents hex string; lengths must stay identical after replacement.
    let digit_pattern = b"1000000000 1000000000 1000000000";
    let digits_pos = find_subslice(&buf, digit_pattern)
        .ok_or_else(|| SignError::InvalidDocument("placeholder ByteRange not found".into()))?;
    let bracket_open = digits_pos - 3; // "[0 "
    if buf.get(bracket_open) != Some(&b'[') {
        return Err(SignError::InvalidDocument(
            "placeholder ByteRange shape unexpected".into(),
        ));
    }
    let bracket_close = buf[digits_pos..]
        .iter()
        .position(|b| *b == b']')
        .map(|p| p + digits_pos)
        .ok_or_else(|| SignError::InvalidDocument("placeholder ByteRange unterminated".into()))?;
    let region_len = bracket_close - bracket_open + 1;

    let contents_key = find_subslice(&buf[bracket_open..], b"/Contents")
        .map(|p| p + bracket_open)
        .ok_or_else(|| {
            let snippet = String::from_utf8_lossy(
                &buf[bracket_open..(bracket_open + 300).min(buf.len())],
            )
            .replace('\n', "\\n");
            SignError::InvalidDocument(format!(
                "placeholder Contents not found near ByteRange: {snippet}"
            ))
        })?;
    let hex_start = buf[contents_key..]
        .iter()
        .position(|b| *b == b'<')
        .map(|p| p + contents_key + 1)
        .ok_or_else(|| SignError::InvalidDocument("placeholder Contents '<' not found".into()))?;
    let hex_end = buf[hex_start..]
        .iter()
        .position(|b| *b == b'>')
        .map(|p| p + hex_start)
        .ok_or_else(|| SignError::InvalidDocument("placeholder Contents unterminated".into()))?;
    let hex_digit_positions: Vec<usize> = (hex_start..hex_end)
        .filter(|&i| buf[i].is_ascii_hexdigit())
        .collect();
    if hex_digit_positions.len() != SIGNATURE_PLACEHOLDER_BYTES * 2 {
        return Err(SignError::InvalidDocument(format!(
            "placeholder Contents has wrong size {}",
            hex_digit_positions.len()
        )));
    }
    let a = hex_start - 1; // '<' position (excluded)
    let b = hex_end + 1; // just after '>' (second range start)
    let total = buf.len();
    let c_len = total - b;

    // Rebuild the ByteRange text at exactly the placeholder width.
    let plain = format!("0 {a} {b} {c_len}");
    let inner_width = region_len - 2;
    if plain.len() > inner_width {
        return Err(SignError::InvalidDocument(
            "file too large for placeholder ByteRange".into(),
        ));
    }
    let pad = inner_width - plain.len();
    let replacement = format!("[0 {a} {b} {:0>width$}]", c_len, width = plain.rsplit(' ').next().unwrap().len() + pad);
    if replacement.len() != region_len {
        return Err(SignError::InvalidDocument(
            "ByteRange replacement length mismatch".into(),
        ));
    }
    buf[bracket_open..bracket_close + 1].copy_from_slice(replacement.as_bytes());

    // Digest over the two ByteRange segments of the final layout.
    let mut hasher = Sha256::new();
    hasher.update(&buf[..a]);
    hasher.update(&buf[b..]);
    let digest: [u8; 32] = hasher.finalize().into();

    let cms_der = build_cms_detached(&digest, &cert_der, &key)?;
    let hex: String = cms_der.iter().map(|byte| format!("{byte:02x}")).collect();
    if hex.len() > SIGNATURE_PLACEHOLDER_BYTES * 2 {
        return Err(SignError::SignatureTooLarge);
    }
    for (pos, byte) in hex_digit_positions.iter().zip(hex.as_bytes()) {
        buf[*pos] = *byte;
    }
    Ok(buf)
}
