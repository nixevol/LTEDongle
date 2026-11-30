mod api_cell;
mod api_sms;
mod api_system;
mod api_wifi;
mod cellular;
mod classic;
mod forward;
mod forward_log;
mod hotspot;
mod http;
mod imei;
mod imei_adapt;
mod live;
mod metrics;
mod mmcli;
mod pages;
mod qmi_band;
mod radio_adapt;
mod settings;
mod sms_ops;
mod store;
mod system;
mod terminal;
mod usb;
mod wifi;

use http::AppState;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

/// nft、tc、hostapd 这些工具装在 sbin 目录里。服务文件给的 PATH 不带 sbin 时它们一个都找不到，
/// 防火墙、限速、共享上网就全都不生效。这里在起线程之前把常用目录补齐，不依赖服务文件写得对不对。
#[cfg(unix)]
fn widen_path() {
    let current = std::env::var("PATH").unwrap_or_default();
    let mut dirs: Vec<&str> = current.split(':').filter(|item| !item.is_empty()).collect();
    for dir in ["/usr/local/sbin", "/usr/local/bin", "/usr/sbin", "/usr/bin", "/sbin", "/bin"] {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    std::env::set_var("PATH", dirs.join(":"));
}

fn main() {
    #[cfg(unix)]
    widen_path();
    if imei::invoked_as_tool() {
        std::process::exit(imei::cli());
    }
    // 刷机工具和在线升级靠这个确认装上去的程序能跑、是哪个版本。
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("{}", settings::VERSION);
        return;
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
    // 刷机工具靠这个文件知道设备上跑的是哪个版本。
    let _ = std::fs::create_dir_all("/run/mifipanel");
    let _ = std::fs::write("/run/mifipanel/version", settings::VERSION);
    let modem = std::env::var("MIFIPANEL_MODEM").ok().and_then(|text| text.parse().ok()).unwrap_or(0);
    let addr: SocketAddr = std::env::var("MIFIPANEL_ADDR")
        .unwrap_or_else(|_| "0.0.0.0:80".into())
        .parse()
        .unwrap_or_else(|_| SocketAddr::from(([0, 0, 0, 0], 80)));
    let app = Arc::new(AppState::new(store, modem, web.clone(), data.clone()));
    let watcher = Arc::clone(&app);
    tokio::spawn(async move { live::watch(watcher).await });
    let original_root = data.clone();
    tokio::task::spawn_blocking({
        let root = data.clone();
        move || imei::prepare(&root)
    }).await.ok();
    tokio::task::spawn_blocking({
        let root = data.clone();
        move || radio_adapt::prepare(&root)
    }).await.ok();
    tokio::task::spawn_blocking(move || imei::capture_original(&original_root)).await.ok();
    let retry_root = data.clone();
    let wifi_root = data.clone();
    let wifi_keep = data.clone();
    let boot_root = data.clone();
    tokio::task::spawn_blocking(move || {
        settings::ensure_boot();
        settings::restore(&boot_root);
        usb::prepare(&boot_root);
    }).await.ok();
    tokio::task::spawn_blocking(move || wifi::restore(&wifi_root)).await.ok();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(20)).await;
            let root = wifi_keep.clone();
            tokio::task::spawn_blocking(move || wifi::maintain(&root)).await.ok();
        }
    });
    tokio::spawn(imei::supervise(data));
    api_sms::start(&app);
    api_wifi::start(&app);
    api_cell::start(&app);
    api_system::start(&app);
    terminal::start();
    let publisher = Arc::clone(&app);
    tokio::spawn(async move { publish_metrics(publisher).await });
    tokio::spawn(async move {
        let mut retries = 0u32;
        let mut radio_retries = 0u32;
        // 第一轮等 20 秒再做：开机时基带要十几秒才起来，马上去认多半落空。
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
        loop {
            // 开机时基带可能还没起来，那一次会认不出 IMEI 方案。之后每分钟再认一次，最多 10 次。
            if !imei::can_show() && retries < 10 {
                retries += 1;
                let root = retry_root.clone();
                tokio::task::spawn_blocking(move || imei::prepare(&root)).await.ok();
            }
            // 网络能力（锁频、APN）也一样：开机时没认出来，首页就没有这两个按钮，过一会儿再认。
            if !radio_adapt::ready() && radio_retries < 10 {
                radio_retries += 1;
                let root = retry_root.clone();
                tokio::task::spawn_blocking(move || radio_adapt::prepare(&root)).await.ok();
            }
            let root = retry_root.clone();
            tokio::task::spawn_blocking(move || imei::capture_original(&root)).await.ok();
            tokio::task::spawn_blocking(imei::refresh_cache).await.ok();
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
    });
    let listener = tokio::net::TcpListener::bind(addr).await.map_err(|err| format!("无法监听 {addr}：{err}"))?;
    println!("mifipanel 已启动：http://{addr}");
    axum::serve(listener, http::router(app, web).into_make_service_with_connect_info::<SocketAddr>())
        .await
        .map_err(|err| format!("服务退出：{err}"))
}

async fn publish_metrics(app: Arc<AppState>) {
    let mut ticker = tokio::time::interval(std::time::Duration::from_secs(2));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        ticker.tick().await;
        // 没有人开着页面就不采样。采样要扫一遍进程表，还会去问基带，白白耗电又打扰基带。
        if app.events.receiver_count() == 0 {
            continue;
        }
        let sampled = tokio::task::spawn_blocking(metrics::sample).await;
        let Ok(Ok(metrics)) = sampled else { continue };
        let Ok(json) = serde_json::to_string(&metrics) else { continue };
        *app.latest.lock().unwrap_or_else(|err| err.into_inner()) = Some((std::time::Instant::now(), json.clone()));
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
