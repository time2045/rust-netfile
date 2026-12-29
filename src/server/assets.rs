use crate::state::AppState;
use axum::http::{header, HeaderName, HeaderValue};
use axum::response::{IntoResponse, Response};

pub const INDEX_HTML: &str = include_str!("../../web/index.html");
pub const LOGIN_HTML: &str = include_str!("../../web/login.html");
pub const SHARE_HTML: &str = include_str!("../../web/share.html");
pub const FAVICON: &[u8] = include_bytes!("../../icons/favicon.ico");
pub const FAVICON_SVG: &str = include_str!("../../icons/logo.svg");

pub fn html_response(html: &'static str, _state: &AppState) -> Response {
    let mut response = html.into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    response.headers_mut().insert(
        HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; frame-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'",
        ),
    );
    response
}

pub fn static_asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    Some(match path {
        "css/base.css" => (
            "text/css; charset=utf-8",
            include_bytes!("../../web/css/base.css").as_slice(),
        ),
        "css/files.css" => (
            "text/css; charset=utf-8",
            include_bytes!("../../web/css/files.css").as_slice(),
        ),
        "css/login.css" => (
            "text/css; charset=utf-8",
            include_bytes!("../../web/css/login.css").as_slice(),
        ),
        "js/core.js" => (
            "application/javascript; charset=utf-8",
            include_bytes!("../../web/js/core.js").as_slice(),
        ),
        "js/files.js" => (
            "application/javascript; charset=utf-8",
            include_bytes!("../../web/js/files.js").as_slice(),
        ),
        "js/preview.js" => (
            "application/javascript; charset=utf-8",
            include_bytes!("../../web/js/preview.js").as_slice(),
        ),
        "js/upload.js" => (
            "application/javascript; charset=utf-8",
            include_bytes!("../../web/js/upload.js").as_slice(),
        ),
        "js/speed.js" => (
            "application/javascript; charset=utf-8",
            include_bytes!("../../web/js/speed.js").as_slice(),
        ),
        "js/notes.js" => (
            "application/javascript; charset=utf-8",
            include_bytes!("../../web/js/notes.js").as_slice(),
        ),
        "js/app.js" => (
            "application/javascript; charset=utf-8",
            include_bytes!("../../web/js/app.js").as_slice(),
        ),
        "js/login.js" => (
            "application/javascript; charset=utf-8",
            include_bytes!("../../web/js/login.js").as_slice(),
        ),
        "js/share.js" => (
            "application/javascript; charset=utf-8",
            include_bytes!("../../web/js/share.js").as_slice(),
        ),
        "js/qrcode.js" => (
            "application/javascript; charset=utf-8",
            include_bytes!("../../web/js/qrcode.js").as_slice(),
        ),
        _ => return None,
    })
}
