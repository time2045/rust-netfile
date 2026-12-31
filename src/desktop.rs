use crate::config;
use crate::config::{ConflictMode, ZipCompress};
use crate::state::{AppState, SharedState, Snapshot};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::image::Image;
use tauri::menu::{MenuBuilder, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, State, Wry};

static TRAY_READY: AtomicBool = AtomicBool::new(false);
static EXITING: AtomicBool = AtomicBool::new(false);
static WINDOW_READY: AtomicBool = AtomicBool::new(false);
static HIDE_GEN: AtomicU64 = AtomicU64::new(0);
static LOCK_ITEMS: Mutex<Option<(MenuItem<Wry>, MenuItem<Wry>)>> = Mutex::new(None);

const IDLE_DESTROY_SECS: u64 = 600;

pub fn tray_ready() -> bool {
    TRAY_READY.load(Ordering::SeqCst)
}

pub fn is_exiting() -> bool {
    EXITING.load(Ordering::SeqCst)
}

fn show_error(message: &str) {
    let _ = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("NetFile")
        .set_description(message)
        .show();
}

#[cfg(windows)]
fn set_webview_suspended(window: &tauri::WebviewWindow, suspend: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
    use webview2_com::TrySuspendCompletedHandler;
    use windows_core::Interface;

    let _ = window.with_webview(move |webview| unsafe {
        let controller = webview.controller();
        if let Ok(core) = controller.CoreWebView2() {
            if let Ok(core3) = core.cast::<ICoreWebView2_3>() {
                if suspend {
                    let handler = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
                    let _ = core3.TrySuspend(&handler);
                } else {
                    let _ = core3.Resume();
                }
            }
        }
    });
}

#[cfg(not(windows))]
fn set_webview_suspended(_window: &tauri::WebviewWindow, _suspend: bool) {}

fn hide_to_tray(app: &AppHandle, window: &tauri::WebviewWindow) {
    let _ = window.hide();
    set_webview_suspended(window, true);
    let gen = HIDE_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(IDLE_DESTROY_SECS)).await;
        if HIDE_GEN.load(Ordering::SeqCst) == gen && !is_exiting() {
            if let Some(win) = app.get_webview_window("main") {
                if !win.is_visible().unwrap_or(false) {
                    WINDOW_READY.store(false, Ordering::SeqCst);
                    let _ = win.destroy();
                }
            }
        }
    });
}

fn schedule_show_fallback(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        if !WINDOW_READY.load(Ordering::SeqCst) {
            if let Some(window) = app.get_webview_window("main") {
                WINDOW_READY.store(true, Ordering::SeqCst);
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }
    });
}

#[tauri::command]
pub async fn check_update(mirror: Option<String>) -> Result<crate::updater::UpdateInfo, String> {
    let m = mirror.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || crate::updater::check_update(true, &m))
        .await
        .map_err(|e| format!("检查更新失败：{e}"))?
}

#[tauri::command]
pub fn start_update(
    tag: String,
    asset_name: String,
    download_url: String,
    mirror: Option<String>,
    state: State<'_, SharedState>,
) -> Result<crate::updater::UpdateProgress, String> {
    if state.updater.is_busy() {
        return Err("正在下载更新中，请稍候".into());
    }
    let updater = state.updater.clone();
    let m = mirror.unwrap_or_default();
    state
        .log
        .line(&format!("开始在线更新：{tag}（{asset_name}）"));
    std::thread::spawn(move || {
        crate::updater::run_update_job(updater, tag, asset_name, download_url, m);
    });
    Ok(state.updater.status())
}

#[tauri::command]
pub fn get_update_status(state: State<'_, SharedState>) -> crate::updater::UpdateProgress {
    state.updater.status()
}

#[tauri::command]
pub async fn restart_app(app: AppHandle, state: State<'_, SharedState>) -> Result<(), String> {
    EXITING.store(true, Ordering::SeqCst);
    let state = state.inner().clone();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), state.stop_server()).await;
    state.release_instance_lock();
    state.updater.spawn_updated()?;
    app.exit(0);
    Ok(())
}

#[tauri::command]
pub fn show_window(window: tauri::WebviewWindow) {
    HIDE_GEN.fetch_add(1, Ordering::SeqCst);
    WINDOW_READY.store(true, Ordering::SeqCst);
    set_webview_suspended(&window, false);
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
}

fn show_main(app: &AppHandle) {
    HIDE_GEN.fetch_add(1, Ordering::SeqCst);
    if let Some(window) = app.get_webview_window("main") {
        if WINDOW_READY.load(Ordering::SeqCst) {
            set_webview_suspended(&window, false);
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
        return;
    }
    if let Some(cfg) = app.config().app.windows.first() {
        WINDOW_READY.store(false, Ordering::SeqCst);
        match tauri::WebviewWindowBuilder::from_config(app, cfg) {
            Ok(builder) => match builder.visible(false).build() {
                Ok(_) => schedule_show_fallback(app.clone()),
                Err(err) => show_error(&format!("重新打开管理窗口失败：{err}")),
            },
            Err(err) => show_error(&format!("重建管理窗口配置失败：{err}")),
        }
    }
}

fn sync_lock(locked: bool) {
    if let Ok(guard) = LOCK_ITEMS.lock() {
        if let Some((lock, unlock)) = guard.as_ref() {
            let _ = lock.set_enabled(!locked);
            let _ = unlock.set_enabled(locked);
        }
    }
}

fn open_web_url(state: &AppState) -> Result<String, String> {
    let url = state.web_url().ok_or_else(|| "服务尚未启动".to_string())?;
    open::that(&url).map_err(|e| format!("无法打开浏览器：{e}"))?;
    Ok(url)
}

fn launch_web(state: SharedState) {
    tauri::async_runtime::spawn(async move {
        if !state.running.load(Ordering::Relaxed) {
            if let Err(err) = state.start_server().await {
                show_error(&err);
                return;
            }
        }
        if let Err(err) = open_web_url(&state) {
            show_error(&err);
        }
    });
}

pub fn setup(app: &AppHandle, state: SharedState) -> Result<(), String> {
    let show = MenuItem::with_id(app, "show", "显示管理窗口", true, None::<&str>)
        .map_err(|e| format!("无法创建托盘菜单：{e}"))?;
    let web = MenuItem::with_id(app, "web", "打开 Web 文件页", true, None::<&str>)
        .map_err(|e| format!("无法创建托盘菜单：{e}"))?;
    let locked = state.is_locked();
    let lock = MenuItem::with_id(app, "lock", "锁定服务", !locked, None::<&str>)
        .map_err(|e| format!("无法创建托盘菜单：{e}"))?;
    let unlock = MenuItem::with_id(app, "unlock", "解锁服务", locked, None::<&str>)
        .map_err(|e| format!("无法创建托盘菜单：{e}"))?;
    let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)
        .map_err(|e| format!("无法创建托盘菜单：{e}"))?;
    let menu = MenuBuilder::new(app)
        .item(&show)
        .item(&web)
        .separator()
        .item(&lock)
        .item(&unlock)
        .separator()
        .item(&quit)
        .build()
        .map_err(|e| format!("无法创建托盘菜单：{e}"))?;
    let icon = Image::from_bytes(include_bytes!("../icons/tray.png"))
        .map_err(|e| format!("无法加载托盘图标：{e}"))?;
    let menu_state = state.clone();
    TrayIconBuilder::with_id("main")
        .icon(icon)
        .tooltip("NetFile")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "show" => show_main(app),
            "web" => launch_web(menu_state.clone()),
            "lock" => menu_state.set_locked(true),
            "unlock" => menu_state.set_locked(false),
            "quit" => {
                if EXITING.swap(true, Ordering::SeqCst) {
                    return;
                }
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.hide();
                }
                let stop_state = menu_state.clone();
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_secs(2),
                        stop_state.stop_server(),
                    )
                    .await;
                    handle.exit(0);
                });
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
            | TrayIconEvent::DoubleClick { .. } => show_main(tray.app_handle()),
            _ => {}
        })
        .build(app)
        .map_err(|e| format!("无法创建系统托盘：{e}"))?;
    if let Ok(mut guard) = LOCK_ITEMS.lock() {
        *guard = Some((lock, unlock));
    }
    state.set_lock_callback(Arc::new(|locked: bool| sync_lock(locked)));
    TRAY_READY.store(true, Ordering::SeqCst);
    Ok(())
}

#[tauri::command]
pub fn get_snapshot(state: State<'_, SharedState>) -> Snapshot {
    state.snapshot()
}

#[tauri::command]
pub async fn start_server(state: State<'_, SharedState>) -> Result<Snapshot, String> {
    let state = state.inner().clone();
    state.start_server().await?;
    Ok(state.snapshot())
}

#[tauri::command]
pub async fn stop_server(state: State<'_, SharedState>) -> Result<Snapshot, String> {
    let state = state.inner().clone();
    state.stop_server().await;
    Ok(state.snapshot())
}

#[tauri::command]
pub fn set_locked(locked: bool, state: State<'_, SharedState>) -> Snapshot {
    state.set_locked(locked);
    state.snapshot()
}

#[tauri::command]
pub async fn reset_password(
    new_password: String,
    state: State<'_, SharedState>,
) -> Result<Snapshot, String> {
    let state = state.inner().clone();
    let mut cfg = state.cfg();
    if new_password.is_empty() {
        cfg.password_hash = None;
        state.log.line("桌面端已清除网页访问密码");
    } else {
        crate::auth::validate_password(&new_password)?;
        let password = new_password;
        let hash =
            tauri::async_runtime::spawn_blocking(move || crate::auth::hash_password(&password))
                .await
                .map_err(|e| format!("密码处理失败：{e}"))??;
        cfg.password_hash = Some(hash);
        state.log.line("桌面端已重置网页访问密码");
    }
    cfg.rotate_auth_epoch();
    state.save_config(cfg)?;
    Ok(state.snapshot())
}

#[tauri::command]
pub async fn reset_guest_password(
    new_password: String,
    guest_subpath: String,
    state: State<'_, SharedState>,
) -> Result<Snapshot, String> {
    let state = state.inner().clone();
    let mut cfg = state.cfg();
    let clean_sub = guest_subpath
        .replace('\\', "/")
        .trim()
        .trim_matches('/')
        .to_string();
    if !clean_sub.is_empty() {
        crate::paths::validate_rel_path(&clean_sub)
            .map_err(|e| format!("访客子目录路径无效：{e}"))?;
        let root = state.root();
        let target = crate::paths::resolve_existing(&root, &clean_sub)
            .map_err(|_| format!("访客限定子目录 /{clean_sub} 不存在，请先在共享目录中创建"))?;
        if !target.is_dir() {
            return Err("访客限定路径必须是文件夹".into());
        }
    }
    cfg.guest_subpath = clean_sub;
    if new_password.is_empty() {
        cfg.guest_password_hash = None;
        state.log.line("桌面端已清除只读访客密码");
    } else {
        crate::auth::validate_password(&new_password)?;
        let password = new_password;
        let hash =
            tauri::async_runtime::spawn_blocking(move || crate::auth::hash_password(&password))
                .await
                .map_err(|e| format!("密码处理失败：{e}"))??;
        cfg.guest_password_hash = Some(hash);
        state.log.line("桌面端已更新只读访客密码");
    }
    cfg.rotate_auth_epoch();
    state.save_config(cfg)?;
    Ok(state.snapshot())
}

#[tauri::command]
pub fn get_shares(state: State<'_, SharedState>) -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({ "items": state.shares.list() }))
}

#[tauri::command]
pub fn delete_share(id: String, state: State<'_, SharedState>) -> bool {
    let removed = state.shares.delete(&id);
    if removed {
        state.log.line(&format!("桌面端撤销临时分享：{id}"));
    }
    removed
}

#[tauri::command]
pub async fn pick_directory(current: Option<String>) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut dialog = rfd::FileDialog::new();
        if let Some(dir) = current.as_ref() {
            if !dir.trim().is_empty() {
                dialog = dialog.set_directory(dir);
            }
        }
        dialog
            .pick_folder()
            .map(|path| path.to_string_lossy().to_string())
    })
    .await
    .map_err(|e| format!("无法打开文件夹选择框：{e}"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsPayload {
    pub port: u16,
    pub bind_lan: bool,
    pub root_dir: String,
    pub upload_limit_mb: u64,
    pub conflict_mode: ConflictMode,
    pub zip_compress: ZipCompress,
    pub zip_include_folder: bool,
    pub recycle_days: u32,
    pub session_hours: u32,
    pub max_login_failures: u32,
    pub login_block_minutes: u32,
    pub auto_start: bool,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub guest_subpath: Option<String>,
}

#[derive(Serialize)]
pub struct SaveSettingsResult {
    pub snapshot: Snapshot,
    pub restarting: bool,
    pub message: String,
}

#[tauri::command]
pub async fn save_settings(
    settings: SettingsPayload,
    state: State<'_, SharedState>,
) -> Result<SaveSettingsResult, String> {
    let state = state.inner().clone();
    let current = state.cfg();
    if settings.root_dir.trim().is_empty() {
        return Err("共享目录不能为空".into());
    }
    let running = state.running.load(Ordering::Relaxed);
    let old_port = {
        let port = state.bound_port.load(Ordering::Relaxed);
        if port == 0 {
            current.port
        } else {
            port
        }
    };
    let old_bind = state.bound_bind_lan.load(Ordering::Relaxed);
    let mut next = current.clone();
    next.port = settings.port;
    next.bind_lan = settings.bind_lan;
    next.root_dir = settings.root_dir;
    next.upload_limit_mb = settings.upload_limit_mb;
    next.conflict_mode = settings.conflict_mode;
    next.zip_compress = settings.zip_compress;
    next.zip_include_folder = settings.zip_include_folder;
    next.recycle_days = settings.recycle_days;
    next.session_hours = settings.session_hours;
    next.max_login_failures = settings.max_login_failures;
    next.login_block_minutes = settings.login_block_minutes;
    next.auto_start = settings.auto_start;
    next.read_only = settings.read_only;
    if let Some(sub) = settings.guest_subpath {
        next.guest_subpath = sub;
    }
    state.save_config(next.clone())?;
    let restarting = running && (next.port != old_port || next.bind_lan != old_bind);
    if restarting {
        state.restart_server(old_port, old_bind).await?;
    }
    let message = if restarting {
        "设置已保存，服务已重启".to_string()
    } else {
        "设置已保存并生效".to_string()
    };
    Ok(SaveSettingsResult {
        snapshot: state.snapshot(),
        restarting,
        message,
    })
}

#[tauri::command]
pub fn save_file_types(
    file_types: Vec<crate::config::FileTypeFilter>,
    state: State<'_, SharedState>,
) -> Result<Snapshot, String> {
    let mut cfg = state.cfg();
    cfg.file_types = crate::config::sanitize_file_types(&file_types);
    state.save_config(cfg)?;
    state.log.line("桌面端已更新 Web 文件类型筛选配置");
    Ok(state.snapshot())
}

#[tauri::command]
pub fn reset_file_types(state: State<'_, SharedState>) -> Result<Snapshot, String> {
    let mut cfg = state.cfg();
    cfg.file_types = crate::config::default_file_types();
    state.save_config(cfg)?;
    state.log.line("桌面端已恢复默认文件类型筛选配置");
    Ok(state.snapshot())
}

#[tauri::command]
pub fn get_logs(
    kind: String,
    page: Option<usize>,
    page_size: Option<usize>,
    query: Option<String>,
    state: State<'_, SharedState>,
) -> Result<serde_json::Value, String> {
    let page = page.unwrap_or(1).max(1);
    let page_size = page_size.unwrap_or(50).clamp(10, 500);
    let q = query.unwrap_or_default();
    let value = match kind.as_str() {
        "upload" => serde_json::to_value(state.log.audit_page_filtered("upload", page, page_size, &q)),
        "download" => serde_json::to_value(state.log.audit_page_filtered("download", page, page_size, &q)),
        _ => serde_json::to_value(state.log.access_page_filtered(page, page_size, &q)),
    }
    .map_err(|e| format!("序列化日志失败：{e}"))?;
    Ok(value)
}

#[tauri::command]
pub fn clear_logs(state: State<'_, SharedState>) {
    state.log.clear_all();
}

#[tauri::command]
pub async fn get_recycle(state: State<'_, SharedState>) -> Result<serde_json::Value, String> {
    let state2 = state.inner().clone();
    let days = state2.cfg().recycle_days;
    let handle = tauri::async_runtime::spawn_blocking(move || crate::recycle::scan(&state2));
    let entries = handle.await.map_err(|e| format!("读取回收站失败：{e}"))?;
    Ok(serde_json::json!({ "entries": entries, "days": days }))
}

#[tauri::command]
pub async fn restore_recycle(
    names: Vec<String>,
    state: State<'_, SharedState>,
) -> Result<serde_json::Value, String> {
    let state2 = state.inner().clone();
    let result =
        tauri::async_runtime::spawn_blocking(move || crate::recycle::restore(&state2, &names))
            .await
            .map_err(|e| format!("还原失败：{e}"))?;
    Ok(serde_json::json!({ "ok": result.0, "failures": result.1 }))
}

#[tauri::command]
pub async fn purge_recycle(
    names: Vec<String>,
    state: State<'_, SharedState>,
) -> Result<serde_json::Value, String> {
    let state2 = state.inner().clone();
    let result =
        tauri::async_runtime::spawn_blocking(move || crate::recycle::purge(&state2, &names))
            .await
            .map_err(|e| format!("永久删除失败：{e}"))?;
    Ok(serde_json::json!({ "ok": result.0, "failures": result.1 }))
}

#[tauri::command]
pub async fn clear_recycle(state: State<'_, SharedState>) -> Result<serde_json::Value, String> {
    let state2 = state.inner().clone();
    let result = tauri::async_runtime::spawn_blocking(move || crate::recycle::clear(&state2))
        .await
        .map_err(|e| format!("清空回收站失败：{e}"))?;
    Ok(serde_json::json!({ "ok": result.0, "failures": result.1 }))
}

#[tauri::command]
pub fn generate_nginx(
    backend: String,
    prefix: String,
    listen: String,
    kind: Option<String>,
) -> String {
    crate::nginx::build_proxy_config(kind.as_deref().unwrap_or("nginx"), &backend, &prefix, &listen)
}

#[tauri::command]
pub async fn open_web(state: State<'_, SharedState>) -> Result<String, String> {
    let state = state.inner().clone();
    if !state.running.load(Ordering::Relaxed) {
        return Err("服务尚未启动，请先启动服务".into());
    }
    open_web_url(&state)
}

#[tauri::command]
pub fn open_shared_dir(state: State<'_, SharedState>) -> Result<(), String> {
    let dir = state.cfg().root_dir;
    open::that(&dir).map_err(|e| format!("无法打开共享目录：{e}"))
}

#[tauri::command]
pub fn open_data_dir(state: State<'_, SharedState>) -> Result<(), String> {
    open::that(&state.data_dir).map_err(|e| format!("无法打开数据目录：{e}"))
}

#[tauri::command]
pub fn open_logs_dir(state: State<'_, SharedState>) -> Result<(), String> {
    let dir = state.data_dir.join("logs");
    open::that(&dir).map_err(|e| format!("无法打开日志目录：{e}"))
}

#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("只允许打开 HTTP 地址".into());
    }
    open::that(&url).map_err(|e| format!("无法打开浏览器：{e}"))
}

#[cfg(windows)]
fn reg_command() -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = std::process::Command::new("reg");
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[tauri::command]
pub fn get_auto_launch() -> bool {
    #[cfg(windows)]
    {
        reg_command()
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "NetFile",
            ])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[tauri::command]
pub fn set_auto_launch(enabled: bool) -> Result<bool, String> {
    #[cfg(windows)]
    {
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        if enabled {
            let exe = std::env::current_exe().map_err(|e| format!("无法获取程序路径：{e}"))?;
            let value = format!("\"{}\" --minimized", exe.display());
            let out = reg_command()
                .args([
                    "add",
                    key,
                    "/v",
                    "NetFile",
                    "/t",
                    "REG_SZ",
                    "/d",
                    &value,
                    "/f",
                ])
                .output()
                .map_err(|e| format!("设置开机自启失败：{e}"))?;
            if !out.status.success() {
                return Err("写入开机自启注册表项失败".into());
            }
            Ok(true)
        } else {
            let _ = reg_command()
                .args(["delete", key, "/v", "NetFile", "/f"])
                .output();
            let _ = reg_command()
                .args(["delete", key, "/v", "NBFileManager", "/f"])
                .output();
            Ok(false)
        }
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Err("当前平台不支持桌面开机自启设置".into())
    }
}

pub fn run() {
    crate::updater::cleanup_old_binary();
    #[cfg(windows)]
    std::thread::spawn(|| {
        if get_auto_launch() {
            let _ = set_auto_launch(true);
        }
    });
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()));
    let data_dir = config::resolve_data_dir(exe_dir);
    if let Err(err) = std::fs::create_dir_all(&data_dir) {
        show_error(&format!("无法创建数据目录 {}：{err}", data_dir.display()));
        return;
    }
    let instance_lock = match crate::state::acquire_instance(&data_dir) {
        Ok(file) => file,
        Err(err) => {
            show_error(&err);
            return;
        }
    };
    let (cfg, warning) = config::load(&data_dir);
    let log = crate::logging::LogStore::new(&data_dir);
    if let Some(warning) = warning {
        log.line(&warning);
    }
    // 首次启动即落盘，确保会话密钥与默认共享目录跨重启保持稳定
    if let Err(err) = config::save(&data_dir, &cfg) {
        log.line(&format!("初始化配置失败：{err}"));
    }
    let state = AppState::new(data_dir, cfg, log, Some(instance_lock));
    let builder = tauri::Builder::default()
        .manage(state.clone())
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            start_server,
            stop_server,
            set_locked,
            reset_password,
            reset_guest_password,
            get_shares,
            delete_share,
            save_settings,
            save_file_types,
            reset_file_types,
            get_logs,
            clear_logs,
            get_recycle,
            restore_recycle,
            purge_recycle,
            clear_recycle,
            generate_nginx,
            pick_directory,
            open_web,
            open_shared_dir,
            open_data_dir,
            open_logs_dir,
            open_url,
            get_auto_launch,
            set_auto_launch,
            show_window,
            check_update,
            start_update,
            get_update_status,
            restart_app
        ])
        .setup(move |app| {
            let state = app.state::<SharedState>().inner().clone();
            if let Err(err) = setup(app.handle(), state.clone()) {
                state.log.line(&format!("系统托盘初始化失败：{err}"));
            }
            if tray_ready() && std::env::args().any(|arg| arg == "--minimized") {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.destroy();
                }
            } else {
                WINDOW_READY.store(false, Ordering::SeqCst);
                schedule_show_fallback(app.handle().clone());
            }
            if state.cfg().auto_start {
                tauri::async_runtime::spawn(async move {
                    let _ = state.start_server().await;
                });
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if tray_ready() && !is_exiting() {
                    api.prevent_close();
                    if let Some(wv) = window.app_handle().get_webview_window(window.label()) {
                        hide_to_tray(window.app_handle(), &wv);
                    }
                }
            }
        });
    let app = match builder.build(tauri::generate_context!()) {
        Ok(app) => app,
        Err(err) => {
            show_error(&format!(
                "桌面界面初始化失败：{err}\n\n\
如果当前系统（如 Windows Server）未安装 Microsoft Edge WebView2 Runtime：\n\
1. 推荐直接运行免 WebView2 的 NetFile-Server-windows-x64.exe（自带本机浏览器管理台）；\n\
2. 或安装微软官方 WebView2 离线运行时后重试。"
            ));
            return;
        }
    };
    app.run(|_app_handle, event| {
        if let tauri::RunEvent::ExitRequested { api, .. } = event {
            if tray_ready() && !is_exiting() {
                api.prevent_exit();
            }
        }
    });
}
