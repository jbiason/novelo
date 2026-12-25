//! The files that pages use, which are part of the binary.

use std::hash::{DefaultHasher, Hasher};

use axum::{
    extract::Path,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};

const JAVASCRIPT: &str = "text/javascript; charset=utf-8";

pub async fn asset(Path(name): Path<String>, headers: HeaderMap) -> Response {
    let (kind, content) = match name.as_str() {
        "app.js" => (JAVASCRIPT, include_str!("../assets/app.js")),
        "htmx.min.js" => (JAVASCRIPT, include_str!("../assets/htmx.min.js")),
        "length.js" => (JAVASCRIPT, include_str!("../assets/length.js")),
        "style.css" => (
            "text/css; charset=utf-8",
            include_str!("../assets/style.css"),
        ),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };

    let mut hasher = DefaultHasher::new();
    hasher.write(content.as_bytes());
    let tag = format!("\"{:016x}\"", hasher.finish());
    let caching = [
        (header::CACHE_CONTROL, "no-cache".to_owned()),
        (header::ETAG, tag.clone()),
    ];
    match headers.get(header::IF_NONE_MATCH) {
        Some(known) if *known == tag => (StatusCode::NOT_MODIFIED, caching).into_response(),
        _ => (caching, [(header::CONTENT_TYPE, kind)], content).into_response(),
    }
}
