use crate::http::{self, AppState};
use crate::mmcli::{self, Sms};
use crate::pages;
use crate::store::{DingTalkForward, EmailForward, PushPlusForward, TelegramForward, WechatForward};
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;
use std::sync::Arc;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/", get(home))
        .route("/login", get(login_page).post(login_submit))
        .route("/Home/Index", get(home))
        .route("/Home/LoginOut", get(logout))
        .route("/Home/GetLogo", get(logo))
        .route("/Home/Welcome", get(welcome))
        .route("/Home/Metrics", get(metrics))
        .route("/Home/Menu", get(menu))
        .route("/Home/Bands", get(bands_get).post(bands_set))
        .route("/Home/Apn", get(apn_get).post(apn_set))
        .route("/Home/Wifi", get(wifi_page))
        .route("/Home/Wifi/Status", get(wifi_status))
        .route("/Home/Wifi/Save", post(wifi_save))
        .route("/Home/Wifi/Restart", post(wifi_restart))
        .route("/Home/Wifi/Client", post(wifi_client))
        .route("/Home/Settings", get(settings_page))
        .route("/Home/Settings/Status", get(settings_status))
        .route("/Home/Settings/RebootPlan", post(settings_reboot_plan))
        .route("/Home/Settings/Adb", post(settings_adb))
        .route("/Home/Settings/Radio", post(settings_radio))
        .route("/Home/Settings/Imei", post(settings_imei))
        .route("/Home/Reboot", post(reboot_board))
        .route("/Home/KillProcess", post(kill_process))
        .route("/Home/Imei", get(imei_page))
        .route("/Home/Imei/Status", get(imei_status))
        .route("/Home/Imei/Save", post(imei_manual))
        .route("/Home/Imei/Plan", post(imei_plan_save))
        .route("/Home/Imei/List", post(imei_list_save))
        .route("/Home/Imei/Now", post(imei_now))
        .route("/Home/Imei/Reboot", post(imei_reboot_flag))
        .route("/Home/Sendedsms", get(sent_page))
        .route("/Home/Sms_list", get(sent_list))
        .route("/Home/Tempdsms", get(draft_page))
        .route("/Home/TempSms_list", get(draft_list))
        .route("/Home/SendingSms", get(compose_page).post(compose_send))
        .route("/Home/TempSaveSms", post(compose_draft))
        .route("/Home/Receivesms", get(inbox_page))
        .route("/Home/ReceiveSms_list", get(inbox_list))
        .route("/Home/ReceivesmsHistory", get(history_page))
        .route("/Home/ReceivesmsHistory_list", get(history_list))
        .route("/Home/ViewSms", get(view_sms))
        .route("/Home/EditSms", get(edit_sms))
        .route("/Home/EditingSms", post(edit_submit))
        // 删除和发送只收 POST：别的网站上的一个链接就能触发 GET，不能让它替用户删短信、发短信。
        .route("/Home/DeleteSms", post(delete_sms))
        .route("/Home/DeleteSmsHistory", post(delete_history))
        .route("/Home/SendSms", post(send_draft))
        .route("/Home/Emailfoward", get(email_page))
        .route("/Home/EmailfowardStatusChange", post(email_save))
        .route("/Home/Wechatfoward", get(wechat_page))
        .route("/Home/WechatfowardStatusChange", post(wechat_save))
        .route("/Home/PushPlusfoward", get(pushplus_page))
        .route("/Home/PushPlusStatusChange", post(pushplus_save))
        .route("/Home/TGBotfoward", get(telegram_page))
        .route("/Home/TGBotfowardStatusChange", post(telegram_save))
        .route("/Home/DDBotfoward", get(dingtalk_page))
        .route("/Home/DDBotfowardStatusChange", post(dingtalk_save))
        .route("/Home/EditPwd", get(password_page).post(password_save))
        .route("/Home/Language", post(language_save))
}

pub(crate) fn render(template: &str, text: &[(&str, &str)], raw: &[(&str, &str)]) -> Response {
    Html(pages::render(template, text, raw)).into_response()
}

pub(crate) fn redirect(path: &str) -> Response {
    (StatusCode::SEE_OTHER, [(header::LOCATION, path.to_string())]).into_response()
}

pub(crate) fn expired() -> Response {
    Html(toast_page("error.session", 2, "(window.top||window).location.href='/login';")).into_response()
}

pub(crate) fn script_go(message: &str, path: &str) -> Response {
    Html(toast_page(message, 2, &format!("location.href='{path}';"))).into_response()
}

pub(crate) fn toast_page(message: &str, icon: u8, after: &str) -> String {
    format!(
        "<script>(function(){{var raw='{}';var text=raw;var lib=window.I18n||(window.parent&&window.parent.I18n);if(lib&&lib.text)text=lib.text(raw);var next=function(){{{after}}};var api=(window.parent&&window.parent.layer)||window.layer;if(api&&api.msg){{api.msg(String(text).replace(/[&<>]/g,function(c){{return '&#'+c.charCodeAt(0)+';';}}),{{icon:{icon},time:2200,shade:0,shadeClose:true}},next);return;}}var box=document.createElement('div');box.textContent=text;box.style.cssText='position:fixed;left:50%;top:28px;transform:translateX(-50%);z-index:19991015;max-width:70%;background:rgba(0,0,0,.72);color:#fff;padding:10px 16px;border-radius:3px;font:14px/1.4 sans-serif;';(document.body||document.documentElement).appendChild(box);setTimeout(function(){{if(box.parentNode)box.parentNode.removeChild(box);next();}},2200);}})();</script>",
        js_escape(message)
    )
}

fn js_escape(text: &str) -> String {
    // 尖括号也要转掉：这段文字放在 <script> 里，原样的 </script> 会把脚本提前结束。
    text.replace('\\', "\\\\")
        .replace('\'', "\\'")
        .replace('<', "\\x3c")
        .replace('>', "\\x3e")
        .replace(['\n', '\r', '\u{2028}', '\u{2029}'], " ")
}

pub(crate) fn require<'a>(app: &'a AppState, headers: &HeaderMap) -> Result<String, Response> {
    http::current_user(app, headers).ok_or_else(expired)
}

async fn home(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    match http::current_user(&app, &headers) {
        Some(name) => render(pages::SHELL, &[("name", &name)], &[]),
        None => redirect("/login"),
    }
}

async fn login_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if http::current_user(&app, &headers).is_some() {
        return redirect("/");
    }
    login_view(&app, "", "")
}

/// 登录页。初始账号密码的提示只在密码还没改过时显示，改过以后再显示就是误导。
fn login_view(app: &AppState, uname: &str, error: &str) -> Response {
    let fresh = app.store.lock().expect("配置锁").check_password("admin", "admin");
    render(pages::LOGIN, &[("uname", uname), ("error", error), ("hint", if fresh { "" } else { "hidden" })], &[])
}

#[derive(Deserialize)]
struct LoginForm {
    uname: String,
    upassword: String,
}

async fn login_submit(
    State(app): State<Arc<AppState>>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    Form(form): Form<LoginForm>,
) -> Response {
    let uname = form.uname.trim().to_string();
    let password = form.upassword;
    if uname.is_empty() || password.is_empty() {
        return login_view(&app, &uname, "error.login.empty");
    }
    if http::login_wait(&app, peer.ip()) > 0 {
        return login_view(&app, &uname, "error.login.locked");
    }
    if !app.store.lock().expect("配置锁").check_password(&uname, &password) {
        http::login_failed(&app, peer.ip());
        return login_view(&app, &uname, "error.login.bad");
    }
    http::login_passed(&app, peer.ip());
    let token = http::issue_session(&app, &uname);
    (
        StatusCode::SEE_OTHER,
        [(header::SET_COOKIE, http::cookie_set(&token)), (header::LOCATION, "/".to_string())],
    ).into_response()
}

async fn logout(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    http::clear_session(&app, &headers);
    (
        StatusCode::SEE_OTHER,
        [(header::SET_COOKIE, http::cookie_clear()), (header::LOCATION, "/login".to_string())],
    ).into_response()
}

async fn logo(State(app): State<Arc<AppState>>) -> Response {
    let svg = app.web.join("layuimini/images/logo.svg");
    if let Ok(bytes) = std::fs::read(&svg) {
        return ([(header::CONTENT_TYPE, "image/svg+xml")], bytes).into_response();
    }
    match std::fs::read(app.web.join("layuimini/images/logo.png")) {
        Ok(bytes) => ([(header::CONTENT_TYPE, "image/png")], bytes).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn welcome(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if require(&app, &headers).is_err() {
        return expired();
    }
    let counts = block_modem(Arc::clone(&app), |modem| count_sms(modem)).await.unwrap_or((0, 0, 0, 0));
    let total = counts.0.to_string();
    let sent = counts.1.to_string();
    let draft = counts.2.to_string();
    let received = counts.3.to_string();
    render(pages::WELCOME, &[("smscount", &total), ("sendcount", &sent), ("tempcount", &draft), ("receivecount", &received)], &[])
}

#[derive(Deserialize)]
struct KillBody {
    pid: i32,
}

async fn bands_get(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    match block_modem(Arc::clone(&app), |_| mmcli::band_status()).await {
        Ok(status) => axum::Json(status).into_response(),
        Err(err) => axum::Json(serde_json::json!({"error": err})).into_response(),
    }
}

#[derive(Deserialize)]
struct BandBody {
    bands: Vec<String>,
}

async fn bands_set(State(app): State<Arc<AppState>>, headers: HeaderMap, axum::Json(body): axum::Json<BandBody>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    let bands = body.bands;
    match block_modem(Arc::clone(&app), move |_| mmcli::apply_bands(&bands)).await {
        Ok(()) => axum::Json(serde_json::json!({"ok": true})).into_response(),
        Err(err) => axum::Json(serde_json::json!({"error": err})).into_response(),
    }
}

async fn apn_get(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    match block_modem(Arc::clone(&app), |_| crate::radio_adapt::apn_get()).await {
        Ok(apn) => axum::Json(apn).into_response(),
        Err(err) => axum::Json(serde_json::json!({"error": err})).into_response(),
    }
}

#[derive(Deserialize)]
struct ApnBody {
    apn: String,
    ip: String,
    user: String,
    password: String,
    auth: String,
}

async fn apn_set(State(app): State<Arc<AppState>>, headers: HeaderMap, axum::Json(body): axum::Json<ApnBody>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    let wan = (body.apn.clone(), body.ip.clone(), body.user.clone(), body.password.clone());
    let changed = block_modem(Arc::clone(&app), move |_| {
        let before = crate::radio_adapt::apn_get().ok();
        let changed = before.map_or(true, |old| {
            old.apn != body.apn || old.ip != body.ip || old.user != body.user || old.auth != body.auth || old.password != body.password
        });
        // 1 号配置也是附着用的，内容没变也去改写的话基带会重新附着，数据连接白白断一次。
        if changed {
            crate::radio_adapt::apn_set(&body.apn, &body.ip, &body.user, &body.password, &body.auth)?;
        }
        Ok(changed)
    }).await;
    let changed = match changed {
        Ok(changed) => changed,
        Err(err) => return axum::Json(serde_json::json!({"error": err})).into_response(),
    };
    // 重拨要几十秒，放在基带锁外面做，不挡住短信和其他基带操作。
    match tokio::task::spawn_blocking(move || crate::cellular::sync_wan(&wan.0, &wan.1, &wan.2, &wan.3, changed)).await {
        Ok(Ok(())) => axum::Json(serde_json::json!({"ok": true})).into_response(),
        Ok(Err(err)) => axum::Json(serde_json::json!({"error": err})).into_response(),
        Err(_) => axum::Json(serde_json::json!({"error": "error.cell.wan"})).into_response(),
    }
}

async fn settings_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if require(&app, &headers).is_err() {
        return expired();
    }
    render(pages::SETTINGS, &[], &[])
}

async fn settings_status(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    let root = app.data.clone();
    let body = tokio::task::spawn_blocking(move || {
        serde_json::json!({
            "version": crate::settings::VERSION,
            "reboot": crate::settings::schedule(&root),
            "adb": crate::usb::enabled(&root),
            "radio_version": crate::radio_adapt::catalog_version(),
            "imei_version": crate::imei_adapt::catalog_version(),
        })
    }).await.unwrap_or_else(|_| serde_json::json!({"error": "error.scheme"}));
    axum::Json(body).into_response()
}

#[derive(Deserialize)]
struct ScheduleBody {
    enabled: bool,
    time: String,
    days: Vec<String>,
}

async fn settings_reboot_plan(State(app): State<Arc<AppState>>, headers: HeaderMap, axum::Json(body): axum::Json<ScheduleBody>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    let root = app.data.clone();
    let plan = crate::settings::Schedule { enabled: body.enabled, time: body.time, days: body.days };
    match tokio::task::spawn_blocking(move || crate::settings::save_schedule(&root, &plan)).await {
        Ok(Ok(plan)) => axum::Json(serde_json::json!({"ok": true, "reboot": plan})).into_response(),
        Ok(Err(err)) => axum::Json(serde_json::json!({"error": err})).into_response(),
        Err(err) => axum::Json(serde_json::json!({"error": err.to_string()})).into_response(),
    }
}

#[derive(Deserialize)]
struct AdbBody {
    enabled: bool,
}

async fn settings_adb(State(app): State<Arc<AppState>>, headers: HeaderMap, axum::Json(body): axum::Json<AdbBody>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    let root = app.data.clone();
    match tokio::task::spawn_blocking(move || crate::usb::set_enabled(&root, body.enabled)).await {
        Ok(Ok(())) => axum::Json(serde_json::json!({"ok": true})).into_response(),
        Ok(Err(err)) => axum::Json(serde_json::json!({"error": err})).into_response(),
        Err(err) => axum::Json(serde_json::json!({"error": err.to_string()})).into_response(),
    }
}

async fn settings_radio(State(app): State<Arc<AppState>>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    scheme_upload(app, headers, body, crate::settings::install_radio).await
}

async fn settings_imei(State(app): State<Arc<AppState>>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    scheme_upload(app, headers, body, crate::settings::install_imei).await
}

async fn scheme_upload(
    app: Arc<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
    install: fn(&std::path::Path, &[u8]) -> Result<String, String>,
) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    let root = app.data.clone();
    let bytes = body.to_vec();
    match tokio::task::spawn_blocking(move || install(&root, &bytes)).await {
        Ok(Ok(version)) => axum::Json(serde_json::json!({"ok": true, "version": version})).into_response(),
        Ok(Err(err)) => axum::Json(serde_json::json!({"error": err})).into_response(),
        Err(err) => axum::Json(serde_json::json!({"error": err.to_string()})).into_response(),
    }
}

async fn reboot_board(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(400));
        let _ = std::process::Command::new("systemctl").args(["reboot"]).spawn();
    });
    axum::Json(serde_json::json!({"ok": true})).into_response()
}

async fn wifi_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if require(&app, &headers).is_err() {
        return expired();
    }
    render(pages::WIFI, &[], &[])
}

async fn wifi_status(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    let root = app.data.clone();
    match tokio::task::spawn_blocking(move || crate::wifi::status(&root)).await {
        Ok(Ok(status)) => axum::Json(status).into_response(),
        Ok(Err(err)) => axum::Json(serde_json::json!({"error": err})).into_response(),
        Err(err) => axum::Json(serde_json::json!({"error": err.to_string()})).into_response(),
    }
}

async fn wifi_save(State(app): State<Arc<AppState>>, headers: HeaderMap, axum::Json(body): axum::Json<crate::wifi::ApForm>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    let root = app.data.clone();
    match tokio::task::spawn_blocking(move || crate::wifi::save(&root, &body)).await {
        Ok(Ok(())) => axum::Json(serde_json::json!({"ok": true})).into_response(),
        Ok(Err(err)) => axum::Json(serde_json::json!({"error": err})).into_response(),
        Err(err) => axum::Json(serde_json::json!({"error": err.to_string()})).into_response(),
    }
}

async fn wifi_restart(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    let root = app.data.clone();
    match tokio::task::spawn_blocking(move || crate::wifi::restart(&root)).await {
        Ok(Ok(())) => axum::Json(serde_json::json!({"ok": true})).into_response(),
        Ok(Err(err)) => axum::Json(serde_json::json!({"error": err})).into_response(),
        Err(err) => axum::Json(serde_json::json!({"error": err.to_string()})).into_response(),
    }
}

async fn wifi_client(State(app): State<Arc<AppState>>, headers: HeaderMap, axum::Json(body): axum::Json<crate::wifi::ClientAction>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    let root = app.data.clone();
    match tokio::task::spawn_blocking(move || crate::wifi::act(&root, &body)).await {
        Ok(Ok(())) => axum::Json(serde_json::json!({"ok": true})).into_response(),
        Ok(Err(err)) => axum::Json(serde_json::json!({"error": err})).into_response(),
        Err(err) => axum::Json(serde_json::json!({"error": err.to_string()})).into_response(),
    }
}

async fn kill_process(State(app): State<Arc<AppState>>, headers: HeaderMap, axum::Json(body): axum::Json<KillBody>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    match end_process(body.pid) {
        Ok(()) => axum::Json(serde_json::json!({"ok": true})).into_response(),
        Err(err) => (StatusCode::BAD_REQUEST, axum::Json(serde_json::json!({"error": err}))).into_response(),
    }
}

fn end_process(pid: i32) -> Result<(), String> {
    if pid <= 1 {
        return Err("error.proc.system".into());
    }
    // 面板自己的线程号也不行，结束其中一个线程等于结束面板。
    if pid == std::process::id() as i32 || std::path::Path::new(&format!("/proc/self/task/{pid}")).exists() {
        return Err("error.proc.self".into());
    }
    #[cfg(target_os = "linux")]
    {
        let rc = unsafe { libc::kill(pid, libc::SIGTERM) };
        if rc == 0 {
            Ok(())
        } else {
            Err(match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::ESRCH) => "error.proc.gone".into(),
                Some(libc::EPERM) => "error.proc.perm".into(),
                _ => "error.proc.fail".into(),
            })
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        Err("error.proc.device".into())
    }
}

async fn imei_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    if !crate::imei::can_write() { return redirect("/"); }
    render(pages::IMEI, &[], &[])
}

async fn menu(State(app): State<Arc<AppState>>) -> Response {
    let path = app.web.join("layuimini/api/init.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return ([(header::CONTENT_TYPE, "application/json")], text).into_response();
    };
    if !crate::imei::can_write() {
        if let Some(items) = value.get_mut("menuInfo").and_then(|item| item.as_array_mut()) {
            items.retain(|item| {
                item.get("href").and_then(|href| href.as_str()) != Some("/Home/Imei")
                    && item.get("title").and_then(|title| title.as_str()) != Some("nav.imei")
            });
        }
    }
    axum::Json(value).into_response()
}

fn imei_closed() -> Option<Response> {
    if crate::imei::can_write() {
        None
    } else {
        Some(axum::Json(serde_json::json!({"error": "error.imei.unsupported"})).into_response())
    }
}

#[derive(Deserialize)]
struct FreshQuery {
    fresh: Option<String>,
}

async fn imei_status(State(app): State<Arc<AppState>>, headers: HeaderMap, Query(query): Query<FreshQuery>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    if let Some(closed) = imei_closed() { return closed; }
    // “重新读取”要真的去问基带；平时用缓存，免得每次开页面都去打扰它。
    let fresh = query.fresh.as_deref() == Some("1");
    let current = tokio::task::spawn_blocking(move || {
        let cached = crate::imei::cached();
        if fresh || cached.is_empty() { crate::imei::read().unwrap_or(cached) } else { cached }
    }).await.unwrap_or_default();
    if !current.is_empty() {
        crate::imei::remember(&current);
    }
    let mut plan = crate::imei::load_plan(&app.data);
    if crate::imei::ensure_original(&mut plan, &current) {
        let _ = crate::imei::update_plan(&app.data, |plan| crate::imei::ensure_original(plan, &current));
    }
    axum::Json(serde_json::json!({
        "current": current,
        "original": plan.original,
        "reboot": plan.reboot,
        "enabled": plan.enabled,
        "every": plan.every,
        "unit": plan.unit,
        "mode": plan.mode,
        "list": plan.list,
        "cursor": plan.cursor,
        "next_unix": plan.next_unix,
        "history": plan.history,
        "uses": plan.uses,
    })).into_response()
}

#[derive(serde::Deserialize)]
struct ImeiBody {
    imei: String,
}

async fn imei_manual(State(app): State<Arc<AppState>>, headers: HeaderMap, axum::Json(body): axum::Json<ImeiBody>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    if let Some(closed) = imei_closed() { return closed; }
    let data = app.data.clone();
    let imei = body.imei.trim().to_string();
    match tokio::task::spawn_blocking(move || crate::imei::apply_change(&data, "manual", Some(imei))).await {
        Ok(Ok(value)) => axum::Json(serde_json::json!({"ok": true, "imei": value})).into_response(),
        Ok(Err(err)) => axum::Json(serde_json::json!({"error": err})).into_response(),
        Err(err) => axum::Json(serde_json::json!({"error": err.to_string()})).into_response(),
    }
}

#[derive(serde::Deserialize)]
struct ImeiPlanBody {
    enabled: bool,
    every: u32,
    unit: String,
    mode: String,
}

async fn imei_plan_save(State(app): State<Arc<AppState>>, headers: HeaderMap, axum::Json(body): axum::Json<ImeiPlanBody>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    if let Some(closed) = imei_closed() { return closed; }
    let unit = match body.unit.as_str() {
        "minute" | "hour" | "day" | "week" | "month" | "year" => body.unit,
        _ => return axum::Json(serde_json::json!({"error": "error.imei.unit"})).into_response(),
    };
    let mode = match body.mode.as_str() {
        "random" | "list" => body.mode,
        _ => return axum::Json(serde_json::json!({"error": "error.imei.mode"})).into_response(),
    };
    let saved = crate::imei::update_plan(&app.data, |plan| {
        plan.enabled = body.enabled;
        plan.every = body.every.clamp(1, 9999);
        plan.unit = unit;
        plan.mode = mode;
        plan.next_unix = if plan.enabled { crate::imei::now_unix() + crate::imei::plan_interval(plan) } else { 0 };
        plan.next_unix
    });
    match saved {
        Ok(next_unix) => axum::Json(serde_json::json!({"ok": true, "next_unix": next_unix})).into_response(),
        Err(err) => axum::Json(serde_json::json!({"error": err})).into_response(),
    }
}

#[derive(serde::Deserialize)]
struct ImeiListBody {
    text: String,
}

async fn imei_list_save(State(app): State<Arc<AppState>>, headers: HeaderMap, axum::Json(body): axum::Json<ImeiListBody>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    if let Some(closed) = imei_closed() { return closed; }
    let mut list = Vec::new();
    for line in body.text.lines() {
        let imei = line.trim();
        if imei.is_empty() {
            continue;
        }
        if let Err(err) = crate::imei::validate(imei) {
            return axum::Json(serde_json::json!({"error": err})).into_response();
        }
        if !list.iter().any(|item: &String| item == imei) {
            list.push(imei.to_string());
        }
    }
    if list.is_empty() {
        return axum::Json(serde_json::json!({"error": "error.imei.emptyList"})).into_response();
    }
    let count = list.len();
    let saved = crate::imei::update_plan(&app.data, |plan| {
        plan.list = list;
        plan.cursor = 0;
    });
    match saved {
        Ok(()) => axum::Json(serde_json::json!({"ok": true, "count": count})).into_response(),
        Err(err) => axum::Json(serde_json::json!({"error": err})).into_response(),
    }
}

#[derive(serde::Deserialize)]
struct RebootFlag {
    reboot: bool,
}

async fn imei_reboot_flag(State(app): State<Arc<AppState>>, headers: HeaderMap, axum::Json(body): axum::Json<RebootFlag>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    if let Some(closed) = imei_closed() { return closed; }
    match crate::imei::update_plan(&app.data, |plan| plan.reboot = body.reboot) {
        Ok(()) => axum::Json(serde_json::json!({"ok": true})).into_response(),
        Err(err) => axum::Json(serde_json::json!({"error": err})).into_response(),
    }
}

#[derive(serde::Deserialize)]
struct ImeiNowBody {
    mode: String,
}

async fn imei_now(State(app): State<Arc<AppState>>, headers: HeaderMap, axum::Json(body): axum::Json<ImeiNowBody>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    if let Some(closed) = imei_closed() { return closed; }
    let data = app.data.clone();
    let mode = body.mode;
    if mode != "list" && mode != "random" {
        return axum::Json(serde_json::json!({"error": "error.imei.mode"})).into_response();
    }
    let chosen = if mode == "list" {
        let plan = crate::imei::load_plan(&data);
        if plan.list.is_empty() {
            return axum::Json(serde_json::json!({"error": "error.imei.listEmpty"})).into_response();
        }
        Some(plan.list[plan.cursor % plan.list.len()].clone())
    } else {
        None
    };
    let label = if mode == "list" { "list" } else { "random" };
    match tokio::task::spawn_blocking(move || crate::imei::apply_change(&data, label, chosen)).await {
        Ok(Ok(value)) => {
            if mode == "list" {
                let _ = crate::imei::update_plan(&app.data, |plan| {
                    if !plan.list.is_empty() {
                        plan.cursor = (plan.cursor + 1) % plan.list.len();
                    }
                });
            }
            axum::Json(serde_json::json!({"ok": true, "imei": value})).into_response()
        }
        Ok(Err(err)) => axum::Json(serde_json::json!({"error": err})).into_response(),
        Err(err) => axum::Json(serde_json::json!({"error": err.to_string()})).into_response(),
    }
}

async fn metrics(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    // 刚采过就直接用：两次采样挨得太近，算出来的网速会是一个尖峰。
    let recent = app.latest.lock().unwrap_or_else(|err| err.into_inner()).as_ref().and_then(|(at, json)| {
        if at.elapsed() < std::time::Duration::from_millis(2500) { Some(json.clone()) } else { None }
    });
    if let Some(json) = recent {
        return ([(header::CONTENT_TYPE, "application/json")], json).into_response();
    }
    match tokio::task::spawn_blocking(crate::metrics::sample).await {
        Ok(Ok(metrics)) => {
            if let Ok(json) = serde_json::to_string(&metrics) {
                *app.latest.lock().unwrap_or_else(|err| err.into_inner()) = Some((std::time::Instant::now(), json));
            }
            axum::Json(metrics).into_response()
        }
        Ok(Err(err)) => (StatusCode::INTERNAL_SERVER_ERROR, axum::Json(serde_json::json!({"error": err}))).into_response(),
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, axum::Json(serde_json::json!({"error": err.to_string()}))).into_response(),
    }
}

async fn sent_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    render(pages::SENT, &[], &[])
}

async fn draft_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    render(pages::DRAFT, &[], &[])
}

async fn compose_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    render(pages::COMPOSE, &[("tel", ""), ("smstext", "")], &[])
}

async fn inbox_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    render(pages::INBOX, &[], &[])
}

async fn history_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    render(pages::HISTORY, &[], &[])
}

#[derive(Deserialize)]
struct TableQuery {
    page: Option<i64>,
    limit: Option<i64>,
    tel: Option<String>,
    text: Option<String>,
}

async fn sent_list(State(app): State<Arc<AppState>>, headers: HeaderMap, Query(query): Query<TableQuery>) -> Response {
    table(app, headers, "sent", query).await
}

async fn draft_list(State(app): State<Arc<AppState>>, headers: HeaderMap, Query(query): Query<TableQuery>) -> Response {
    table(app, headers, "draft", query).await
}

async fn inbox_list(State(app): State<Arc<AppState>>, headers: HeaderMap, Query(query): Query<TableQuery>) -> Response {
    table(app, headers, "received", query).await
}

async fn table(app: Arc<AppState>, headers: HeaderMap, kind: &'static str, query: TableQuery) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"code": 1, "msg": "error.session", "count": 0, "data": []})).into_response();
    }
    let tel = needle(query.tel);
    let text = needle(query.text);
    let page = query.page.unwrap_or(1).max(1) as usize;
    let limit = query.limit.unwrap_or(5).clamp(1, 100) as usize;
    let result = block_modem(Arc::clone(&app), move |modem| collect(modem, kind, tel, text)).await;
    match result {
        Ok(items) => {
            let count = items.len();
            let start = page.saturating_sub(1).saturating_mul(limit);
            let data: Vec<_> = items.into_iter().skip(start).take(limit).collect();
            axum::Json(serde_json::json!({"code": 0, "msg": "", "count": count, "data": data})).into_response()
        }
        Err(err) => axum::Json(serde_json::json!({"code": 1, "msg": err, "count": 0, "data": []})).into_response(),
    }
}

async fn history_list(State(app): State<Arc<AppState>>, headers: HeaderMap, Query(query): Query<TableQuery>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"code": 1, "msg": "error.session", "count": 0, "data": []})).into_response();
    }
    let tel = needle(query.tel);
    let text = needle(query.text);
    let page = query.page.unwrap_or(1).max(1) as usize;
    let limit = query.limit.unwrap_or(5).clamp(1, 100) as usize;
    let mut items: Vec<_> = app.store.lock().expect("配置锁").history.clone().into_iter().filter(|item| hit(&item.tel, &tel) && hit(&item.text, &text)).collect();
    items.reverse();
    let count = items.len();
    let start = page.saturating_sub(1).saturating_mul(limit);
    let data: Vec<_> = items.into_iter().skip(start).take(limit).collect();
    axum::Json(serde_json::json!({"code": 0, "msg": "", "count": count, "data": data})).into_response()
}

#[derive(Deserialize)]
struct ViewQuery {
    tel: Option<String>,
    smstext: Option<String>,
    id: Option<String>,
}

async fn view_sms(State(app): State<Arc<AppState>>, headers: HeaderMap, Query(query): Query<ViewQuery>) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    let tel = query.tel.unwrap_or_default();
    let text = query.smstext.unwrap_or_default();
    render(pages::VIEW, &[("tel", &tel), ("smstext", &text)], &[])
}

async fn edit_sms(State(app): State<Arc<AppState>>, headers: HeaderMap, Query(query): Query<ViewQuery>) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    let sid = query.id.unwrap_or_default();
    let tel = query.tel.unwrap_or_default();
    let text = query.smstext.unwrap_or_default();
    render(pages::EDIT, &[("sid", &sid), ("tel", &tel), ("smstext", &text)], &[])
}

#[derive(Deserialize)]
struct SmsForm {
    id: Option<String>,
    tel: String,
    text: String,
}

async fn edit_submit(State(app): State<Arc<AppState>>, headers: HeaderMap, Form(form): Form<SmsForm>) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    let sid = form.id.clone().unwrap_or_default();
    let tel = form.tel.clone();
    let text = form.text.clone();
    let id = sms_id(&sid);
    let result = block_modem(Arc::clone(&app), {
        let tel = tel.clone();
        let text = text.clone();
        move |modem| {
            // 先建新的再删旧的：新建失败时草稿还在。
            mmcli::create_sms(modem, &tel, &text)?;
            mmcli::delete_sms(modem, &id)
        }
    }).await;
    match result {
        Ok(()) => {
            let js = toast_page("error.sms.saved", 1, "var iframeIndex=parent.layer&&parent.layer.getFrameIndex(window.name);if(iframeIndex)parent.layer.close(iframeIndex);window.parent.location.reload();");
            render(pages::EDIT, &[("sid", &sid), ("tel", &tel), ("smstext", &text)], &[("js", &js)])
        }
        Err(err) => {
            let js = toast_page(&err, 2, "");
            render(pages::EDIT, &[("sid", &sid), ("tel", &tel), ("smstext", &text)], &[("js", &js)])
        }
    }
}

async fn compose_send(State(app): State<Arc<AppState>>, headers: HeaderMap, Form(form): Form<SmsForm>) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    let tel = form.tel.clone();
    let text = form.text.clone();
    let result = block_modem(Arc::clone(&app), move |modem| {
        let sid = mmcli::create_sms(modem, &tel, &text)?;
        mmcli::send_sms(&sid)
    }).await;
    match result {
        Ok(()) => redirect("/Home/SendingSms"),
        Err(err) => {
            // 失败时把号码和正文留在表单里，不让用户重打一遍。
            let js = toast_page(&err, 2, "");
            render(pages::COMPOSE, &[("tel", &form.tel), ("smstext", &form.text)], &[("js", &js)])
        }
    }
}

async fn compose_draft(State(app): State<Arc<AppState>>, headers: HeaderMap, Form(form): Form<SmsForm>) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    let tel = form.tel.clone();
    let text = form.text.clone();
    let result = block_modem(Arc::clone(&app), move |modem| mmcli::create_sms(modem, &tel, &text).map(|_| ())).await;
    match result {
        Ok(()) => redirect("/Home/SendingSms"),
        Err(err) => {
            let js = toast_page(&err, 2, "");
            render(pages::COMPOSE, &[("tel", &form.tel), ("smstext", &form.text)], &[("js", &js)])
        }
    }
}

#[derive(Deserialize)]
struct IdQuery {
    id: String,
    from: Option<String>,
}

async fn delete_sms(State(app): State<Arc<AppState>>, headers: HeaderMap, Query(query): Query<IdQuery>) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    let id = sms_id(&query.id);
    let back = back_path(query.from.as_deref().unwrap_or("Receivesms"));
    let result = block_modem(Arc::clone(&app), move |modem| mmcli::delete_sms(modem, &id)).await;
    match result {
        Ok(()) => redirect(&back),
        Err(err) => script_go(&err, &back),
    }
}

async fn send_draft(State(app): State<Arc<AppState>>, headers: HeaderMap, Query(query): Query<IdQuery>) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    let id = sms_id(&query.id);
    let result = block_modem(Arc::clone(&app), move |_modem| mmcli::send_sms(&id)).await;
    match result {
        Ok(()) => redirect("/Home/Tempdsms"),
        Err(err) => script_go(&err, "/Home/Tempdsms"),
    }
}

async fn delete_history(State(app): State<Arc<AppState>>, headers: HeaderMap, Query(query): Query<IdQuery>) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    match app.store.lock().expect("配置锁").delete_history(&query.id) {
        Ok(()) => redirect("/Home/ReceivesmsHistory"),
        Err(err) => script_go(&err, "/Home/ReceivesmsHistory"),
    }
}

fn switch_values(enabled: bool) -> (&'static str, &'static str) {
    if enabled { ("checked", "true") } else { ("", "false") }
}

async fn email_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    let email = app.store.lock().expect("配置锁").settings.email.clone();
    email_view(email)
}

fn email_view(email: EmailForward) -> Response {
    let (status, kg) = switch_values(email.enabled);
    let port = email.smtp_port.to_string();
    render(pages::EMAIL, &[
        ("status", status), ("kg", kg), ("smtp", &email.smtp_host), ("smtpPort", &port),
        ("key", &email.secret), ("sendEmial", &email.from), ("reciveEmial", &email.to),
    ], &[])
}

#[derive(Deserialize)]
struct EmailForm {
    kg: Option<String>,
    smtp: String,
    smtpport: String,
    key: String,
    #[serde(rename = "sendEmial")]
    send_emial: String,
    #[serde(rename = "reciveEmial")]
    recive_emial: String,
}

async fn email_save(State(app): State<Arc<AppState>>, headers: HeaderMap, Form(form): Form<EmailForm>) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    let port = form.smtpport.trim().parse::<u16>().unwrap_or(587);
    let email = EmailForward {
        enabled: form.kg.as_deref() != Some("false"),
        smtp_host: form.smtp.trim().to_string(),
        smtp_port: if port == 0 { 587 } else { port },
        account: form.send_emial.trim().to_string(),
        secret: form.key,
        from: form.send_emial.trim().to_string(),
        to: form.recive_emial.trim().to_string(),
    };
    let mut store = app.store.lock().expect("配置锁");
    store.settings.email = email.clone();
    if let Err(err) = store.save_settings() {
        return script_go(&err, "/Home/Emailfoward");
    }
    email_view(email)
}

async fn wechat_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    wechat_view(app.store.lock().expect("配置锁").settings.wechat.clone())
}

fn wechat_view(wechat: WechatForward) -> Response {
    let (status, kg) = switch_values(wechat.enabled);
    render(pages::WECHAT, &[
        ("status", status), ("kg", kg), ("qyid", &wechat.corp_id), ("apid", &wechat.agent_id), ("ApplicationSecret", &wechat.secret),
    ], &[])
}

#[derive(Deserialize)]
struct WechatForm {
    kg: Option<String>,
    qyid: String,
    apid: String,
    #[serde(rename = "ApplicationSecret")]
    secret: String,
}

async fn wechat_save(State(app): State<Arc<AppState>>, headers: HeaderMap, Form(form): Form<WechatForm>) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    let wechat = WechatForward {
        enabled: form.kg.as_deref() != Some("false"),
        corp_id: form.qyid.trim().to_string(),
        agent_id: form.apid.trim().to_string(),
        secret: form.secret,
    };
    let mut store = app.store.lock().expect("配置锁");
    store.settings.wechat = wechat.clone();
    if let Err(err) = store.save_settings() {
        return script_go(&err, "/Home/Wechatfoward");
    }
    wechat_view(wechat)
}

async fn pushplus_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    pushplus_view(app.store.lock().expect("配置锁").settings.pushplus.clone())
}

fn pushplus_view(push: PushPlusForward) -> Response {
    let (status, kg) = switch_values(push.enabled);
    render(pages::PUSHPLUS, &[("status", status), ("kg", kg), ("pptoken", &push.token)], &[])
}

#[derive(Deserialize)]
struct PushForm {
    kg: Option<String>,
    pptoken: String,
}

async fn pushplus_save(State(app): State<Arc<AppState>>, headers: HeaderMap, Form(form): Form<PushForm>) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    let push = PushPlusForward { enabled: form.kg.as_deref() != Some("false"), token: form.pptoken.trim().to_string() };
    let mut store = app.store.lock().expect("配置锁");
    store.settings.pushplus = push.clone();
    if let Err(err) = store.save_settings() {
        return script_go(&err, "/Home/PushPlusfoward");
    }
    pushplus_view(push)
}

async fn telegram_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    telegram_view(app.store.lock().expect("配置锁").settings.telegram.clone())
}

fn telegram_view(item: TelegramForward) -> Response {
    let (status, kg) = switch_values(item.enabled);
    render(pages::TELEGRAM, &[("status", status), ("kg", kg), ("tgbToken", &item.token), ("tgbChatID", &item.chat_id)], &[])
}

#[derive(Deserialize)]
struct TelegramForm {
    kg: Option<String>,
    tgbtoken: String,
    tgbchatid: String,
}

async fn telegram_save(State(app): State<Arc<AppState>>, headers: HeaderMap, Form(form): Form<TelegramForm>) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    let item = TelegramForward { enabled: form.kg.as_deref() != Some("false"), token: form.tgbtoken.trim().to_string(), chat_id: form.tgbchatid.trim().to_string() };
    let mut store = app.store.lock().expect("配置锁");
    store.settings.telegram = item.clone();
    if let Err(err) = store.save_settings() {
        return script_go(&err, "/Home/TGBotfoward");
    }
    telegram_view(item)
}

async fn dingtalk_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    dingtalk_view(app.store.lock().expect("配置锁").settings.dingtalk.clone())
}

fn dingtalk_view(item: DingTalkForward) -> Response {
    let (status, kg) = switch_values(item.enabled);
    render(pages::DINGTALK, &[("status", status), ("kg", kg), ("ddbAccToken", &item.token), ("ddbSecret", &item.secret)], &[])
}

#[derive(Deserialize)]
struct DingForm {
    kg: Option<String>,
    #[serde(rename = "ddbAcctoken")]
    token: String,
    #[serde(rename = "ddbSecret")]
    secret: String,
}

async fn dingtalk_save(State(app): State<Arc<AppState>>, headers: HeaderMap, Form(form): Form<DingForm>) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    let item = DingTalkForward { enabled: form.kg.as_deref() != Some("false"), token: form.token.trim().to_string(), secret: form.secret.trim().to_string() };
    let mut store = app.store.lock().expect("配置锁");
    store.settings.dingtalk = item.clone();
    if let Err(err) = store.save_settings() {
        return script_go(&err, "/Home/DDBotfoward");
    }
    dingtalk_view(item)
}

#[derive(Deserialize)]
struct LangBody {
    lang: String,
}

async fn language_save(State(app): State<Arc<AppState>>, headers: HeaderMap, axum::Json(body): axum::Json<LangBody>) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return axum::Json(serde_json::json!({"error": "error.session"})).into_response();
    }
    if !matches!(body.lang.as_str(), "en" | "zh-CN" | "zh-TW" | "kk") {
        return axum::Json(serde_json::json!({"ok": false})).into_response();
    }
    let _ = crate::store::write_atomic(&app.data.join("language"), body.lang.as_bytes());
    axum::Json(serde_json::json!({"ok": true})).into_response()
}

async fn password_page(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if require(&app, &headers).is_err() { return expired(); }
    render(pages::PASSWORD, &[], &[])
}

#[derive(Deserialize)]
struct PasswordForm {
    oapwd: String,
    napwd: String,
    againnapwd: String,
}

async fn password_save(State(app): State<Arc<AppState>>, headers: HeaderMap, Form(form): Form<PasswordForm>) -> Response {
    let Some(username) = http::current_user(&app, &headers) else { return expired(); };
    let js = if form.oapwd.trim().is_empty() || form.napwd.trim().is_empty() || form.againnapwd.trim().is_empty() {
        toast_page("error.password.empty", 2, "")
    } else if form.napwd != form.againnapwd {
        toast_page("error.password.mismatch", 2, "")
    } else if !app.store.lock().expect("配置锁").check_password(&username, form.oapwd.trim()) {
        toast_page("error.password.old", 2, "")
    } else {
        match app.store.lock().expect("配置锁").set_password(form.napwd.trim()) {
            Ok(()) => {
                http::clear_other_sessions(&app, &headers);
                toast_page("error.password.saved", 1, "window.parent.location.replace('/Home/LoginOut');")
            }
            Err(err) => {
                let js = toast_page(&err, 2, "");
                return render(pages::PASSWORD, &[], &[("js", &js)]);
            }
        }
    };
    render(pages::PASSWORD, &[], &[("js", &js)])
}

fn count_sms(modem: u32) -> Result<(usize, usize, usize, usize), String> {
    let listed = mmcli::list_sms(modem)?;
    let mut sent = 0;
    let mut draft = 0;
    let mut received = 0;
    for (_, state) in listed {
        match mmcli::category(&state) {
            Some("sent") => sent += 1,
            Some("draft") => draft += 1,
            Some("received") => received += 1,
            _ => {}
        }
    }
    Ok((sent + draft + received, sent, draft, received))
}

fn collect(modem: u32, kind: &str, tel: Option<String>, text: Option<String>) -> Result<Vec<Sms>, String> {
    let listed = mmcli::list_sms(modem)?;
    let mut items = Vec::new();
    for (sid, state) in listed {
        if mmcli::category(&state) != Some(kind) {
            continue;
        }
        let sms = mmcli::read_sms(modem, &sid)?;
        if hit(&sms.tel, &tel) && hit(&sms.text, &text) {
            items.push(sms);
        }
    }
    items.sort_by(|left, right| sms_number(&right.sid).cmp(&sms_number(&left.sid)));
    Ok(items)
}

fn needle(value: Option<String>) -> Option<String> {
    let text = value.unwrap_or_default();
    let text = text.trim();
    if text.is_empty() || text == "_-" { None } else { Some(text.to_string()) }
}

fn hit(hay: &str, needle: &Option<String>) -> bool {
    match needle {
        None => true,
        Some(part) => hay.to_lowercase().contains(&part.to_lowercase()),
    }
}

fn sms_number(sid: &str) -> u64 {
    sid.chars().filter(|ch| ch.is_ascii_digit()).collect::<String>().parse().unwrap_or(0)
}

fn sms_id(raw: &str) -> String {
    let tail = raw.rsplit('/').next().unwrap_or(raw);
    tail.chars().filter(|ch| ch.is_ascii_digit()).collect()
}

fn back_path(from: &str) -> String {
    match from {
        "Sendedsms" | "Tempdsms" | "Receivesms" | "ReceivesmsHistory" | "SendingSms" => format!("/Home/{from}"),
        _ => "/Home/Receivesms".into(),
    }
}

pub(crate) async fn block_modem<T: Send + 'static>(app: Arc<AppState>, job: impl FnOnce(u32) -> Result<T, String> + Send + 'static) -> Result<T, String> {
    let fixed = app.modem;
    let gate = Arc::clone(&app.modem_lock);
    match tokio::task::spawn_blocking(move || {
        let _busy = gate.lock().unwrap_or_else(|err| err.into_inner());
        // 猫的编号会变，每次都重新找，不能用启动时记下的那个。
        let modem = mmcli::active_modem().unwrap_or(fixed);
        job(modem)
    }).await {
        Ok(result) => result,
        Err(err) => Err(err.to_string()),
    }
}
