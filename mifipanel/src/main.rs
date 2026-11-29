mod classic;
mod forward;
mod http;
mod imei;
mod live;
mod metrics;
mod mmcli;
mod pages;
mod store;
mod wifi;

use http::AppState;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

fn main() {
    if imei::invoked_as_tool() {
        std::process::exit(imei::cli());
    }
    if let Err(err) = server() {
        eprintln!("{err}");
        std::process::exit(1);
    }
}

#[tokio::main]
async fn server() -> Result<(), String> {
    let root = data_dir();
    let web = web_dir();
    let store = store::Store::open(root.clone())?;
    let data = store.root().to_path_buf();
    let modem = std::env::var("MIFIPANEL_MODEM").ok().and_then(|text| text.parse().ok()).unwrap_or(0);
    let addr: SocketAddr = std::env::var("MIFIPANEL_ADDR")
        .unwrap_or_else(|_| "0.0.0.0:8080".into())
        .parse()
        .unwrap_or_else(|_| SocketAddr::from(([0, 0, 0, 0], 8080)));
    let app = Arc::new(AppState::new(store, modem, web.clone(), data.clone()));
    let watcher = Arc::clone(&app);
    tokio::spawn(async move { live::watch(watcher).await });
    let original_root = data.clone();
    tokio::task::spawn_blocking(move || imei::capture_original(&original_root)).await.ok();
    let retry_root = data.clone();
    let wifi_root = data.clone();
    tokio::task::spawn_blocking(move || wifi::restore(&wifi_root));
    tokio::spawn(imei::supervise(data));
    let publisher = Arc::clone(&app);
    tokio::spawn(async move { publish_metrics(publisher).await });
    tokio::spawn(async move {
        loop {
            let root = retry_root.clone();
            tokio::task::spawn_blocking(move || imei::capture_original(&root)).await.ok();
            tokio::task::spawn_blocking(imei::refresh_cache).await.ok();
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
    });
    let listener = tokio::net::TcpListener::bind(addr).await.map_err(|err| format!("无法监听 {addr}：{err}"))?;
    println!("mifipanel 已启动：http://{addr}");
    axum::serve(listener, http::router(app, web)).await.map_err(|err| format!("服务退出：{err}"))
}

async fn publish_metrics(app: Arc<AppState>) {
    let mut ticker = tokio::time::interval(std::time::Duration::from_secs(2));
    loop {
        ticker.tick().await;
        let sampled = tokio::task::spawn_blocking(metrics::sample).await;
        let Ok(Ok(metrics)) = sampled else { continue };
        let Ok(json) = serde_json::to_string(&metrics) else { continue };
        let _ = app.events.send(http::Push::Metrics(json));
    }
}

fn data_dir() -> PathBuf {
    if let Ok(path) = std::env::var("MIFIPANEL_DATA") {
        return PathBuf::from(path);
    }
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|parent| parent.join("data")))
        .unwrap_or_else(|| PathBuf::from("data"))
}

fn web_dir() -> PathBuf {
    if let Ok(path) = std::env::var("MIFIPANEL_WEB") {
        return PathBuf::from(path);
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(|path| path.to_path_buf());
        for _ in 0..4 {
            if let Some(path) = dir {
                candidates.push(path.join("web"));
                dir = path.parent().map(|parent| parent.to_path_buf());
            }
        }
    }
    candidates.push(PathBuf::from("web"));
    candidates.into_iter().find(|path| path.join("layuimini").is_dir()).unwrap_or_else(|| PathBuf::from("web"))
}
