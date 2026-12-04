use crate::auth::client_ip;
use crate::error::{ApiError, ApiResult};
use crate::server::{get_str, json_value, shared};
use crate::state::SharedState;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use axum::Json;
use serde_json::{json, Value};
use std::net::SocketAddr;

pub async fn list(state: State<SharedState>) -> Json<Value> {
    let state = shared(state);
    let items = state.notes.list();
    Json(json!({ "success": true, "items": items }))
}

pub async fn add(
    state: State<SharedState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let data = json_value(&body)?;
    let text = get_str(&data, "text")?;
    let ip = client_ip(&headers, &addr);
    let item = state.notes.add(&text, &ip).map_err(ApiError::bad)?;
    state.log.line(&format!("{ip} 发送互传文本（{} 字节）", item.text.len()));
    Ok(Json(json!({ "success": true, "item": item })))
}

pub async fn delete(state: State<SharedState>, body: Bytes) -> ApiResult<Json<Value>> {
    let state = shared(state);
    let data = json_value(&body)?;
    let id = get_str(&data, "id")?;
    state.notes.delete(&id);
    Ok(Json(json!({ "success": true })))
}
