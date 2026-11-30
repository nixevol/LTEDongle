//! 热点备注、访问控制和固定地址。这些改动立即生效，不走“应用”。
//! 路由写在 routes() 里，后台任务在 start() 里启动。两个函数的签名不要改，http.rs 和 main.rs 在用。

use crate::http::AppState;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use std::sync::Arc;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/Home/Wifi/Alias", post(alias))
        .route("/Home/Wifi/Acl", post(acl))
        .route("/Home/Wifi/Reserve", post(reserve))
}

pub fn start(_app: &Arc<AppState>) {}

async fn alias(State(app): State<Arc<AppState>>, headers: HeaderMap, axum::Json(body): axum::Json<crate::wifi::AliasBody>) -> Response {
    if crate::http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    let root = app.data.clone();
    match tokio::task::spawn_blocking(move || crate::wifi::set_alias(&root, &body)).await {
        Ok(Ok(())) => axum::Json(serde_json::json!({"ok": true})).into_response(),
        Ok(Err(err)) => axum::Json(serde_json::json!({"error": err})).into_response(),
        Err(_) => axum::Json(serde_json::json!({"error": "error.wifi.fail"})).into_response(),
    }
}

async fn acl(State(app): State<Arc<AppState>>, headers: HeaderMap, axum::Json(body): axum::Json<crate::wifi::AclBody>) -> Response {
    if crate::http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    let root = app.data.clone();
    match tokio::task::spawn_blocking(move || crate::wifi::set_acl(&root, &body)).await {
        Ok(Ok(())) => axum::Json(serde_json::json!({"ok": true})).into_response(),
        Ok(Err(err)) => axum::Json(serde_json::json!({"error": err})).into_response(),
        Err(_) => axum::Json(serde_json::json!({"error": "error.wifi.fail"})).into_response(),
    }
}

async fn reserve(State(app): State<Arc<AppState>>, headers: HeaderMap, axum::Json(body): axum::Json<crate::wifi::ReserveBody>) -> Response {
    if crate::http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    let root = app.data.clone();
    match tokio::task::spawn_blocking(move || crate::wifi::set_reserve(&root, &body)).await {
        Ok(Ok(())) => axum::Json(serde_json::json!({"ok": true})).into_response(),
        Ok(Err(err)) => axum::Json(serde_json::json!({"error": err})).into_response(),
        Err(_) => axum::Json(serde_json::json!({"error": "error.wifi.fail"})).into_response(),
    }
}
