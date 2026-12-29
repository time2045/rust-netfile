use crate::auth::LoginLimiter;
use crate::config::{self, AppConfig};
use crate::logging::LogStore;
use crate::notes::NoteStore;
use crate::paths::DirSizeCache;
use crate::shares::ShareStore;
use crate::tasks::TaskManager;
use crate::updater::Updater;
use crate::uploads::UploadManager;
use fs2::FileExt;
use serde::Serialize;
use std::fs::OpenOptions;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

struct ClientRecord {
    last_seen: Instant,
    last_path: String,
    requests: u64,
}

#[derive(Serialize)]
pub struct ClientView {
    pub ip: String,
    pub idle_secs: u64,
    pub last_path: String,
    pub requests: u64,
}

pub struct Stats {
    started: Mutex<Option<Instant>>,
    upload_bytes: AtomicU64,
    download_bytes: AtomicU64,
    active: AtomicI64,
    clients: Mutex<std::collections::HashMap<String, ClientRecord>>,
}

#[derive(Serialize)]
pub struct StatsView {
    pub uptime_secs: u64,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub online_clients: usize,
    pub active_requests: i64,
    pub clients: Vec<ClientView>,
}

impl Stats {
    fn new() -> Self {
        Self {
            started: Mutex::new(None),
            upload_bytes: AtomicU64::new(0),
            download_bytes: AtomicU64::new(0),
            active: AtomicI64::new(0),
            clients: Mutex::new(std::collections::HashMap::new()),
        }
    }

    pub fn start(&self) {
        if let Ok(mut guard) = self.started.lock() {
            *guard = Some(Instant::now());
        }
        self.upload_bytes.store(0, Ordering::Relaxed);
        self.download_bytes.store(0, Ordering::Relaxed);
        self.active.store(0, Ordering::Relaxed);
        if let Ok(mut guard) = self.clients.lock() {
            guard.clear();
        }
    }

    pub fn stop(&self) {
        if let Ok(mut guard) = self.started.lock() {
            *guard = None;
        }
        self.active.store(0, Ordering::Relaxed);
        if let Ok(mut guard) = self.clients.lock() {
            guard.clear();
        }
    }

    pub fn add_upload(&self, n: u64) {
        self.upload_bytes.fetch_add(n, Ordering::Relaxed);
    }

    pub fn add_download(&self, n: u64) {
        self.download_bytes.fetch_add(n, Ordering::Relaxed);
    }

    pub fn request_start(&self) {
        self.active.fetch_add(1, Ordering::Relaxed);
    }

    pub fn request_end(&self) {
        let _ = self
            .active
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                Some(v.saturating_sub(1).max(0))
            });
    }

    pub fn touch_client(&self, ip: &str, path: &str) {
        let now = Instant::now();
        if let Ok(mut guard) = self.clients.lock() {
            if guard.len() > 5000 {
                guard.retain(|_, c| now.duration_since(c.last_seen) < Duration::from_secs(60));
                if guard.len() > 5000 {
                    guard.clear();
                }
            }
            let entry = guard.entry(ip.to_string()).or_insert_with(|| ClientRecord {
                last_seen: now,
                last_path: String::new(),
                requests: 0,
            });
            entry.last_seen = now;
            entry.requests = entry.requests.saturating_add(1);
            if !path.is_empty() && path != "/api/ping" && !path.starts_with("/static/") {
                entry.last_path = path.chars().take(120).collect();
            }
        }
    }

    pub fn online_clients(&self) -> usize {
        let now = Instant::now();
        let Ok(mut guard) = self.clients.lock() else {
            return 0;
        };
        guard.retain(|_, c| now.duration_since(c.last_seen) < Duration::from_secs(60));
        guard.len()
    }

    pub fn online_clients_list(&self) -> Vec<ClientView> {
        let now = Instant::now();
        let Ok(mut guard) = self.clients.lock() else {
            return Vec::new();
        };
        guard.retain(|_, c| now.duration_since(c.last_seen) < Duration::from_secs(60));
        let mut list: Vec<ClientView> = guard
            .iter()
            .map(|(ip, c)| ClientView {
                ip: ip.clone(),
                idle_secs: now.duration_since(c.last_seen).as_secs(),
                last_path: c.last_path.clone(),
                requests: c.requests,
            })
            .collect();
        list.sort_by_key(|c| c.idle_secs);
        list.truncate(50);
        list
    }

    pub fn view(&self) -> StatsView {
        let uptime = self
            .started
            .lock()
            .ok()
            .and_then(|g| *g)
            .map(|t| t.elapsed().as_secs())
            .unwrap_or(0);
        let clients = self.online_clients_list();
        StatsView {
            uptime_secs: uptime,
            upload_bytes: self.upload_bytes.load(Ordering::Relaxed),
            download_bytes: self.download_bytes.load(Ordering::Relaxed),
            online_clients: clients.len(),
            clients,
            active_requests: self.active.load(Ordering::Relaxed),
        }
    }
}

pub struct ServerControl {
    pub running: bool,
    pub port: u16,
    pub shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    pub join: Option<tokio::task::JoinHandle<()>>,
}

#[derive(Clone, Debug, Serialize)]
pub struct UrlEntry {
    pub url: String,
    pub ip: String,
    pub name: String,
    pub is_virtual: bool,
    pub is_primary: bool,
    pub is_loopback: bool,
}

fn is_virtual_interface(name: &str, ip: Ipv4Addr) -> bool {
    let lower = name.to_ascii_lowercase();
    let virtual_keywords = [
        "vmware",
        "vmnet",
        "virtualbox",
        "vbox",
        "hyper-v",
        "vethernet",
        "wsl",
        "docker",
        "br-",
        "veth",
        "virbr",
        "tailscale",
        "zerotier",
        "utun",
        "tun",
        "tap",
        "clash",
        "mihomo",
        "sing-box",
        "singbox",
        "wireguard",
        "hamachi",
        "radmin",
        "npcap",
        "loopback",
        "bluetooth",
        "蓝牙",
        "teredo",
        "isatap",
        "local area connection*",
        "本地连接*",
    ];
    if virtual_keywords.iter().any(|kw| lower.contains(kw)) {
        return true;
    }
    if lower == "wg" || lower.starts_with("wg0") || lower.starts_with("wg1") {
        return true;
    }
    // Windows 移动热点默认网关 IP
    ip == Ipv4Addr::new(192, 168, 137, 1)
}

pub type SharedState = Arc<AppState>;
type LockCallback = Arc<dyn Fn(bool) + Send + Sync>;
type UrlsCacheEntry = (Instant, u16, bool, Vec<UrlEntry>);

pub struct AppState {
    pub data_dir: PathBuf,
    pub config: RwLock<AppConfig>,
    root_path: RwLock<PathBuf>,
    pub log: LogStore,
    pub dir_sizes: DirSizeCache,
    pub stats: Stats,
    pub locked: AtomicBool,
    pub limiter: LoginLimiter,
    pub tasks: TaskManager,
    pub updater: Arc<Updater>,
    pub uploads: UploadManager,
    pub notes: NoteStore,
    pub shares: ShareStore,
    pub recycle_lock: Mutex<()>,
    pub server: tokio::sync::Mutex<ServerControl>,
    pub running: AtomicBool,
    pub bound_port: AtomicU16,
    pub bound_bind_lan: AtomicBool,
    pub last_server_error: Mutex<Option<String>>,
    lock_callback: Mutex<Option<LockCallback>>,
    urls_cache: Mutex<Option<UrlsCacheEntry>>,
    maintenance_started: AtomicBool,
    _instance_lock: Mutex<Option<std::fs::File>>,
}

#[derive(Serialize)]
pub struct Snapshot {
    pub version: String,
    pub running: bool,
    pub port: u16,
    pub bind_lan: bool,
    pub root_dir: String,
    pub data_dir: String,
    pub has_password: bool,
    pub has_guest_password: bool,
    pub guest_subpath: String,
    pub active_shares: usize,
    pub auto_start: bool,
    pub read_only: bool,
    pub file_types: Vec<crate::config::FileTypeFilter>,
    pub upload_limit_mb: u64,
    pub conflict_mode: crate::config::ConflictMode,
    pub zip_compress: crate::config::ZipCompress,
    pub zip_include_folder: bool,
    pub recycle_days: u32,
    pub session_hours: u32,
    pub max_login_failures: u32,
    pub login_block_minutes: u32,
    pub locked: bool,
    pub urls: Vec<String>,
    pub url_items: Vec<UrlEntry>,
    pub stats: StatsView,
    pub disk_total: Option<u64>,
    pub disk_free: Option<u64>,
    pub log_path: String,
    pub last_server_error: Option<String>,
}

pub fn acquire_instance(data_dir: &Path) -> Result<std::fs::File, String> {
    std::fs::create_dir_all(data_dir)
        .map_err(|e| format!("无法创建数据目录 {}：{e}", data_dir.display()))?;
    let path = data_dir.join("instance.lock");
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|e| format!("无法创建实例锁：{e}"))?;
    for attempt in 0..8 {
        if file.try_lock_exclusive().is_ok() {
            return Ok(file);
        }
        if attempt < 7 {
            std::thread::sleep(Duration::from_millis(150));
        }
    }
    Err("程序已在运行中，请勿重复启动。".to_string())
}

impl AppState {
    pub fn new(
        data_dir: PathBuf,
        cfg: AppConfig,
        log: LogStore,
        instance_lock: Option<std::fs::File>,
    ) -> Arc<Self> {
        let canonical_root =
            std::fs::canonicalize(&cfg.root_dir).unwrap_or_else(|_| PathBuf::from(&cfg.root_dir));
        let notes = NoteStore::new(&data_dir);
        let shares = ShareStore::new(&data_dir);
        Arc::new(Self {
            data_dir,
            config: RwLock::new(cfg),
            root_path: RwLock::new(canonical_root),
            log,
            dir_sizes: DirSizeCache::new(),
            stats: Stats::new(),
            locked: AtomicBool::new(false),
            limiter: LoginLimiter::new(),
            tasks: TaskManager::new(),
            updater: Arc::new(Updater::new()),
            uploads: UploadManager::new(),
            notes,
            shares,
            recycle_lock: Mutex::new(()),
            server: tokio::sync::Mutex::new(ServerControl {
                running: false,
                port: 0,
                shutdown: None,
                join: None,
            }),
            running: AtomicBool::new(false),
            bound_port: AtomicU16::new(0),
            bound_bind_lan: AtomicBool::new(true),
            last_server_error: Mutex::new(None),
            lock_callback: Mutex::new(None),
            urls_cache: Mutex::new(None),
            maintenance_started: AtomicBool::new(false),
            _instance_lock: Mutex::new(instance_lock),
        })
    }

    pub fn release_instance_lock(&self) {
        if let Ok(mut guard) = self._instance_lock.lock() {
            *guard = None;
        }
    }

    pub fn cfg(&self) -> AppConfig {
        self.config
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|p| p.into_inner().clone())
    }

    pub fn root(&self) -> PathBuf {
        self.root_path
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|p| p.into_inner().clone())
    }

    pub fn effective_root(&self, is_guest: bool) -> Result<PathBuf, crate::error::ApiError> {
        let base = self.root();
        if !is_guest {
            return Ok(base);
        }
        let sub = self.cfg().guest_subpath;
        if sub.is_empty() {
            return Ok(base);
        }
        let target = crate::paths::resolve_existing(&base, &sub)
            .map_err(|_| crate::error::ApiError::not_found("访客限定目录不存在，请联系管理员检查配置"))?;
        if !target.is_dir() {
            return Err(crate::error::ApiError::bad("访客限定路径不是文件夹"));
        }
        Ok(target)
    }

    fn refresh_root(&self, cfg: &AppConfig) {
        let canonical =
            std::fs::canonicalize(&cfg.root_dir).unwrap_or_else(|_| PathBuf::from(&cfg.root_dir));
        if let Ok(mut guard) = self.root_path.write() {
            *guard = canonical;
        }
    }

    pub fn save_config(&self, mut cfg: AppConfig) -> Result<(), String> {
        config::validate(&mut cfg, &self.data_dir)?;
        config::save(&self.data_dir, &cfg)?;
        let old_root = self.cfg().root_dir;
        if let Ok(mut guard) = self.config.write() {
            *guard = cfg.clone();
        }
        self.refresh_root(&cfg);
        if old_root != cfg.root_dir {
            self.dir_sizes.invalidate();
        }
        Ok(())
    }

    pub fn replace_config(&self, cfg: AppConfig) {
        if let Ok(mut guard) = self.config.write() {
            *guard = cfg.clone();
        }
        self.refresh_root(&cfg);
        self.dir_sizes.invalidate();
    }

    pub fn set_locked(&self, locked: bool) {
        let previous = self.locked.swap(locked, Ordering::SeqCst);
        if previous != locked {
            self.log.line(if locked {
                "服务已锁定，所有网页访问将被拒绝"
            } else {
                "服务已解锁，恢复网页访问"
            });
            let callback = self
                .lock_callback
                .lock()
                .ok()
                .and_then(|g| g.as_ref().cloned());
            if let Some(cb) = callback {
                cb(locked);
            }
        }
    }

    pub fn is_locked(&self) -> bool {
        self.locked.load(Ordering::SeqCst)
    }

    pub fn set_lock_callback(&self, callback: Arc<dyn Fn(bool) + Send + Sync>) {
        if let Ok(mut guard) = self.lock_callback.lock() {
            *guard = Some(callback);
        }
    }

    pub fn set_last_error(&self, message: Option<String>) {
        if let Ok(mut guard) = self.last_server_error.lock() {
            *guard = message;
        }
    }

    pub fn local_url_entries(&self) -> Vec<UrlEntry> {
        if !self.running.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let port = self.bound_port.load(Ordering::Relaxed);
        if port == 0 {
            return Vec::new();
        }
        let bind_lan = self.bound_bind_lan.load(Ordering::Relaxed);
        let now = Instant::now();
        if let Ok(guard) = self.urls_cache.lock() {
            if let Some((stamp, cached_port, cached_lan, items)) = guard.as_ref() {
                if *cached_port == port
                    && *cached_lan == bind_lan
                    && now.duration_since(*stamp) < Duration::from_secs(5)
                {
                    return items.clone();
                }
            }
        }
        let mut items: Vec<UrlEntry> = Vec::new();
        let mut seen_ips = std::collections::HashSet::new();

        if bind_lan {
            let primary_ip = local_ip_address::local_ip()
                .ok()
                .and_then(|ip| match ip {
                    IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_link_local() && !v4.is_unspecified() => {
                        Some(v4)
                    }
                    _ => None,
                });
            if let Ok(list) = local_ip_address::list_afinet_netifas() {
                for (name, ip) in list {
                    let IpAddr::V4(v4) = ip else { continue };
                    if v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() {
                        continue;
                    }
                    if !seen_ips.insert(v4) {
                        continue;
                    }
                    let ip_str = v4.to_string();
                    let is_primary = primary_ip == Some(v4);
                    let clean_name = name.trim().to_string();
                    let is_virtual = !is_primary && is_virtual_interface(&clean_name, v4);
                    items.push(UrlEntry {
                        url: format!("http://{ip_str}:{port}"),
                        ip: ip_str,
                        name: if clean_name.is_empty() {
                            "局域网".to_string()
                        } else {
                            clean_name
                        },
                        is_virtual,
                        is_primary,
                        is_loopback: false,
                    });
                }
            }
            // 若网卡列表未能包含默认出口 IP，补充一条推荐项
            if let Some(pv4) = primary_ip {
                if seen_ips.insert(pv4) {
                    let ip_str = pv4.to_string();
                    items.push(UrlEntry {
                        url: format!("http://{ip_str}:{port}"),
                        ip: ip_str,
                        name: "默认网卡".to_string(),
                        is_virtual: false,
                        is_primary: true,
                        is_loopback: false,
                    });
                }
            }
        }

        items.push(UrlEntry {
            url: format!("http://127.0.0.1:{port}"),
            ip: "127.0.0.1".to_string(),
            name: "本机回环".to_string(),
            is_virtual: false,
            is_primary: !bind_lan,
            is_loopback: true,
        });

        // 排序：推荐出口 > 其他物理网卡 > 本机回环 > 虚拟/VPN网卡
        items.sort_by(|a, b| {
            let rank = |e: &UrlEntry| -> u8 {
                if e.is_primary {
                    0
                } else if !e.is_loopback && !e.is_virtual {
                    1
                } else if e.is_loopback {
                    2
                } else {
                    3
                }
            };
            rank(a)
                .cmp(&rank(b))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.ip.cmp(&b.ip))
        });

        if let Ok(mut guard) = self.urls_cache.lock() {
            *guard = Some((now, port, bind_lan, items.clone()));
        }
        items
    }

    pub fn local_urls(&self) -> Vec<String> {
        self.local_url_entries()
            .into_iter()
            .map(|e| e.url)
            .collect()
    }

    pub fn snapshot(&self) -> Snapshot {
        let cfg = self.cfg();
        let running = self.running.load(Ordering::Relaxed);
        let port = if running {
            self.bound_port.load(Ordering::Relaxed)
        } else {
            cfg.port
        };
        let root = self.root();
        let disk_total = fs2::total_space(&root).ok();
        let disk_free = fs2::available_space(&root).ok();
        Snapshot {
            version: config::APP_VERSION.to_string(),
            running,
            port,
            bind_lan: cfg.bind_lan,
            root_dir: cfg.root_dir.clone(),
            data_dir: self.data_dir.to_string_lossy().to_string(),
            has_password: cfg.has_password(),
            has_guest_password: cfg.has_guest_password(),
            guest_subpath: cfg.guest_subpath.clone(),
            active_shares: self.shares.active_count(),
            auto_start: cfg.auto_start,
            read_only: cfg.read_only,
            file_types: cfg.file_types.clone(),
            upload_limit_mb: cfg.upload_limit_mb,
            conflict_mode: cfg.conflict_mode,
            zip_compress: cfg.zip_compress,
            zip_include_folder: cfg.zip_include_folder,
            recycle_days: cfg.recycle_days,
            session_hours: cfg.session_hours,
            max_login_failures: cfg.max_login_failures,
            login_block_minutes: cfg.login_block_minutes,
            locked: self.is_locked(),
            url_items: self.local_url_entries(),
            urls: self.local_urls(),
            stats: self.stats.view(),
            disk_total,
            disk_free,
            log_path: self.log.file_path().to_string_lossy().to_string(),
            last_server_error: self.last_server_error.lock().ok().and_then(|g| g.clone()),
        }
    }

    pub fn web_url(&self) -> Option<String> {
        if !self.running.load(Ordering::Relaxed) {
            return None;
        }
        let port = self.bound_port.load(Ordering::Relaxed);
        if port == 0 {
            return None;
        }
        Some(format!("http://127.0.0.1:{port}/"))
    }

    pub async fn start_server(self: &Arc<Self>) -> Result<u16, String> {
        let mut guard = self.server.lock().await;
        if guard.running {
            return Ok(guard.port);
        }
        let cfg = self.cfg();
        let bind_ip = if cfg.bind_lan {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
        } else {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        };
        let addr = SocketAddr::new(bind_ip, cfg.port);
        let std_listener = match std::net::TcpListener::bind(addr) {
            Ok(listener) => listener,
            Err(err) => {
                let message = format!("端口 {} 启动失败（可能已被占用）：{err}", cfg.port);
                self.set_last_error(Some(message.clone()));
                self.log.line(&message);
                return Err(message);
            }
        };
        if let Err(err) = std_listener.set_nonblocking(true) {
            let message = format!("无法配置监听端口：{err}");
            self.set_last_error(Some(message.clone()));
            return Err(message);
        }
        let listener = match tokio::net::TcpListener::from_std(std_listener) {
            Ok(listener) => listener,
            Err(err) => {
                let message = format!("无法创建监听器：{err}");
                self.set_last_error(Some(message.clone()));
                return Err(message);
            }
        };
        let port = match listener.local_addr() {
            Ok(addr) => addr.port(),
            Err(err) => {
                let message = format!("无法读取监听地址：{err}");
                self.set_last_error(Some(message.clone()));
                return Err(message);
            }
        };
        let router = crate::server::build_router(self.clone());
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let state_bg = self.clone();
        let join = tokio::spawn(async move {
            let serve = axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                let _ = rx.await;
            });
            if let Err(err) = serve.await {
                let message = format!("HTTP 服务异常退出：{err}");
                eprintln!("{message}");
                state_bg.set_last_error(Some(message.clone()));
                state_bg.log.line(&message);
                state_bg.running.store(false, Ordering::SeqCst);
                state_bg.bound_port.store(0, Ordering::SeqCst);
                state_bg.stats.stop();
                let mut guard = state_bg.server.lock().await;
                guard.running = false;
                guard.shutdown = None;
                guard.join = None;
            }
        });
        guard.running = true;
        guard.port = port;
        guard.shutdown = Some(tx);
        guard.join = Some(join);
        drop(guard);
        self.running.store(true, Ordering::SeqCst);
        self.bound_port.store(port, Ordering::SeqCst);
        self.bound_bind_lan.store(cfg.bind_lan, Ordering::SeqCst);
        self.set_last_error(None);
        self.stats.start();
        self.log.line(&format!(
            "Web 服务已启动：端口 {port}，监听 {}，共享目录 {}",
            if cfg.bind_lan { "0.0.0.0" } else { "127.0.0.1" },
            cfg.root_dir
        ));
        self.spawn_maintenance();
        Ok(port)
    }

    pub async fn stop_server(&self) {
        let (tx, mut join, was_running) = {
            let mut guard = self.server.lock().await;
            if !guard.running {
                (None, None, false)
            } else {
                guard.running = false;
                (guard.shutdown.take(), guard.join.take(), true)
            }
        };
        if !was_running {
            return;
        }
        if let Some(tx) = tx {
            let _ = tx.send(());
        }
        if let Some(handle) = join.as_mut() {
            if tokio::time::timeout(Duration::from_secs(5), &mut *handle)
                .await
                .is_err()
            {
                handle.abort();
                let _ = handle.await;
            }
        }
        self.running.store(false, Ordering::SeqCst);
        self.bound_port.store(0, Ordering::SeqCst);
        self.stats.stop();
        self.log.line("Web 服务已停止");
    }

    pub fn shutdown_now(&self) {
        if let Ok(mut guard) = self.server.try_lock() {
            if let Some(tx) = guard.shutdown.take() {
                let _ = tx.send(());
            }
            guard.running = false;
        }
        self.running.store(false, Ordering::SeqCst);
    }

    pub async fn restart_server(
        self: &Arc<Self>,
        old_port: u16,
        old_bind: bool,
    ) -> Result<u16, String> {
        self.stop_server().await;
        match self.start_server().await {
            Ok(port) => Ok(port),
            Err(err) => {
                let mut cfg = self.cfg();
                cfg.port = old_port;
                cfg.bind_lan = old_bind;
                let _ = config::save(&self.data_dir, &cfg);
                self.replace_config(cfg);
                let message = match self.start_server().await {
                    Ok(_) => format!("{err}；已恢复原端口配置（{old_port}）"),
                    Err(rollback_err) => {
                        format!("{err}；尝试恢复原端口 {old_port} 也失败：{rollback_err}")
                    }
                };
                self.set_last_error(Some(message.clone()));
                self.log.line(&message);
                Err(message)
            }
        }
    }

    fn spawn_maintenance(self: &Arc<Self>) {
        if self.maintenance_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let state = self.clone();
        tokio::spawn(async move {
            let initial = state.clone();
            let _ = tokio::task::spawn_blocking(move || initial.startup_cleanup()).await;
            loop {
                tokio::time::sleep(Duration::from_secs(300)).await;
                let state = state.clone();
                let _ = tokio::task::spawn_blocking(move || state.sweep_once()).await;
            }
        });
    }

    fn tmp_dir(&self) -> PathBuf {
        self.data_dir.join(config::TMP_DIR)
    }

    fn startup_cleanup(&self) {
        let removed_tasks = self.tasks.remove_finished();
        let purged_recycle = crate::recycle::purge_expired(self);
        let purged_staging = crate::uploads::purge_staging(&self.root());
        let purged_shares = self.shares.purge_expired();
        let mut removed_tmp = 0;
        if let Ok(entries) = std::fs::read_dir(self.tmp_dir()) {
            for entry in entries.flatten() {
                if entry.file_type().map(|t| t.is_file()).unwrap_or(false)
                    && std::fs::remove_file(entry.path()).is_ok()
                {
                    removed_tmp += 1;
                }
            }
        }
        if removed_tasks as u64 + purged_recycle + purged_staging + purged_shares + removed_tmp > 0 {
            self.log.line(&format!(
                "启动清理：临时任务 {removed_tasks}，回收站超期 {purged_recycle}，上传分片 {purged_staging}，过期分享 {purged_shares}，临时文件 {removed_tmp}"
            ));
        }
    }

    fn sweep_once(&self) {
        let tasks = self.tasks.sweep(Duration::from_secs(1800));
        let recycle = crate::recycle::purge_expired(self);
        let staging = crate::uploads::purge_staging(&self.root());
        let shares = self.shares.purge_expired();
        let mut tmp = 0;
        if let Ok(entries) = std::fs::read_dir(self.tmp_dir()) {
            let now = std::time::SystemTime::now();
            for entry in entries.flatten() {
                let old = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| now.duration_since(t).ok())
                    .map(|age| age > Duration::from_secs(24 * 3600))
                    .unwrap_or(false);
                if old
                    && entry.file_type().map(|t| t.is_file()).unwrap_or(false)
                    && std::fs::remove_file(entry.path()).is_ok()
                {
                    tmp += 1;
                }
            }
        }
        if tasks as u64 + recycle + staging + shares + tmp > 0 {
            self.log.line(&format!(
                "定期清理：过期任务 {tasks}，回收站 {recycle}，上传分片 {staging}，过期分享 {shares}，临时文件 {tmp}"
            ));
        }
    }

    pub fn temp_dir(&self) -> PathBuf {
        let dir = self.tmp_dir();
        let _ = std::fs::create_dir_all(&dir);
        dir
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_interface_detection() {
        assert!(!is_virtual_interface("WLAN", Ipv4Addr::new(192, 168, 1, 20)));
        assert!(!is_virtual_interface("以太网", Ipv4Addr::new(10, 0, 0, 5)));
        assert!(!is_virtual_interface("eth0", Ipv4Addr::new(192, 168, 100, 3)));
        assert!(is_virtual_interface(
            "VMware Network Adapter VMnet8",
            Ipv4Addr::new(192, 168, 92, 1)
        ));
        assert!(is_virtual_interface(
            "vEthernet (WSL)",
            Ipv4Addr::new(172, 18, 0, 1)
        ));
        assert!(is_virtual_interface(
            "docker0",
            Ipv4Addr::new(172, 17, 0, 1)
        ));
        assert!(is_virtual_interface(
            "本地连接* 10",
            Ipv4Addr::new(192, 168, 137, 1)
        ));
        assert!(is_virtual_interface(
            "Tailscale",
            Ipv4Addr::new(100, 64, 0, 1)
        ));
    }
}
