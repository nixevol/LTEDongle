//! 网页终端。设备上跑官方 ttyd 1.7.7，只听 127.0.0.1，不对外开端口。
//! 浏览器仍然只访问面板自己的 80 端口，登录之后才能看到 /tty/。
//! ttyd 负责真正的终端，这里只做登录检查和字节转发。

use crate::classic;
use crate::http::{self, AppState};
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use axum::Router;
use hyper_util::rt::TokioIo;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const MAX_BODY: usize = 4 * 1024 * 1024;

pub fn listen_addr() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 7681))
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/tty", get(slash))
        .route("/tty/", any(proxy))
        .route("/tty/*path", any(proxy))
}

pub fn start() {
    #[cfg(unix)]
    {
        tokio::spawn(supervise());
    }
}

#[cfg(unix)]
async fn supervise() {
    let mut missing_logged = false;
    loop {
        // 离线包里有 ttyd，但系统路径上没有时，先装到 /usr/local/bin。
        install_bundled_ttyd();
        let Some(bin) = ttyd_path() else {
            if !missing_logged {
                eprintln!("没有找到终端程序 ttyd，网页终端先不启动");
                missing_logged = true;
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
            continue;
        };
        missing_logged = false;
        // 离线包跟着面板拷过来时往往没有执行权限。启动前补上，避免只更新面板后终端起不来。
        ensure_exec(&bin);
        let port = listen_addr().port().to_string();
        let iface = listen_addr().ip().to_string();
        // 最多四个终端。页面反复重连时，不会无限制地拉起 root shell。
        let mut command = std::process::Command::new(&bin);
        command
            .args([
                "--interface",
                &iface,
                "--port",
                &port,
                "--base-path",
                "/tty",
                "--writable",
                "--max-clients",
                "4",
                "--client-option",
                "disableLeaveAlert=true",
                "--cwd",
                "/",
                shell(),
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::inherit());
        match command.spawn() {
            Ok(mut child) => {
                let status = tokio::task::spawn_blocking(move || child.wait()).await;
                eprintln!("终端程序退出了：{status:?}");
            }
            Err(err) => eprintln!("终端程序启动失败：{err}"),
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

#[cfg(unix)]
fn shell() -> &'static str {
    if std::path::Path::new("/bin/bash").is_file() {
        "/bin/bash"
    } else {
        "/bin/sh"
    }
}

#[cfg(unix)]
fn ensure_exec(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
}

#[cfg(unix)]
fn install_bundled_ttyd() {
    if std::path::Path::new("/usr/local/bin/ttyd").is_file() || std::path::Path::new("/usr/bin/ttyd").is_file() {
        return;
    }
    let source = std::path::Path::new("/usr/local/share/mifipanel/offline/ttyd");
    if !source.is_file() {
        return;
    }
    let dest = std::path::Path::new("/usr/local/bin/ttyd");
    if std::fs::copy(source, dest).is_ok() {
        ensure_exec(dest);
        eprintln!("已从离线包安装 ttyd");
    }
}

fn ttyd_path() -> Option<PathBuf> {
    ttyd_candidates().into_iter().find(|path| path.is_file())
}

fn ttyd_candidates() -> Vec<PathBuf> {
    let mut candidates = vec![
        PathBuf::from("/usr/local/bin/ttyd"),
        PathBuf::from("/usr/bin/ttyd"),
        PathBuf::from("/usr/local/share/mifipanel/offline/ttyd"),
    ];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("ttyd"));
            candidates.push(dir.join("offline").join("ttyd"));
        }
    }
    candidates
}

fn ttyd_installed() -> bool {
    ttyd_path().is_some()
}

async fn slash(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if http::current_user(&app, &headers).is_none() {
        return classic::expired();
    }
    classic::redirect("/tty/")
}

async fn proxy(State(app): State<Arc<AppState>>, req: Request) -> Response {
    serve(&app, req).await
}

async fn serve(app: &AppState, mut req: Request) -> Response {
    let target = req.uri().path_and_query().map(|item| item.as_str().to_string()).unwrap_or_else(|| "/".into());
    let path = req.uri().path().to_string();
    if !safe_path(&path) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let websocket = wants_upgrade(&req);
    if http::current_user(app, req.headers()).is_none() {
        return if websocket { StatusCode::UNAUTHORIZED.into_response() } else { classic::expired() };
    }
    if req.method() != Method::GET {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let pending = if websocket { Some(hyper::upgrade::on(&mut req)) } else { None };
    let bytes = encode_request(&req, &target, websocket);
    let connect = tokio::time::timeout(Duration::from_secs(2), TcpStream::connect(app.ttyd)).await;
    let mut stream = match connect {
        Ok(Ok(stream)) => stream,
        _ => return unavailable(),
    };
    let _ = stream.set_nodelay(true);
    if tokio::time::timeout(Duration::from_secs(2), stream.write_all(&bytes)).await.ok().and_then(Result::ok).is_none() {
        return unavailable();
    }
    let (head, leftover) = match read_head(&mut stream).await {
        Ok(value) => value,
        Err(()) => return unavailable(),
    };
    if head.status == 101 {
        let Some(pending) = pending else {
            return unavailable();
        };
        tokio::spawn(bridge(stream, pending, leftover));
        return upstream_response(&head, Vec::new());
    }
    let body = match read_body(&mut stream, &head, leftover).await {
        Ok(body) => body,
        Err(()) => return unavailable(),
    };
    upstream_response(&head, body)
}

fn wants_upgrade(req: &Request) -> bool {
    req.headers()
        .get(header::UPGRADE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
}

fn safe_path(path: &str) -> bool {
    (path == "/tty" || path.starts_with("/tty/"))
        && !path.contains('\\')
        && !path.contains('\0')
        && !path.split('/').any(|part| part == "..")
}

/// 登录 cookie 不到 ttyd 那里去。ttyd 只听本机，真正的门槛是面板这次登录。
fn encode_request(req: &Request, target: &str, websocket: bool) -> Vec<u8> {
    let mut out = format!("GET {target} HTTP/1.1\r\n").into_bytes();
    let mut wrote_host = false;
    for (name, value) in req.headers() {
        if !forward_request_header(name.as_str(), websocket) {
            continue;
        }
        let bytes = value.as_bytes();
        if bytes.contains(&b'\r') || bytes.contains(&b'\n') {
            continue;
        }
        if name.as_str().eq_ignore_ascii_case("host") {
            wrote_host = true;
        }
        out.extend_from_slice(name.as_str().as_bytes());
        out.extend_from_slice(b": ");
        out.extend_from_slice(bytes);
        out.extend_from_slice(b"\r\n");
    }
    if !wrote_host {
        out.extend_from_slice(b"host: 127.0.0.1\r\n");
    }
    if websocket {
        out.extend_from_slice(b"connection: Upgrade\r\nupgrade: websocket\r\n");
    } else {
        // 不要压缩，也不要分块。读完这一份响应就关掉，后面好按长度收干净。
        out.extend_from_slice(b"connection: close\r\n");
    }
    out.extend_from_slice(b"\r\n");
    out
}

fn forward_request_header(name: &str, websocket: bool) -> bool {
    let name = name.to_ascii_lowercase();
    if matches!(
        name.as_str(),
        "cookie"
            | "authorization"
            | "proxy-authorization"
            | "connection"
            | "keep-alive"
            | "transfer-encoding"
            | "te"
            | "trailer"
            | "proxy-connection"
            | "content-length"
            | "accept-encoding"
            | "upgrade"
    ) {
        return false;
    }
    websocket || !name.starts_with("sec-websocket-")
}

struct UpstreamHead {
    status: u16,
    headers: Vec<(String, String)>,
    chunked: bool,
    length: Option<usize>,
}

async fn read_head(stream: &mut TcpStream) -> Result<(UpstreamHead, Vec<u8>), ()> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 8192];
    let end = loop {
        if let Some(end) = header_end(&buf) {
            break end;
        }
        if buf.len() > 64 * 1024 {
            return Err(());
        }
        let n = read_some(stream, &mut tmp).await?;
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = parse_head(&buf[..end])?;
    Ok((head, buf[end..].to_vec()))
}

async fn read_body(stream: &mut TcpStream, head: &UpstreamHead, mut body: Vec<u8>) -> Result<Vec<u8>, ()> {
    let mut tmp = [0u8; 8192];
    if head.chunked {
        loop {
            match decode_chunked(&body)? {
                Some(decoded) => return Ok(decoded),
                None if body.len() > MAX_BODY + 64 => return Err(()),
                None => {
                    let n = read_some(stream, &mut tmp).await?;
                    body.extend_from_slice(&tmp[..n]);
                }
            }
        }
    }
    if let Some(len) = head.length {
        if len > MAX_BODY {
            return Err(());
        }
        while body.len() < len {
            let n = read_some(stream, &mut tmp).await?;
            body.extend_from_slice(&tmp[..n]);
            if body.len() > MAX_BODY {
                return Err(());
            }
        }
        body.truncate(len);
        return Ok(body);
    }
    loop {
        match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut tmp)).await {
            Ok(Ok(0)) => return Ok(body),
            Ok(Ok(n)) => {
                body.extend_from_slice(&tmp[..n]);
                if body.len() > MAX_BODY {
                    return Err(());
                }
            }
            _ => return Err(()),
        }
    }
}

async fn read_some(stream: &mut TcpStream, buf: &mut [u8]) -> Result<usize, ()> {
    match tokio::time::timeout(Duration::from_secs(5), stream.read(buf)).await {
        Ok(Ok(0)) | Ok(Err(_)) | Err(_) => Err(()),
        Ok(Ok(n)) => Ok(n),
    }
}

fn header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|item| item == b"\r\n\r\n").map(|index| index + 4)
}

fn parse_head(bytes: &[u8]) -> Result<UpstreamHead, ()> {
    let text = std::str::from_utf8(bytes).map_err(|_| ())?;
    let mut lines = text.split("\r\n");
    let status_line = lines.next().ok_or(())?;
    let status = status_line.split_whitespace().nth(1).ok_or(())?.parse().map_err(|_| ())?;
    let mut headers = Vec::new();
    let mut chunked = false;
    let mut length = None;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else { return Err(()) };
        let name = name.trim();
        let value = value.trim();
        if name.eq_ignore_ascii_case("transfer-encoding") && value.to_ascii_lowercase().contains("chunked") {
            chunked = true;
        }
        if name.eq_ignore_ascii_case("content-length") {
            length = value.parse().ok();
        }
        headers.push((name.to_string(), value.to_string()));
    }
    Ok(UpstreamHead { status, headers, chunked, length })
}

/// `Ok(None)` 表示后面还有数据。声明的块比页面上限还大，直接当坏掉。
fn decode_chunked(data: &[u8]) -> Result<Option<Vec<u8>>, ()> {
    let mut out = Vec::new();
    let mut index = 0;
    loop {
        let Some(mark) = data[index..].windows(2).position(|item| item == b"\r\n") else {
            return Ok(None);
        };
        let line = std::str::from_utf8(&data[index..index + mark]).map_err(|_| ())?;
        let hex = line.split(';').next().unwrap_or("").trim();
        if hex.is_empty() {
            return Err(());
        }
        let size = usize::from_str_radix(hex, 16).map_err(|_| ())?;
        if size > MAX_BODY {
            return Err(());
        }
        index += mark + 2;
        if size == 0 {
            return Ok(Some(out));
        }
        if index + size + 2 > data.len() {
            return Ok(None);
        }
        if &data[index + size..index + size + 2] != b"\r\n" {
            return Err(());
        }
        out.extend_from_slice(&data[index..index + size]);
        if out.len() > MAX_BODY {
            return Err(());
        }
        index += size + 2;
    }
}

fn upstream_response(head: &UpstreamHead, body: Vec<u8>) -> Response {
    let Ok(status) = StatusCode::from_u16(head.status) else {
        return unavailable();
    };
    let mut builder = Response::builder().status(status);
    for (name, value) in &head.headers {
        if hop(name) {
            continue;
        }
        let Ok(name) = HeaderName::try_from(name.as_str()) else { continue };
        let Ok(value) = HeaderValue::from_str(value) else { continue };
        builder = builder.header(name, value);
    }
    builder = builder.header(header::CACHE_CONTROL, "no-store");
    if head.status == 101 {
        builder = builder.header(header::CONNECTION, "upgrade").header(header::UPGRADE, "websocket");
    }
    let payload = if head.status == 101 { Body::empty() } else { Body::from(body) };
    builder.body(payload).unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

fn hop(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection"
            | "keep-alive"
            | "proxy-connection"
            | "transfer-encoding"
            | "te"
            | "trailer"
            | "upgrade"
            | "content-length"
            | "cache-control"
    )
}

async fn bridge(mut upstream: TcpStream, pending: hyper::upgrade::OnUpgrade, leftover: Vec<u8>) {
    let Ok(upgraded) = pending.await else { return };
    let mut client = TokioIo::new(upgraded);
    if !leftover.is_empty() && client.write_all(&leftover).await.is_err() {
        return;
    }
    // 握手之后两边都是原始字节，包含浏览器和 ttyd 协商好的压缩帧。这里不拆帧。
    let _ = tokio::io::copy_bidirectional(&mut upstream, &mut client).await;
}

fn unavailable() -> Response {
    let (key, fallback) = if ttyd_installed() {
        ("terminal.down", "终端暂时打不开，请稍后再试")
    } else {
        ("terminal.missing", "这台设备还没有安装终端程序")
    };
    let html = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><script src=\"/i18n/i18n.js?v=22\"></script><style>html,body{{height:100%;margin:0}}body{{display:flex;align-items:center;justify-content:center;background:#f6f6f6;color:#333;font:15px/1.6 sans-serif}}p{{margin:0 24px;text-align:center}}</style></head><body><p data-i18n=\"{key}\">{fallback}</p></body></html>"
    );
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")],
        html,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 官方 ttyd 1.7.7 aarch64 静态程序的校验和。
    const TTYD_SHA256: &str = "b38acadd89d1d396a0f5649aa52c539edbad07f4bc7348b27b4f4b7219dd4165";
    use crate::http::AppState;
    use crate::store::Store;
    use axum::body::to_bytes;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::net::TcpListener;

    fn app_at(addr: SocketAddr) -> (Arc<AppState>, PathBuf) {
        let root = std::env::temp_dir().join(format!("mifipanel-tty-{}-{}", std::process::id(), addr.port()));
        let _ = std::fs::remove_dir_all(&root);
        let store = Store::open(root.clone()).unwrap();
        let mut state = AppState::new(store, 0, PathBuf::from("web"), root.clone());
        state.ttyd = addr;
        (Arc::new(state), root)
    }

    fn cookie(app: &AppState) -> HeaderValue {
        format!("mifipanel={}", http::issue_session(app, "admin")).parse().unwrap()
    }

    fn get(path: &str, cookie: Option<&HeaderValue>) -> Request {
        let mut builder = Request::builder().method(Method::GET).uri(path);
        if let Some(cookie) = cookie {
            builder = builder.header(header::COOKIE, cookie);
        }
        builder.body(Body::empty()).unwrap()
    }

    async fn text_of(response: Response) -> (StatusCode, String, HeaderMap) {
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = to_bytes(response.into_body(), MAX_BODY).await.unwrap_or_default();
        (status, String::from_utf8_lossy(&bytes).into_owned(), headers)
    }

    #[test]
    fn chunked_body_joins_and_rejects_a_huge_chunk() {
        let joined = decode_chunked(b"5\r\nhello\r\n1\r\n!\r\n0\r\n\r\n").unwrap().unwrap();
        assert_eq!(joined, b"hello!");
        let with_ext = decode_chunked(b"5;note=1\r\nhello\r\n0\r\n").unwrap().unwrap();
        assert_eq!(with_ext, b"hello");
        assert!(decode_chunked(b"5\r\nhel").unwrap().is_none());
        assert!(decode_chunked(b"400001\r\n").is_err());
    }

    #[test]
    fn bundled_ttyd_is_the_pinned_aarch64_build() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("offline/ttyd");
        let bytes = std::fs::read(&path).expect("offline/ttyd");
        assert_eq!(&bytes[..4], b"\x7fELF");
        assert_eq!(bytes[4], 2);
        assert_eq!(u16::from_le_bytes([bytes[18], bytes[19]]), 183);
        let license = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("offline/LICENSE-ttyd")).unwrap();
        assert!(license.contains("Shuanglei Tao"));
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        assert_eq!(format!("{:x}", hasher.finalize()), TTYD_SHA256);
        let menu = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web/layuimini/api/init.json")).unwrap();
        assert!(menu.contains("nav.terminal"));
        assert!(menu.contains("\"/tty/\""));
        let places: Vec<String> = ttyd_candidates().iter().map(|path| path.to_string_lossy().replace('\\', "/")).collect();
        assert!(places.iter().any(|path| path.ends_with("/usr/local/share/mifipanel/offline/ttyd")));
    }

    #[tokio::test]
    async fn guest_cannot_open_the_terminal() {
        let (app, root) = app_at(SocketAddr::from(([127, 0, 0, 1], 1)));
        let (status, body, _) = text_of(serve(&app, get("/tty/", None)).await).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("error.session"));
        assert!(!body.contains("terminal."));
        let (status, _, _) = text_of(serve(&app, get("/tty/../etc/passwd", None)).await).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let mut upgrade = get("/tty/ws", None);
        upgrade.headers_mut().insert(header::UPGRADE, HeaderValue::from_static("websocket"));
        let (status, _, _) = text_of(serve(&app, upgrade).await).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn logged_in_page_is_proxied_without_the_session_cookie() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (app, root) = app_at(addr);
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut got = Vec::new();
            let mut tmp = [0u8; 2048];
            loop {
                let n = sock.read(&mut tmp).await.unwrap();
                got.extend_from_slice(&tmp[..n]);
                if got.windows(4).any(|item| item == b"\r\n\r\n") {
                    break;
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&got).into_owned());
            let body = "{\"token\":\"\"}";
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(reply.as_bytes()).await.unwrap();
        });
        let session = cookie(&app);
        let response = serve(&app, get("/tty/token?x=1", Some(&session))).await;
        let (status, body, headers) = text_of(response).await;
        let seen = rx.await.unwrap();
        let seen_lower = seen.to_ascii_lowercase();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "{\"token\":\"\"}");
        assert_eq!(headers.get(header::CONTENT_TYPE).unwrap(), "application/json");
        assert!(seen_lower.contains("get /tty/token?x=1 http/1.1"));
        assert!(seen_lower.contains("connection: close"));
        assert!(!seen_lower.contains("cookie"));
        assert!(!seen.contains("mifipanel="));
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn chunked_upstream_page_is_decoded() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (app, root) = app_at(addr);
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut tmp = [0u8; 1024];
            let mut got = Vec::new();
            loop {
                let n = sock.read(&mut tmp).await.unwrap();
                got.extend_from_slice(&tmp[..n]);
                if got.windows(4).any(|item| item == b"\r\n\r\n") {
                    break;
                }
            }
            sock.write_all(b"HTTP/1.1 302 Redirect\r\nLocation: /tty/\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n0\r\n\r\n")
                .await
                .unwrap();
        });
        let session = cookie(&app);
        let (status, body, headers) = text_of(serve(&app, get("/tty/", Some(&session))).await).await;
        assert_eq!(status, StatusCode::FOUND);
        assert_eq!(headers.get(header::LOCATION).unwrap(), "/tty/");
        assert!(body.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn closed_terminal_explains_why() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let (app, root) = app_at(addr);
        let session = cookie(&app);
        let (status, body, _) = text_of(serve(&app, get("/tty/", Some(&session))).await).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(body.contains("terminal.missing") || body.contains("terminal.down"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn websocket_bytes_pass_both_ways_and_guests_do_not_reach_it() {
        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream.local_addr().unwrap();
        let (app, root) = app_at(upstream_addr);
        let session = cookie(&app).to_str().unwrap().to_string();
        let hit = Arc::new(AtomicBool::new(false));
        let seen = hit.clone();
        let upstream_task = tokio::spawn(async move {
            let (mut sock, _) = tokio::time::timeout(Duration::from_secs(3), upstream.accept()).await.unwrap().unwrap();
            seen.store(true, Ordering::SeqCst);
            let mut got = Vec::new();
            let mut tmp = [0u8; 2048];
            loop {
                let n = tokio::time::timeout(Duration::from_secs(3), sock.read(&mut tmp)).await.unwrap().unwrap();
                got.extend_from_slice(&tmp[..n]);
                if got.windows(4).any(|item| item == b"\r\n\r\n") {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&got).to_ascii_lowercase();
            assert!(text.contains("get /tty/ws http/1.1"));
            assert!(text.contains("sec-websocket-protocol: tty"));
            assert!(!text.contains("mifipanel="));
            sock.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\nSec-WebSocket-Protocol: tty\r\n\r\nfrom-device")
                .await
                .unwrap();
            let mut back = Vec::new();
            while !back.windows(9).any(|item| item == b"from-user") {
                let n = tokio::time::timeout(Duration::from_secs(3), sock.read(&mut tmp)).await.unwrap().unwrap();
                if n == 0 {
                    break;
                }
                back.extend_from_slice(&tmp[..n]);
            }
            assert!(back.windows(9).any(|item| item == b"from-user"));
        });

        let panel = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let panel_addr = panel.local_addr().unwrap();
        let served = Arc::clone(&app);
        tokio::spawn(async move {
            axum::serve(panel, crate::http::router(served, PathBuf::from("web")).into_make_service()).await.ok();
        });

        let mut guest = TcpStream::connect(panel_addr).await.unwrap();
        guest
            .write_all(b"GET /tty/ws HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n")
            .await
            .unwrap();
        let mut guest_buf = [0u8; 256];
        let n = tokio::time::timeout(Duration::from_secs(3), guest.read(&mut guest_buf)).await.unwrap().unwrap();
        let guest_text = String::from_utf8_lossy(&guest_buf[..n]);
        assert!(guest_text.starts_with("HTTP/1.1 401"));
        drop(guest);
        assert!(!hit.load(Ordering::SeqCst));

        let mut sock = TcpStream::connect(panel_addr).await.unwrap();
        let req = format!(
            "GET /tty/ws HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: tty\r\nCookie: {session}\r\n\r\n"
        );
        sock.write_all(req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        let head_end = loop {
            let n = tokio::time::timeout(Duration::from_secs(3), sock.read(&mut tmp)).await.unwrap().unwrap();
            assert!(n > 0);
            buf.extend_from_slice(&tmp[..n]);
            if let Some(index) = buf.windows(4).position(|item| item == b"\r\n\r\n") {
                break index + 4;
            }
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
        assert!(head.starts_with("HTTP/1.1 101"));
        assert!(head.to_ascii_lowercase().contains("sec-websocket-protocol: tty"));
        sock.write_all(b"from-user").await.unwrap();
        let mut rest = buf[head_end..].to_vec();
        while !rest.windows(11).any(|item| item == b"from-device") {
            let n = tokio::time::timeout(Duration::from_secs(3), sock.read(&mut tmp)).await.unwrap().unwrap();
            if n == 0 {
                break;
            }
            rest.extend_from_slice(&tmp[..n]);
        }
        assert!(rest.windows(11).any(|item| item == b"from-device"));
        upstream_task.await.unwrap();
        let _ = std::fs::remove_dir_all(root);
    }
}
