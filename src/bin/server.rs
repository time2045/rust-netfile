use netfile::auth;
use netfile::config::{self, APP_NAME};
use netfile::logging::LogStore;
use netfile::state::{self, AppState};
use std::path::PathBuf;

#[derive(Default)]
struct Cli {
    port: Option<u16>,
    admin_port: Option<u16>,
    no_admin: bool,
    dir: Option<String>,
    data_dir: Option<PathBuf>,
    password: Option<Option<String>>,
    max_upload_mb: Option<u64>,
    bind: Option<bool>,
    read_only: Option<bool>,
    no_banner: bool,
    help: bool,
    version: bool,
}

fn parse_args(args: &[String]) -> Result<Cli, String> {
    let mut cli = Cli::default();
    let mut index = 0;
    while index < args.len() {
        let raw = &args[index];
        let (key, inline_value) = match raw.split_once('=') {
            Some((k, v)) => (k, Some(v.to_string())),
            None => (raw.as_str(), None),
        };
        let mut take_value = |label: &str| -> Result<String, String> {
            if let Some(value) = &inline_value {
                return Ok(value.clone());
            }
            index += 1;
            args.get(index)
                .cloned()
                .ok_or_else(|| format!("参数 {label} 缺少取值"))
        };
        match key {
            "-h" | "--help" => cli.help = true,
            "--version" => cli.version = true,
            "--no-banner" => cli.no_banner = true,
            "--no-admin" => cli.no_admin = true,
            "--no-password" => cli.password = Some(None),
            "--read-only" => cli.read_only = Some(true),
            "--read-write" => cli.read_only = Some(false),
            "--port" => {
                let value = take_value("--port")?;
                cli.port = Some(
                    value
                        .parse()
                        .map_err(|_| format!("端口格式不正确：{value}"))?,
                );
            }
            "--admin-port" => {
                let value = take_value("--admin-port")?;
                cli.admin_port = Some(
                    value
                        .parse()
                        .map_err(|_| format!("管理台端口格式不正确：{value}"))?,
                );
            }
            "--dir" => cli.dir = Some(take_value("--dir")?),
            "--data-dir" => cli.data_dir = Some(PathBuf::from(take_value("--data-dir")?)),
            "--password" => cli.password = Some(Some(take_value("--password")?)),
            "--max-upload" => {
                let value = take_value("--max-upload")?;
                cli.max_upload_mb = Some(
                    value
                        .parse()
                        .map_err(|_| format!("上传上限格式不正确：{value}"))?,
                );
            }
            "--bind" => {
                let value = take_value("--bind")?;
                cli.bind = Some(match value.to_ascii_lowercase().as_str() {
                    "lan" => true,
                    "loopback" | "local" => false,
                    other => return Err(format!("未知的监听范围：{other}")),
                });
            }
            other => return Err(format!("未知参数：{other}")),
        }
        index += 1;
    }
    Ok(cli)
}

fn help_text() -> String {
    format!(
        "{APP_NAME} 命令行服务\n\n\
用法：netfile-server [选项]\n\n\
选项：\n\
  --port <端口>          文件服务监听端口（默认读取保存的配置，首次为 8888）\n\
  --admin-port <端口>    本机图形管理台端口，仅监听 127.0.0.1（默认 8889，0 为关闭）\n\
  --no-admin             关闭本机图形管理台\n\
  --dir <目录>           共享目录（默认 数据目录/files）\n\
  --data-dir <目录>      配置、日志与临时数据目录\n\
  --password <密码>      设置网页访问密码\n\
  --no-password          清除访问密码（局域网内可匿名访问，慎用）\n\
  --max-upload <MB>      单文件上传上限，0 表示无限制\n\
  --bind <lan|loopback>  监听 0.0.0.0 或 127.0.0.1\n\
  --read-only            开启只读模式（仅允许浏览与下载）\n\
  --read-write           关闭只读模式（恢复读写权限）\n\
  --no-banner            不打印启动横幅\n\
  -h, --help             显示帮助\n\
  --version              显示版本\n"
    )
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = match parse_args(&args) {
        Ok(cli) => cli,
        Err(err) => {
            eprintln!("参数错误：{err}\n\n{}", help_text());
            std::process::exit(2);
        }
    };
    if cli.help {
        println!("{}", help_text());
        return;
    }
    if cli.version {
        println!("{APP_NAME} v{}", config::APP_VERSION);
        return;
    }
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
        .clamp(2, 4);
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("无法初始化异步运行时：{err}");
            std::process::exit(1);
        }
    };
    rt.block_on(run_server(cli));
}

async fn run_server(cli: Cli) {
    netfile::updater::cleanup_old_binary();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()));
    let data_dir = cli
        .data_dir
        .clone()
        .unwrap_or_else(|| config::resolve_data_dir(exe_dir));
    if let Err(err) = std::fs::create_dir_all(&data_dir) {
        eprintln!("无法创建数据目录 {}：{err}", data_dir.display());
        std::process::exit(1);
    }
    let instance_lock = match state::acquire_instance(&data_dir) {
        Ok(file) => file,
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(1);
        }
    };
    let (mut cfg, warning) = config::load(&data_dir);
    let mut printed_password: Option<String> = None;
    if let Some(port) = cli.port {
        cfg.port = port;
    }
    if let Some(dir) = cli.dir {
        cfg.root_dir = dir;
    }
    if let Some(bind) = cli.bind {
        cfg.bind_lan = bind;
    }
    if let Some(limit) = cli.max_upload_mb {
        cfg.upload_limit_mb = limit;
    }
    if let Some(ro) = cli.read_only {
        cfg.read_only = ro;
    }
    match cli.password {
        Some(Some(password)) => {
            if let Err(err) = auth::validate_password(&password) {
                eprintln!("{err}");
                std::process::exit(2);
            }
            match auth::hash_password(&password) {
                Ok(hash) => {
                    cfg.password_hash = Some(hash);
                    cfg.rotate_auth_epoch();
                    printed_password = Some(password);
                }
                Err(err) => {
                    eprintln!("{err}");
                    std::process::exit(1);
                }
            }
        }
        Some(None) => {
            cfg.password_hash = None;
            cfg.rotate_auth_epoch();
        }
        None => {}
    }
    if let Err(err) = config::validate(&mut cfg, &data_dir) {
        eprintln!("配置无效：{err}");
        std::process::exit(1);
    }
    if let Err(err) = config::save(&data_dir, &cfg) {
        eprintln!("{err}");
        std::process::exit(1);
    }
    let log = LogStore::new(&data_dir);
    if let Some(warning) = warning {
        log.line(&warning);
        eprintln!("警告：{warning}");
    }
    let state = AppState::new(data_dir.clone(), cfg.clone(), log, Some(instance_lock));
    let port = match state.start_server().await {
        Ok(port) => port,
        Err(err) => {
            eprintln!("启动失败：{err}");
            std::process::exit(1);
        }
    };
    let admin_handle = if !cli.no_admin && cli.admin_port != Some(0) {
        let preferred = cli.admin_port.unwrap_or(8889);
        match netfile::server::admin::start_admin_server(state.clone(), preferred).await {
            Ok(h) => Some(h),
            Err(err) => {
                eprintln!("警告：本机管理台启动失败：{err}");
                None
            }
        }
    } else {
        None
    };
    if !cli.no_banner {
        print_banner(
            &state,
            &cfg,
            &data_dir,
            port,
            admin_handle.as_ref().map(|h| h.port),
            printed_password.as_deref(),
        );
    }
    shutdown_signal().await;
    println!("\n正在停止服务...");
    if let Some(admin) = admin_handle {
        admin.stop().await;
    }
    state.stop_server().await;
    println!("NetFile 服务已安全停止。");
}

fn print_banner(
    state: &std::sync::Arc<AppState>,
    cfg: &config::AppConfig,
    data_dir: &std::path::Path,
    port: u16,
    admin_port: Option<u16>,
    printed_password: Option<&str>,
) {
    let color = std::env::var_os("NO_COLOR").is_none()
        && (!cfg!(windows)
            || std::env::var_os("WT_SESSION").is_some()
            || std::env::var_os("TERM").is_some()
            || std::env::var_os("ANSICON").is_some());
    let (c_brand, c_ok, c_cyan, c_warn, c_dim, c_bold, c_reset) = if color {
        (
            "\x1b[1;34m",
            "\x1b[1;32m",
            "\x1b[36m",
            "\x1b[33m",
            "\x1b[90m",
            "\x1b[1m",
            "\x1b[0m",
        )
    } else {
        ("", "", "", "", "", "", "")
    };

    let sep = format!("{c_dim}  ────────────────────────────────────────────────────────────{c_reset}");
    println!();
    println!("  {c_brand}NetFile{c_reset} {c_bold}v{}{c_reset}  {c_ok}● 运行中{c_reset}  {c_dim}(服务器模式 · {}/{}){c_reset}", config::APP_VERSION, std::env::consts::OS, std::env::consts::ARCH);
    println!("{sep}");

    if let Some(ap) = admin_port {
        println!(
            "  {c_bold}本机管理台{c_reset}  {c_cyan}http://127.0.0.1:{ap}{c_reset}  {c_dim}[仅限本机浏览器访问]{c_reset}"
        );
    } else {
        println!("  {c_bold}本机管理台{c_reset}  {c_dim}已关闭（可通过 --admin-port 8889 启用）{c_reset}");
    }

    println!("  {c_bold}Web 文件页{c_reset}");
    let mut virtual_count = 0usize;
    for item in state.local_url_entries() {
        if item.is_virtual {
            virtual_count += 1;
            continue;
        }
        let badge = if item.is_primary {
            format!("{c_ok}[推荐]{c_reset}")
        } else if item.is_loopback {
            format!("{c_dim}[本机]{c_reset}")
        } else {
            String::new()
        };
        println!(
            "    {c_cyan}➜{c_reset}  {c_bold}{}{c_reset}  {c_dim}({}){c_reset} {badge}",
            item.url, item.name
        );
    }
    if virtual_count > 0 {
        println!("    {c_dim}   （另有 {virtual_count} 个虚拟/VPN 网卡地址已折叠，可在管理台查看）{c_reset}");
    }

    println!("{sep}");
    let pwd_text = match printed_password {
        Some(pw) => format!("{c_ok}{pw}{c_reset}"),
        None if cfg.has_password() => format!("{c_ok}已启用{c_reset}"),
        None => format!("{c_warn}未设置（局域网可匿名访问，建议在管理台设置）{c_reset}"),
    };
    let mode_text = if cfg.read_only {
        format!("{c_warn}全局只读{c_reset}")
    } else {
        format!("{c_ok}正常读写{c_reset}")
    };
    let bind_text = if cfg.bind_lan {
        format!("0.0.0.0:{port} (允许局域网)")
    } else {
        format!("127.0.0.1:{port} (仅本机)")
    };
    println!("  {c_dim}监听地址{c_reset}    {bind_text}");
    println!("  {c_dim}访问密码{c_reset}    {pwd_text}    {c_dim}权限模式{c_reset}  {mode_text}");
    println!("  {c_dim}共享目录{c_reset}    {}", cfg.root_dir);
    println!("  {c_dim}数据目录{c_reset}    {}", data_dir.display());
    println!("  {c_dim}日志文件{c_reset}    {}", state.log.file_path().display());
    println!("{sep}");
    println!("  {c_dim}按 Ctrl+C 优雅停止服务{c_reset}");
    println!();
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            eprintln!("等待退出信号失败：{err}");
        }
    };
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let terminate = async {
            if let Ok(mut sig) = signal(SignalKind::terminate()) {
                sig.recv().await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            _ = ctrl_c => {}
            _ = terminate => {}
        }
    }
    #[cfg(not(unix))]
    {
        ctrl_c.await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parsing() {
        let args = vec![
            "--port".to_string(),
            "9999".to_string(),
            "--dir=D:\\data".to_string(),
            "--no-password".to_string(),
            "--bind".to_string(),
            "loopback".to_string(),
        ];
        let cli = parse_args(&args).unwrap();
        assert_eq!(cli.port, Some(9999));
        assert_eq!(cli.dir.as_deref(), Some("D:\\data"));
        assert_eq!(cli.password, Some(None));
        assert_eq!(cli.bind, Some(false));
        assert!(parse_args(&["--port".into()]).is_err());
        assert!(parse_args(&["--unknown".into()]).is_err());
    }
}
