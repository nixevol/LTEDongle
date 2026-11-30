use crate::store::Store;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;
use std::collections::HashMap;
use std::convert::Infallible;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use tower_http::services::ServeDir;

/// 登录后多久没有操作就要重新登录。
const SESSION_IDLE: Duration = Duration::from_secs(12 * 3600);
const SESSION_MAX: usize = 32;
/// 同一个地址连续输错这么多次后，要等一会儿才能再试。
const LOGIN_TRIES: u32 = 5;
const LOGIN_WAIT: Duration = Duration::from_secs(60);

struct Session {
    user: String,
    seen: Instant,
}

pub struct AppState {
    pub store: Mutex<Store>,
    pub modem_lock: Arc<Mutex<()>>,
    pub modem: u32,
    sessions: Mutex<HashMap<String, Session>>,
    fails: Mutex<HashMap<IpAddr, (u32, Instant)>>,
    /// 最近一次性能采样的结果，首页直接取它，不用为一次打开页面再采一遍。
    pub latest: Mutex<Option<(Instant, String)>>,
    pub events: broadcast::Sender<Push>,
    pub data: PathBuf,
    pub web: PathBuf,
    /// ttyd 只听这个本机地址。测试可以换成自己的模拟端口。
    pub ttyd: std::net::SocketAddr,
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
            fails: Mutex::new(HashMap::new()),
            latest: Mutex::new(None),
            events,
            web,
            data,
            ttyd: crate::terminal::listen_addr(),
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
        .merge(crate::api_sms::routes())
        .merge(crate::api_wifi::routes())
        .merge(crate::api_cell::routes())
        .merge(crate::api_system::routes())
        .merge(crate::terminal::routes())
        .route("/events", get(events))
        .nest_service("/layuimini", ServeDir::new(web.join("layuimini")))
        .nest_service("/moban2", ServeDir::new(web.join("moban2")))
        .nest_service("/i18n", ServeDir::new(web.join("i18n")))
        .with_state(state)
}

pub fn issue_session(app: &AppState, username: &str) -> String {
    let token = random_token(app.session_seq.fetch_add(1, Ordering::Relaxed));
    let mut sessions = app.sessions.lock().unwrap_or_else(|err| err.into_inner());
    let now = Instant::now();
    sessions.retain(|_, item| now.duration_since(item.seen) < SESSION_IDLE);
    while sessions.len() >= SESSION_MAX {
        let Some(oldest) = sessions.iter().min_by_key(|(_, item)| item.seen).map(|(key, _)| key.clone()) else { break };
        sessions.remove(&oldest);
    }
    sessions.insert(token.clone(), Session { user: username.to_string(), seen: now });
    token
}

pub fn clear_session(app: &AppState, headers: &HeaderMap) {
    if let Some(token) = session_token(headers) {
        app.sessions.lock().unwrap_or_else(|err| err.into_inner()).remove(&token);
    }
}

/// 改了密码以后，别的浏览器上的登录都作废。
pub fn clear_other_sessions(app: &AppState, headers: &HeaderMap) {
    let keep = session_token(headers).unwrap_or_default();
    app.sessions.lock().unwrap_or_else(|err| err.into_inner()).retain(|token, _| token == &keep);
}

/// 当前这次登录改了用户名。会话里的名字一起改，其它登录作废。
pub fn rename_session(app: &AppState, headers: &HeaderMap, username: &str) {
    let keep = session_token(headers).unwrap_or_default();
    let mut sessions = app.sessions.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(item) = sessions.get_mut(&keep) {
        item.user = username.trim().to_string();
        item.seen = Instant::now();
    }
    sessions.retain(|token, _| token == &keep);
}

/// 所有登录都作废（改用户名、恢复配置、恢复出厂之后用）。
pub fn clear_all_sessions(app: &AppState) {
    app.sessions.lock().unwrap_or_else(|err| err.into_inner()).clear();
}

/// 还要等多少秒才能再试登录。0 表示现在可以试。
pub fn login_wait(app: &AppState, from: IpAddr) -> u64 {
    let fails = app.fails.lock().unwrap_or_else(|err| err.into_inner());
    match fails.get(&from) {
        Some((count, last)) if *count >= LOGIN_TRIES => LOGIN_WAIT.saturating_sub(last.elapsed()).as_secs(),
        _ => 0,
    }
}

pub fn login_failed(app: &AppState, from: IpAddr) {
    let mut fails = app.fails.lock().unwrap_or_else(|err| err.into_inner());
    if fails.len() > 256 {
        fails.retain(|_, item| item.1.elapsed() < LOGIN_WAIT);
    }
    let entry = fails.entry(from).or_insert((0, Instant::now()));
    if entry.0 >= LOGIN_TRIES || entry.1.elapsed() > Duration::from_secs(600) {
        entry.0 = 0;
    }
    entry.0 += 1;
    entry.1 = Instant::now();
}

pub fn login_passed(app: &AppState, from: IpAddr) {
    app.fails.lock().unwrap_or_else(|err| err.into_inner()).remove(&from);
}

/// 登录令牌必须猜不到：同一个热点下的人都能访问这个页面。
fn random_token(seq: u64) -> String {
    use sha2::{Digest, Sha256};
    let mut seed = [0u8; 32];
    let filled = std::fs::File::open("/dev/urandom")
        .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut seed))
        .is_ok();
    let mut hasher = Sha256::new();
    hasher.update(seed);
    if !filled {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|item| item.as_nanos()).unwrap_or(0);
        hasher.update(nanos.to_le_bytes());
        hasher.update(std::process::id().to_le_bytes());
        hasher.update((&seed as *const _ as usize).to_le_bytes());
        hasher.update(format!("{:?}", Instant::now()).as_bytes());
    }
    hasher.update(seq.to_le_bytes());
    format!("{:x}", hasher.finalize())
}

pub fn cookie_set(token: &str) -> String {
    format!("mifipanel={token}; HttpOnly; SameSite=Lax; Path=/")
}

pub fn cookie_clear() -> String {
    "mifipanel=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0".into()
}

pub fn current_user(app: &AppState, headers: &HeaderMap) -> Option<String> {
    let token = session_token(headers)?;
    let mut sessions = app.sessions.lock().unwrap_or_else(|err| err.into_inner());
    let now = Instant::now();
    let alive = sessions.get(&token).map(|item| now.duration_since(item.seen) < SESSION_IDLE)?;
    if !alive {
        sessions.remove(&token);
        return None;
    }
    let item = sessions.get_mut(&token)?;
    item.seen = now;
    Some(item.user.clone())
}

/// 只看登录还在不在，不算作一次操作。
fn session_alive(app: &AppState, token: &str) -> bool {
    let sessions = app.sessions.lock().unwrap_or_else(|err| err.into_inner());
    sessions.get(token).map(|item| item.seen.elapsed() < SESSION_IDLE).unwrap_or(false)
}

fn session_token(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::COOKIE)?.to_str().ok()?;
    value.split(';').find_map(|part| part.trim().strip_prefix("mifipanel=").map(|token| token.to_string()))
}

async fn events(State(app): State<Arc<AppState>>, headers: HeaderMap) -> impl IntoResponse {
    if current_user(&app, &headers).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let token = session_token(&headers).unwrap_or_default();
    let state = (app.events.subscribe(), Arc::clone(&app), token);
    let stream = futures_util::stream::unfold(state, |(mut rx, app, token)| async move {
        loop {
            let event = match rx.recv().await {
                Ok(Push::Reload) => Event::default().event("reload").data("1"),
                Ok(Push::Metrics(json)) => Event::default().event("metrics").data(json),
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            };
            // 退出登录或登录过期后，已经开着的页面不能再继续收数据（里面有 IMEI 和本机号码）。
            if !session_alive(&app, &token) {
                return None;
            }
            return Some((Ok::<Event, Infallible>(event), (rx, app, token)));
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
        tokio::spawn(async move {
            axum::serve(listener, router(app, web).into_make_service_with_connect_info::<std::net::SocketAddr>()).await.ok();
        });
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

    #[test]
    fn tokens_differ_and_wrong_passwords_lock_the_address() {
        let root = std::env::temp_dir().join(format!("mifipanel-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = crate::store::Store::open(root.clone()).unwrap();
        let app = AppState::new(store, 0, PathBuf::from("web"), PathBuf::from("data"));
        let first = issue_session(&app, "admin");
        let second = issue_session(&app, "admin");
        assert_eq!(first.len(), 64);
        assert_ne!(first, second);
        let from: IpAddr = "192.168.8.20".parse().unwrap();
        let other: IpAddr = "192.168.8.21".parse().unwrap();
        for _ in 0..LOGIN_TRIES {
            assert_eq!(login_wait(&app, from), 0);
            login_failed(&app, from);
        }
        assert!(login_wait(&app, from) > 0);
        assert_eq!(login_wait(&app, other), 0);
        login_passed(&app, from);
        assert_eq!(login_wait(&app, from), 0);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rename_keeps_this_login_and_drops_the_others() {
        let root = std::env::temp_dir().join(format!("mifipanel-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = crate::store::Store::open(root.clone()).unwrap();
        let app = AppState::new(store, 0, PathBuf::from("web"), root.clone());
        let first = issue_session(&app, "admin");
        let second = issue_session(&app, "admin");
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, format!("mifipanel={first}").parse().unwrap());
        rename_session(&app, &headers, "ops");
        assert_eq!(current_user(&app, &headers).as_deref(), Some("ops"));
        let mut other = HeaderMap::new();
        other.insert(header::COOKIE, format!("mifipanel={second}").parse().unwrap());
        assert!(current_user(&app, &other).is_none());
        let _ = std::fs::remove_dir_all(root);
    }
}
