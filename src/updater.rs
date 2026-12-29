use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const REPO: &str = "time2045/rust-netfile";
const API_LATEST: &str = "https://api.github.com/repos/time2045/rust-netfile/releases/latest";
const RELEASE_PAGE_BASE: &str = "https://github.com/time2045/rust-netfile/releases";

pub const DEFAULT_MIRRORS: &[&str] = &[
    "https://gh-proxy.com/",
    "https://ghfast.top/",
    "https://mirror.ghproxy.com/",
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

fn make_cmd(program: &str) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn curl_bin() -> &'static str {
    if cfg!(windows) {
        "curl.exe"
    } else {
        "curl"
    }
}

fn http_get_text(url: &str, timeout_secs: u64) -> Result<String, String> {
    let ua = format!("NetFile/{}", crate::config::APP_VERSION);
    let out = make_cmd(curl_bin())
        .args([
            "-fsSL",
            "--connect-timeout",
            "8",
            "--max-time",
            &timeout_secs.to_string(),
            "-A",
            &ua,
            "-H",
            "Accept: application/vnd.github+json",
            url,
        ])
        .output();
    if let Ok(output) = out {
        if output.status.success() {
            return String::from_utf8(output.stdout)
                .map_err(|e| format!("响应内容编码错误：{e}"));
        }
    }
    #[cfg(windows)]
    {
        let script = format!(
            "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
             (Invoke-WebRequest -UseBasicParsing -TimeoutSec {timeout_secs} -Uri '{}' -Headers @{{'User-Agent'='{ua}'}}).Content",
            url.replace('\'', "''")
        );
        if let Ok(output) = make_cmd("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
        {
            if output.status.success() {
                return String::from_utf8(output.stdout)
                    .map_err(|e| format!("响应内容编码错误：{e}"));
            }
        }
    }
    Err("网络请求失败".into())
}

fn http_effective_url(url: &str) -> Option<String> {
    let ua = format!("NetFile/{}", crate::config::APP_VERSION);
    let output = make_cmd(curl_bin())
        .args([
            "-fsSLI",
            "--connect-timeout",
            "8",
            "--max-time",
            "12",
            "-A",
            &ua,
            "-o",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
            "-w",
            "%{url_effective}",
            url,
        ])
        .output()
        .ok()?;
    if output.status.success() {
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !text.is_empty() {
            return Some(text);
        }
    }
    None
}

fn http_content_length(url: &str) -> u64 {
    let ua = format!("NetFile/{}", crate::config::APP_VERSION);
    let Ok(output) = make_cmd(curl_bin())
        .args([
            "-fsSLI",
            "--connect-timeout",
            "6",
            "--max-time",
            "10",
            "-A",
            &ua,
            url,
        ])
        .output()
    else {
        return 0;
    };
    if !output.status.success() {
        return 0;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut size = 0u64;
    for line in text.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                if let Ok(n) = v.trim().parse::<u64>() {
                    size = n;
                }
            }
        }
    }
    size
}

fn http_download_file(url: &str, dest: &Path, updater: &Updater) -> Result<u64, String> {
    let ua = format!("NetFile/{}", crate::config::APP_VERSION);
    let expected = http_content_length(url);
    if expected > 0 {
        updater.set(|p| p.total = expected);
    }

    let mut child = make_cmd(curl_bin())
        .args([
            "-fsSL",
            "--connect-timeout",
            "10",
            "--max-time",
            "300",
            "-A",
            &ua,
            "-o",
        ])
        .arg(dest)
        .arg(url)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("无法启动下载器：{e}"))?;

    loop {
        if let Ok(meta) = fs::metadata(dest) {
            updater.set(|p| p.downloaded = meta.len());
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    let final_size = fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
                    updater.set(|p| p.downloaded = final_size);
                    return Ok(final_size);
                }
                return Err(format!("下载器返回异常状态（{status}）"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => return Err(format!("等待下载失败：{e}")),
        }
    }
}

fn check_via_api(is_desktop: bool) -> Result<UpdateInfo, String> {
    let text = http_get_text(API_LATEST, 10)?;
    let json: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("解析版本信息失败：{e}"))?;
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
    for mirror in mirror_candidates(custom_mirror) {
        let url = apply_mirror(&mirror, &target);
        if let Some(final_url) = http_effective_url(&url) {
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
    for mirror in mirrors {
        let url = apply_mirror(mirror, &sums_url);
        if let Ok(text) = http_get_text(&url, 10) {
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
    None
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("读取下载文件失败：{e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("校验文件失败：{e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(hex, "{b:02x}");
    }
    Ok(hex)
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
    let _ = fs::remove_file(backup_path_for(&exe));
    let _ = fs::remove_file(temp_path_for(&exe));
}

pub fn spawn_updated_self() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法获取当前程序路径：{e}"))?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    Command::new(&exe)
        .args(&args)
        .spawn()
        .map_err(|e| format!("拉起新版本失败：{e}"))?;
    Ok(())
}

pub fn run_update_job(
    updater: Arc<Updater>,
    tag: String,
    asset_name: String,
    download_url: String,
    custom_mirror: String,
) {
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
    let tmp_path = temp_path_for(&exe);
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

    let mut downloaded = false;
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

        match http_download_file(&url, &tmp_path, &updater) {
            Ok(written) if written >= 256 * 1024 => {
                downloaded = true;
                break;
            }
            Ok(_) => {
                let _ = fs::remove_file(&tmp_path);
                last_err = format!("{label} 返回文件异常（体积过小），自动切换下一节点");
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp_path);
                last_err = format!("{label} 失败：{e}");
            }
        }
    }

    if !downloaded {
        let _ = fs::remove_file(&tmp_path);
        updater.set(|p| {
            p.phase = "error".into();
            p.message = format!("下载失败：{last_err}");
        });
        return;
    }

    updater.set(|p| {
        p.phase = "verifying".into();
        p.message = "正在校验 SHA-256 文件完整性…".into();
    });
    let actual_sha = match sha256_file(&tmp_path) {
        Ok(h) => h,
        Err(e) => {
            let _ = fs::remove_file(&tmp_path);
            updater.set(|p| {
                p.phase = "error".into();
                p.message = e;
            });
            return;
        }
    };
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
        if let Err(e) = fs::rename(&tmp_path, &exe) {
            let _ = fs::remove_file(&tmp_path);
            updater.set(|p| {
                p.phase = "error".into();
                p.message = format!("替换程序失败：{e}");
            });
            return;
        }
    }

    #[cfg(windows)]
    {
        let _ = fs::remove_file(&old_path);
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
    }

    updater.set(|p| {
        p.phase = "ready".into();
        p.message = format!("已就绪（{tag}），点击「立即重启生效」即可完成升级");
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
}
