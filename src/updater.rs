use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const REPO: &str = "time2045/rust-netfile";
const API_LATEST: &str = "https://api.github.com/repos/time2045/rust-netfile/releases/latest";
const RELEASE_PAGE_BASE: &str = "https://github.com/time2045/rust-netfile/releases";

pub const DEFAULT_MIRRORS: &[&str] = &[
    "https://gh-proxy.com/",
    "https://ghfast.top/",
    "https://wget.la/",
    "https://ghproxy.net/",
    "",
];

#[derive(Clone, Debug, Serialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub tag: String,
    pub has_update: bool,
    pub notes: String,
    pub asset_name: String,
    pub download_url: String,
    pub release_url: String,
    pub published_at: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct UpdateProgress {
    pub phase: String, // idle | downloading | verifying | applying | ready | error
    pub downloaded: u64,
    pub total: u64,
    pub mirror: String,
    pub message: String,
    pub version: String,
}

impl Default for UpdateProgress {
    fn default() -> Self {
        Self {
            phase: "idle".into(),
            downloaded: 0,
            total: 0,
            mirror: String::new(),
            message: String::new(),
            version: String::new(),
        }
    }
}

pub struct Updater {
    progress: Mutex<UpdateProgress>,
    next_exe: Mutex<Option<PathBuf>>,
}

impl Default for Updater {
    fn default() -> Self {
        Self::new()
    }
}

impl Updater {
    pub fn new() -> Self {
        Self {
            progress: Mutex::new(UpdateProgress::default()),
            next_exe: Mutex::new(None),
        }
    }

    pub fn status(&self) -> UpdateProgress {
        self.progress
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|p| p.into_inner().clone())
    }

    pub fn is_busy(&self) -> bool {
        let phase = self.status().phase;
        matches!(phase.as_str(), "downloading" | "verifying" | "applying")
    }

    fn set(&self, f: impl FnOnce(&mut UpdateProgress)) {
        let mut guard = match self.progress.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        f(&mut guard);
    }

    fn set_next_exe(&self, path: Option<PathBuf>) {
        let mut guard = match self.next_exe.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        *guard = path;
    }

    pub fn spawn_updated(&self) -> Result<(), String> {
        let target = self
            .next_exe
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|p| p.into_inner().clone());
        let exe = match target {
            Some(p) if p.exists() => p,
            _ => std::env::current_exe().map_err(|e| format!("无法获取当前程序路径：{e}"))?,
        };
        let args: Vec<String> = std::env::args().skip(1).collect();
        Command::new(&exe)
            .args(&args)
            .spawn()
            .map_err(|e| format!("拉起新版本失败：{e}"))?;
        Ok(())
    }
}

pub fn expected_asset_name(tag: &str, is_desktop: bool) -> String {
    let kind = if is_desktop { "Desktop" } else { "Server" };
    let os = if cfg!(windows) { "windows" } else { "linux" };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        _ => "x64",
    };
    let ext = if cfg!(windows) { ".exe" } else { "" };
    format!("NetFile-{kind}-{tag}-{os}-{arch}{ext}")
}

pub fn parse_semver(text: &str) -> (u32, u32, u32) {
    let clean = text.trim().trim_start_matches(['v', 'V']);
    let clean = clean.split('-').next().unwrap_or(clean);
    let mut parts = clean.split('.');
    let major = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (major, minor, patch)
}

pub fn is_newer(current: &str, latest: &str) -> bool {
    parse_semver(latest) > parse_semver(current)
}

fn build_agent(read_timeout_secs: u64) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(8))
        .timeout_read(Duration::from_secs(read_timeout_secs))
        .user_agent(&format!("NetFile/{}", crate::config::APP_VERSION))
        .build()
}

fn mirror_candidates(custom_mirror: &str) -> Vec<String> {
    let mut out = Vec::new();
    let custom = custom_mirror.trim();
    if !custom.is_empty() && (custom.starts_with("http://") || custom.starts_with("https://")) {
        let norm = if custom.ends_with('/') {
            custom.to_string()
        } else {
            format!("{custom}/")
        };
        out.push(norm);
    }
    for &m in DEFAULT_MIRRORS {
        if !out.iter().any(|x| x == m) {
            out.push(m.to_string());
        }
    }
    out
}

fn apply_mirror(mirror: &str, url: &str) -> String {
    if mirror.is_empty() {
        url.to_string()
    } else {
        format!("{mirror}{url}")
    }
}

fn mirror_label(mirror: &str) -> String {
    if mirror.is_empty() {
        "GitHub 直连".into()
    } else {
        mirror
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_end_matches('/')
            .to_string()
    }
}

fn check_via_api(is_desktop: bool) -> Result<UpdateInfo, String> {
    let agent = build_agent(10);
    let resp = agent
        .get(API_LATEST)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("无法访问 GitHub API：{e}"))?;
    let json: serde_json::Value = resp
        .into_json()
        .map_err(|e| format!("解析版本信息失败：{e}"))?;
    let tag = json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "未找到最新版本号".to_string())?
        .trim()
        .to_string();
    let latest_version = tag.trim_start_matches(['v', 'V']).to_string();
    let notes = json
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .chars()
        .take(1200)
        .collect::<String>();
    let published_at = json
        .get("published_at")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let asset_name = expected_asset_name(&tag, is_desktop);
    let download_url = json
        .get("assets")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter().find_map(|a| {
                let name = a.get("name").and_then(|v| v.as_str())?;
                if name == asset_name {
                    a.get("browser_download_url")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                } else {
                    None
                }
            })
        })
        .unwrap_or_else(|| format!("{RELEASE_PAGE_BASE}/download/{tag}/{asset_name}"));
    let current_version = crate::config::APP_VERSION.to_string();
    Ok(UpdateInfo {
        has_update: is_newer(&current_version, &latest_version),
        current_version,
        latest_version,
        release_url: format!("{RELEASE_PAGE_BASE}/tag/{tag}"),
        tag,
        notes,
        asset_name,
        download_url,
        published_at,
    })
}

fn check_via_redirect_fallback(is_desktop: bool, custom_mirror: &str) -> Result<UpdateInfo, String> {
    let target = format!("https://github.com/{REPO}/releases/latest");
    let agent = build_agent(10);
    for mirror in mirror_candidates(custom_mirror) {
        let url = apply_mirror(&mirror, &target);
        if let Ok(resp) = agent.get(&url).call() {
            let final_url = resp.get_url().to_string();
            if let Some(pos) = final_url.rfind("/releases/tag/") {
                let tag = final_url[pos + "/releases/tag/".len()..]
                    .split(['?', '#', '/'])
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if !tag.is_empty() && tag.starts_with('v') {
                    let latest_version = tag.trim_start_matches(['v', 'V']).to_string();
                    let asset_name = expected_asset_name(&tag, is_desktop);
                    let current_version = crate::config::APP_VERSION.to_string();
                    return Ok(UpdateInfo {
                        has_update: is_newer(&current_version, &latest_version),
                        current_version,
                        latest_version,
                        release_url: format!("{RELEASE_PAGE_BASE}/tag/{tag}"),
                        download_url: format!("{RELEASE_PAGE_BASE}/download/{tag}/{asset_name}"),
                        tag,
                        notes: "通过加速镜像检测到新版本，可点击「一键更新」自动下载升级。".into(),
                        asset_name,
                        published_at: String::new(),
                    });
                }
            }
        }
    }
    Err("检查更新失败：无法连接 GitHub 或加速镜像，请检查网络连接".into())
}

pub fn check_update(is_desktop: bool, custom_mirror: &str) -> Result<UpdateInfo, String> {
    match check_via_api(is_desktop) {
        Ok(info) => Ok(info),
        Err(_) => check_via_redirect_fallback(is_desktop, custom_mirror),
    }
}

fn fetch_expected_sha256(tag: &str, asset_name: &str, mirrors: &[String]) -> Option<String> {
    let sums_url = format!("{RELEASE_PAGE_BASE}/download/{tag}/SHA256SUMS.txt");
    let agent = build_agent(10);
    for mirror in mirrors {
        let url = apply_mirror(mirror, &sums_url);
        if let Ok(resp) = agent.get(&url).call() {
            if let Ok(text) = resp.into_string() {
                for line in text.lines() {
                    let mut parts = line.split_whitespace();
                    let Some(hash) = parts.next() else { continue };
                    let Some(name) = parts.next() else { continue };
                    let clean_name = name.trim_start_matches('*');
                    if clean_name == asset_name
                        && hash.len() == 64
                        && hash.chars().all(|c| c.is_ascii_hexdigit())
                    {
                        return Some(hash.to_ascii_lowercase());
                    }
                }
            }
        }
    }
    None
}

fn is_versioned_release_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    for prefix in ["netfile-desktop-v", "netfile-server-v"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            if rest.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                return true;
            }
        }
    }
    false
}

fn resolve_target_exe(current_exe: &Path, asset_name: &str) -> PathBuf {
    let cur_name = current_exe
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let valid_asset = !asset_name.is_empty()
        && !asset_name.contains('/')
        && !asset_name.contains('\\')
        && !asset_name.contains("..");
    if valid_asset && is_versioned_release_name(&cur_name) {
        current_exe.with_file_name(asset_name)
    } else {
        current_exe.to_path_buf()
    }
}

fn backup_path_for(exe: &Path) -> PathBuf {
    let name = exe
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "netfile".into());
    exe.with_file_name(format!("{name}.old"))
}

fn temp_path_for(exe: &Path) -> PathBuf {
    let name = exe
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "netfile".into());
    exe.with_file_name(format!("{name}.update.tmp"))
}

pub fn cleanup_old_binary() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut candidates = vec![backup_path_for(&exe), temp_path_for(&exe)];
    if let Some(dir) = exe.parent() {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
                let is_netfile_residual = lower.starts_with("netfile-")
                    && (lower.ends_with(".old") || lower.ends_with(".update.tmp"));
                if is_netfile_residual && !candidates.iter().any(|p| p == &path) {
                    candidates.push(path);
                }
            }
        }
    }

    let mut pending_retry = Vec::new();
    for path in candidates {
        if path.exists() && fs::remove_file(&path).is_err() {
            pending_retry.push(path);
        }
    }

    if !pending_retry.is_empty() {
        std::thread::spawn(move || {
            for delay_ms in [300u64, 600, 1200] {
                std::thread::sleep(Duration::from_millis(delay_ms));
                pending_retry.retain(|p| p.exists() && fs::remove_file(p).is_err());
                if pending_retry.is_empty() {
                    break;
                }
            }
        });
    }
}

pub fn run_update_job(
    updater: Arc<Updater>,
    tag: String,
    asset_name: String,
    download_url: String,
    custom_mirror: String,
) {
    updater.set_next_exe(None);
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            updater.set(|p| {
                p.phase = "error".into();
                p.message = format!("无法定位当前程序路径：{e}");
            });
            return;
        }
    };
    let target_exe = resolve_target_exe(&exe, &asset_name);
    let tmp_path = temp_path_for(&target_exe);
    let old_path = backup_path_for(&exe);
    let mirrors = mirror_candidates(&custom_mirror);

    if let Err(e) = File::create(&tmp_path) {
        updater.set(|p| {
            p.phase = "error".into();
            p.message = format!("程序所在目录无写入权限（{e}），请手动下载替换");
        });
        return;
    }
    let _ = fs::remove_file(&tmp_path);

    let agent = build_agent(30);
    let mut downloaded_hash: Option<String> = None;
    let mut last_err = String::from("所有加速节点与直连均下载失败");

    for mirror in &mirrors {
        let label = mirror_label(mirror);
        let url = apply_mirror(mirror, &download_url);
        updater.set(|p| {
            p.phase = "downloading".into();
            p.downloaded = 0;
            p.total = 0;
            p.mirror = label.clone();
            p.version = tag.clone();
            p.message = format!("正在通过 {label} 下载 {asset_name}…");
        });

        let resp = match agent.get(&url).call() {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("{label} 连接失败：{e}");
                continue;
            }
        };
        let total = resp
            .header("Content-Length")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        updater.set(|p| p.total = total);

        let mut reader = resp.into_reader();
        let mut out = match File::create(&tmp_path) {
            Ok(f) => f,
            Err(e) => {
                last_err = format!("创建临时文件失败：{e}");
                break;
            }
        };
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut written = 0u64;
        let mut ok = true;
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if let Err(e) = out.write_all(&buf[..n]) {
                        last_err = format!("写入临时文件失败：{e}");
                        ok = false;
                        break;
                    }
                    hasher.update(&buf[..n]);
                    written += n as u64;
                    updater.set(|p| p.downloaded = written);
                }
                Err(e) => {
                    last_err = format!("{label} 下载中断：{e}");
                    ok = false;
                    break;
                }
            }
        }
        let _ = out.flush();
        drop(out);

        if ok && written >= 256 * 1024 && (total == 0 || written == total) {
            let digest = hasher.finalize();
            let mut hex = String::with_capacity(64);
            for b in digest {
                use std::fmt::Write;
                let _ = write!(hex, "{b:02x}");
            }
            downloaded_hash = Some(hex);
            break;
        }
        let _ = fs::remove_file(&tmp_path);
        if ok && written < 256 * 1024 {
            last_err = format!("{label} 返回文件异常（体积过小），自动切换下一节点");
        }
    }

    let Some(actual_sha) = downloaded_hash else {
        let _ = fs::remove_file(&tmp_path);
        updater.set(|p| {
            p.phase = "error".into();
            p.message = format!("下载失败：{last_err}");
        });
        return;
    };

    updater.set(|p| {
        p.phase = "verifying".into();
        p.message = "正在校验 SHA-256 文件完整性…".into();
    });
    if let Some(expected_sha) = fetch_expected_sha256(&tag, &asset_name, &mirrors) {
        if expected_sha != actual_sha {
            let _ = fs::remove_file(&tmp_path);
            updater.set(|p| {
                p.phase = "error".into();
                p.message = "文件 SHA-256 校验不一致，已中止替换以保障安全".into();
            });
            return;
        }
    }

    updater.set(|p| {
        p.phase = "applying".into();
        p.message = "正在替换程序文件…".into();
    });

    #[cfg(unix)]
    {
        let _ = &old_path;
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o755));
        if let Err(e) = fs::rename(&tmp_path, &target_exe) {
            let _ = fs::remove_file(&tmp_path);
            updater.set(|p| {
                p.phase = "error".into();
                p.message = format!("替换程序失败：{e}");
            });
            return;
        }
        if target_exe != exe {
            let _ = fs::remove_file(&exe);
        }
    }

    #[cfg(windows)]
    {
        let _ = fs::remove_file(&old_path);
        if target_exe == exe {
            if let Err(e) = fs::rename(&exe, &old_path) {
                let _ = fs::remove_file(&tmp_path);
                updater.set(|p| {
                    p.phase = "error".into();
                    p.message = format!("无法重命名旧版本程序：{e}");
                });
                return;
            }
            if let Err(e) = fs::rename(&tmp_path, &exe) {
                let _ = fs::rename(&old_path, &exe);
                let _ = fs::remove_file(&tmp_path);
                updater.set(|p| {
                    p.phase = "error".into();
                    p.message = format!("写入新版本失败，已恢复原程序：{e}");
                });
                return;
            }
        } else {
            let _ = fs::remove_file(&target_exe);
            if let Err(e) = fs::rename(&tmp_path, &target_exe) {
                let _ = fs::remove_file(&tmp_path);
                updater.set(|p| {
                    p.phase = "error".into();
                    p.message = format!("写入新版本失败：{e}");
                });
                return;
            }
            let _ = fs::rename(&exe, &old_path);
        }
    }

    updater.set_next_exe(Some(target_exe));
    updater.set(|p| {
        p.phase = "ready".into();
        p.message = format!("新版本（{tag}）已就绪，点击「立即重启生效」完成更新");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_works() {
        assert!(is_newer("1.4.3", "1.5.0"));
        assert!(is_newer("1.4.9", "1.4.10"));
        assert!(!is_newer("1.5.0", "1.4.9"));
        assert!(!is_newer("1.5.0", "v1.5.0"));
    }

    #[test]
    fn target_exe_resolution() {
        let dir = Path::new("/opt/netfile");
        assert_eq!(
            resolve_target_exe(
                &dir.join("NetFile-Desktop-v1.5.2-windows-x64.exe"),
                "NetFile-Desktop-v1.5.5-windows-x64.exe"
            ),
            dir.join("NetFile-Desktop-v1.5.5-windows-x64.exe")
        );
        assert_eq!(
            resolve_target_exe(
                &dir.join("NetFile-Server-v1.5.2-linux-arm64"),
                "NetFile-Server-v1.5.5-linux-arm64"
            ),
            dir.join("NetFile-Server-v1.5.5-linux-arm64")
        );
        assert_eq!(
            resolve_target_exe(
                &dir.join("NetFile.exe"),
                "NetFile-Desktop-v1.5.5-windows-x64.exe"
            ),
            dir.join("NetFile.exe")
        );
        assert_eq!(
            resolve_target_exe(
                &dir.join("my-file-server"),
                "NetFile-Server-v1.5.5-linux-x64"
            ),
            dir.join("my-file-server")
        );
    }
}
