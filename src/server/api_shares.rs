use crate::archive::{build_zip, ZipSpec};
use crate::auth::{self, client_ip, SessionRole};
use crate::error::{ApiError, ApiResult};
use crate::paths::{format_size, format_time, resolve_existing};
use crate::server::api_download::{
    mime_for, parse_range, range_not_satisfiable, stream_response, ZipCleanup,
};
use crate::server::{assets, get_str, get_str_opt, json_value, shared};
use crate::state::SharedState;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Extension, Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Deserialize, Default)]
pub struct ShareQuery {
    id: Option<String>,
    code: Option<String>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub async fn share_page(
    State(state): State<SharedState>,
    AxumPath(_id): AxumPath<String>,
) -> Response {
    assets::html_response(assets::SHARE_HTML, &state)
}

pub async fn share_info(
    state: State<SharedState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<ShareQuery>,
) -> ApiResult<Json<Value>> {
    let state = shared(state);
    if state.is_locked() {
        return Err(ApiError::locked());
    }
    let id = query.id.unwrap_or_default();
    let Some(item) = state.shares.get(&id) else {
        return Err(ApiError::not_found("分享链接不存在或已被撤销"));
    };
    let cfg = state.cfg();
    let ip = client_ip(&headers, &addr);
    let now = now_secs();
    let expired = item.is_expired(now);
    let exhausted = item.is_exhausted();

    let mut verified = item.code_hash.is_none();
    if !verified {
        if let Some(code) = query.code.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let limiter_key = format!("share:{ip}");
            if let Some(retry) = state.limiter.retry_after(&limiter_key) {
                return Err(
                    ApiError::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        format!("提取码尝试次数过多，请在 {retry} 秒后重试"),
                    )
                    .with_extra(json!({ "retry_after": retry })),
                );
            }
            if state.shares.verify_code(&item, Some(code), &cfg.secret) {
                state.limiter.reset(&limiter_key);
                verified = true;
            } else {
                let _ = state.limiter.record_failure(
                    &limiter_key,
                    cfg.max_login_failures,
                    cfg.login_block_minutes,
                );
                return Err(ApiError::unauthorized("提取码错误，请重新输入"));
            }
        }
    }

    let root = state.root();
    let target = resolve_existing(&root, &item.rel_path)
        .map_err(|_| ApiError::not_found("分享的文件或目录已不存在"))?;
    let meta = tokio::fs::metadata(&target)
        .await
        .map_err(|_| ApiError::not_found("分享的文件或目录已不存在"))?;
    let is_dir = meta.is_dir();
    let (size_bytes, size_text) = if is_dir {
        let state2 = state.clone();
        let target2 = target.clone();
        let (_cnt, sz) = tokio::task::spawn_blocking(move || state2.dir_sizes.get(&target2))
            .await
            .unwrap_or((0, 0));
        (sz, format_size(sz))
    } else {
        (meta.len(), format_size(meta.len()))
    };
    let mtime = meta.modified().map(format_time).unwrap_or_default();
    let view = item.to_view();

    Ok(Json(json!({
        "success": true,
        "id": view.id,
        "name": view.name,
        "is_dir": is_dir,
        "size": size_text,
        "size_bytes": size_bytes,
        "mtime": mtime,
        "has_code": view.has_code,
        "verified": verified,
        "expired": expired,
        "exhausted": exhausted,
        "downloads": view.downloads,
        "max_downloads": view.max_downloads,
        "expires_time": view.expires_time,
        "note": view.note,
    })))
}

pub async fn share_download(
    state: State<SharedState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<ShareQuery>,
) -> ApiResult<Response> {
    let state = shared(state);
    if state.is_locked() {
        return Err(ApiError::locked());
    }
    let id = query.id.unwrap_or_default();
    let Some(item) = state.shares.get(&id) else {
        return Err(ApiError::not_found("分享链接不存在或已被撤销"));
    };
    let now = now_secs();
    if item.is_expired(now) {
        return Err(ApiError::new(StatusCode::GONE, "分享链接已过期"));
    }
    if item.is_exhausted() {
        return Err(ApiError::new(StatusCode::GONE, "分享链接已达到下载次数上限"));
    }
    let cfg = state.cfg();
    let ip = client_ip(&headers, &addr);
    let limiter_key = format!("share:{ip}");
    if item.code_hash.is_some() {
        if let Some(retry) = state.limiter.retry_after(&limiter_key) {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                format!("提取码尝试次数过多，请在 {retry} 秒后重试"),
            ));
        }
        if !state
            .shares
            .verify_code(&item, query.code.as_deref(), &cfg.secret)
        {
            let _ = state.limiter.record_failure(
                &limiter_key,
                cfg.max_login_failures,
                cfg.login_block_minutes,
            );
            return Err(ApiError::unauthorized("提取码错误或未提供提取码"));
        }
        state.limiter.reset(&limiter_key);
    }

    let root = state.root();
    let path = resolve_existing(&root, &item.rel_path)
        .map_err(|_| ApiError::not_found("分享的文件或目录已不存在"))?;
    let meta = tokio::fs::metadata(&path)
        .await
        .map_err(|_| ApiError::not_found("分享的文件或目录已不存在"))?;

    if meta.is_file() {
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
        let is_initial = range.map(|(start, _)| start == 0).unwrap_or(true);
        if is_initial {
            state
                .shares
                .record_download(&item.id)
                .map_err(|msg| ApiError::new(StatusCode::GONE, msg))?;
            let filename = item.display_name();
            state
                .log
                .audit("download", &format!("[分享] {filename}"), size, &ip, "开始下载");
        }
        let filename = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "download".into());
        let mime = mime_for(&path);
        return stream_response(
            state,
            &path,
            &filename,
            size,
            modified,
            range,
            &mime,
            false,
            Some(&headers),
            None,
        )
        .await;
    }

    if !meta.is_dir() {
        return Err(ApiError::not_found("分享的目标不可用"));
    }

    // 目录分享：按需打包为临时 ZIP 后流式返回并自动清理
    state
        .shares
        .record_download(&item.id)
        .map_err(|msg| ApiError::new(StatusCode::GONE, msg))?;
    let name = item.display_name();
    let Some(task) = state
        .tasks
        .try_create_heavy("zip", format!("分享打包：{name}"))
    else {
        return Err(ApiError::too_many("当前打包任务过多，请稍后重试"));
    };
    let task_id = task.id.clone();
    let zip_path = state.temp_dir().join(format!("share_{task_id}.zip"));
    let include_top = cfg.zip_include_folder;
    let compress = cfg.zip_compress;
    let specs = vec![ZipSpec {
        path: path.clone(),
        prefix: if include_top {
            name.clone()
        } else {
            String::new()
        },
    }];
    let zip_path_t = zip_path.clone();
    let task_t = task.clone();
    let built = tokio::task::spawn_blocking(move || build_zip(&specs, &zip_path_t, compress, &task_t))
        .await
        .map_err(|e| ApiError::internal(format!("打包失败：{e}")))?;
    let size = match built {
        Ok(size) => {
            task.finish_done("分享打包完成", None);
            size
        }
        Err(err) => {
            let _ = tokio::fs::remove_file(&zip_path).await;
            state.tasks.remove(&task_id);
            return Err(ApiError::internal(format!("打包分享目录失败：{err}")));
        }
    };
    let filename = format!("{name}.zip");
    state
        .log
        .audit("download", &format!("[分享] {filename}"), size, &ip, "打包下载");
    let cleanup = Some(ZipCleanup {
        state: state.clone(),
        task_id,
        path: zip_path.clone(),
    });
    stream_response(
        state,
        &zip_path,
        &filename,
        size,
        None,
        None,
        "application/zip",
        false,
        None,
        cleanup,
    )
    .await
}

pub async fn list_shares(
    state: State<SharedState>,
    Extension(role): Extension<SessionRole>,
) -> ApiResult<Json<Value>> {
    if role.is_guest() {
        return Err(ApiError::forbidden("访客无权查看分享管理列表"));
    }
    let state = shared(state);
    Ok(Json(json!({
        "success": true,
        "items": state.shares.list(),
    })))
}

pub async fn create_share(
    state: State<SharedState>,
    Extension(role): Extension<SessionRole>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    if role.is_guest() {
        return Err(ApiError::forbidden("访客无权创建分享链接"));
    }
    let state = shared(state);
    let data = json_value(&body)?;
    let rel = get_str(&data, "path")?
        .replace('\\', "/")
        .trim_matches('/')
        .to_string();
    let root = state.root();
    let target = resolve_existing(&root, &rel)?;
    if target == root {
        return Err(ApiError::bad("不允许分享整个共享根目录"));
    }
    let is_dir = target.is_dir();
    let expire_hours = data.get("expire_hours").and_then(|v| v.as_u64());
    let max_downloads = data.get("max_downloads").and_then(|v| v.as_u64());
    let code = get_str_opt(&data, "code");
    let note = get_str_opt(&data, "note").unwrap_or_default();
    let ip = client_ip(&headers, &addr);
    let secret = state.cfg().secret;
    let item = state
        .shares
        .create(
            rel.clone(),
            is_dir,
            expire_hours,
            max_downloads,
            code.as_deref(),
            &note,
            &ip,
            &secret,
        )
        .map_err(ApiError::bad)?;
    let prefix = auth::forwarded_prefix(&headers, &addr);
    let url_path = if prefix.is_empty() {
        format!("/s/{}", item.id)
    } else {
        format!("{prefix}/s/{}", item.id)
    };
    state
        .log
        .line(&format!("{ip} 创建临时分享：/{rel}（ID: {}）", item.id));
    Ok(Json(json!({
        "success": true,
        "item": item.to_view(),
        "url_path": url_path,
    })))
}

pub async fn delete_share(
    state: State<SharedState>,
    Extension(role): Extension<SessionRole>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    if role.is_guest() {
        return Err(ApiError::forbidden("访客无权管理分享链接"));
    }
    let state = shared(state);
    let data = json_value(&body)?;
    let id = get_str(&data, "id")?;
    let removed = state.shares.delete(&id);
    if removed {
        let ip = client_ip(&headers, &addr);
        state.log.line(&format!("{ip} 撤销临时分享：{id}"));
    }
    Ok(Json(json!({ "success": true, "removed": removed })))
}
