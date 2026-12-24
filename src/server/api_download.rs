use crate::archive::{
    build_zip, copy_zip_entry, extract_zip, inspect_zip_entry, list_zip, unique_top_names, ZipSpec,
};
use crate::auth::{client_ip, SessionRole};
use crate::error::{ApiError, ApiResult};
use crate::paths::{is_link_like, resolve_existing};
use crate::server::{get_str, get_str_opt, json_value, shared};
use crate::state::SharedState;
use crate::tasks::TaskResult;
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Extension, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::Stream;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

#[derive(Debug, PartialEq, Eq)]
pub struct RangeError;

#[derive(Deserialize, Default)]
pub struct DownloadQuery {
    path: Option<String>,
    inline: Option<String>,
    task_id: Option<String>,
    entry: Option<String>,
}

pub fn parse_range(header_value: Option<&str>, size: u64) -> Result<Option<(u64, u64)>, RangeError> {
    let Some(raw) = header_value else {
        return Ok(None);
    };
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    if raw.contains(',') {
        return Ok(None);
    }
    let Some(spec) = raw.strip_prefix("bytes=") else {
        return Err(RangeError);
    };
    let Some((start_text, end_text)) = spec.split_once('-') else {
        return Err(RangeError);
    };
    if size == 0 {
        return Err(RangeError);
    }
    if start_text.trim().is_empty() {
        let suffix: u64 = end_text.trim().parse().map_err(|_| RangeError)?;
        if suffix == 0 {
            return Err(RangeError);
        }
        let start = size.saturating_sub(suffix);
        return Ok(Some((start, size - 1)));
    }
    let start: u64 = start_text.trim().parse().map_err(|_| RangeError)?;
    if start >= size {
        return Err(RangeError);
    }
    let end = if end_text.trim().is_empty() {
        size - 1
    } else {
        let end: u64 = end_text.trim().parse().map_err(|_| RangeError)?;
        end.min(size - 1)
    };
    if end < start {
        return Err(RangeError);
    }
    Ok(Some((start, end)))
}

fn clean_fallback(filename: &str) -> String {
    filename
        .chars()
        .map(|c| {
            if c.is_ascii() && !c.is_control() && c != '"' && c != '\\' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub fn content_disposition(filename: &str, inline: bool) -> String {
    let kind = if inline { "inline" } else { "attachment" };
    let fallback = clean_fallback(filename);
    let encoded = utf8_percent_encode(filename, NON_ALPHANUMERIC).to_string();
    format!("{kind}; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

fn inline_safe(mime: &str) -> bool {
    if mime == "image/svg+xml" || mime == "text/html" || mime == "application/xhtml+xml" {
        return false;
    }
    mime.starts_with("image/")
        || mime.starts_with("video/")
        || mime.starts_with("audio/")
        || mime == "application/pdf"
}

pub(crate) fn mime_for(path: &std::path::Path) -> String {
    mime_guess::from_path(path)
        .first_or_octet_stream()
        .essence_str()
        .to_string()
}

pub(crate) fn range_not_satisfiable(size: u64) -> Response {
    let mut response = (StatusCode::RANGE_NOT_SATISFIABLE, "请求范围无效").into_response();
    response.headers_mut().insert(
        header::CONTENT_RANGE,
        HeaderValue::from_str(&format!("bytes */{size}")).unwrap(),
    );
    response
}

#[derive(Clone)]
pub(crate) struct ZipCleanup {
    pub(crate) state: SharedState,
    pub(crate) task_id: String,
    pub(crate) path: PathBuf,
}

impl ZipCleanup {
    fn run(self) {
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
            self.state.tasks.remove(&self.task_id);
            let _ = tokio::fs::remove_file(&self.path).await;
        });
    }
}

struct TrackedFileStream {
    inner: ReaderStream<tokio::io::Take<tokio::fs::File>>,
    state: SharedState,
    cleanup: Option<ZipCleanup>,
}

impl Stream for TrackedFileStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let poll = Pin::new(&mut self.inner).poll_next(cx);
        match &poll {
            Poll::Ready(Some(Ok(chunk))) => {
                self.state.stats.add_download(chunk.len() as u64);
            }
            Poll::Ready(None) => {
                if let Some(cleanup) = self.cleanup.take() {
                    cleanup.run();
                }
            }
            _ => {}
        }
        poll
    }
}

impl Drop for TrackedFileStream {
    fn drop(&mut self) {
        if let Some(cleanup) = self.cleanup.take() {
            cleanup.run();
        }
    }
}

fn tracked_body(
    file: tokio::fs::File,
    length: u64,
    state: SharedState,
    cleanup: Option<ZipCleanup>,
) -> Body {
    let inner = ReaderStream::with_capacity(file.take(length), 256 * 1024);
    Body::from_stream(TrackedFileStream {
        inner,
        state,
        cleanup,
    })
}

fn check_not_modified(
    req_headers: &HeaderMap,
    etag: &str,
    modified_secs: Option<u64>,
) -> bool {
    if let Some(inm) = req_headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    {
        return inm
            .split(',')
            .any(|part| part.trim() == etag || part.trim() == "*");
    }
    if let (Some(ims), Some(mtime)) = (
        req_headers
            .get(header::IF_MODIFIED_SINCE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| httpdate::parse_http_date(s).ok()),
        modified_secs,
    ) {
        let ims_secs = ims
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if mtime <= ims_secs {
            return true;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn stream_response(
    state: SharedState,
    path: &std::path::Path,
    filename: &str,
    size: u64,
    modified: Option<std::time::SystemTime>,
    range: Option<(u64, u64)>,
    mime: &str,
    inline: bool,
    req_headers: Option<&HeaderMap>,
    cleanup: Option<ZipCleanup>,
) -> ApiResult<Response> {
    let modified_secs = modified.and_then(|m| {
        m.duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .ok()
    });
    let etag = modified_secs.map(|stamp| format!("\"{size:x}-{stamp:x}\""));
    if range.is_none() {
        if let (Some(req_h), Some(tag)) = (req_headers, etag.as_deref()) {
            if check_not_modified(req_h, tag, modified_secs) {
                let mut builder = Response::builder()
                    .status(StatusCode::NOT_MODIFIED)
                    .header(header::ETAG, tag);
                if let Some(m) = modified {
                    builder = builder.header(header::LAST_MODIFIED, httpdate::fmt_http_date(m));
                }
                return builder
                    .body(Body::empty())
                    .map_err(|e| ApiError::internal(format!("构造响应失败：{e}")));
            }
        }
    }

    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|e| ApiError::not_found(format!("无法打开文件：{e}")))?;
    let (start, end, length, partial) = match range {
        Some((start, end)) => (start, end, end - start + 1, true),
        None => (0, size.saturating_sub(1), size, false),
    };
    if let Err(err) = file.seek(std::io::SeekFrom::Start(start)).await {
        return Err(ApiError::internal(format!("读取文件失败：{err}")));
    }
    let body = if size == 0 {
        if let Some(cleanup) = cleanup {
            cleanup.run();
        }
        Body::empty()
    } else {
        tracked_body(file, length, state, cleanup)
    };
    let mut builder = Response::builder()
        .status(if partial {
            StatusCode::PARTIAL_CONTENT
        } else {
            StatusCode::OK
        })
        .header(header::CONTENT_TYPE, mime)
        .header(
            header::CONTENT_DISPOSITION,
            content_disposition(filename, inline),
        )
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, length.to_string());
    if partial {
        builder = builder.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
    }
    if let Some(m) = modified {
        builder = builder.header(header::LAST_MODIFIED, httpdate::fmt_http_date(m));
    }
    if let Some(tag) = etag {
        builder = builder.header(header::ETAG, tag);
    }
    if inline {
        builder = builder.header(header::CACHE_CONTROL, "private, max-age=60");
        if mime == "application/pdf" {
            builder = builder
                .header(header::X_FRAME_OPTIONS, "SAMEORIGIN")
                .header(
                    header::HeaderName::from_static("content-security-policy"),
                    "default-src 'self'; object-src 'self'; frame-ancestors 'self'",
                );
        }
    }
    builder
        .body(body)
        .map_err(|e| ApiError::internal(format!("构造响应失败：{e}")))
}

pub async fn download(
    state: State<SharedState>,
    Extension(role): Extension<SessionRole>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<DownloadQuery>,
) -> ApiResult<Response> {
    let state = shared(state);
    let rel = query
        .path
        .unwrap_or_default()
        .replace('\\', "/")
        .trim_matches('/')
        .to_string();
    let root = state.effective_root(role.is_guest())?;
    let path = resolve_existing(&root, &rel)?;
    if path.is_dir() {
        state.log.audit(
            "download",
            if rel.is_empty() {
                "共享根目录"
            } else {
                &rel
            },
            0,
            &client_ip(&headers, &addr),
            "失败：目标为文件夹",
        );
        return Err(ApiError::bad("目标为文件夹，请使用“打包下载”功能"));
    }
    let meta = tokio::fs::metadata(&path)
        .await
        .map_err(|_| ApiError::not_found("文件不存在"))?;
    if !meta.is_file() {
        return Err(ApiError::not_found("文件不存在"));
    }
    let size = meta.len();
    let modified = meta.modified().ok();
    let range_header = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let range = match parse_range(range_header.as_deref(), size) {
        Ok(range) => range,
        Err(_) => return Ok(range_not_satisfiable(size)),
    };
    let ip = client_ip(&headers, &addr);
    let filename = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "download".into());
    let inline = matches!(query.inline.as_deref(), Some("1") | Some("true"));
    let mime = mime_for(&path);
    let allow_inline = inline && inline_safe(&mime);
    let is_initial = range.map(|(start, _)| start == 0).unwrap_or(true);
    if !allow_inline && is_initial {
        state
            .log
            .audit("download", &filename, size, &ip, "开始下载");
    }
    stream_response(
        state,
        &path,
        &filename,
        size,
        modified,
        range,
        &mime,
        allow_inline,
        Some(&headers),
        None,
    )
    .await
}

fn is_text_ext(ext: &str) -> bool {
    matches!(
        ext,
        "txt"
            | "md"
            | "log"
            | "json"
            | "xml"
            | "csv"
            | "yml"
            | "yaml"
            | "toml"
            | "ini"
            | "conf"
            | "cfg"
            | "env"
            | "properties"
            | "mjs"
            | "cjs"
            | "jsx"
            | "tsx"
            | "scss"
            | "less"
            | "svg"
            | "cmd"
            | "hpp"
            | "kt"
            | "swift"
            | "rb"
            | "lua"
            | "rs"
            | "go"
            | "py"
            | "js"
            | "ts"
            | "css"
            | "html"
            | "htm"
            | "sh"
            | "bat"
            | "ps1"
            | "sql"
            | "c"
            | "cpp"
            | "h"
            | "java"
            | "php"
            | "vue"
    )
}

fn trim_incomplete_utf8_tail(buf: &mut Vec<u8>) {
    let check_start = buf.len().saturating_sub(4);
    if let Err(err) = std::str::from_utf8(&buf[check_start..]) {
        if err.error_len().is_none() {
            buf.truncate(check_start + err.valid_up_to());
        }
    }
}

async fn rename_with_retry(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    let mut last_err = None;
    for attempt in 0..5 {
        match tokio::fs::rename(from, to).await {
            Ok(_) => return Ok(()),
            Err(err) => {
                last_err = Some(err);
                if attempt < 4 {
                    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("重命名失败")))
}

pub async fn preview(
    state: State<SharedState>,
    Extension(role): Extension<SessionRole>,
    Query(query): Query<DownloadQuery>,
) -> ApiResult<Response> {
    let state = shared(state);
    let rel = query
        .path
        .unwrap_or_default()
        .replace('\\', "/")
        .trim_matches('/')
        .to_string();
    let root = state.effective_root(role.is_guest())?;
    let path = resolve_existing(&root, &rel)?;
    let meta = tokio::fs::metadata(&path)
        .await
        .map_err(|_| ApiError::not_found("文件不存在"))?;
    if !meta.is_file() {
        return Err(ApiError::not_found("文件不存在"));
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if !is_text_ext(&ext) {
        return Err(ApiError::bad("该文件类型不支持文本预览"));
    }
    const LIMIT: u64 = 512 * 1024;
    let file = tokio::fs::File::open(&path)
        .await
        .map_err(|e| ApiError::internal(format!("读取文件失败：{e}")))?;
    let mut buffer = Vec::new();
    file.take(LIMIT)
        .read_to_end(&mut buffer)
        .await
        .map_err(|e| ApiError::internal(format!("读取文件失败：{e}")))?;
    let truncated = meta.len() > LIMIT;
    if truncated {
        trim_incomplete_utf8_tail(&mut buffer);
    }
    let text = String::from_utf8_lossy(&buffer).to_string();
    let filename = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut response = text.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&content_disposition(&filename, true))
            .unwrap_or_else(|_| HeaderValue::from_static("inline")),
    );
    if truncated {
        headers.insert(
            header::HeaderName::from_static("x-preview-truncated"),
            HeaderValue::from_static("1"),
        );
    }
    Ok(response)
}

pub async fn save_text(state: State<SharedState>, body: Bytes) -> ApiResult<Json<Value>> {
    const MAX_EDIT_BYTES: usize = 1024 * 1024;
    let state = shared(state);
    let data = json_value(&body)?;
    let rel = get_str(&data, "path")?;
    let content = get_str(&data, "content")?;
    if content.len() > MAX_EDIT_BYTES {
        return Err(ApiError::too_large("在线编辑文本不能超过 1 MB"));
    }
    let root = state.root();
    let path = resolve_existing(&root, &rel)?;
    let meta = tokio::fs::symlink_metadata(&path)
        .await
        .map_err(|_| ApiError::not_found("文件不存在"))?;
    if is_link_like(&meta) || !meta.is_file() {
        return Err(ApiError::bad("目标不是可编辑的普通文件"));
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if !is_text_ext(&ext) {
        return Err(ApiError::bad("该文件类型不支持在线编辑"));
    }
    // 同目录临时文件 + 原子替换，防止中途异常损坏原文件
    let tmp_name = format!(".nb_edit_{}.tmp", uuid::Uuid::new_v4().simple());
    let tmp_path = path.with_file_name(tmp_name);
    if let Err(err) = tokio::fs::write(&tmp_path, content.as_bytes()).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(ApiError::internal(format!("保存文件失败：{err}")));
    }
    if let Err(err) = rename_with_retry(&tmp_path, &path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(ApiError::internal(format!("保存文件失败：{err}")));
    }
    state.dir_sizes.invalidate_ancestors(&root, &path);
    state
        .log
        .line(&format!("在线编辑保存：{rel}（{} 字节）", content.len()));
    Ok(Json(json!({ "success": true, "size": content.len() })))
}

pub async fn zip_list(
    state: State<SharedState>,
    Extension(role): Extension<SessionRole>,
    Query(query): Query<DownloadQuery>,
) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let rel = query
        .path
        .unwrap_or_default()
        .replace('\\', "/")
        .trim_matches('/')
        .to_string();
    let root = state.effective_root(role.is_guest())?;
    let path = resolve_existing(&root, &rel)?;
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext != "zip" || !path.is_file() {
        return Err(ApiError::bad("仅支持查看 ZIP 压缩包内容"));
    }
    let result = tokio::task::spawn_blocking(move || list_zip(&path))
        .await
        .map_err(|e| ApiError::internal(format!("读取压缩包失败：{e}")))?
        .map_err(ApiError::bad)?;
    Ok(Json(json!({
        "success": true,
        "entries": result.entries,
        "total_entries": result.total_entries,
        "total_size": result.total_size,
        "truncated": result.truncated,
    })))
}

struct ChannelWriter {
    tx: tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>,
    state: SharedState,
}

impl std::io::Write for ChannelWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.state.stats.add_download(buf.len() as u64);
        self.tx
            .blocking_send(Ok(Bytes::copy_from_slice(buf)))
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "客户端已断开"))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct ReceiverStream {
    rx: tokio::sync::mpsc::Receiver<Result<Bytes, std::io::Error>>,
}

impl Stream for ReceiverStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

pub async fn zip_entry(
    state: State<SharedState>,
    Extension(role): Extension<SessionRole>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<DownloadQuery>,
) -> ApiResult<Response> {
    let state = shared(state);
    let rel = query
        .path
        .unwrap_or_default()
        .replace('\\', "/")
        .trim_matches('/')
        .to_string();
    let entry_name = query.entry.unwrap_or_default();
    if entry_name.is_empty() {
        return Err(ApiError::bad("缺少压缩包条目路径"));
    }
    let root = state.effective_root(role.is_guest())?;
    let zip_path = resolve_existing(&root, &rel)?;
    let ext = zip_path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext != "zip" || !zip_path.is_file() {
        return Err(ApiError::bad("目标不是有效的 ZIP 压缩包"));
    }
    let zip_path_inspect = zip_path.clone();
    let entry_inspect = entry_name.clone();
    let (filename, size) =
        tokio::task::spawn_blocking(move || inspect_zip_entry(&zip_path_inspect, &entry_inspect))
            .await
            .map_err(|e| ApiError::internal(format!("读取压缩包失败：{e}")))?
            .map_err(ApiError::bad)?;
    let ip = client_ip(&headers, &addr);
    state.log.audit(
        "download",
        &format!("{rel}/{filename}"),
        size,
        &ip,
        "压缩包单文件下载",
    );
    let mime = mime_for(std::path::Path::new(&filename));
    let (tx, rx) = tokio::sync::mpsc::channel(8);
    let state_t = state.clone();
    tokio::task::spawn_blocking(move || {
        let writer = ChannelWriter {
            tx: tx.clone(),
            state: state_t,
        };
        if let Err(err) = copy_zip_entry(&zip_path, &entry_name, writer) {
            let _ = tx.blocking_send(Err(std::io::Error::other(err)));
        }
    });
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(
            header::CONTENT_DISPOSITION,
            content_disposition(&filename, false),
        )
        .header(header::CONTENT_LENGTH, size.to_string())
        .body(Body::from_stream(ReceiverStream { rx }))
        .map_err(|e| ApiError::internal(format!("构造响应失败：{e}")))
}

fn reserve_extract_dir(parent: &std::path::Path, stem: &str) -> Result<PathBuf, ApiError> {
    let first = parent.join(stem);
    match std::fs::create_dir(&first) {
        Ok(_) => return Ok(first),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(ApiError::internal(format!("无法创建解压目录：{e}"))),
    }
    for i in 1..10_000u32 {
        let candidate = parent.join(format!("{stem}({i})"));
        match std::fs::create_dir(&candidate) {
            Ok(_) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(ApiError::internal(format!("无法创建解压目录：{e}"))),
        }
    }
    Err(ApiError::conflict("同名解压目录过多，请手动清理后重试"))
}

pub async fn zip_extract(state: State<SharedState>, body: Bytes) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let data = json_value(&body)?;
    let rel = get_str(&data, "path")?;
    let root = state.root();
    let zip_path = resolve_existing(&root, &rel)?;
    let ext = zip_path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext != "zip" || !zip_path.is_file() {
        return Err(ApiError::bad("仅支持解压 ZIP 压缩包"));
    }
    let parent = zip_path
        .parent()
        .ok_or_else(|| ApiError::bad("无法定位压缩包所在目录"))?;
    let stem = zip_path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "解压文件".into());
    // 原子抢占独立解压目录，消除并发重复点击解压时的目录竞态
    let dest_dir = reserve_extract_dir(parent, &stem)?;
    let dest_name = dest_dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or(stem);
    let Some(task) = state
        .tasks
        .try_create_heavy("unzip", format!("正在解压到 {dest_name} ..."))
    else {
        let _ = std::fs::remove_dir(&dest_dir);
        return Err(ApiError::too_many("当前后台任务过多，请稍后重试"));
    };
    let task_id = task.id.clone();
    let task_t = task.clone();
    let state_t = state.clone();
    let root_t = root.clone();
    tokio::task::spawn_blocking(move || match extract_zip(&zip_path, &dest_dir, &task_t) {
        Ok((files, _bytes)) => {
            state_t.dir_sizes.invalidate_ancestors(&root_t, &dest_dir);
            state_t
                .log
                .line(&format!("解压完成：{rel} → {dest_name}（共 {files} 个文件）"));
            task_t.finish_done(format!("解压完成：已解压 {files} 个文件到 {dest_name}"), None);
        }
        Err(err) => {
            let _ = std::fs::remove_dir_all(&dest_dir);
            if task_t.is_cancelled() {
                task_t.finish_cancelled("解压已取消");
            } else {
                task_t.finish_failed(format!("解压失败：{err}"));
            }
        }
    });
    Ok(Json(json!({ "success": true, "task_id": task_id })))
}

fn zip_filename(folder: &str) -> String {
    format!("{folder}.zip")
}

async fn spawn_zip_task(
    state: SharedState,
    label: String,
    filename: String,
    specs: Vec<ZipSpec>,
    ip: String,
) -> ApiResult<String> {
    let Some(task) = state.tasks.try_create_heavy("zip", label) else {
        return Err(ApiError::too_many("当前后台任务过多，请稍后重试"));
    };
    let task_id = task.id.clone();
    let task_t = task.clone();
    let state_t = state.clone();
    let filename_t = filename.clone();
    tokio::task::spawn_blocking(move || {
        let zip_path = state_t.temp_dir().join(format!("{}.zip", task_t.id));
        let compress = state_t.cfg().zip_compress;
        match build_zip(&specs, &zip_path, compress, &task_t) {
            Ok(size) => {
                state_t.log.audit(
                    "download",
                    &format!("{filename_t}（打包）"),
                    size,
                    &ip,
                    "打包完成",
                );
                task_t.finish_done(
                    "打包完成",
                    Some(TaskResult {
                        path: zip_path,
                        filename: filename_t,
                        size,
                    }),
                );
            }
            Err(err) => {
                let _ = std::fs::remove_file(&zip_path);
                if task_t.is_cancelled() {
                    task_t.finish_cancelled("打包已取消");
                } else {
                    task_t.finish_failed(format!("打包失败：{err}"));
                }
            }
        }
    });
    Ok(task_id)
}

pub async fn download_folder(
    state: State<SharedState>,
    Extension(role): Extension<SessionRole>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let ip = client_ip(&headers, &addr);
    let data = json_value(&body)?;
    let rel = get_str_opt(&data, "path").unwrap_or_default();
    let root = state.effective_root(role.is_guest())?;
    let folder = resolve_existing(&root, &rel)?;
    if folder == root {
        return Err(ApiError::bad("不允许打包下载共享根目录"));
    }
    if !folder.is_dir() {
        return Err(ApiError::not_found("文件夹不存在"));
    }
    let name = folder
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "打包下载".into());
    let include_top = state.cfg().zip_include_folder;
    let specs = vec![ZipSpec {
        path: folder.clone(),
        prefix: if include_top {
            name.clone()
        } else {
            String::new()
        },
    }];
    state.log.line(&format!("打包下载文件夹：{}", name));
    let task_id = spawn_zip_task(
        state.clone(),
        format!("正在打包文件夹 {name} ..."),
        zip_filename(&name),
        specs,
        ip,
    )
    .await?;
    Ok(Json(json!({ "success": true, "task_id": task_id })))
}

pub async fn download_many(
    state: State<SharedState>,
    Extension(role): Extension<SessionRole>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let ip = client_ip(&headers, &addr);
    let data = json_value(&body)?;
    let paths: Vec<String> = data
        .get("paths")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if paths.is_empty() {
        return Err(ApiError::bad("未选择任何项目"));
    }
    let root = state.effective_root(role.is_guest())?;
    let mut sources = Vec::new();
    for rel in paths {
        let path = resolve_existing(&root, &rel)?;
        if path == root {
            return Err(ApiError::bad("不允许打包下载共享根目录"));
        }
        sources.push(path);
    }
    let named = unique_top_names(&sources);
    let specs: Vec<ZipSpec> = named
        .into_iter()
        .map(|(path, prefix)| ZipSpec { path, prefix })
        .collect();
    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
    let filename = format!("批量下载_{stamp}.zip");
    state
        .log
        .line(&format!("批量打包下载 {} 个项目", specs.len()));
    let task_id = spawn_zip_task(
        state.clone(),
        format!("正在打包 {} 个项目 ...", specs.len()),
        filename,
        specs,
        ip,
    )
    .await?;
    Ok(Json(json!({ "success": true, "task_id": task_id })))
}

pub async fn task_status(
    state: State<SharedState>,
    Query(query): Query<DownloadQuery>,
) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let task_id = query.task_id.unwrap_or_default();
    let Some(task) = state.tasks.get(&task_id) else {
        return Err(ApiError::not_found("任务不存在或已过期"));
    };
    let view = task.view();
    Ok(Json(json!({
        "success": true,
        "status": view.status,
        "kind": view.kind,
        "message": view.message,
        "done": view.done,
        "total": view.total,
    })))
}

pub async fn task_cancel(state: State<SharedState>, body: Bytes) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let data = json_value(&body)?;
    let task_id = get_str(&data, "task_id")?;
    if let Some(task) = state.tasks.get(&task_id) {
        task.cancel();
    }
    Ok(Json(json!({ "success": true })))
}

pub async fn task_cleanup(state: State<SharedState>, body: Bytes) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let data = json_value(&body)?;
    let task_id = get_str(&data, "task_id")?;
    if let Some(task) = state.tasks.remove(&task_id) {
        if let Some((path, _name, _size)) = task.result() {
            let _ = tokio::fs::remove_file(path).await;
        }
    }
    Ok(Json(json!({ "success": true })))
}

pub async fn download_file(
    state: State<SharedState>,
    headers: HeaderMap,
    Query(query): Query<DownloadQuery>,
) -> ApiResult<Response> {
    let state = shared(state);
    let task_id = query.task_id.unwrap_or_default();
    let Some(task) = state.tasks.get(&task_id) else {
        return Err(ApiError::not_found("任务不存在或已过期"));
    };
    if task.view().status != "done" {
        return Err(ApiError::bad("任务尚未完成"));
    }
    let Some((path, filename, size)) = task.result() else {
        return Err(ApiError::not_found("打包结果不存在"));
    };
    task.touch_finished();
    let range_header = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let range = match parse_range(range_header.as_deref(), size) {
        Ok(range) => range,
        Err(_) => return Ok(range_not_satisfiable(size)),
    };
    let cleanup = if range.is_none() {
        Some(ZipCleanup {
            state: state.clone(),
            task_id: task_id.clone(),
            path: path.clone(),
        })
    } else {
        None
    };
    let modified = tokio::fs::metadata(&path)
        .await
        .ok()
        .and_then(|m| m.modified().ok());
    stream_response(
        state,
        &path,
        &filename,
        size,
        modified,
        range,
        "application/zip",
        false,
        None,
        cleanup,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_parsing() {
        assert_eq!(parse_range(None, 100).unwrap(), None);
        assert_eq!(parse_range(Some("bytes=0-9"), 100).unwrap(), Some((0, 9)));
        assert_eq!(parse_range(Some("bytes=90-"), 100).unwrap(), Some((90, 99)));
        assert_eq!(parse_range(Some("bytes=-10"), 100).unwrap(), Some((90, 99)));
        assert_eq!(
            parse_range(Some("bytes=0-200"), 100).unwrap(),
            Some((0, 99))
        );
        assert!(parse_range(Some("bytes=100-"), 100).is_err());
        assert!(parse_range(Some("bytes=5-2"), 100).is_err());
        assert!(parse_range(Some("bytes=-0"), 100).is_err());
        assert_eq!(parse_range(Some("bytes=0-1,4-5"), 100).unwrap(), None);
    }

    #[test]
    fn dispositions() {
        let value = content_disposition("报告.pdf", false);
        assert!(value.starts_with("attachment;"));
        assert!(value.contains("filename*=UTF-8''"));
        assert!(inline_safe("image/png"));
        assert!(!inline_safe("image/svg+xml"));
        assert!(!inline_safe("text/html"));
    }
}
