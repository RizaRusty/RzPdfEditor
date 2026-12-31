use std::path::{Path, PathBuf};

const MAX_RECENT: usize = 10;

fn recent_file() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("RzPdfEditor").join("recent.json"))
}

/// Insert `path` at the front, removing any older duplicate; cap at 10.
pub fn recents_push(list: &mut Vec<PathBuf>, path: &Path) {
    let key = path.to_path_buf();
    list.retain(|p| p != &key);
    list.insert(0, key);
    list.truncate(MAX_RECENT);
}

pub fn recents_clear(list: &mut Vec<PathBuf>) {
    list.clear();
}

/// Clear all recent files (persisted as an empty list).
pub fn clear() {
    let mut list = load();
    recents_clear(&mut list);
    if let Some(file) = recent_file() {
        if let Some(parent) = file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&file, "[]");
    }
}

/// Load recent files (most-recent-first). Missing/corrupt file → empty list.
pub fn load() -> Vec<PathBuf> {
    let Some(file) = recent_file() else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(&file) else {
        return Vec::new();
    };
    let parsed: Vec<String> = serde_json::from_str(&text).unwrap_or_default();
    parsed.into_iter().map(PathBuf::from).collect()
}

/// Record `path` as most-recently opened and persist the list.
pub fn push(path: &Path) {
    let mut list = load();
    recents_push(&mut list, path);
    if let Some(file) = recent_file() {
        if let Some(parent) = file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let strings: Vec<String> = list
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        if let Ok(text) = serde_json::to_string(&strings) {
            let _ = std::fs::write(&file, text);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::recents_push;

    #[test]
    fn recent_clear_empties_list() {
        let mut list = vec![PathBuf::from("/tmp/a.pdf"), PathBuf::from("/tmp/b.pdf")];
        super::recents_clear(&mut list);
        assert!(list.is_empty());
    }

    #[test]
    fn recent_push_dedupes_and_caps() {
        let mut list: Vec<PathBuf> = vec![];
        for i in 0..12 {
            recents_push(&mut list, Path::new(&format!("/tmp/f{i}.pdf")));
        }
        assert_eq!(list.len(), 10);
        assert_eq!(list[0], Path::new("/tmp/f11.pdf"));
        recents_push(&mut list, Path::new("/tmp/f11.pdf"));
        assert_eq!(list.len(), 10);
        assert_eq!(list[0], Path::new("/tmp/f11.pdf"));
    }
}
