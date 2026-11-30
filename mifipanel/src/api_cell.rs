//! 蜂窝网络与流量统计的新增接口。
//! 路由写在 routes() 里，后台任务在 start() 里启动。两个函数的签名不要改，http.rs 和 main.rs 在用。

use crate::classic;
use crate::http::{self, AppState};
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/Home/Pin", get(pin_get).post(pin_post))
        .route("/Home/Modes", get(modes_get).post(modes_post))
        .route("/Home/Airplane", post(airplane_post))
        .route("/Home/Wan", post(wan_post))
        .route("/Home/Traffic", get(traffic_page))
        .route("/Home/Traffic/Status", get(traffic_status))
        .route("/Home/Traffic/Save", post(traffic_save))
        .route("/Home/Traffic/Calibrate", post(traffic_calibrate))
}

pub fn start(app: &Arc<AppState>) {
    crate::cellular::load_airplane(&app.data);
    tokio::spawn(async move {
        // 第一轮尽早做：旧镜像里没有蜂窝连接，要先建好，网络管理器才会在基带就绪时自动拨号。
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        loop {
            tokio::task::spawn_blocking(crate::cellular::maintain_wan).await.ok();
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
    });
    let watch = Arc::clone(app);
    tokio::spawn(async move {
        loop {
            let root = watch.data.clone();
            tokio::task::spawn_blocking(move || crate::cellular::reconcile_airplane(&root)).await.ok();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
    });
    let traffic = Arc::clone(app);
    tokio::spawn(async move {
        loop {
            let app = Arc::clone(&traffic);
            tokio::task::spawn_blocking(move || crate::cellular::traffic::tick(&app)).await.ok();
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
    });
}

fn guest() -> Response {
    Json(json!({ "error": "error.session" })).into_response()
}

fn fail(err: String) -> Response {
    let key = if err.starts_with("error.") { err } else { "error.cell.modem".into() };
    Json(json!({ "error": key })).into_response()
}

async fn pin_get(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return guest();
    }
    match classic::block_modem(Arc::clone(&app), |_| crate::cellular::pin_status()).await {
        Ok(view) => Json(json!({
            "ok": true,
            "present": view.present,
            "enabled": view.enabled,
            "lock": view.lock,
            "pin_retries": view.pin_retries,
            "puk_retries": view.puk_retries,
        }))
        .into_response(),
        Err(err) => fail(err),
    }
}

#[derive(Deserialize)]
struct PinBody {
    action: String,
    #[serde(default)]
    pin: String,
    #[serde(default)]
    next: String,
    #[serde(default)]
    puk: String,
    #[serde(default)]
    confirmed: bool,
}

async fn pin_post(State(app): State<Arc<AppState>>, headers: HeaderMap, Json(body): Json<PinBody>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return guest();
    }
    if body.pin.len() > 8 || body.next.len() > 8 || body.puk.len() > 8 || body.action.len() > 16 {
        return fail(if body.action == "puk" { "error.cell.puk".into() } else { "error.cell.pin".into() });
    }
    let action = body.action;
    let pin = body.pin;
    let next = body.next;
    let puk = body.puk;
    let confirmed = body.confirmed;
    match classic::block_modem(Arc::clone(&app), move |_| crate::cellular::pin_action(&action, &pin, &next, &puk, confirmed)).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(err) => fail(err),
    }
}

async fn modes_get(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return guest();
    }
    match classic::block_modem(Arc::clone(&app), |_| crate::cellular::mode_list()).await {
        Ok((modes, current)) => Json(json!({ "ok": true, "modes": modes, "current": current })).into_response(),
        Err(err) => fail(err),
    }
}

#[derive(Deserialize)]
struct ModeBody {
    allowed: Vec<String>,
    #[serde(default)]
    preferred: String,
}

async fn modes_post(State(app): State<Arc<AppState>>, headers: HeaderMap, Json(body): Json<ModeBody>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return guest();
    }
    if body.allowed.len() > 4 || body.preferred.len() > 8 || body.allowed.iter().any(|item| item.len() > 8) {
        return fail("error.cell.mode".into());
    }
    let allowed = body.allowed;
    let preferred = body.preferred;
    match classic::block_modem(Arc::clone(&app), move |_| crate::cellular::apply_mode(&allowed, &preferred)).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(err) => fail(err),
    }
}

#[derive(Deserialize)]
struct AirBody {
    on: bool,
}

async fn wan_post(State(app): State<Arc<AppState>>, headers: HeaderMap, Json(body): Json<AirBody>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return guest();
    }
    let on = body.on;
    match tokio::task::spawn_blocking(move || crate::cellular::set_wan(on)).await {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(err)) => fail(err),
        Err(_) => fail("error.cell.wan".into()),
    }
}

async fn airplane_post(State(app): State<Arc<AppState>>, headers: HeaderMap, Json(body): Json<AirBody>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return guest();
    }
    let root = app.data.clone();
    let on = body.on;
    match tokio::task::spawn_blocking(move || crate::cellular::set_airplane(&root, on)).await {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(err)) => fail(err),
        Err(_) => fail("error.cell.air".into()),
    }
}

async fn traffic_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if classic::require(&app, &headers).is_err() {
        return classic::expired();
    }
    classic::render(include_str!("pages/traffic.html"), &[], &[])
}

async fn traffic_status(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return guest();
    }
    let root = app.data.clone();
    match tokio::task::spawn_blocking(move || crate::cellular::traffic::status(&root)).await {
        Ok(body) => Json(body).into_response(),
        Err(_) => fail("error.cell.modem".into()),
    }
}

async fn traffic_save(State(app): State<Arc<AppState>>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return guest();
    }
    let Some(enabled) = body.get("enabled").and_then(|item| item.as_bool()) else { return fail("error.cell.quota".into()) };
    let Some(amount) = body.get("amount").and_then(|item| item.as_u64()) else { return fail("error.cell.quota".into()) };
    let Some(unit) = body.get("unit").and_then(|item| item.as_str()) else { return fail("error.cell.quota".into()) };
    let Some(bill_day) = body.get("bill_day").and_then(|item| item.as_u64()) else { return fail("error.cell.quota".into()) };
    let Some(warn_percent) = body.get("warn_percent").and_then(|item| item.as_u64()) else { return fail("error.cell.quota".into()) };
    let Some(cutoff) = body.get("cutoff").and_then(|item| item.as_bool()) else { return fail("error.cell.quota".into()) };
    if bill_day > 28 || warn_percent > 100 {
        return fail("error.cell.quota".into());
    }
    let root = app.data.clone();
    let unit = unit.to_string();
    match tokio::task::spawn_blocking(move || crate::cellular::traffic::save_quota(&root, enabled, amount, &unit, bill_day as u32, warn_percent as u32, cutoff)).await {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(err)) => fail(err),
        Err(_) => fail("error.cell.quota".into()),
    }
}

async fn traffic_calibrate(State(app): State<Arc<AppState>>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return guest();
    }
    let Some(amount) = body.get("amount").and_then(|item| item.as_u64()) else { return fail("error.cell.calibrate".into()) };
    let Some(unit) = body.get("unit").and_then(|item| item.as_str()) else { return fail("error.cell.calibrate".into()) };
    let root = app.data.clone();
    let unit = unit.to_string();
    match tokio::task::spawn_blocking(move || crate::cellular::traffic::calibrate(&root, amount, &unit)).await {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(err)) => fail(err),
        Err(_) => fail("error.cell.calibrate".into()),
    }
}
