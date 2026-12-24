use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

const MAX_SHARES: usize = 200;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn hash_code(secret: &str, id: &str, code: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("hmac accepts any key");
    mac.update(format!("nb-share-code:v1:{id}:{code}").as_bytes());
    let bytes = mac.finalize().into_bytes();
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShareItem {
    pub id: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub created_ts: u64,
    #[serde(default)]
    pub expires_ts: Option<u64>,
    #[serde(default)]
    pub max_downloads: Option<u64>,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub code_hash: Option<String>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub creator_ip: String,
}

impl ShareItem {
    pub fn is_expired(&self, now: u64) -> bool {
        self.expires_ts.map(|exp| now >= exp).unwrap_or(false)
    }

    pub fn is_exhausted(&self) -> bool {
        self.max_downloads
            .map(|max| self.downloads >= max)
            .unwrap_or(false)
    }

    pub fn is_active(&self, now: u64) -> bool {
        !self.is_expired(now) && !self.is_exhausted()
    }

    pub fn display_name(&self) -> String {
        self.rel_path
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("共享根目录")
            .to_string()
    }

    pub fn to_view(&self) -> ShareView {
        let now = now_secs();
        ShareView {
            id: self.id.clone(),
            name: self.display_name(),
            rel_path: self.rel_path.clone(),
            is_dir: self.is_dir,
            created_ts: self.created_ts,
            created_time: crate::paths::format_time_text(self.created_ts as f64),
            expires_ts: self.expires_ts,
            expires_time: self
                .expires_ts
                .map(|ts| crate::paths::format_time_text(ts as f64)),
            max_downloads: self.max_downloads,
            downloads: self.downloads,
            has_code: self.code_hash.is_some(),
            expired: self.is_expired(now),
            exhausted: self.is_exhausted(),
            note: self.note.clone(),
            creator_ip: self.creator_ip.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ShareView {
    pub id: String,
    pub name: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub created_ts: u64,
    pub created_time: String,
    pub expires_ts: Option<u64>,
    pub expires_time: Option<String>,
    pub max_downloads: Option<u64>,
    pub downloads: u64,
    pub has_code: bool,
    pub expired: bool,
    pub exhausted: bool,
    pub note: String,
    pub creator_ip: String,
}

pub struct ShareStore {
    inner: Mutex<Vec<ShareItem>>,
    path: PathBuf,
}

impl ShareStore {
    pub fn new(data_dir: &Path) -> Self {
        let path = data_dir.join("shares.json");
        let items = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Vec<ShareItem>>(&text).ok())
            .unwrap_or_default();
        Self {
            inner: Mutex::new(items),
            path,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<ShareItem>> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn list(&self) -> Vec<ShareView> {
        let guard = self.lock();
        guard.iter().map(ShareItem::to_view).collect()
    }

    pub fn active_count(&self) -> usize {
        let now = now_secs();
        self.lock().iter().filter(|s| s.is_active(now)).count()
    }

    pub fn get(&self, id: &str) -> Option<ShareItem> {
        if !valid_share_id(id) {
            return None;
        }
        self.lock().iter().find(|s| s.id == id).cloned()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create(
        &self,
        rel_path: String,
        is_dir: bool,
        expire_hours: Option<u64>,
        max_downloads: Option<u64>,
        code: Option<&str>,
        note: &str,
        creator_ip: &str,
        secret: &str,
    ) -> Result<ShareItem, String> {
        let now = now_secs();
        let clean_code = code.map(|c| c.trim()).filter(|c| !c.is_empty());
        if let Some(c) = clean_code {
            if c.len() > 32 || c.chars().any(|ch| ch.is_control()) {
                return Err("提取码格式无效（最多 32 字符，不能包含控制字符）".into());
            }
        }
        let expires_ts = expire_hours
            .filter(|&h| h > 0)
            .map(|h| now.saturating_add(h.min(24 * 3650).saturating_mul(3600)));
        let max_dl = max_downloads.filter(|&n| n > 0);
        let id = crate::config::random_hex(6);
        let code_hash = clean_code.map(|c| hash_code(secret, &id, c));
        let item = ShareItem {
            id,
            rel_path,
            is_dir,
            created_ts: now,
            expires_ts,
            max_downloads: max_dl,
            downloads: 0,
            code_hash,
            note: note.trim().chars().take(120).collect(),
            creator_ip: creator_ip.chars().take(64).collect(),
        };
        let snapshot = {
            let mut guard = self.lock();
            guard.retain(|s| s.is_active(now));
            if guard.len() >= MAX_SHARES {
                return Err(format!("活跃分享链接已达上限（{MAX_SHARES} 条），请先清理旧分享"));
            }
            guard.insert(0, item.clone());
            guard.clone()
        };
        self.persist(&snapshot);
        Ok(item)
    }

    pub fn verify_code(&self, item: &ShareItem, code: Option<&str>, secret: &str) -> bool {
        let Some(expected) = item.code_hash.as_deref() else {
            return true;
        };
        let Some(raw) = code.map(|s| s.trim()).filter(|s| !s.is_empty()) else {
            return false;
        };
        let actual = hash_code(secret, &item.id, raw);
        expected.as_bytes().ct_eq(actual.as_bytes()).unwrap_u8() == 1
    }

    pub fn record_download(&self, id: &str) -> Result<ShareItem, String> {
        let now = now_secs();
        let (result, snapshot) = {
            let mut guard = self.lock();
            let Some(item) = guard.iter_mut().find(|s| s.id == id) else {
                return Err("分享链接不存在或已被撤销".into());
            };
            if item.is_expired(now) {
                return Err("分享链接已过期".into());
            }
            if item.is_exhausted() {
                return Err("分享链接已达到下载次数上限".into());
            }
            item.downloads = item.downloads.saturating_add(1);
            (item.clone(), guard.clone())
        };
        self.persist(&snapshot);
        Ok(result)
    }

    pub fn delete(&self, id: &str) -> bool {
        let (removed, snapshot) = {
            let mut guard = self.lock();
            let before = guard.len();
            guard.retain(|s| s.id != id);
            (guard.len() != before, guard.clone())
        };
        if removed {
            self.persist(&snapshot);
        }
        removed
    }

    pub fn purge_expired(&self) -> u64 {
        let now = now_secs();
        let (removed, snapshot) = {
            let mut guard = self.lock();
            let before = guard.len();
            guard.retain(|s| s.is_active(now));
            ((before - guard.len()) as u64, guard.clone())
        };
        if removed > 0 {
            self.persist(&snapshot);
        }
        removed
    }

    fn persist(&self, items: &[ShareItem]) {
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

pub fn valid_share_id(id: &str) -> bool {
    (8..=32).contains(&id.len()) && id.chars().all(|c| c.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_lifecycle_and_code() {
        let dir = std::env::temp_dir().join(format!("nb-shares-{}", crate::config::random_hex(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let store = ShareStore::new(&dir);
        let secret = crate::config::random_hex(32);
        let item = store
            .create(
                "docs/a.txt".into(),
                false,
                Some(24),
                Some(2),
                Some("1234"),
                "测试",
                "127.0.0.1",
                &secret,
            )
            .unwrap();
        assert!(store.verify_code(&item, Some("1234"), &secret));
        assert!(!store.verify_code(&item, Some("0000"), &secret));
        assert!(!store.verify_code(&item, None, &secret));
        assert!(store.record_download(&item.id).is_ok());
        assert!(store.record_download(&item.id).is_ok());
        assert!(store.record_download(&item.id).is_err());
        assert!(store.delete(&item.id));
        assert!(store.get(&item.id).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
