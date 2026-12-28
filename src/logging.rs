use chrono::Local;
use serde::Serialize;
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

const MAX_ENTRIES: usize = 1000;
const LOG_MAX_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Clone, Serialize)]
pub struct AccessEntry {
    pub seq: u64,
    pub time: String,
    pub ip: String,
    pub method: String,
    pub path: String,
    pub status: u16,
    pub ms: u64,
}

#[derive(Clone, Serialize)]
pub struct AuditEntry {
    pub seq: u64,
    pub time: String,
    pub name: String,
    pub size: u64,
    pub ip: String,
    pub result: String,
}

#[derive(Serialize)]
pub struct LogPage<T> {
    pub items: Vec<T>,
    pub total: usize,
    pub total_pages: usize,
    pub page: usize,
    pub page_size: usize,
    #[serde(skip)]
    pub _marker: std::marker::PhantomData<T>,
}

pub struct LogStore {
    access: Mutex<VecDeque<AccessEntry>>,
    upload: Mutex<VecDeque<AuditEntry>>,
    download: Mutex<VecDeque<AuditEntry>>,
    seq: AtomicU64,
    file: Mutex<Option<File>>,
    written_bytes: AtomicU64,
    file_path: PathBuf,
}

pub fn now_text() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

pub fn paginate<T: Clone>(
    items: &[T],
    page: usize,
    page_size: usize,
) -> (Vec<T>, usize, usize, usize) {
    let total = items.len();
    let page_size = page_size.clamp(1, 1000);
    let total_pages = total.div_ceil(page_size).max(1);
    let page = page.clamp(1, total_pages);
    let start = (page - 1) * page_size;
    let end = (start + page_size).min(total);
    (items[start..end].to_vec(), total, total_pages, page)
}

fn paginate_deque_rev<T: Clone>(
    deque: &VecDeque<T>,
    page: usize,
    page_size: usize,
) -> (Vec<T>, usize, usize, usize) {
    let total = deque.len();
    let page_size = page_size.clamp(1, 1000);
    let total_pages = total.div_ceil(page_size).max(1);
    let page = page.clamp(1, total_pages);
    let start = (page - 1) * page_size;
    let items = deque
        .iter()
        .rev()
        .skip(start)
        .take(page_size)
        .cloned()
        .collect();
    (items, total, total_pages, page)
}

fn paginate_refs_rev<T: Clone>(
    refs: &[&T],
    page: usize,
    page_size: usize,
) -> (Vec<T>, usize, usize, usize) {
    let total = refs.len();
    let page_size = page_size.clamp(1, 1000);
    let total_pages = total.div_ceil(page_size).max(1);
    let page = page.clamp(1, total_pages);
    let start = (page - 1) * page_size;
    let end = (start + page_size).min(total);
    let items = refs[start..end].iter().map(|item| (*item).clone()).collect();
    (items, total, total_pages, page)
}

fn access_matches(entry: &AccessEntry, needle: &str) -> bool {
    entry.ip.to_ascii_lowercase().contains(needle)
        || entry.method.to_ascii_lowercase().contains(needle)
        || entry.path.to_lowercase().contains(needle)
        || entry.status.to_string().contains(needle)
        || entry.time.contains(needle)
}

fn audit_matches(entry: &AuditEntry, needle: &str) -> bool {
    entry.ip.to_ascii_lowercase().contains(needle)
        || entry.name.to_lowercase().contains(needle)
        || entry.result.to_lowercase().contains(needle)
        || entry.time.contains(needle)
}

impl LogStore {
    pub fn new(data_dir: &Path) -> Self {
        let logs_dir = data_dir.join(crate::config::LOGS_DIR);
        let _ = std::fs::create_dir_all(&logs_dir);
        let file_path = logs_dir.join("server.log");
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file_path)
            .ok();
        let initial_bytes = file
            .as_ref()
            .and_then(|f| f.metadata().ok())
            .map(|m| m.len())
            .unwrap_or(0);
        Self {
            access: Mutex::new(VecDeque::with_capacity(64)),
            upload: Mutex::new(VecDeque::with_capacity(64)),
            download: Mutex::new(VecDeque::with_capacity(64)),
            seq: AtomicU64::new(0),
            file: Mutex::new(file),
            written_bytes: AtomicU64::new(initial_bytes),
            file_path,
        }
    }

    pub fn file_path(&self) -> &Path {
        &self.file_path
    }

    pub fn line(&self, message: &str) {
        let text = format!("[{}] {}\n", now_text(), message);
        let mut guard = match self.file.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if guard.is_none() {
            return;
        }
        if self.written_bytes.load(Ordering::Relaxed) >= LOG_MAX_BYTES {
            self.rotate_locked(&mut guard);
        }
        let Some(file) = guard.as_mut() else { return };
        if file.write_all(text.as_bytes()).is_ok() {
            let _ = file.flush();
            self.written_bytes
                .fetch_add(text.len() as u64, Ordering::Relaxed);
        }
    }

    fn rotate_locked(&self, guard: &mut Option<File>) {
        // 先关闭当前句柄，避免 Windows 下 rename 已打开文件失败
        *guard = None;
        let backup = self.file_path.with_extension("log.1");
        let _ = std::fs::remove_file(&backup);
        let _ = std::fs::rename(&self.file_path, &backup);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file_path)
            .ok();
        *guard = file;
        self.written_bytes.store(0, Ordering::Relaxed);
    }

    pub fn access(&self, ip: &str, method: &str, path: &str, status: u16, ms: u64) {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let entry = AccessEntry {
            seq,
            time: now_text(),
            ip: ip.to_string(),
            method: method.to_string(),
            path: path.to_string(),
            status,
            ms,
        };
        if let Ok(mut guard) = self.access.lock() {
            if guard.len() >= MAX_ENTRIES {
                guard.pop_front();
            }
            guard.push_back(entry);
        }
        self.line(&format!("{ip} \"{method} {path}\" {status} {ms}ms"));
    }

    pub fn audit(&self, kind: &str, name: &str, size: u64, ip: &str, result: &str) {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let entry = AuditEntry {
            seq,
            time: now_text(),
            name: name.chars().take(300).collect(),
            size,
            ip: ip.chars().take(64).collect(),
            result: result.chars().take(120).collect(),
        };
        let target = match kind {
            "upload" => &self.upload,
            "download" => &self.download,
            _ => return,
        };
        if let Ok(mut guard) = target.lock() {
            if guard.len() >= MAX_ENTRIES {
                guard.pop_front();
            }
            guard.push_back(entry);
        }
        self.line(&format!(
            "{} {} {} {} {}",
            if kind == "upload" {
                "UPLOAD"
            } else {
                "DOWNLOAD"
            },
            ip,
            name,
            crate::paths::format_size(size),
            result
        ));
    }

    pub fn access_page(&self, page: usize, page_size: usize) -> LogPage<AccessEntry> {
        self.access_page_filtered(page, page_size, "")
    }

    pub fn access_page_filtered(
        &self,
        page: usize,
        page_size: usize,
        query: &str,
    ) -> LogPage<AccessEntry> {
        let guard = match self.access.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        let needle = query.trim().to_lowercase();
        let (items, total, total_pages, page) = if needle.is_empty() {
            paginate_deque_rev(&guard, page, page_size)
        } else {
            let matched: Vec<&AccessEntry> = guard
                .iter()
                .rev()
                .filter(|e| access_matches(e, &needle))
                .collect();
            paginate_refs_rev(&matched, page, page_size)
        };
        LogPage {
            items,
            total,
            total_pages,
            page,
            page_size: page_size.clamp(1, 1000),
            _marker: std::marker::PhantomData,
        }
    }

    pub fn audit_page(&self, kind: &str, page: usize, page_size: usize) -> LogPage<AuditEntry> {
        self.audit_page_filtered(kind, page, page_size, "")
    }

    pub fn audit_page_filtered(
        &self,
        kind: &str,
        page: usize,
        page_size: usize,
        query: &str,
    ) -> LogPage<AuditEntry> {
        let target = match kind {
            "upload" => &self.upload,
            _ => &self.download,
        };
        let guard = match target.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        let needle = query.trim().to_lowercase();
        let (items, total, total_pages, page) = if needle.is_empty() {
            paginate_deque_rev(&guard, page, page_size)
        } else {
            let matched: Vec<&AuditEntry> = guard
                .iter()
                .rev()
                .filter(|e| audit_matches(e, &needle))
                .collect();
            paginate_refs_rev(&matched, page, page_size)
        };
        LogPage {
            items,
            total,
            total_pages,
            page,
            page_size: page_size.clamp(1, 1000),
            _marker: std::marker::PhantomData,
        }
    }

    pub fn clear_all(&self) {
        if let Ok(mut g) = self.access.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.upload.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.download.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.file.lock() {
            if let Some(file) = g.as_mut() {
                let _ = file.set_len(0);
            }
            self.written_bytes.store(0, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pagination_clamps() {
        let items = vec![1, 2, 3, 4, 5];
        let (page, total, pages, current) = paginate(&items, 9, 2);
        assert_eq!(total, 5);
        assert_eq!(pages, 3);
        assert_eq!(current, 3);
        assert_eq!(page, vec![5]);
    }

    #[test]
    fn deque_rev_pagination_returns_latest_first() {
        let deque: VecDeque<i32> = [1, 2, 3, 4, 5].into_iter().collect();
        let (p1, total, pages, current) = paginate_deque_rev(&deque, 1, 2);
        assert_eq!((total, pages, current), (5, 3, 1));
        assert_eq!(p1, vec![5, 4]);
        let (p3, _, _, current) = paginate_deque_rev(&deque, 9, 2);
        assert_eq!(current, 3);
        assert_eq!(p3, vec![1]);
    }
}
