use netfile::auth;
use netfile::config::{self, AppConfig};
use netfile::logging::LogStore;
use netfile::recycle;
use netfile::state::AppState;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

struct HttpResp {
    status: u16,
    headers: HashMap<String, Vec<String>>,
    body: Vec<u8>,
}

impl HttpResp {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .and_then(|v| v.first())
            .map(|s| s.as_str())
    }

    fn cookies(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();
        if let Some(list) = self.headers.get("set-cookie") {
            for item in list {
                if let Some((pair, _)) = item.split_once(';') {
                    if let Some((k, v)) = pair.split_once('=') {
                        map.insert(k.trim().to_string(), v.trim().to_string());
                    }
                } else if let Some((k, v)) = item.split_once('=') {
                    map.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
        }
        map
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

async fn send_http(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> HttpResp {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect test server");
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    if !body.is_empty() {
        stream.write_all(body).await.unwrap();
    }
    stream.flush().await.unwrap();

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("http header separator");
    let head = String::from_utf8_lossy(&raw[..split]);
    let body = raw[split + 4..].to_vec();
    let mut lines = head.lines();
    let status_line = lines.next().expect("status line");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .expect("status code")
        .parse()
        .expect("numeric status");
    let mut hdrs: HashMap<String, Vec<String>> = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            hdrs.entry(k.trim().to_ascii_lowercase())
                .or_default()
                .push(v.trim().to_string());
        }
    }
    HttpResp {
        status,
        headers: hdrs,
        body,
    }
}

async fn start_test_server(password: Option<&str>) -> (Arc<AppState>, u16, PathBuf) {
    let base = std::env::temp_dir().join(format!("nb-http-test-{}", config::random_hex(8)));
    let data_dir = base.join("data");
    let root_dir = base.join("files");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&root_dir).unwrap();
    let canonical = std::fs::canonicalize(&root_dir).unwrap();
    let cfg = AppConfig {
        port: 0,
        bind_lan: false,
        root_dir: canonical.to_string_lossy().to_string(),
        password_hash: password.map(|p| auth::hash_password(p).unwrap()),
        max_login_failures: 3,
        login_block_minutes: 1,
        ..Default::default()
    };
    let log = LogStore::new(&data_dir);
    let state = AppState::new(data_dir, cfg, log, None);
    let port = state.start_server().await.expect("start server");
    (state, port, base)
}

#[tokio::test]
async fn auth_csrf_rate_limit_and_lock() {
    let (state, port, base) = start_test_server(Some("secret123")).await;

    // 1. 未登录访问受保护接口返回 401
    let r = send_http(port, "GET", "/api/list", &[], &[]).await;
    assert_eq!(r.status, 401);

    // 2. 静态资源不应下发 CSRF Cookie（避免并发覆盖）
    let st = send_http(port, "GET", "/static/js/core.js", &[], &[]).await;
    assert_eq!(st.status, 200);
    assert!(!st.cookies().contains_key("netfile_csrf"));
    let etag = st.header("etag").expect("static etag").to_string();
    let st304 = send_http(
        port,
        "GET",
        "/static/js/core.js",
        &[("If-None-Match", &etag)],
        &[],
    )
    .await;
    assert_eq!(st304.status, 304);

    // 3. /api/ping 下发 CSRF Cookie
    let ping = send_http(port, "GET", "/api/ping", &[], &[]).await;
    assert_eq!(ping.status, 200);
    let csrf = ping
        .cookies()
        .get("netfile_csrf")
        .cloned()
        .expect("csrf cookie from ping");

    // 4. 缺少 CSRF Header 的 POST 返回 403
    let bad_csrf = send_http(
        port,
        "POST",
        "/api/login",
        &[("Content-Type", "application/json")],
        br#"{"password":"secret123"}"#,
    )
    .await;
    assert_eq!(bad_csrf.status, 403);

    // 5. 连续密码错误触发 429 限流
    let cookie_hdr = format!("netfile_csrf={csrf}");
    for i in 0..3 {
        let resp = send_http(
            port,
            "POST",
            "/api/login",
            &[
                ("Content-Type", "application/json"),
                ("Cookie", &cookie_hdr),
                ("X-CSRF-Token", &csrf),
            ],
            br#"{"password":"wrong"}"#,
        )
        .await;
        if i < 2 {
            assert_eq!(resp.status, 401);
        } else {
            assert_eq!(resp.status, 429);
        }
    }
    state.limiter.reset("127.0.0.1");

    // 6. 正确密码登录成功并下发 netfile_session
    let ok = send_http(
        port,
        "POST",
        "/api/login",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &cookie_hdr),
            ("X-CSRF-Token", &csrf),
        ],
        br#"{"password":"secret123"}"#,
    )
    .await;
    assert_eq!(ok.status, 200);
    let session = ok
        .cookies()
        .get("netfile_session")
        .cloned()
        .expect("session cookie");
    let authed_cookie = format!("netfile_csrf={csrf}; netfile_session={session}");

    // 7. 登录后访问 /api/list 成功
    let list = send_http(
        port,
        "GET",
        "/api/list",
        &[("Cookie", &authed_cookie)],
        &[],
    )
    .await;
    assert_eq!(list.status, 200);
    assert_eq!(list.json()["success"], true);

    // 8. 锁定服务返回 423，解锁恢复 200
    state.set_locked(true);
    let locked = send_http(
        port,
        "GET",
        "/api/list",
        &[("Cookie", &authed_cookie)],
        &[],
    )
    .await;
    assert_eq!(locked.status, 423);
    state.set_locked(false);
    let unlocked = send_http(
        port,
        "GET",
        "/api/list",
        &[("Cookie", &authed_cookie)],
        &[],
    )
    .await;
    assert_eq!(unlocked.status, 200);

    state.stop_server().await;
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn upload_download_range_304_zip_and_recycle() {
    let (state, port, base) = start_test_server(None).await;

    let ping = send_http(port, "GET", "/api/ping", &[], &[]).await;
    let csrf = ping.cookies().get("netfile_csrf").cloned().unwrap();
    let cookie = format!("netfile_csrf={csrf}");

    // 1. 新建文件夹
    let mk = send_http(
        port,
        "POST",
        "/api/mkdir",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        br#"{"current_path":"","name":"docs"}"#,
    )
    .await;
    assert_eq!(mk.status, 200);

    // 2. 分片上传两片到 docs/hello.txt
    let upload_id = "u_integration_001";
    let part1 = b"Hello, ";
    let part2 = b"Rust NetFile!";
    let total = part1.len() + part2.len();

    let st0 = send_http(
        port,
        "GET",
        &format!(
            "/api/upload/status?upload_id={upload_id}&rel_path=hello.txt&current_path=docs&total_size={total}"
        ),
        &[("Cookie", &cookie)],
        &[],
    )
    .await;
    assert_eq!(st0.status, 200);
    assert_eq!(st0.json()["offset"], 0);

    let c1 = send_http(
        port,
        "POST",
        &format!(
            "/api/upload/chunk?upload_id={upload_id}&rel_path=hello.txt&current_path=docs&total_size={total}&offset=0"
        ),
        &[
            ("Content-Type", "application/octet-stream"),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        part1,
    )
    .await;
    assert_eq!(c1.status, 200);
    assert_eq!(c1.json()["offset"], part1.len());

    let c2 = send_http(
        port,
        "POST",
        &format!(
            "/api/upload/chunk?upload_id={upload_id}&rel_path=hello.txt&current_path=docs&total_size={total}&offset={}",
            part1.len()
        ),
        &[
            ("Content-Type", "application/octet-stream"),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        part2,
    )
    .await;
    assert_eq!(c2.status, 200);
    assert_eq!(c2.json()["offset"], total);

    let comp_body = format!(
        r#"{{"upload_id":"{upload_id}","rel_path":"hello.txt","current_path":"docs","total_size":{total},"mode":"overwrite"}}"#
    );
    let comp = send_http(
        port,
        "POST",
        "/api/upload/complete",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        comp_body.as_bytes(),
    )
    .await;
    assert_eq!(comp.status, 200);

    // 3. 全量下载、ETag 304 与 Range 206
    let dl = send_http(
        port,
        "GET",
        "/api/download?path=docs/hello.txt",
        &[("Cookie", &cookie)],
        &[],
    )
    .await;
    assert_eq!(dl.status, 200);
    assert_eq!(dl.body, b"Hello, Rust NetFile!");
    let etag = dl.header("etag").expect("download etag").to_string();

    let dl304 = send_http(
        port,
        "GET",
        "/api/download?path=docs/hello.txt",
        &[("Cookie", &cookie), ("If-None-Match", &etag)],
        &[],
    )
    .await;
    assert_eq!(dl304.status, 304);

    let dl206 = send_http(
        port,
        "GET",
        "/api/download?path=docs/hello.txt",
        &[("Cookie", &cookie), ("Range", "bytes=7-10")],
        &[],
    )
    .await;
    assert_eq!(dl206.status, 206);
    assert_eq!(dl206.body, b"Rust");

    // 4. 禁止打包共享根目录，允许打包子目录并下载 ZIP
    let bad_zip = send_http(
        port,
        "POST",
        "/api/download_folder",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        br#"{"path":""}"#,
    )
    .await;
    assert_eq!(bad_zip.status, 400);

    let zip_req = send_http(
        port,
        "POST",
        "/api/download_folder",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        br#"{"path":"docs"}"#,
    )
    .await;
    assert_eq!(zip_req.status, 200);
    let task_id = zip_req.json()["task_id"].as_str().unwrap().to_string();

    let mut done = false;
    for _ in 0..30 {
        let st = send_http(
            port,
            "GET",
            &format!("/api/task/status?task_id={task_id}"),
            &[("Cookie", &cookie)],
            &[],
        )
        .await;
        if st.json()["status"] == "done" {
            done = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(done, "zip task should complete");

    let zip_dl = send_http(
        port,
        "GET",
        &format!("/api/download_file?task_id={task_id}"),
        &[("Cookie", &cookie)],
        &[],
    )
    .await;
    assert_eq!(zip_dl.status, 200);
    assert!(zip_dl.body.starts_with(b"PK"));

    // 5. 删除至回收站并还原
    let del = send_http(
        port,
        "POST",
        "/api/delete",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        br#"{"path":"docs/hello.txt"}"#,
    )
    .await;
    assert_eq!(del.status, 200);
    let del_id = del.json()["task_id"].as_str().unwrap().to_string();
    for _ in 0..20 {
        let st = send_http(
            port,
            "GET",
            &format!("/api/task/status?task_id={del_id}"),
            &[("Cookie", &cookie)],
            &[],
        )
        .await;
        if st.json()["status"] == "done" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let entries = recycle::scan(&state);
    assert_eq!(entries.len(), 1);
    let (ok_count, fails) = recycle::restore(&state, &[entries[0].name.clone()]);
    assert_eq!(ok_count, 1, "{fails:?}");
    assert!(state.root().join("docs/hello.txt").exists());

    state.stop_server().await;
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn read_only_text_edit_notes_pdf_and_zip_extract() {
    let (state, port, base) = start_test_server(None).await;
    let root = state.root();
    std::fs::write(root.join("note.txt"), b"initial text").unwrap();
    std::fs::write(root.join("sample.pdf"), b"%PDF-1.4\n%test").unwrap();

    // 构造一个包含合法文件与恶意 Zip Slip 条目的测试 ZIP
    {
        let zip_file = std::fs::File::create(root.join("pack.zip")).unwrap();
        let mut writer = zip::ZipWriter::new(zip_file);
        let opts = zip::write::SimpleFileOptions::default();
        writer.start_file("inner/hello.txt", opts).unwrap();
        std::io::Write::write_all(&mut writer, b"zip content").unwrap();
        writer.start_file("../escape.txt", opts).unwrap();
        std::io::Write::write_all(&mut writer, b"evil").unwrap();
        writer.finish().unwrap();
    }

    let ping = send_http(port, "GET", "/api/ping", &[], &[]).await;
    let csrf = ping.cookies().get("netfile_csrf").cloned().unwrap();
    let cookie = format!("netfile_csrf={csrf}");

    // 1. 文本在线编辑保存
    let save = send_http(
        port,
        "POST",
        "/api/text/save",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        br#"{"path":"note.txt","content":"updated content"}"#,
    )
    .await;
    assert_eq!(save.status, 200);
    assert_eq!(
        std::fs::read_to_string(root.join("note.txt")).unwrap(),
        "updated content"
    );

    // 2. 跨设备文本互传 CRUD
    let add_note = send_http(
        port,
        "POST",
        "/api/notes",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        br#"{"text":"https://example.com"}"#,
    )
    .await;
    assert_eq!(add_note.status, 200);
    let note_id = add_note.json()["item"]["id"].as_str().unwrap().to_string();

    let notes_list = send_http(port, "GET", "/api/notes", &[("Cookie", &cookie)], &[]).await;
    assert_eq!(notes_list.status, 200);
    assert_eq!(notes_list.json()["items"].as_array().unwrap().len(), 1);

    let del_note = send_http(
        port,
        "POST",
        "/api/notes/delete",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        format!(r#"{{"id":"{note_id}"}}"#).as_bytes(),
    )
    .await;
    assert_eq!(del_note.status, 200);

    // 3. PDF inline 预览响应头
    let pdf = send_http(
        port,
        "GET",
        "/api/download?inline=1&path=sample.pdf",
        &[("Cookie", &cookie)],
        &[],
    )
    .await;
    assert_eq!(pdf.status, 200);
    assert_eq!(pdf.header("x-frame-options"), Some("SAMEORIGIN"));
    assert!(pdf
        .header("content-security-policy")
        .unwrap_or("")
        .contains("frame-ancestors 'self'"));
    assert!(pdf
        .header("content-disposition")
        .unwrap_or("")
        .starts_with("inline;"));

    // 4. ZIP 查看列表与安全解压（忽略 ../escape.txt）
    let zlist = send_http(
        port,
        "GET",
        "/api/zip/list?path=pack.zip",
        &[("Cookie", &cookie)],
        &[],
    )
    .await;
    assert_eq!(zlist.status, 200);
    assert_eq!(zlist.json()["total_entries"], 2);

    let zext = send_http(
        port,
        "POST",
        "/api/zip/extract",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        br#"{"path":"pack.zip"}"#,
    )
    .await;
    assert_eq!(zext.status, 200);
    let task_id = zext.json()["task_id"].as_str().unwrap().to_string();
    let mut done = false;
    for _ in 0..30 {
        let st = send_http(
            port,
            "GET",
            &format!("/api/task/status?task_id={task_id}"),
            &[("Cookie", &cookie)],
            &[],
        )
        .await;
        if st.json()["status"] == "done" {
            done = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(done, "unzip task should finish");
    assert_eq!(
        std::fs::read_to_string(root.join("pack/inner/hello.txt")).unwrap(),
        "zip content"
    );
    assert!(!root.join("escape.txt").exists());

    // 5. 只读模式拦截写接口、放行读接口
    let mut cfg = state.cfg();
    cfg.read_only = true;
    state.replace_config(cfg);

    let ro_mkdir = send_http(
        port,
        "POST",
        "/api/mkdir",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        br#"{"current_path":"","name":"blocked"}"#,
    )
    .await;
    assert_eq!(ro_mkdir.status, 403);

    let ro_note = send_http(
        port,
        "POST",
        "/api/notes",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &cookie),
            ("X-CSRF-Token", &csrf),
        ],
        br#"{"text":"blocked"}"#,
    )
    .await;
    assert_eq!(ro_note.status, 403);

    let ro_list = send_http(port, "GET", "/api/list", &[("Cookie", &cookie)], &[]).await;
    assert_eq!(ro_list.status, 200);

    state.stop_server().await;
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn shares_mkfile_stat_zip_entry_kind_folders_and_guest_isolation() {
    let (state, port, base) = start_test_server(Some("admin123")).await;
    let root = state.root();
    std::fs::create_dir_all(root.join("a_dir")).unwrap();
    std::fs::create_dir_all(root.join("b_dir")).unwrap();
    std::fs::create_dir_all(root.join("c,comma")).unwrap();
    std::fs::create_dir_all(root.join("public")).unwrap();
    std::fs::write(root.join("public/readme.txt"), b"guest visible").unwrap();
    std::fs::write(root.join("secret.txt"), b"admin only").unwrap();
    std::fs::write(root.join("pic.png"), b"\x89PNG").unwrap();

    // 配置只读访客密码并限定在 public 子目录
    let mut cfg = state.cfg();
    cfg.guest_password_hash = Some(auth::hash_password("guest123").unwrap());
    cfg.guest_subpath = "public".to_string();
    state.replace_config(cfg);

    let ping = send_http(port, "GET", "/api/ping", &[], &[]).await;
    let csrf = ping.cookies().get("netfile_csrf").cloned().unwrap();
    let base_cookie = format!("netfile_csrf={csrf}");

    // 1. 管理员登录
    let admin_login = send_http(
        port,
        "POST",
        "/api/login",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &base_cookie),
            ("X-CSRF-Token", &csrf),
        ],
        br#"{"password":"admin123"}"#,
    )
    .await;
    assert_eq!(admin_login.status, 200);
    assert_eq!(admin_login.json()["role"], "admin");
    let admin_session = admin_login.cookies().get("netfile_session").cloned().unwrap();
    let admin_cookie = format!("netfile_csrf={csrf}; netfile_session={admin_session}");

    // 2. /api/folders 按升序输出且 exclude_json 支持含逗号目录名
    let folders = send_http(
        port,
        "GET",
        "/api/folders?exclude_json=%5B%22c%2Ccomma%22%5D",
        &[("Cookie", &admin_cookie)],
        &[],
    )
    .await;
    assert_eq!(folders.status, 200);
    let folders_json = folders.json();
    let f_names: Vec<&str> = folders_json["folders"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v["name"].as_str())
        .collect();
    assert!(f_names.contains(&"a_dir") && f_names.contains(&"b_dir"));
    assert!(!f_names.contains(&"c,comma"));
    let pos_a = f_names.iter().position(|&n| n == "a_dir").unwrap();
    let pos_b = f_names.iter().position(|&n| n == "b_dir").unwrap();
    assert!(pos_a < pos_b, "folders must be sorted ascending: {f_names:?}");

    // 3. 新建文本文件 + 属性与 SHA-256 校验 + 按类型筛选
    let mkf = send_http(
        port,
        "POST",
        "/api/mkfile",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &admin_cookie),
            ("X-CSRF-Token", &csrf),
        ],
        br#"{"current_path":"","name":"hello.md","content":"abc"}"#,
    )
    .await;
    assert_eq!(mkf.status, 200);

    let st = send_http(
        port,
        "GET",
        "/api/stat?path=hello.md&hash=1",
        &[("Cookie", &admin_cookie)],
        &[],
    )
    .await;
    assert_eq!(st.status, 200);
    // sha256("abc")
    assert_eq!(
        st.json()["sha256"],
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );

    let imgs = send_http(
        port,
        "GET",
        "/api/list?kind=image",
        &[("Cookie", &admin_cookie)],
        &[],
    )
    .await;
    assert_eq!(imgs.status, 200);
    let img_items = imgs.json()["items"].as_array().unwrap().clone();
    assert_eq!(img_items.len(), 1);
    assert_eq!(img_items[0]["name"], "pic.png");

    // 4. 在线压缩为 ZIP 并通过 /api/zip/entry 免解压单文件下载
    let zc = send_http(
        port,
        "POST",
        "/api/zip/create",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &admin_cookie),
            ("X-CSRF-Token", &csrf),
        ],
        br#"{"current_path":"","paths":["hello.md"],"name":"bundle.zip"}"#,
    )
    .await;
    assert_eq!(zc.status, 200);
    let zc_task = zc.json()["task_id"].as_str().unwrap().to_string();
    let mut zc_done = false;
    for _ in 0..30 {
        let s = send_http(
            port,
            "GET",
            &format!("/api/task/status?task_id={zc_task}"),
            &[("Cookie", &admin_cookie)],
            &[],
        )
        .await;
        if s.json()["status"] == "done" {
            zc_done = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(zc_done, "zip create task should finish");

    let zentry = send_http(
        port,
        "GET",
        "/api/zip/entry?path=bundle.zip&entry=hello.md",
        &[("Cookie", &admin_cookie)],
        &[],
    )
    .await;
    assert_eq!(zentry.status, 200);
    assert_eq!(zentry.body, b"abc");

    // 5. 临时分享链接：带提取码 + 限次 1 次
    let sh = send_http(
        port,
        "POST",
        "/api/shares",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &admin_cookie),
            ("X-CSRF-Token", &csrf),
        ],
        r#"{"path":"hello.md","expire_hours":24,"max_downloads":1,"code":"9527","note":"测试"}"#
            .as_bytes(),
    )
    .await;
    assert_eq!(sh.status, 200);
    let share_id = sh.json()["item"]["id"].as_str().unwrap().to_string();

    let info_no_code = send_http(
        port,
        "GET",
        &format!("/api/share/info?id={share_id}"),
        &[],
        &[],
    )
    .await;
    assert_eq!(info_no_code.status, 200);
    assert_eq!(info_no_code.json()["verified"], false);

    let dl_no_code = send_http(
        port,
        "GET",
        &format!("/api/share/download?id={share_id}"),
        &[],
        &[],
    )
    .await;
    assert_eq!(dl_no_code.status, 401);

    let dl_ok = send_http(
        port,
        "GET",
        &format!("/api/share/download?id={share_id}&code=9527"),
        &[],
        &[],
    )
    .await;
    assert_eq!(dl_ok.status, 200);
    assert_eq!(dl_ok.body, b"abc");

    let dl_exhausted = send_http(
        port,
        "GET",
        &format!("/api/share/download?id={share_id}&code=9527"),
        &[],
        &[],
    )
    .await;
    assert_eq!(dl_exhausted.status, 410);

    // 6. 访客登录：仅可见 public 子目录，且禁止写操作与分享
    let guest_login = send_http(
        port,
        "POST",
        "/api/login",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &base_cookie),
            ("X-CSRF-Token", &csrf),
        ],
        br#"{"password":"guest123"}"#,
    )
    .await;
    assert_eq!(guest_login.status, 200);
    assert_eq!(guest_login.json()["role"], "guest");
    let guest_session = guest_login.cookies().get("netfile_session").cloned().unwrap();
    let guest_cookie = format!("netfile_csrf={csrf}; netfile_session={guest_session}");

    let glist = send_http(port, "GET", "/api/list", &[("Cookie", &guest_cookie)], &[]).await;
    assert_eq!(glist.status, 200);
    let glist_json = glist.json();
    let gnames: Vec<&str> = glist_json["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v["name"].as_str())
        .collect();
    assert_eq!(gnames, vec!["readme.txt"]);

    let g_escape = send_http(
        port,
        "GET",
        "/api/download?path=../secret.txt",
        &[("Cookie", &guest_cookie)],
        &[],
    )
    .await;
    assert_eq!(g_escape.status, 403);

    let g_mkdir = send_http(
        port,
        "POST",
        "/api/mkdir",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &guest_cookie),
            ("X-CSRF-Token", &csrf),
        ],
        br#"{"current_path":"","name":"x"}"#,
    )
    .await;
    assert_eq!(g_mkdir.status, 403);

    let g_shares = send_http(port, "GET", "/api/shares", &[("Cookie", &guest_cookie)], &[]).await;
    assert_eq!(g_shares.status, 403);

    state.stop_server().await;
    let _ = std::fs::remove_dir_all(&base);
}
