use crate::forward::{self, Incoming};
use crate::http::AppState;
use futures_util::StreamExt;
use std::sync::Arc;
use std::time::Duration;
use zbus::message::Message;
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, Proxy};

pub async fn watch(app: Arc<AppState>) {
    let mut absent = false;
    loop {
        let found = tokio::task::spawn_blocking(crate::mmcli::active_modem).await.ok().and_then(|item| item.ok());
        let Some(index) = found else {
            if !absent {
                eprintln!("没有调制解调器，30 秒后再找");
                absent = true;
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
            continue;
        };
        absent = false;
        match listen(Arc::clone(&app), index).await {
            Ok(()) => eprintln!("短信监听结束，5 秒后重连"),
            Err(err) => eprintln!("短信监听中断：{err}，5 秒后重连"),
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

async fn listen(app: Arc<AppState>, index: u32) -> Result<(), String> {
    let connection = Connection::system().await.map_err(|err| err.to_string())?;
    let path = format!("/org/freedesktop/ModemManager1/Modem/{index}");
    let proxy = Proxy::new(
        &connection,
        "org.freedesktop.ModemManager1",
        path.as_str(),
        "org.freedesktop.ModemManager1.Modem.Messaging",
    )
    .await
    .map_err(|err| err.to_string())?;
    let mut signals = proxy.receive_signal("Added").await.map_err(|err| err.to_string())?;
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let reader = tokio::spawn(async move {
        while let Some(signal) = signals.next().await {
            if tx.send(signal).await.is_err() {
                break;
            }
        }
    });
    eprintln!("已连接调制解调器 {index}，只转发这次启动之后新到的短信");
    let mut tick = tokio::time::interval(Duration::from_secs(30));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.tick().await;
    let outcome = loop {
        tokio::select! {
            incoming = rx.recv() => {
                let Some(signal) = incoming else { break Ok(()); };
                match read_added(&connection, &signal).await {
                    Ok(Some(sms)) => {
                        // 转发要联网，可能要等十几秒，放到阻塞线程里做，不耽误接下一条。
                        let owner = Arc::clone(&app);
                        tokio::task::spawn_blocking(move || {
                            if forward::accept_live(&owner.store, sms) {
                                let _ = owner.events.send(crate::http::Push::Reload);
                            }
                        });
                    }
                    Ok(None) => {}
                    Err(err) => eprintln!("读取新短信失败：{err}"),
                }
            }
            _ = tick.tick() => {
                let current = tokio::task::spawn_blocking(crate::mmcli::active_modem).await.ok().and_then(|item| item.ok());
                if current != Some(index) {
                    break Err("调制解调器已更换".into());
                }
            }
        }
    };
    reader.abort();
    outcome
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
