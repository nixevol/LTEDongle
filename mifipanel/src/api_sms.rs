//! 短信与短信转发的新增接口。
//! 路由写在 routes() 里，后台任务在 start() 里启动。两个函数的签名不要改，http.rs 和 main.rs 在用。

use crate::classic::{self, block_modem};
use crate::forward_log::{self, Record};
use crate::http::{self, AppState};
use crate::sms_ops;
use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

const FORWARD_LOG_PAGE: &str = include_str!("pages/forwardlog.html");

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/Home/Forward/Test", post(forward_test))
        .route("/Home/ForwardLog", get(forward_log_page))
        .route("/Home/ForwardLog/List", get(forward_log_list))
        .route("/Home/ForwardLog/Retry", post(forward_log_retry))
        .route("/Home/ForwardLog/Clear", post(forward_log_clear))
        .route("/Home/Sms/Delete", post(sms_delete))
        .route("/Home/Sms/Clear", post(sms_clear))
        .route("/Home/Sms/HistoryDelete", post(history_delete))
        .route("/Home/Sms/HistoryClear", post(history_clear))
        .route("/Home/Sms/Clean", get(clean_get).post(clean_save))
}

pub fn start(app: &Arc<AppState>) {
    sms_ops::start(Arc::clone(app));
}

fn session_error() -> Response {
    Json(json!({"error": "error.session"})).into_response()
}

fn error_key(key: &str) -> Response {
    Json(json!({"error": key})).into_response()
}

fn counts(success: usize, failed: usize) -> Response {
    Json(json!({"ok": true, "success": success, "failed": failed})).into_response()
}

async fn forward_test(State(app): State<Arc<AppState>>, headers: HeaderMap, body: Result<Json<Value>, JsonRejection>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return session_error();
    }
    let Ok(Json(body)) = body else {
        return error_key("error.forward.fields");
    };
    let root = app.data.clone();
    match tokio::task::spawn_blocking(move || crate::forward::send_test(&body, &crate::forward::language(&root))).await {
        Ok(Ok(())) => Json(json!({"ok": true})).into_response(),
        Ok(Err(err)) => error_key(&err),
        Err(_) => error_key("error.sms.fail"),
    }
}

async fn forward_log_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if classic::require(&app, &headers).is_err() {
        return classic::expired();
    }
    classic::render(FORWARD_LOG_PAGE, &[], &[])
}

async fn forward_log_list(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return session_error();
    }
    let root = app.data.clone();
    let items = tokio::task::spawn_blocking(move || forward_log::list(&root)).await.unwrap_or_default();
    Json(json!({"ok": true, "items": items.iter().map(record_json).collect::<Vec<_>>()})).into_response()
}

fn record_json(item: &Record) -> Value {
    json!({
        "time": item.time,
        "tel": item.tel,
        "channel": item.channel,
        "ok": item.ok,
        "reason": item.reason,
        "attempts": item.attempts,
        "saved_id": item.saved_id,
    })
}

#[derive(Deserialize)]
struct RetryBody {
    saved_id: String,
    channel: String,
}

async fn forward_log_retry(State(app): State<Arc<AppState>>, headers: HeaderMap, body: Result<Json<RetryBody>, JsonRejection>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return session_error();
    }
    let Ok(Json(body)) = body else {
        return error_key("error.forward.fields");
    };
    let worker = Arc::clone(&app);
    match tokio::task::spawn_blocking(move || sms_ops::manual_retry(&worker, &body.saved_id, &body.channel)).await {
        Ok(Ok(())) => Json(json!({"ok": true})).into_response(),
        Ok(Err(err)) => error_key(&err),
        Err(_) => error_key("error.sms.fail"),
    }
}

async fn forward_log_clear(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return session_error();
    }
    let root = app.data.clone();
    match tokio::task::spawn_blocking(move || forward_log::clear(&root)).await {
        Ok(Ok(())) => Json(json!({"ok": true})).into_response(),
        _ => error_key("error.sms.fail"),
    }
}

#[derive(Deserialize)]
struct IdsBody {
    ids: Vec<Value>,
}

fn id_strings(ids: &[Value]) -> Result<Vec<String>, &'static str> {
    let mut out = Vec::new();
    for id in ids {
        let text = match id {
            Value::String(text) => text.clone(),
            Value::Number(number) => number.as_u64().map(|item| item.to_string()).unwrap_or_default(),
            _ => return Err("error.sms.id"),
        };
        out.push(text);
    }
    Ok(out)
}

async fn sms_delete(State(app): State<Arc<AppState>>, headers: HeaderMap, body: Result<Json<IdsBody>, JsonRejection>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return session_error();
    }
    let Ok(Json(body)) = body else {
        return error_key("error.sms.id");
    };
    let Ok(raw) = id_strings(&body.ids) else {
        return error_key("error.sms.id");
    };
    let ids = match sms_ops::parse_modem_ids(&raw) {
        Ok(ids) => ids,
        Err(err) => return error_key(err),
    };
    match block_modem(Arc::clone(&app), move |modem| Ok::<_, String>(sms_ops::delete_on_modem(modem, &ids))).await {
        Ok((success, failed)) => counts(success, failed),
        Err(err) => error_key(&sms_ops::public_error(err)),
    }
}

#[derive(Deserialize)]
struct ClearBody {
    kind: String,
}

async fn sms_clear(State(app): State<Arc<AppState>>, headers: HeaderMap, body: Result<Json<ClearBody>, JsonRejection>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return session_error();
    }
    let Ok(Json(body)) = body else {
        return error_key("error.sms.kind");
    };
    let Ok(kind) = sms_ops::parse_kind(&body.kind) else {
        return error_key("error.sms.kind");
    };
    let kind = kind.to_string();
    match block_modem(Arc::clone(&app), move |modem| sms_ops::clear_on_modem(modem, &kind)).await {
        Ok((success, failed)) => counts(success, failed),
        Err(err) => error_key(&sms_ops::public_error(err)),
    }
}

async fn history_delete(State(app): State<Arc<AppState>>, headers: HeaderMap, body: Result<Json<IdsBody>, JsonRejection>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return session_error();
    }
    let Ok(Json(body)) = body else {
        return error_key("error.sms.id");
    };
    let Ok(raw) = id_strings(&body.ids) else {
        return error_key("error.sms.id");
    };
    let ids = match sms_ops::parse_history_ids(&raw) {
        Ok(ids) => ids,
        Err(err) => return error_key(err),
    };
    let worker = Arc::clone(&app);
    match tokio::task::spawn_blocking(move || worker.store.lock().unwrap_or_else(|err| err.into_inner()).delete_history_ids(&ids)).await {
        Ok(Ok((success, failed))) => counts(success, failed),
        _ => error_key("error.sms.fail"),
    }
}

async fn history_clear(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return session_error();
    }
    let worker = Arc::clone(&app);
    match tokio::task::spawn_blocking(move || worker.store.lock().unwrap_or_else(|err| err.into_inner()).clear_history()).await {
        Ok(Ok(removed)) => counts(removed, 0),
        _ => error_key("error.sms.fail"),
    }
}

async fn clean_get(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return session_error();
    }
    let root = app.data.clone();
    let clean = tokio::task::spawn_blocking(move || sms_ops::load_clean(&root)).await.unwrap_or_default();
    Json(json!({"ok": true, "mode": clean.mode, "keep": clean.keep})).into_response()
}

#[derive(Deserialize)]
struct CleanBody {
    mode: String,
    keep: Option<u32>,
}

async fn clean_save(State(app): State<Arc<AppState>>, headers: HeaderMap, body: Result<Json<CleanBody>, JsonRejection>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return session_error();
    }
    let Ok(Json(body)) = body else {
        return error_key("error.sms.cleanMode");
    };
    let clean = match sms_ops::normalize_clean(&body.mode, body.keep) {
        Ok(clean) => clean,
        Err(err) => return error_key(err),
    };
    let root = app.data.clone();
    match tokio::task::spawn_blocking(move || sms_ops::save_clean(&root, &clean)).await {
        Ok(Ok(())) => Json(json!({"ok": true})).into_response(),
        Ok(Err(err)) => error_key(&err),
        Err(_) => error_key("error.sms.fail"),
    }
}
