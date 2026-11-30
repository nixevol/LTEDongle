//! 系统设置的新增接口。
//! 路由写在 routes() 里，后台任务在 start() 里启动。两个函数的签名不要改，http.rs 和 main.rs 在用。

use crate::http::AppState;
use crate::system;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use std::sync::Arc;

const SYSTEM_PAGE: &str = include_str!("pages/system.html");
const SETUP_PAGE: &str = include_str!("pages/setup.html");

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/Home/System", get(system_page))
        .route("/Home/Setup", get(setup_page))
        .route("/api/system/setup", get(setup_status).post(setup_save))
        .route("/api/system/access", get(access_status).post(access_save))
        .route("/api/system/username", post(username_save))
        .route("/api/system/backup", get(backup_export))
        .route("/api/system/restore", post(backup_import))
        .route("/api/system/factory", post(factory_reset))
        .route("/api/system/time", get(time_status).post(time_set))
        .route("/api/system/timezone", post(timezone_set))
        .route("/api/system/upgrade", post(upgrade).layer(DefaultBodyLimit::max(system::MAX_IMAGE)))
}

pub fn start(app: &Arc<AppState>) {
    let root = app.data.clone();
    let later = root.clone();
    tokio::spawn(async move {
        let _ = tokio::task::spawn_blocking(move || system::apply_boot(&root)).await;
    });
    // 网桥端口可能比面板晚几秒才出现。晚一点按同一份配置再套一次，避免无线口被漏拒。
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
        let _ = tokio::task::spawn_blocking(move || system::apply_boot(&later)).await;
    });
}

fn authed(app: &AppState, headers: &HeaderMap) -> bool {
    crate::http::current_user(app, headers).is_some()
}

fn json_error(key: &str) -> Response {
    Json(serde_json::json!({"error": key})).into_response()
}

fn json_ok() -> Response {
    Json(serde_json::json!({"ok": true})).into_response()
}

fn joined<T>(result: Result<Result<T, String>, tokio::task::JoinError>, fallback: &str) -> Result<T, String> {
    match result {
        Ok(inner) => inner,
        Err(_) => Err(fallback.into()),
    }
}

async fn system_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if crate::classic::require(&app, &headers).is_err() {
        return crate::classic::expired();
    }
    crate::classic::render(SYSTEM_PAGE, &[], &[])
}

async fn setup_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if crate::classic::require(&app, &headers).is_err() {
        return crate::classic::expired();
    }
    crate::classic::render(SETUP_PAGE, &[], &[])
}

async fn setup_status(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if !authed(&app, &headers) {
        return json_error("error.session");
    }
    let root = app.data.clone();
    let result = tokio::task::spawn_blocking(move || {
        Ok::<_, String>(serde_json::json!({
            "ok": true,
            "done": system::setup_done(&root),
            "ssid": system::current_ssid(&root),
        }))
    }).await;
    match joined(result, "error.system.save") {
        Ok(body) => Json(body).into_response(),
        Err(err) => json_error(&err),
    }
}

#[derive(Deserialize)]
struct SetupBody {
    #[serde(default)]
    skip: bool,
    #[serde(default)]
    password: String,
    #[serde(default)]
    password2: String,
    #[serde(default)]
    ssid: String,
    #[serde(default)]
    wifi_password: String,
}

async fn setup_save(State(app): State<Arc<AppState>>, headers: HeaderMap, body: Bytes) -> Response {
    if !authed(&app, &headers) {
        return json_error("error.session");
    }
    let Ok(form) = serde_json::from_slice::<SetupBody>(&body) else { return json_error("error.system.save") };
    let plan = match system::plan_setup(&system::SetupForm {
        skip: form.skip,
        password: form.password,
        confirm: form.password2,
        ssid: form.ssid,
        wifi_password: form.wifi_password,
    }) {
        Ok(plan) => plan,
        Err(err) => return json_error(&err),
    };
    let password_changed = plan.password.is_some();
    let root = app.data.clone();
    let state = Arc::clone(&app);
    let result = tokio::task::spawn_blocking(move || -> Result<(), String> {
        let mut plan = plan;
        // 向导里的热点名称是预先填好的。没改名也没填密码时不去重启热点，免得把已经连上的设备踢下线。
        if plan.ssid.as_deref() == Some(system::current_ssid(&root).as_str()) {
            plan.ssid = None;
        }
        if !plan.skip && (plan.ssid.is_some() || plan.wifi_password.is_some()) {
            // 正处在定时关闭时段时，新名称和密码已经存下，只是这会儿不发射，不算失败。
            match crate::wifi::rename(&root, plan.ssid.as_deref(), plan.wifi_password.as_deref()) {
                Ok(()) => {}
                Err(err) if err == "error.wifi.quiet" => {}
                Err(err) => return Err(system::as_key(err)),
            }
        }
        if let Some(password) = plan.password {
            let mut store = state.store.lock().unwrap_or_else(|err| err.into_inner());
            store.set_password(&password)?;
        }
        system::mark_setup_done(&root)
    }).await;
    match joined(result, "error.system.save") {
        Ok(()) => {
            if password_changed {
                crate::http::clear_other_sessions(&app, &headers);
            }
            json_ok()
        }
        Err(err) => json_error(&err),
    }
}

async fn access_status(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if !authed(&app, &headers) {
        return json_error("error.session");
    }
    let root = app.data.clone();
    let username = app.store.lock().unwrap_or_else(|err| err.into_inner()).settings.username.clone();
    let result = tokio::task::spawn_blocking(move || Ok::<_, String>(system::load_prefs(&root))).await;
    match joined(result, "error.system.access") {
        Ok(prefs) => Json(serde_json::json!({"ok": true, "wan": prefs.wan, "ssh": prefs.ssh, "username": username})).into_response(),
        Err(err) => json_error(&err),
    }
}

#[derive(Deserialize)]
struct AccessBody {
    wan: bool,
    ssh: bool,
}

async fn access_save(State(app): State<Arc<AppState>>, headers: HeaderMap, body: Bytes) -> Response {
    if !authed(&app, &headers) {
        return json_error("error.session");
    }
    let Ok(form) = serde_json::from_slice::<AccessBody>(&body) else { return json_error("error.system.access") };
    let root = app.data.clone();
    let result = tokio::task::spawn_blocking(move || system::set_access(&root, form.wan, form.ssh)).await;
    match joined(result, "error.system.access") {
        Ok(()) => json_ok(),
        Err(err) => json_error(&err),
    }
}

#[derive(Deserialize)]
struct UserBody {
    username: String,
    password: String,
}

async fn username_save(State(app): State<Arc<AppState>>, headers: HeaderMap, body: Bytes) -> Response {
    if !authed(&app, &headers) {
        return json_error("error.session");
    }
    let Ok(form) = serde_json::from_slice::<UserBody>(&body) else { return json_error("error.system.user") };
    let username = form.username.trim().to_string();
    let password = form.password;
    let state = Arc::clone(&app);
    let result = tokio::task::spawn_blocking(move || {
        let mut store = state.store.lock().unwrap_or_else(|err| err.into_inner());
        system::change_username(&mut store, &username, &password)
    }).await;
    match joined(result, "error.system.user") {
        Ok(changed) => {
            if changed {
                crate::http::rename_session(&app, &headers, form.username.trim());
            }
            json_ok()
        }
        Err(err) => json_error(&err),
    }
}

async fn backup_export(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if !authed(&app, &headers) {
        return json_error("error.session");
    }
    let root = app.data.clone();
    let result = tokio::task::spawn_blocking(move || system::export_backup(&root)).await;
    match joined(result, "error.system.backup") {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, "application/json; charset=utf-8"),
                (header::CONTENT_DISPOSITION, "attachment; filename=\"mifipanel-backup.json\""),
                (header::CACHE_CONTROL, "no-store"),
            ],
            bytes,
        ).into_response(),
        Err(err) => json_error(&err),
    }
}

async fn backup_import(State(app): State<Arc<AppState>>, headers: HeaderMap, body: Bytes) -> Response {
    if !authed(&app, &headers) {
        return json_error("error.session");
    }
    let root = app.data.clone();
    let state = Arc::clone(&app);
    let bytes = body.to_vec();
    let result = tokio::task::spawn_blocking(move || -> Result<(), String> {
        let files = system::parse_backup(&bytes)?;
        system::restore_backup(&root, &files)?;
        {
            let mut store = state.store.lock().unwrap_or_else(|err| err.into_inner());
            system::reload_store(&mut store)?;
        }
        system::reapply_saved(&root);
        Ok(())
    }).await;
    match joined(result, "error.system.restore") {
        Ok(()) => {
            crate::http::clear_all_sessions(&app);
            system::schedule_restart();
            json_ok()
        }
        Err(err) => json_error(&err),
    }
}

async fn factory_reset(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if !authed(&app, &headers) {
        return json_error("error.session");
    }
    let root = app.data.clone();
    let state = Arc::clone(&app);
    let result = tokio::task::spawn_blocking(move || -> Result<(), String> {
        system::factory_files(&root)?;
        {
            let mut store = state.store.lock().unwrap_or_else(|err| err.into_inner());
            system::reset_memory(&mut store)?;
        }
        if crate::wifi::factory(&root).is_err() {
            return Err("error.system.factory".into());
        }
        system::reapply_saved(&root);
        Ok(())
    }).await;
    match joined(result, "error.system.factory") {
        Ok(()) => {
            crate::http::clear_all_sessions(&app);
            system::schedule_restart();
            json_ok()
        }
        Err(err) => json_error(&err),
    }
}

async fn time_status(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if !authed(&app, &headers) {
        return json_error("error.session");
    }
    let root = app.data.clone();
    let result = tokio::task::spawn_blocking(move || {
        let clock = system::read_clock(&root);
        Ok::<_, String>(serde_json::json!({
            "ok": true,
            "time": clock.time,
            "timezone": clock.timezone,
            "syncing": clock.syncing,
            "zones": clock.zones,
        }))
    }).await;
    match joined(result, "error.system.time") {
        Ok(body) => Json(body).into_response(),
        Err(err) => json_error(&err),
    }
}

#[derive(Deserialize)]
struct TimeBody {
    timestamp: i64,
}

async fn time_set(State(app): State<Arc<AppState>>, headers: HeaderMap, body: Bytes) -> Response {
    if !authed(&app, &headers) {
        return json_error("error.session");
    }
    let Ok(form) = serde_json::from_slice::<TimeBody>(&body) else { return json_error("error.system.time") };
    let result = tokio::task::spawn_blocking(move || system::set_clock(form.timestamp)).await;
    match joined(result, "error.system.time") {
        Ok(()) => json_ok(),
        Err(err) => json_error(&err),
    }
}

#[derive(Deserialize)]
struct ZoneBody {
    timezone: String,
}

async fn timezone_set(State(app): State<Arc<AppState>>, headers: HeaderMap, body: Bytes) -> Response {
    if !authed(&app, &headers) {
        return json_error("error.session");
    }
    let Ok(form) = serde_json::from_slice::<ZoneBody>(&body) else { return json_error("error.system.zone") };
    let root = app.data.clone();
    let result = tokio::task::spawn_blocking(move || system::set_timezone(&root, &form.timezone)).await;
    match joined(result, "error.system.zone") {
        Ok(()) => json_ok(),
        Err(err) => json_error(&err),
    }
}

async fn upgrade(State(app): State<Arc<AppState>>, headers: HeaderMap, body: Bytes) -> Response {
    if !authed(&app, &headers) {
        return json_error("error.session");
    }
    let web = app.web.clone();
    let result = tokio::task::spawn_blocking(move || system::upgrade_image(&body, &web)).await;
    match joined(result, "error.system.upgrade") {
        Ok(version) => {
            system::schedule_restart();
            Json(serde_json::json!({"ok": true, "version": version})).into_response()
        }
        Err(err) => json_error(&err),
    }
}
