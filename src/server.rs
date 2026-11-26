//!   GET  /health                          liveness
//!   GET  /capabilities                    (Bearer STUDIO_KEY) renderers, sandbox, hardware
//!   POST /renders                         (Bearer STUDIO_KEY) { renderer, spec, limits } → result
//!   GET  /files/<render>/<name>?exp=&sig= a rendered file (signed link, expires)

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;
use tokio::sync::Semaphore;

use crate::spec::RenderRequest;
use crate::{config, hardware, links, pipeline};

pub struct AppState {
    slots: Semaphore,
    waiting: AtomicUsize,
    running: AtomicUsize,
}

fn authorized(headers: &HeaderMap) -> bool {
    let key = &config::get().key;
    let given = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
    given.len() == key.len() && given.bytes().zip(key.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

async fn health(State(s): State<Arc<AppState>>) -> Response {
    Json(json!({ "ok": true, "running": s.running.load(Ordering::SeqCst), "waiting": s.waiting.load(Ordering::SeqCst) })).into_response()
}

async fn capabilities(headers: HeaderMap) -> Response {
    if !authorized(&headers) {
        return error(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let c = config::get();
    let hw = tokio::task::spawn_blocking(hardware::probe).await.ok();
    let mut body = serde_json::to_value(config::capabilities(c)).unwrap_or_default();
    body["concurrency"] = json!(c.concurrency);
    body["hardware"] = serde_json::to_value(hw).unwrap_or_default();
    Json(body).into_response()
}

async fn renders(State(s): State<Arc<AppState>>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    if !authorized(&headers) {
        return error(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Ok(req) = serde_json::from_slice::<RenderRequest>(&body) else { return error(StatusCode::BAD_REQUEST, "expected { renderer, spec, limits }") };
    let c = config::get();
    if s.slots.available_permits() == 0 && s.waiting.load(Ordering::SeqCst) >= c.queue {
        return error(StatusCode::SERVICE_UNAVAILABLE, "Studio is busy; try again in a few minutes");
    }
    s.waiting.fetch_add(1, Ordering::SeqCst);
    let permit = s.slots.acquire().await;
    s.waiting.fetch_sub(1, Ordering::SeqCst);
    let Ok(_permit) = permit else { return error(StatusCode::SERVICE_UNAVAILABLE, "shutting down") };
    s.running.fetch_add(1, Ordering::SeqCst);
    let result = pipeline::render(&req.renderer, req.spec, req.limits).await;
    s.running.fetch_sub(1, Ordering::SeqCst);
    eprintln!(
        "[studio] {} {} {} in {:.1}s{}",
        result.id,
        result.renderer,
        if result.ok { "ok" } else { "failed" },
        result.duration_ms as f64 / 1000.0,
        result.error.as_deref().map(|e| format!(": {}", e.lines().next().unwrap_or(""))).unwrap_or_default()
    );
    Json(result).into_response()
}

#[derive(serde::Deserialize)]
struct Signed {
    exp: Option<i64>,
    sig: Option<String>,
}

async fn files(Path((render_id, name)): Path<(String, String)>, Query(q): Query<Signed>) -> Response {
    let c = config::get();
    if !links::verify(&c.key, &render_id, &name, q.exp.unwrap_or(0), q.sig.as_deref().unwrap_or("")) {
        return error(StatusCode::FORBIDDEN, "link expired or invalid");
    }
    let Some(path) = pipeline::output_path(&render_id, &name) else { return error(StatusCode::NOT_FOUND, "not found (renders are kept for a limited time)") };
    let Ok(file) = tokio::fs::File::open(&path).await else { return error(StatusCode::NOT_FOUND, "not found") };
    let size = file.metadata().await.map(|m| m.len()).unwrap_or(0);
    let stream = tokio_util::io::ReaderStream::new(file);
    Response::builder()
        .header(header::CONTENT_TYPE, reel::mime_of(&path))
        .header(header::CONTENT_LENGTH, size)
        .header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""))
        .header("x-content-type-options", "nosniff")
        .header(header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox")
        .header(header::CACHE_CONTROL, "private, max-age=600")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "error"))
}

pub fn router() -> Router {
    let c = config::get();
    let state = Arc::new(AppState { slots: Semaphore::new(c.concurrency), waiting: AtomicUsize::new(0), running: AtomicUsize::new(0) });
    Router::new()
        .route("/health", get(health))
        .route("/capabilities", get(capabilities))
        .route("/renders", post(renders))
        .route("/files/{render}/{name}", get(files))
        .layer(DefaultBodyLimit::max(24 << 20))
        .with_state(state)
}
