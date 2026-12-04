use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAX_NOTES: usize = 30;
const MAX_NOTE_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NoteItem {
    pub id: String,
    pub text: String,
    pub ip: String,
    pub time: String,
}

pub struct NoteStore {
    inner: Mutex<VecDeque<NoteItem>>,
    path: PathBuf,
}

impl NoteStore {
    pub fn new(data_dir: &Path) -> Self {
        let path = data_dir.join("notes.json");
        let items = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Vec<NoteItem>>(&text).ok())
            .map(|mut list| {
                list.truncate(MAX_NOTES);
                VecDeque::from(list)
            })
            .unwrap_or_default();
        Self {
            inner: Mutex::new(items),
            path,
        }
    }

    pub fn list(&self) -> Vec<NoteItem> {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.iter().cloned().collect()
    }

    pub fn add(&self, text: &str, ip: &str) -> Result<NoteItem, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("文本内容不能为空".into());
        }
        if trimmed.len() > MAX_NOTE_BYTES {
            return Err("单条文本不能超过 16 KB".into());
        }
        let item = NoteItem {
            id: uuid::Uuid::new_v4().simple().to_string(),
            text: trimmed.to_string(),
            ip: ip.chars().take(64).collect(),
            time: crate::logging::now_text(),
        };
        let snapshot = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.push_front(item.clone());
            while guard.len() > MAX_NOTES {
                guard.pop_back();
            }
            guard.iter().cloned().collect::<Vec<_>>()
        };
        self.persist(&snapshot);
        Ok(item)
    }

    pub fn delete(&self, id: &str) -> bool {
        let (removed, snapshot) = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let before = guard.len();
            guard.retain(|item| item.id != id);
            (
                guard.len() != before,
                guard.iter().cloned().collect::<Vec<_>>(),
            )
        };
        if removed {
            self.persist(&snapshot);
        }
        removed
    }

    fn persist(&self, items: &[NoteItem]) {
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = self.path.with_extension("json.tmp");
        if let Ok(text) = serde_json::to_string_pretty(items) {
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_roundtrip_and_limit() {
        let dir = std::env::temp_dir().join(format!("nb-notes-{}", crate::config::random_hex(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let store = NoteStore::new(&dir);
        let item = store.add("hello 局域网", "127.0.0.1").unwrap();
        assert_eq!(store.list().len(), 1);
        assert!(store.delete(&item.id));
        assert!(store.list().is_empty());
        assert!(store.add("   ", "127.0.0.1").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
