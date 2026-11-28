use crate::forward::{self, Incoming};
use crate::http::AppState;
use futures_util::StreamExt;
use std::sync::Arc;
use std::time::Duration;
use zbus::message::Message;
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, Proxy};

pub async fn watch(app: Arc<AppState>) {
    loop {
        match listen(Arc::clone(&app)).await {
            Ok(()) => eprintln!("短信监听结束，3 秒后重连"),
            Err(err) => eprintln!("短信监听中断：{err}，3 秒后重连"),
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

async fn listen(app: Arc<AppState>) -> Result<(), String> {
    let connection = Connection::system().await.map_err(|err| err.to_string())?;
    let path = format!("/org/freedesktop/ModemManager1/Modem/{}", app.modem);
    let proxy = Proxy::new(
        &connection,
        "org.freedesktop.ModemManager1",
        path.as_str(),
        "org.freedesktop.ModemManager1.Modem.Messaging",
    )
    .await
    .map_err(|err| err.to_string())?;
    let mut signals = proxy.receive_signal("Added").await.map_err(|err| err.to_string())?;
    eprintln!("已连接 ModemManager，只转发这次启动之后新到的短信");
    while let Some(signal) = signals.next().await {
        match read_added(&connection, &signal).await {
            Ok(Some(sms)) => {
                if forward::accept_live(&app.store, sms) {
                    let _ = app.events.send(crate::http::Push::Reload);
                }
            }
            Ok(None) => {}
            Err(err) => eprintln!("读取新短信失败：{err}"),
        }
    }
    Ok(())
}

async fn read_added(connection: &Connection, signal: &Message) -> Result<Option<Incoming>, String> {
    let (path, received): (OwnedObjectPath, bool) = signal.body().deserialize().map_err(|err| err.to_string())?;
    let sid = path.as_str().rsplit('/').next().unwrap_or("").to_string();
    if !received {
        if !sid.is_empty() {
            eprintln!("忽略已保存在卡或模块中的短信：{sid}");
        }
        return Ok(None);
    }
    if sid.is_empty() {
        return Ok(None);
    }
    let sms = Proxy::new(
        connection,
        "org.freedesktop.ModemManager1",
        path.as_str(),
        "org.freedesktop.ModemManager1.Sms",
    )
    .await
    .map_err(|err| err.to_string())?;
    let tel: String = sms.get_property("Number").await.unwrap_or_default();
    let timestamp: String = sms.get_property("Timestamp").await.unwrap_or_default();
    let mut text = String::new();
    for _ in 0..10 {
        text = sms.get_property("Text").await.unwrap_or_default();
        if !text.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Ok(Some(Incoming { sid, tel, text, timestamp }))
}
