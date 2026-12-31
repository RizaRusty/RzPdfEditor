use std::collections::HashMap;
use std::path::Path;

use lopdf::{Dictionary, Document as LopdfDocument, Object, ObjectId};

use crate::errors::UserError;
use crate::pdf::document::{PdfDoc, save_full};
use crate::pdf::images::{ImageData, add_image_xobject, fmt_num};

const INHERITABLE: [&[u8]; 4] = [b"MediaBox", b"CropBox", b"Resources", b"Rotate"];

fn io_err(detail: impl std::fmt::Display) -> UserError {
    UserError::Io {
        detail: detail.to_string(),
    }
}

fn pages_root_id(doc: &LopdfDocument) -> Result<ObjectId, UserError> {
    let root_ref = doc
        .trailer
        .get(b"Root")
        .map_err(|e| io_err(format!("no catalog ({e})")))?
        .as_reference()
        .map_err(|e| io_err(format!("catalog is not a reference ({e})")))?;
    let catalog = doc
        .get_object(root_ref)
        .map_err(|e| io_err(format!("catalog object ({e})")))?
        .as_dict()
        .map_err(|e| io_err(format!("catalog is not a dictionary ({e})")))?;
    catalog
        .get(b"Pages")
        .map_err(|e| io_err(format!("no page tree ({e})")))?
        .as_reference()
        .map_err(|e| io_err(format!("page tree is not a reference ({e})")))
}

fn ordered_page_ids(doc: &LopdfDocument) -> Vec<ObjectId> {
    doc.get_pages().into_values().collect()
}

/// Copy inherited page attributes (MediaBox/CropBox/Resources/Rotate) from
/// ancestors onto the page itself, so flattening the page tree is safe.
fn materialize_inherited(doc: &mut LopdfDocument, page_id: ObjectId) {
    // Ancestor chain, nearest first.
    let mut ancestors: Vec<ObjectId> = Vec::new();
    let mut current = page_id;
    for _ in 0..32 {
        let parent = doc
            .get_object(current)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .and_then(|d| d.get(b"Parent").ok())
            .and_then(|o| o.as_reference().ok());
        match parent {
            Some(p) if !ancestors.contains(&p) => {
                ancestors.push(p);
                current = p;
            }
            _ => break,
        }
    }
    if ancestors.is_empty() {
        return;
    }
    let mut additions: Vec<(Vec<u8>, Object)> = Vec::new();
    for key in INHERITABLE {
        let has = doc
            .get_object(page_id)
            .and_then(|o| o.as_dict())
            .map(|d| d.has(key))
            .unwrap_or(false);
        if has {
            continue;
        }
        for anc in &ancestors {
            if let Ok(obj) = doc.get_dictionary(*anc).and_then(|d| d.get(key)) {
                additions.push((key.to_vec(), obj.clone()));
                break;
            }
        }
    }
    if additions.is_empty() {
        return;
    }
    if let Ok(page) = doc.get_dictionary_mut(page_id) {
        for (k, v) in additions {
            page.set(k, v);
        }
    }
}

/// Rewrite the page tree as a single flat /Pages node with `ordered` kids.
fn rebuild_page_tree(doc: &mut PdfDoc, ordered: &[ObjectId]) -> Result<(), UserError> {
    let root_id = pages_root_id(&doc.doc)?;
    for id in ordered {
        materialize_inherited(&mut doc.doc, *id);
        let page = doc
            .doc
            .get_dictionary_mut(*id)
            .map_err(|e| io_err(format!("page object ({e})")))?;
        page.set(b"Parent".to_vec(), Object::Reference(root_id));
    }
    let kids: Vec<Object> = ordered.iter().map(|id| Object::Reference(*id)).collect();
    let pages = doc
        .doc
        .get_dictionary_mut(root_id)
        .map_err(|e| io_err(format!("pages object ({e})")))?;
    pages.set(b"Kids".to_vec(), Object::Array(kids));
    pages.set(b"Count".to_vec(), Object::Integer(ordered.len() as i64));
    Ok(())
}

struct Copier {
    map: HashMap<ObjectId, ObjectId>,
}

impl Copier {
    fn copy_object(
        &mut self,
        src: &LopdfDocument,
        dst: &mut LopdfDocument,
        obj: &Object,
        is_page_root: bool,
    ) -> Result<Object, UserError> {
        Ok(match obj {
            Object::Reference(id) => Object::Reference(self.copy_ref(src, dst, *id, false)?),
            Object::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(self.copy_object(src, dst, item, false)?);
                }
                Object::Array(out)
            }
            Object::Dictionary(dict) => Object::Dictionary(self.copy_dict(src, dst, dict, is_page_root)?),
            Object::Stream(stream) => {
                let dict = self.copy_dict(src, dst, &stream.dict, is_page_root)?;
                Object::Stream(lopdf::Stream {
                    dict,
                    content: stream.content.clone(),
                    allows_compression: stream.allows_compression,
                    start_position: None,
                })
            }
            other => other.clone(),
        })
    }

    fn copy_dict(
        &mut self,
        src: &LopdfDocument,
        dst: &mut LopdfDocument,
        dict: &Dictionary,
        is_page_root: bool,
    ) -> Result<Dictionary, UserError> {
        let mut out = Dictionary::new();
        for (k, v) in dict.iter() {
            // The source /Parent points at the source page tree; never copy it.
            if is_page_root && k.as_slice() == b"Parent" {
                continue;
            }
            let copied = self.copy_object(src, dst, v, false)?;
            out.set(k.clone(), copied);
        }
        Ok(out)
    }

    fn copy_ref(
        &mut self,
        src: &LopdfDocument,
        dst: &mut LopdfDocument,
        id: ObjectId,
        is_page_root: bool,
    ) -> Result<ObjectId, UserError> {
        if let Some(existing) = self.map.get(&id) {
            return Ok(*existing);
        }
        let new_id = dst
            .try_new_object_id()
            .map_err(|e| io_err(format!("new object id ({e})")))?;
        self.map.insert(id, new_id);
        // Placeholder first so reference cycles resolve to this id.
        dst.set_object(new_id, Object::Null);
        let src_obj = src
            .get_object(id)
            .map_err(|e| io_err(format!("source object {id:?} ({e})")))?
            .clone();
        let copied = self.copy_object(src, dst, &src_obj, is_page_root)?;
        dst.set_object(new_id, copied);
        Ok(new_id)
    }
}

pub fn insert_pdf_pages(
    doc: &mut PdfDoc,
    at_page: usize,
    src_bytes: &[u8],
) -> Result<usize, UserError> {
    let mut ordered = ordered_page_ids(&doc.doc);
    if at_page > ordered.len() {
        return Err(io_err(format!(
            "Page index {at_page} is out of range (document has {} pages).",
            ordered.len()
        )));
    }
    let mut src = LopdfDocument::load_mem(src_bytes)
        .map_err(|e| UserError::open(format!("source PDF ({e})")))?;
    let src_pages = ordered_page_ids(&src);
    if src_pages.is_empty() {
        return Err(UserError::open("source PDF has no pages"));
    }
    for id in &src_pages {
        materialize_inherited(&mut src, *id);
    }
    let mut copier = Copier {
        map: HashMap::new(),
    };
    let mut new_ids = Vec::with_capacity(src_pages.len());
    for id in &src_pages {
        let page_obj = src
            .get_object(*id)
            .map_err(|e| io_err(format!("source page ({e})")))?
            .clone();
        // Seed the mapping, then transform with the page-root rule.
        let new_id = copier.copy_ref(&src, &mut doc.doc, *id, true)?;
        let _ = page_obj;
        new_ids.push(new_id);
    }
    let n = new_ids.len();
    for (offset, id) in new_ids.into_iter().enumerate() {
        ordered.insert(at_page + offset, id);
    }
    rebuild_page_tree(doc, &ordered)?;
    doc.bump();
    Ok(n)
}

pub fn insert_image_pages(
    doc: &mut PdfDoc,
    at_page: usize,
    images: &[ImageData],
) -> Result<usize, UserError> {
    let mut ordered = ordered_page_ids(&doc.doc);
    if at_page > ordered.len() {
        return Err(io_err(format!(
            "Page index {at_page} is out of range (document has {} pages).",
            ordered.len()
        )));
    }
    if images.is_empty() {
        return Ok(0);
    }
    let mut new_ids = Vec::with_capacity(images.len());
    for img in images {
        let dpi = if img.dpi == 0 { 72 } else { img.dpi } as f32;
        let w_pt = img.width_px as f32 * 72.0 / dpi;
        let h_pt = img.height_px as f32 * 72.0 / dpi;
        let xobject_id = add_image_xobject(&mut doc.doc, img)?;

        let content = format!(
            "q {} {} 0 0 0 0 cm /Im0 Do Q",
            fmt_num(w_pt),
            fmt_num(h_pt)
        );
        let content_id = doc
            .doc
            .try_add_object(Object::Stream(lopdf::Stream::new(
                Dictionary::new(),
                content.into_bytes(),
            )))
            .map_err(|e| io_err(format!("content stream ({e})")))?;

        let mut xobjects = Dictionary::new();
        xobjects.set(b"Im0".to_vec(), Object::Reference(xobject_id));
        let mut resources = Dictionary::new();
        resources.set(b"XObject".to_vec(), Object::Dictionary(xobjects));
        let resources_id = doc
            .doc
            .try_add_object(Object::Dictionary(resources))
            .map_err(|e| io_err(format!("resources ({e})")))?;

        let mut page = Dictionary::new();
        page.set(b"Type".to_vec(), Object::Name(b"Page".to_vec()));
        page.set(
            b"MediaBox".to_vec(),
            Object::Array(vec![
                Object::Integer(0),
                Object::Integer(0),
                Object::Real(f64::from(
                    fmt_num(w_pt).parse::<f32>().unwrap_or(w_pt),
                )),
                Object::Real(f64::from(
                    fmt_num(h_pt).parse::<f32>().unwrap_or(h_pt),
                )),
            ]),
        );
        page.set(
            b"Resources".to_vec(),
            Object::Reference(resources_id),
        );
        page.set(b"Contents".to_vec(), Object::Reference(content_id));
        let page_id = doc
            .doc
            .try_add_object(Object::Dictionary(page))
            .map_err(|e| io_err(format!("page ({e})")))?;
        new_ids.push(page_id);
    }
    let n = new_ids.len();
    for (offset, id) in new_ids.into_iter().enumerate() {
        ordered.insert(at_page + offset, id);
    }
    rebuild_page_tree(doc, &ordered)?;
    doc.bump();
    Ok(n)
}

pub fn delete_page(doc: &mut PdfDoc, page_0based: usize) -> Result<(), UserError> {
    let mut ordered = ordered_page_ids(&doc.doc);
    if ordered.len() <= 1 {
        return Err(io_err("A document must keep at least one page."));
    }
    if page_0based >= ordered.len() {
        return Err(io_err(format!(
            "Page index {page_0based} is out of range (document has {} pages).",
            ordered.len()
        )));
    }
    let removed = ordered.remove(page_0based);
    rebuild_page_tree(doc, &ordered)?;
    let _ = doc.doc.remove_object(&removed);
    doc.bump();
    Ok(())
}

pub fn move_page(
    doc: &mut PdfDoc,
    from_0based: usize,
    to_0based: usize,
) -> Result<(), UserError> {
    let mut ordered = ordered_page_ids(&doc.doc);
    let count = ordered.len();
    if from_0based >= count || to_0based >= count {
        return Err(io_err(format!(
            "Page index out of range (document has {count} pages)."
        )));
    }
    if from_0based == to_0based {
        return Ok(());
    }
    let id = ordered.remove(from_0based);
    ordered.insert(to_0based, id);
    rebuild_page_tree(doc, &ordered)?;
    doc.bump();
    Ok(())
}

pub fn rotate_page(
    doc: &mut PdfDoc,
    page_0based: usize,
    quarter_turns_cw: u8,
) -> Result<(), UserError> {
    let ordered = ordered_page_ids(&doc.doc);
    let Some(page_id) = ordered.get(page_0based).copied() else {
        return Err(io_err(format!(
            "Page index {page_0based} is out of range (document has {} pages).",
            ordered.len()
        )));
    };
    let current = doc
        .doc
        .get_dictionary(page_id)
        .and_then(|d| d.get(b"Rotate"))
        .and_then(|o| o.as_i64())
        .unwrap_or(0);
    let next = ((current + i64::from(quarter_turns_cw) * 90) % 360 + 360) % 360;
    let page = doc
        .doc
        .get_dictionary_mut(page_id)
        .map_err(|e| io_err(format!("page object ({e})")))?;
    page.set(b"Rotate".to_vec(), Object::Integer(next));
    doc.bump();
    Ok(())
}

pub fn extract_pages(doc: &PdfDoc, pages_1based: &[u32], dest: &Path) -> Result<(), UserError> {
    if pages_1based.is_empty() {
        return Err(io_err("No pages were selected to extract."));
    }
    let ordered = ordered_page_ids(&doc.doc);
    let mut selected: Vec<ObjectId> = Vec::with_capacity(pages_1based.len());
    for p in pages_1based {
        let idx = p.saturating_sub(1) as usize;
        let Some(id) = ordered.get(idx).copied() else {
            return Err(io_err(format!(
                "Page {p} is out of range (document has {} pages).",
                ordered.len()
            )));
        };
        selected.push(id);
    }
    let mut cloned = PdfDoc {
        path: Some(dest.to_path_buf()),
        doc: doc.doc.clone(),
        version: 0,
        signed: doc.signed,
        encryption: doc.encryption,
        dirty: false,
    };
    rebuild_page_tree(&mut cloned, &selected)?;
    cloned.doc.prune_objects();
    save_full(&cloned, dest)
}
