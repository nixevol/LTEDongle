use crate::store::Store;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;
use std::collections::HashMap;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;
use tower_http::services::ServeDir;

pub struct AppState {
    pub store: Mutex<Store>,
    pub modem_lock: Arc<Mutex<()>>,
    pub modem: u32,
    pub sessions: Mutex<HashMap<String, String>>,
    pub events: broadcast::Sender<Push>,
    pub data: PathBuf,
    pub web: PathBuf,
    session_seq: AtomicU64,
}

impl AppState {
    pub fn new(store: Store, modem: u32, web: PathBuf, data: PathBuf) -> Self {
        let (events, _) = broadcast::channel(32);
        Self {
            store: Mutex::new(store),
            modem_lock: Arc::new(Mutex::new(())),
            modem,
            sessions: Mutex::new(HashMap::new()),
            events,
            web,
            data,
            session_seq: AtomicU64::new(1),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Push {
    Reload,
    Metrics(String),
}

pub fn router(state: Arc<AppState>, web: PathBuf) -> Router {
    crate::classic::routes()
        .route("/events", get(events))
        .nest_service("/layuimini", ServeDir::new(web.join("layuimini")))
        .nest_service("/moban2", ServeDir::new(web.join("moban2")))
        .nest_service("/i18n", ServeDir::new(web.join("i18n")))
        .with_state(state)
}

pub fn issue_session(app: &AppState, username: &str) -> String {
    let token = format!("{:x}{:x}", app.session_seq.fetch_add(1, Ordering::Relaxed), std::process::id());
    app.sessions.lock().expect("会话锁").insert(token.clone(), username.to_string());
    token
}

pub fn clear_session(app: &AppState, headers: &HeaderMap) {
    if let Some(token) = session_token(headers) {
        app.sessions.lock().expect("会话锁").remove(&token);
    }
}

pub fn cookie_set(token: &str) -> String {
    format!("mifipanel={token}; HttpOnly; SameSite=Lax; Path=/")
}

pub fn cookie_clear() -> String {
    "mifipanel=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0".into()
}

pub fn current_user(app: &AppState, headers: &HeaderMap) -> Option<String> {
    let token = session_token(headers)?;
    app.sessions.lock().expect("会话锁").get(&token).cloned()
}

fn session_token(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::COOKIE)?.to_str().ok()?;
    value.split(';').find_map(|part| part.trim().strip_prefix("mifipanel=").map(|token| token.to_string()))
}

async fn events(State(app): State<Arc<AppState>>, headers: HeaderMap) -> impl IntoResponse {
    if current_user(&app, &headers).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let stream = futures_util::stream::unfold(app.events.subscribe(), |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(Push::Reload) => return Some((Ok::<Event, Infallible>(Event::default().event("reload").data("1")), rx)),
                Ok(Push::Metrics(json)) => return Some((Ok::<Event, Infallible>(Event::default().event("metrics").data(json)), rx)),
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(20))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exchange(url: &str, body: &str) -> (u16, String, String) {
        for _ in 0..40 {
            let agent = ureq::AgentBuilder::new().redirects(0).build();
            match agent.post(url).set("content-type", "application/x-www-form-urlencoded").send_string(body) {
                Ok(response) => {
                    let status = response.status();
                    let cookie = response.header("set-cookie").unwrap_or("").to_string();
                    let text = response.into_string().unwrap_or_default();
                    return (status, cookie, text);
                }
                Err(ureq::Error::Status(status, response)) => {
                    let cookie = response.header("set-cookie").unwrap_or("").to_string();
                    let text = response.into_string().unwrap_or_default();
                    return (status, cookie, text);
                }
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
        (0, String::new(), String::new())
    }

    #[tokio::test]
    async fn login_sets_session() {
        let root = std::env::temp_dir().join(format!(
            "mifipanel-http-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let store = crate::store::Store::open(root.clone()).unwrap();
        let web = PathBuf::from("web");
        let app = Arc::new(AppState::new(store, 0, web.clone(), PathBuf::from("data")));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router(app, web)).await.ok(); });
        let login = format!("http://{addr}/login");
        let home = format!("http://{addr}/");
        let (denied, _, denied_body) = tokio::task::spawn_blocking({
            let login = login.clone();
            move || exchange(&login, "uname=admin&upassword=wrong")
        }).await.unwrap();
        assert_eq!(denied, 200);
        assert!(denied_body.contains("error.login.bad"));
        let (ok, cookie, _) = tokio::task::spawn_blocking({
            let login = login.clone();
            move || exchange(&login, "uname=admin&upassword=admin")
        }).await.unwrap();
        assert_eq!(ok, 303);
        let token = cookie.split(';').next().unwrap().to_string();
        assert!(token.starts_with("mifipanel="));
        let page = tokio::task::spawn_blocking({
            let token = token.clone();
            move || ureq::get(&home).set("cookie", &token).call().unwrap().into_string().unwrap()
        }).await.unwrap();
        assert!(page.contains("MiFiPanel"));
        let _ = std::fs::remove_dir_all(root);
    }
}
