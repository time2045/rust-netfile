use crate::config::ZipCompress;
use crate::paths::{is_link_like, is_system_dir, validate_name};
use crate::tasks::Task;
use serde::Serialize;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

const MAX_ENTRIES: usize = 200_000;
const MAX_LIST_ENTRIES: usize = 2_000;
const MAX_EXTRACT_ENTRIES: usize = 50_000;
const MAX_EXTRACT_BYTES: u64 = 10 * 1024 * 1024 * 1024;

pub struct ZipSpec {
    pub path: PathBuf,
    pub prefix: String,
}

struct Entry {
    abs: PathBuf,
    name: String,
    is_dir: bool,
    size: u64,
    mtime: SystemTime,
}

fn zip_datetime(time: SystemTime) -> zip::DateTime {
    let dt: chrono::DateTime<chrono::Local> = time.into();
    use chrono::{Datelike, Timelike};
    zip::DateTime::from_date_and_time(
        dt.year().clamp(1980, 2107) as u16,
        dt.month() as u8,
        dt.day() as u8,
        dt.hour() as u8,
        dt.minute() as u8,
        dt.second() as u8,
    )
    .unwrap_or_else(|_| zip::DateTime::from_date_and_time(1980, 1, 1, 0, 0, 0).unwrap())
}

fn collect(specs: &[ZipSpec]) -> Result<Vec<Entry>, String> {
    let mut entries: Vec<Entry> = Vec::new();
    for spec in specs {
        let meta = fs::symlink_metadata(&spec.path)
            .map_err(|e| format!("无法读取 {}：{e}", spec.path.display()))?;
        if is_link_like(&meta) {
            continue;
        }
        let prefix = spec.prefix.trim_matches('/');
        if meta.is_file() {
            let name = if prefix.is_empty() {
                spec.path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "file".into())
            } else {
                prefix.to_string()
            };
            entries.push(Entry {
                abs: spec.path.clone(),
                name,
                is_dir: false,
                size: meta.len(),
                mtime: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            });
            continue;
        }
        if !meta.is_dir() {
            continue;
        }
        if !prefix.is_empty() {
            entries.push(Entry {
                abs: spec.path.clone(),
                name: format!("{prefix}/"),
                is_dir: true,
                size: 0,
                mtime: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            });
        }
        for entry in WalkDir::new(&spec.path)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                e.depth() == 0
                    || e.file_name()
                        .to_str()
                        .map(|n| !is_system_dir(n))
                        .unwrap_or(true)
            })
            .flatten()
        {
            if entry.depth() == 0 {
                continue;
            }
            let Ok(emeta) = entry.metadata() else {
                continue;
            };
            if is_link_like(&emeta) {
                continue;
            }
            let rel = match entry.path().strip_prefix(&spec.path) {
                Ok(rel) => rel
                    .components()
                    .filter_map(|c| match c {
                        std::path::Component::Normal(v) => Some(v.to_string_lossy().to_string()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("/"),
                Err(_) => continue,
            };
            if rel.is_empty() {
                continue;
            }
            let name = if prefix.is_empty() {
                rel
            } else {
                format!("{prefix}/{rel}")
            };
            if emeta.is_dir() {
                entries.push(Entry {
                    abs: entry.path().to_path_buf(),
                    name: format!("{name}/"),
                    is_dir: true,
                    size: 0,
                    mtime: emeta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                });
            } else if emeta.is_file() {
                entries.push(Entry {
                    abs: entry.path().to_path_buf(),
                    name,
                    is_dir: false,
                    size: emeta.len(),
                    mtime: emeta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                });
            }
            if entries.len() > MAX_ENTRIES {
                return Err("打包项目过多（超过 20 万个条目）".into());
            }
        }
    }
    Ok(entries)
}

pub fn build_zip(
    specs: &[ZipSpec],
    zip_path: &Path,
    compress: ZipCompress,
    task: &Task,
) -> Result<u64, String> {
    let entries = collect(specs)?;
    let total: u64 = entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
    task.set_total(total);
    let file = fs::File::create(zip_path).map_err(|e| format!("无法创建临时压缩包：{e}"))?;
    let mut writer = ZipWriter::new(file);
    let mut buffer = vec![0u8; 256 * 1024];
    for entry in entries {
        if task.is_cancelled() {
            return Err("任务已取消".into());
        }
        let options = SimpleFileOptions::default()
            .compression_method(if entry.is_dir {
                zip::CompressionMethod::Stored
            } else {
                compress.method()
            })
            .compression_level(if entry.is_dir { None } else { compress.level() })
            .last_modified_time(zip_datetime(entry.mtime))
            .unix_permissions(if entry.is_dir { 0o755 } else { 0o644 })
            .large_file(!entry.is_dir && entry.size > 4 * 1024 * 1024 * 1024);
        if entry.is_dir {
            writer
                .add_directory(&entry.name, options)
                .map_err(|e| format!("写入压缩包目录失败：{e}"))?;
            continue;
        }
        writer
            .start_file(&entry.name, options)
            .map_err(|e| format!("写入压缩包条目失败：{e}"))?;
        let mut input = fs::File::open(&entry.abs)
            .map_err(|e| format!("读取文件失败 {}：{e}", entry.abs.display()))?;
        loop {
            if task.is_cancelled() {
                return Err("任务已取消".into());
            }
            let n = input
                .read(&mut buffer)
                .map_err(|e| format!("读取文件失败：{e}"))?;
            if n == 0 {
                break;
            }
            writer
                .write_all(&buffer[..n])
                .map_err(|e| format!("写入压缩包失败：{e}"))?;
            task.add_done(n as u64);
        }
    }
    let file = writer
        .finish()
        .map_err(|e| format!("完成压缩包失败：{e}"))?;
    file.sync_all().ok();
    let size = fs::metadata(zip_path).map(|m| m.len()).unwrap_or(0);
    Ok(size)
}

pub fn unique_top_names(sources: &[PathBuf]) -> Vec<(PathBuf, String)> {
    let mut used: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for src in sources {
        let file_name = src
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "item".into());
        let stem = src
            .file_stem()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| file_name.clone());
        let ext = src
            .extension()
            .map(|n| format!(".{}", n.to_string_lossy()))
            .unwrap_or_default();
        let mut candidate = file_name.clone();
        let mut index = 1;
        while used
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&candidate))
        {
            candidate = format!("{stem}({index}){ext}");
            index += 1;
        }
        used.push(candidate.clone());
        out.push((src.clone(), candidate));
    }
    out
}

#[derive(Serialize)]
pub struct ZipEntryInfo {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
}

#[derive(Serialize)]
pub struct ZipListResult {
    pub entries: Vec<ZipEntryInfo>,
    pub total_entries: usize,
    pub total_size: u64,
    pub truncated: bool,
}

/// 严格校验 ZIP 内条目路径，防止 Zip Slip 路径穿越、绝对路径、系统保留目录及 Windows 设备名。
pub fn sanitize_zip_entry(raw: &str) -> Option<PathBuf> {
    if raw.is_empty() || raw.contains('\0') {
        return None;
    }
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') {
        return None;
    }
    let trimmed = normalized.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let mut rel = PathBuf::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains(':') {
            return None;
        }
        if validate_name(seg).is_err() {
            return None;
        }
        rel.push(seg);
    }
    Some(rel)
}

pub fn list_zip(zip_path: &Path) -> Result<ZipListResult, String> {
    let file = fs::File::open(zip_path).map_err(|e| format!("无法打开压缩包：{e}"))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("无法解析压缩包：{e}"))?;
    let total_entries = archive.len();
    let mut entries = Vec::new();
    let mut total_size = 0u64;
    let truncated = total_entries > MAX_LIST_ENTRIES;
    for i in 0..total_entries {
        let entry = archive
            .by_index(i)
            .map_err(|e| format!("读取压缩包条目失败：{e}"))?;
        let is_dir = entry.is_dir();
        let size = if is_dir { 0 } else { entry.size() };
        total_size = total_size.saturating_add(size);
        if entries.len() < MAX_LIST_ENTRIES {
            entries.push(ZipEntryInfo {
                name: entry.name().to_string(),
                size,
                is_dir,
            });
        }
    }
    Ok(ZipListResult {
        entries,
        total_entries,
        total_size,
        truncated,
    })
}

pub fn extract_zip(zip_path: &Path, dest_dir: &Path, task: &Task) -> Result<(u64, u64), String> {
    let file = fs::File::open(zip_path).map_err(|e| format!("无法打开压缩包：{e}"))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("无法解析压缩包：{e}"))?;
    let count = archive.len();
    if count > MAX_EXTRACT_ENTRIES {
        return Err(format!(
            "压缩包条目过多（超过 {MAX_EXTRACT_ENTRIES} 个），已拒绝解压"
        ));
    }
    let mut total_bytes = 0u64;
    for i in 0..count {
        let entry = archive
            .by_index(i)
            .map_err(|e| format!("读取压缩包条目失败：{e}"))?;
        if !entry.is_dir() {
            total_bytes = total_bytes.saturating_add(entry.size());
            if total_bytes > MAX_EXTRACT_BYTES {
                return Err("压缩包解压后体积超过 10 GB 上限，已拒绝解压".into());
            }
        }
    }
    task.set_total(total_bytes);
    fs::create_dir_all(dest_dir).map_err(|e| format!("无法创建解压目录：{e}"))?;
    let mut buffer = vec![0u8; 256 * 1024];
    let mut extracted_files = 0u64;
    let mut written_total = 0u64;

    for i in 0..count {
        if task.is_cancelled() {
            return Err("任务已取消".into());
        }
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("读取压缩包条目失败：{e}"))?;
        // 跳过 Unix 符号链接条目，与打包策略保持一致
        if entry
            .unix_mode()
            .map(|m| (m & 0o170000) == 0o120000)
            .unwrap_or(false)
        {
            continue;
        }
        let Some(rel) = sanitize_zip_entry(entry.name()) else {
            continue;
        };
        let target = dest_dir.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|e| format!("无法创建目录：{e}"))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("无法创建目录：{e}"))?;
        }
        let mut output = fs::File::create(&target).map_err(|e| format!("创建文件失败：{e}"))?;
        loop {
            if task.is_cancelled() {
                return Err("任务已取消".into());
            }
            let n = entry
                .read(&mut buffer)
                .map_err(|e| format!("读取压缩数据失败：{e}"))?;
            if n == 0 {
                break;
            }
            written_total = written_total.saturating_add(n as u64);
            if written_total > MAX_EXTRACT_BYTES {
                return Err("压缩包实际解压体积超过 10 GB 上限，已中止".into());
            }
            output
                .write_all(&buffer[..n])
                .map_err(|e| format!("写入文件失败：{e}"))?;
            task.add_done(n as u64);
        }
        extracted_files += 1;
    }
    Ok((extracted_files, written_total))
}

/// 读取 ZIP 中单个文件条目的信息（清理后的文件名与解压后尺寸），用于不解压直接下载。
pub fn inspect_zip_entry(zip_path: &Path, entry_name: &str) -> Result<(String, u64), String> {
    if sanitize_zip_entry(entry_name).is_none() {
        return Err("无效的压缩包条目路径".into());
    }
    let file = fs::File::open(zip_path).map_err(|e| format!("无法打开压缩包：{e}"))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("无法解析压缩包：{e}"))?;
    let entry = archive
        .by_name(entry_name)
        .map_err(|_| "压缩包中未找到指定条目".to_string())?;
    if entry.is_dir() {
        return Err("不能直接下载压缩包内的目录".into());
    }
    if entry
        .unix_mode()
        .map(|m| (m & 0o170000) == 0o120000)
        .unwrap_or(false)
    {
        return Err("不支持下载压缩包内的符号链接".into());
    }
    let filename = entry_name
        .replace('\\', "/")
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("file")
        .to_string();
    Ok((filename, entry.size()))
}

/// 将 ZIP 中的单个条目流式写入同步 Writer。
pub fn copy_zip_entry<W: Write>(
    zip_path: &Path,
    entry_name: &str,
    mut writer: W,
) -> Result<u64, String> {
    let file = fs::File::open(zip_path).map_err(|e| format!("无法打开压缩包：{e}"))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("无法解析压缩包：{e}"))?;
    let mut entry = archive
        .by_name(entry_name)
        .map_err(|_| "压缩包中未找到指定条目".to_string())?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = entry
            .read(&mut buf)
            .map_err(|e| format!("读取压缩数据失败：{e}"))?;
        if n == 0 {
            break;
        }
        writer
            .write_all(&buf[..n])
            .map_err(|e| format!("写出数据失败：{e}"))?;
        total = total.saturating_add(n as u64);
    }
    let _ = writer.flush();
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_slip_rejected() {
        assert!(sanitize_zip_entry("../evil.txt").is_none());
        assert!(sanitize_zip_entry("a/../../b.txt").is_none());
        assert!(sanitize_zip_entry("/etc/passwd").is_none());
        assert!(sanitize_zip_entry("C:\\Windows\\win.ini").is_none());
        assert!(sanitize_zip_entry(".recycle/a.txt").is_none());
        assert!(sanitize_zip_entry("CON.txt").is_none());
        assert_eq!(
            sanitize_zip_entry("docs/hello.txt"),
            Some(PathBuf::from("docs").join("hello.txt"))
        );
    }
}
