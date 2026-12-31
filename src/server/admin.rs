use crate::config::{ConflictMode, FileTypeFilter, ZipCompress};
use crate::state::SharedState;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use subtle::ConstantTimeEq;

const UI_HTML: &str = include_str!("../../ui/index.html");
const UI_CSS: &[u8] = include_bytes!("../../ui/style.css");
const UI_APP_JS: &[u8] = include_bytes!("../../ui/app.js");
const UI_QR_JS: &[u8] = include_bytes!("../../ui/qrcode.js");

struct AdminState {
    app: SharedState,
    token: String,
}

pub struct AdminHandle {
    pub port: u16,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    join: Option<tokio::task::JoinHandle<()>>,
}

impl AdminHandle {
    pub async fn stop(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(mut handle) = self.join.take() {
            if tokio::time::timeout(std::time::Duration::from_secs(2), &mut handle)
                .await
                .is_err()
            {
                handle.abort();
                let _ = handle.await;
            }
        }
    }
}

fn valid_local_host(headers: &HeaderMap) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return true;
    };
    let host_only = host.split(':').next().unwrap_or("").trim();
    host_only.eq_ignore_ascii_case("127.0.0.1")
        || host_only.eq_ignore_ascii_case("localhost")
        || host_only == "[::1]"
}

fn admin_headers(mut resp: Response) -> Response {
    let h = resp.headers_mut();
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    resp
}

async fn admin_index(headers: HeaderMap) -> Response {
    if !valid_local_host(&headers) {
        return (StatusCode::FORBIDDEN, "仅允许本机回环地址访问管理台").into_response();
    }
    let html = UI_HTML.replace(
        "<script type=\"module\" src=\"./app.js\"></script>",
        "<script src=\"./admin-config.js\"></script>\n<script type=\"module\" src=\"./app.js\"></script>",
    );
    let mut resp = html.into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    resp.headers_mut().insert(
        HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'",
        ),
    );
    admin_headers(resp)
}

async fn admin_config_js(State(admin): State<Arc<AdminState>>, headers: HeaderMap) -> Response {
    if !valid_local_host(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let script = format!("window.__NETFILE_ADMIN_TOKEN__ = {:?};", admin.token);
    let mut resp = script.into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/javascript; charset=utf-8"),
    );
    admin_headers(resp)
}

async fn admin_css() -> Response {
    let mut resp = UI_CSS.into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/css; charset=utf-8"),
    );
    admin_headers(resp)
}

async fn admin_app_js() -> Response {
    let mut resp = UI_APP_JS.into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/javascript; charset=utf-8"),
    );
    admin_headers(resp)
}

async fn admin_qr_js() -> Response {
    let mut resp = UI_QR_JS.into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/javascript; charset=utf-8"),
    );
    admin_headers(resp)
}

#[derive(Deserialize)]
struct InvokeReq {
    cmd: String,
    #[serde(default)]
    args: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsPayload {
    port: u16,
    bind_lan: bool,
    root_dir: String,
    upload_limit_mb: u64,
    conflict_mode: ConflictMode,
    zip_compress: ZipCompress,
    zip_include_folder: bool,
    recycle_days: u32,
    session_hours: u32,
    max_login_failures: u32,
    login_block_minutes: u32,
    auto_start: bool,
    #[serde(default)]
    read_only: bool,
    #[serde(default)]
    guest_subpath: Option<String>,
}

#[derive(Serialize)]
struct SaveSettingsResult {
    snapshot: crate::state::Snapshot,
    restarting: bool,
    message: String,
}

fn err_resp(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "ok": false, "error": msg.into() }))).into_response()
}

fn ok_resp(data: Value) -> Response {
    Json(json!({ "ok": true, "data": data })).into_response()
}

async fn admin_invoke(
    State(admin): State<Arc<AdminState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !valid_local_host(&headers) {
        return err_resp(StatusCode::FORBIDDEN, "拒绝非本机来源请求");
    }
    let provided = headers
        .get("x-admin-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let matched = provided.len() == admin.token.len()
        && bool::from(provided.as_bytes().ct_eq(admin.token.as_bytes()));
    if !matched {
        return err_resp(StatusCode::UNAUTHORIZED, "管理会话已失效，请刷新页面");
    }
    let req: InvokeReq = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => return err_resp(StatusCode::BAD_REQUEST, format!("请求格式错误：{e}")),
    };
    let state = admin.app.clone();
    match dispatch_cmd(state, &req.cmd, req.args).await {
        Ok(val) => ok_resp(val),
        Err(msg) => err_resp(StatusCode::BAD_REQUEST, msg),
    }
}

async fn dispatch_cmd(state: SharedState, cmd: &str, args: Value) -> Result<Value, String> {
    match cmd {
        "get_snapshot" => serde_json::to_value(state.snapshot()).map_err(|e| e.to_string()),
        "start_server" => {
            state.start_server().await?;
            serde_json::to_value(state.snapshot()).map_err(|e| e.to_string())
        }
        "stop_server" => {
            state.stop_server().await;
            serde_json::to_value(state.snapshot()).map_err(|e| e.to_string())
        }
        "set_locked" => {
            let locked = args.get("locked").and_then(|v| v.as_bool()).unwrap_or(false);
            state.set_locked(locked);
            serde_json::to_value(state.snapshot()).map_err(|e| e.to_string())
        }
        "save_settings" => {
            let raw = args
                .get("settings")
                .cloned()
                .ok_or_else(|| "缺少设置参数".to_string())?;
            let settings: SettingsPayload =
                serde_json::from_value(raw).map_err(|e| format!("设置参数无效：{e}"))?;
            if settings.root_dir.trim().is_empty() {
                return Err("共享目录不能为空".into());
            }
            let current = state.cfg();
            let running = state.running.load(Ordering::Relaxed);
            let old_port = {
                let p = state.bound_port.load(Ordering::Relaxed);
                if p == 0 { current.port } else { p }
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
            let need_restart =
                running && (next.port != old_port || next.bind_lan != old_bind);
            state.save_config(next)?;
            state.log.line("本机管理台已保存服务器设置");
            let mut restarting = false;
            let message = if need_restart {
                restarting = true;
                let new_port = state.restart_server(old_port, old_bind).await?;
                format!("设置已保存，服务已在新端口 {new_port} 重启")
            } else {
                "设置已保存并生效".into()
            };
            serde_json::to_value(SaveSettingsResult {
                snapshot: state.snapshot(),
                restarting,
                message,
            })
            .map_err(|e| e.to_string())
        }
        "save_file_types" => {
            let raw = args
                .get("fileTypes")
                .cloned()
                .ok_or_else(|| "缺少文件类型参数".to_string())?;
            let list: Vec<FileTypeFilter> =
                serde_json::from_value(raw).map_err(|e| format!("文件类型格式错误：{e}"))?;
            let mut cfg = state.cfg();
            cfg.file_types = crate::config::sanitize_file_types(&list);
            state.save_config(cfg)?;
            state.log.line("本机管理台已更新文件类型筛选配置");
            serde_json::to_value(state.snapshot()).map_err(|e| e.to_string())
        }
        "reset_file_types" => {
            let mut cfg = state.cfg();
            cfg.file_types = crate::config::default_file_types();
            state.save_config(cfg)?;
            state.log.line("本机管理台已恢复默认文件类型筛选配置");
            serde_json::to_value(state.snapshot()).map_err(|e| e.to_string())
        }
        "reset_password" => {
            let new_password = args
                .get("newPassword")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let mut cfg = state.cfg();
            if new_password.is_empty() {
                cfg.password_hash = None;
                state.log.line("本机管理台已清除网页访问密码");
            } else {
                crate::auth::validate_password(&new_password)?;
                let hash = tokio::task::spawn_blocking(move || {
                    crate::auth::hash_password(&new_password)
                })
                .await
                .map_err(|e| format!("密码处理失败：{e}"))??;
                cfg.password_hash = Some(hash);
                state.log.line("本机管理台已重置网页访问密码");
            }
            cfg.rotate_auth_epoch();
            state.save_config(cfg)?;
            serde_json::to_value(state.snapshot()).map_err(|e| e.to_string())
        }
        "reset_guest_password" => {
            let new_password = args
                .get("newPassword")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let guest_subpath = args
                .get("guestSubpath")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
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
                let target = crate::paths::resolve_existing(&root, &clean_sub).map_err(|_| {
                    format!("访客限定子目录 /{clean_sub} 不存在，请先在共享目录中创建")
                })?;
                if !target.is_dir() {
                    return Err("访客限定路径必须是文件夹".into());
                }
            }
            cfg.guest_subpath = clean_sub;
            if new_password.is_empty() {
                cfg.guest_password_hash = None;
                state.log.line("本机管理台已清除只读访客密码");
            } else {
                crate::auth::validate_password(&new_password)?;
                let hash = tokio::task::spawn_blocking(move || {
                    crate::auth::hash_password(&new_password)
                })
                .await
                .map_err(|e| format!("密码处理失败：{e}"))??;
                cfg.guest_password_hash = Some(hash);
                state.log.line("本机管理台已更新只读访客密码");
            }
            cfg.rotate_auth_epoch();
            state.save_config(cfg)?;
            serde_json::to_value(state.snapshot()).map_err(|e| e.to_string())
        }
        "get_shares" => Ok(json!({ "items": state.shares.list() })),
        "delete_share" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let removed = state.shares.delete(id);
            if removed {
                state.log.line(&format!("本机管理台撤销临时分享：{id}"));
            }
            Ok(json!(removed))
        }
        "get_logs" => {
            let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("access");
            let page = args
                .get("page")
                .and_then(|v| v.as_u64())
                .unwrap_or(1)
                .max(1) as usize;
            let page_size = args
                .get("pageSize")
                .and_then(|v| v.as_u64())
                .unwrap_or(50)
                .clamp(10, 500) as usize;
            let q = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            match kind {
                "upload" => {
                    serde_json::to_value(state.log.audit_page_filtered("upload", page, page_size, q))
                }
                "download" => serde_json::to_value(
                    state
                        .log
                        .audit_page_filtered("download", page, page_size, q),
                ),
                _ => serde_json::to_value(state.log.access_page_filtered(page, page_size, q)),
            }
            .map_err(|e| format!("序列化日志失败：{e}"))
        }
        "clear_logs" => {
            state.log.clear_all();
            Ok(Value::Null)
        }
        "get_recycle" => {
            let state2 = state.clone();
            let days = state2.cfg().recycle_days;
            let entries = tokio::task::spawn_blocking(move || crate::recycle::scan(&state2))
                .await
                .map_err(|e| format!("读取回收站失败：{e}"))?;
            Ok(json!({ "entries": entries, "days": days }))
        }
        "restore_recycle" => {
            let names: Vec<String> = args
                .get("names")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let state2 = state.clone();
            let (ok, failures) =
                tokio::task::spawn_blocking(move || crate::recycle::restore(&state2, &names))
                    .await
                    .map_err(|e| format!("还原失败：{e}"))?;
            Ok(json!({ "ok": ok, "failures": failures }))
        }
        "purge_recycle" => {
            let names: Vec<String> = args
                .get("names")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let state2 = state.clone();
            let (ok, failures) =
                tokio::task::spawn_blocking(move || crate::recycle::purge(&state2, &names))
                    .await
                    .map_err(|e| format!("永久删除失败：{e}"))?;
            Ok(json!({ "ok": ok, "failures": failures }))
        }
        "clear_recycle" => {
            let state2 = state.clone();
            let (ok, failures) =
                tokio::task::spawn_blocking(move || crate::recycle::clear(&state2))
                    .await
                    .map_err(|e| format!("清空回收站失败：{e}"))?;
            Ok(json!({ "ok": ok, "failures": failures }))
        }
        "generate_nginx" => {
            let backend = args.get("backend").and_then(|v| v.as_str()).unwrap_or("");
            let prefix = args.get("prefix").and_then(|v| v.as_str()).unwrap_or("");
            let listen = args.get("listen").and_then(|v| v.as_str()).unwrap_or("9000");
            let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("nginx");
            Ok(json!(crate::nginx::build_proxy_config(
                kind, backend, prefix, listen
            )))
        }
        "open_web" => {
            let url = state
                .web_url()
                .ok_or_else(|| "服务尚未启动，请先启动服务".to_string())?;
            Ok(json!(url))
        }
        "check_update" => {
            let mirror = args
                .get("mirror")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let info = tokio::task::spawn_blocking(move || {
                crate::updater::check_update(false, &mirror)
            })
            .await
            .map_err(|e| format!("检查更新失败：{e}"))??;
            serde_json::to_value(info).map_err(|e| e.to_string())
        }
        "start_update" => {
            if state.updater.is_busy() {
                return Err("正在下载更新中，请稍候".into());
            }
            let tag = args
                .get("tag")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let asset_name = args
                .get("assetName")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let download_url = args
                .get("downloadUrl")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let mirror = args
                .get("mirror")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if tag.is_empty() || asset_name.is_empty() || download_url.is_empty() {
                return Err("更新参数不完整".into());
            }
            let updater = state.updater.clone();
            state
                .log
                .line(&format!("本机管理台开始在线更新：{tag}（{asset_name}）"));
            std::thread::spawn(move || {
                crate::updater::run_update_job(updater, tag, asset_name, download_url, mirror);
            });
            serde_json::to_value(state.updater.status()).map_err(|e| e.to_string())
        }
        "get_update_status" => {
            serde_json::to_value(state.updater.status()).map_err(|e| e.to_string())
        }
        "restart_app" => {
            let state_bg = state.clone();
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                let _ = tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    state_bg.stop_server(),
                )
                .await;
                state_bg.release_instance_lock();
                let _ = state_bg.updater.spawn_updated();
                std::process::exit(0);
            });
            Ok(json!(true))
        }
        "get_auto_launch" => Ok(json!(false)),
        "set_auto_launch" => Err("服务器模式请使用系统任务计划或 systemd 配置开机自启".into()),
        "pick_directory" => Err("浏览器管理模式请直接在输入框填写完整目录路径".into()),
        "open_shared_dir" | "open_data_dir" | "open_logs_dir" => {
            Err("浏览器管理模式无法直接唤起本地文件管理器，请点击路径复制".into())
        }
        _ => Err(format!("不支持的管理命令：{cmd}")),
    }
}

pub async fn start_admin_server(
    state: SharedState,
    preferred_port: u16,
) -> Result<AdminHandle, String> {
    let mut bound: Option<(std::net::TcpListener, u16)> = None;
    let start = if preferred_port == 0 { 8889 } else { preferred_port };
    for offset in 0..16u16 {
        let candidate = start.saturating_add(offset);
        if candidate == 0 {
            continue;
        }
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), candidate);
        if let Ok(listener) = std::net::TcpListener::bind(addr) {
            if listener.set_nonblocking(true).is_ok() {
                let actual = listener.local_addr().map(|a| a.port()).unwrap_or(candidate);
                bound = Some((listener, actual));
                break;
            }
        }
    }
    let (std_listener, port) = bound.ok_or_else(|| {
        format!("本机管理台端口 {start} 及附近端口均被占用，请使用 --admin-port 指定其他端口")
    })?;
    let listener = tokio::net::TcpListener::from_std(std_listener)
        .map_err(|e| format!("无法创建管理台监听器：{e}"))?;

    let admin_state = Arc::new(AdminState {
        app: state.clone(),
        token: crate::config::random_hex(16),
    });
    let router = Router::new()
        .route("/", get(admin_index))
        .route("/index.html", get(admin_index))
        .route("/admin-config.js", get(admin_config_js))
        .route("/style.css", get(admin_css))
        .route("/app.js", get(admin_app_js))
        .route("/qrcode.js", get(admin_qr_js))
        .route("/_admin/invoke", post(admin_invoke))
        .with_state(admin_state);

    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let join = tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                let _ = rx.await;
            })
            .await;
    });
    state
        .log
        .line(&format!("本机图形管理台已启动：http://127.0.0.1:{port}（仅限本机访问）"));
    Ok(AdminHandle {
        port,
        shutdown: Some(tx),
        join: Some(join),
    })
}
