use crate::store::{DingTalkForward, EmailForward, PushPlusForward, SavedSms, Store, TelegramForward, WechatForward};
use base64::Engine;
use hmac::{Hmac, Mac};
use lettre::message::{header::ContentType, Mailbox};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{Message, SmtpTransport, Transport};
use serde::Deserialize;
use sha2::Sha256;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Incoming {
    pub sid: String,
    pub tel: String,
    pub text: String,
    pub timestamp: String,
}

pub fn accept_live(store: &Mutex<Store>, sms: Incoming) -> bool {
    let (settings, lang) = {
        let saved = store.lock().unwrap_or_else(|err| err.into_inner());
        (saved.settings.clone(), read_lang(saved.root()))
    };
    // 短信编号在 ModemManager 重启或设备重启后会从头再数，单用编号去重会把新短信当成转发过的。
    // 所以把到达时间和号码一起算进去；没有时间的，用这次启动的时刻区分。
    let saved_id = if sms.timestamp.is_empty() {
        format!("{}_{}_{}", started_at(), sms.tel, sms.sid)
    } else {
        format!("{}_{}_{}", display_time(&sms.timestamp), sms.tel, sms.sid)
    };
    let root = {
        let mut saved = store.lock().unwrap_or_else(|err| err.into_inner());
        let _ = saved.remember(SavedSms { sid: saved_id.clone(), tel: sms.tel.clone(), text: sms.text.clone() });
        if saved.already_forwarded(&saved_id) {
            return false;
        }
        let _ = saved.mark_forwarded(&saved_id);
        saved.root().to_path_buf()
    };
    // 返回值只表示“这是不是一条还没转发过的新短信”。发送失败留给重试，不改变这里的结果。
    dispatch_live(&root, &settings, &lang, &sms, &saved_id);
    true
}

/// 给所有已开启的转发渠道发一条通知（流量提醒这类非短信的消息用）。返回发成功的渠道数。
/// 其它模块在调用这个函数，签名不要改。
pub fn broadcast(store: &Mutex<Store>, title: &str, body: &str) -> usize {
    let settings = store.lock().unwrap_or_else(|err| err.into_inner()).settings.clone();
    let mut sent = 0;
    if settings.email.enabled && send_email(&settings.email, title, body).is_ok() {
        sent += 1;
    }
    if settings.wechat.enabled && send_wechat(&settings.wechat, title, body).is_ok() {
        sent += 1;
    }
    if settings.pushplus.enabled && send_pushplus(&settings.pushplus, title, body).is_ok() {
        sent += 1;
    }
    let text = format!("{title}\n{body}");
    if settings.telegram.enabled && send_telegram(&settings.telegram, &text).is_ok() {
        sent += 1;
    }
    if settings.dingtalk.enabled && send_dingtalk(&settings.dingtalk, &text).is_ok() {
        sent += 1;
    }
    sent
}

fn started_at() -> u64 {
    static START: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *START.get_or_init(|| SystemTime::now().duration_since(UNIX_EPOCH).map(|item| item.as_secs()).unwrap_or(0))
}

/// 所有转发请求共用：20 秒没结果就放弃，不能让一条短信卡住后面的。
fn client() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(20)).build()
}

/// 日志里只留状态码或错误类别。原始错误带着完整地址，里面有 Token 和密钥。
fn net_err(err: ureq::Error) -> String {
    match err {
        ureq::Error::Status(code, _) => format!("HTTP {code}"),
        ureq::Error::Transport(transport) => {
            let kind = transport.kind().to_string().to_ascii_lowercase();
            if kind.contains("time") {
                "timeout".into()
            } else if kind.contains("dns") {
                "DNS".into()
            } else if kind.contains("tls") || kind.contains("cert") {
                "TLS".into()
            } else {
                "connection".into()
            }
        }
    }
}

pub(crate) fn language(root: &std::path::Path) -> String {
    read_lang(root)
}

pub(crate) fn compose_notice(lang: &str, tel: &str, when: &str, text: &str) -> (String, String) {
    notice(lang, tel, when, text)
}

fn read_lang(root: &std::path::Path) -> String {
    let text = std::fs::read_to_string(root.join("language")).unwrap_or_default();
    match text.trim() {
        "zh-CN" | "zh-TW" | "kk" | "en" => text.trim().to_string(),
        _ => "en".into(),
    }
}

fn notice(lang: &str, tel: &str, when: &str, text: &str) -> (String, String) {
    let (from, time, body, title) = match lang {
        "zh-CN" => ("发信电话", "时间", "短信内容", "短信转发"),
        "zh-TW" => ("發訊號碼", "時間", "簡訊內容", "簡訊轉發"),
        "kk" => ("Нөмір", "Уақыт", "Мәтін", "Хабар"),
        _ => ("From", "Time", "Message", "SMS"),
    };
    (format!("{title} {tel}"), format!("{from}: {tel}\n{time}: {when}\n{body}: {text}"))
}

fn dispatch_live(root: &std::path::Path, settings: &crate::store::Settings, lang: &str, sms: &Incoming, saved_id: &str) {
    let names = enabled_channel_names(settings);
    if names.is_empty() {
        crate::sms_ops::on_received();
        return;
    }
    let when = display_time(&sms.timestamp);
    let (title, body) = notice(lang, &sms.tel, &when, &sms.text);
    let mut attempts = Vec::new();
    for name in names {
        let Some(delivery) = delivery_from_saved(settings, name) else { continue };
        let result = delivery.send(&title, &body);
        let (ok, reason) = match result {
            Ok(()) => (true, String::new()),
            Err(reason) => {
                eprintln!("sms forward failed: {name} {reason}");
                (false, reason)
            }
        };
        let _ = crate::forward_log::upsert(root, crate::forward_log::Record {
            time: crate::forward_log::now_text(),
            tel: sms.tel.clone(),
            channel: name.to_string(),
            ok,
            reason,
            attempts: 1,
            saved_id: saved_id.to_string(),
        });
        attempts.push(crate::sms_ops::ChannelAttempt { channel: name.to_string(), ok });
    }
    crate::sms_ops::on_live(crate::sms_ops::LiveForward {
        saved_id: saved_id.to_string(),
        tel: sms.tel.clone(),
        text: sms.text.clone(),
        title,
        body,
        attempts,
    });
}

pub(crate) fn known_channel(channel: &str) -> bool {
    matches!(channel, "email" | "wechat" | "pushplus" | "telegram" | "dingtalk")
}

pub(crate) fn is_enabled(settings: &crate::store::Settings, channel: &str) -> bool {
    match channel {
        "email" => settings.email.enabled,
        "wechat" => settings.wechat.enabled,
        "pushplus" => settings.pushplus.enabled,
        "telegram" => settings.telegram.enabled,
        "dingtalk" => settings.dingtalk.enabled,
        _ => false,
    }
}

pub(crate) fn enabled_channel_names(settings: &crate::store::Settings) -> Vec<&'static str> {
    ["email", "wechat", "pushplus", "telegram", "dingtalk"].into_iter().filter(|name| is_enabled(settings, name)).collect()
}

pub(crate) fn send_named(settings: &crate::store::Settings, channel: &str, title: &str, body: &str) -> Result<(), String> {
    let delivery = delivery_from_saved(settings, channel).ok_or("error.forward.channel")?;
    delivery.send(title, body)
}

/// 用页面上当前填写的值发一条固定测试消息，不写入配置，也不写转发记录。
pub(crate) fn send_test(body: &serde_json::Value, lang: &str) -> Result<(), String> {
    let channel = body.get("channel").and_then(|item| item.as_str()).unwrap_or("").trim();
    let delivery = delivery_from_fields(channel, body)?;
    let (title, text) = test_parts(lang);
    let message = match &delivery {
        Delivery::Telegram(_) | Delivery::Dingtalk(_) => format!("{title}\n{text}"),
        _ => text,
    };
    delivery.send(&title, &message).map_err(|reason| format!("error.forward.test|{reason}"))
}

fn test_parts(lang: &str) -> (String, String) {
    match lang {
        "zh-CN" => ("短信转发测试".into(), "这是一条测试消息。".into()),
        "zh-TW" => ("簡訊轉發測試".into(), "這是一條測試訊息。".into()),
        "kk" => ("Хабарды жіберу сынағы".into(), "Бұл сынақ хабары.".into()),
        _ => ("SMS forward test".into(), "This is a test message.".into()),
    }
}

enum Delivery {
    Email(EmailForward),
    Wechat(WechatForward),
    Pushplus(PushPlusForward),
    Telegram(TelegramForward),
    Dingtalk(DingTalkForward),
}

impl Delivery {
    fn send(&self, title: &str, body: &str) -> Result<(), String> {
        let result = match self {
            Self::Email(item) => send_email(item, title, body),
            Self::Wechat(item) => send_wechat(item, title, body),
            Self::Pushplus(item) => send_pushplus(item, title, body),
            Self::Telegram(item) => send_telegram(item, body),
            Self::Dingtalk(item) => send_dingtalk(item, body),
        };
        result.map_err(|err| crate::forward_log::sanitize_reason(&err))
    }
}

fn delivery_from_saved(settings: &crate::store::Settings, channel: &str) -> Option<Delivery> {
    match channel {
        "email" => Some(Delivery::Email(settings.email.clone())),
        "wechat" => Some(Delivery::Wechat(settings.wechat.clone())),
        "pushplus" => Some(Delivery::Pushplus(settings.pushplus.clone())),
        "telegram" => Some(Delivery::Telegram(settings.telegram.clone())),
        "dingtalk" => Some(Delivery::Dingtalk(settings.dingtalk.clone())),
        _ => None,
    }
}

fn delivery_from_fields(channel: &str, body: &serde_json::Value) -> Result<Delivery, String> {
    match channel {
        "email" => Ok(Delivery::Email(EmailForward {
            enabled: true,
            smtp_host: host_field(body, "smtp")?,
            smtp_port: port_field(body)?,
            account: email_field(body, "sendEmial")?,
            secret: secret_field(body, "key")?,
            from: email_field(body, "sendEmial")?,
            to: email_field(body, "reciveEmial")?,
        })),
        "wechat" => Ok(Delivery::Wechat(WechatForward {
            enabled: true,
            corp_id: token_field(body, "qyid", 64)?,
            agent_id: digits_field(body, "apid")?,
            secret: secret_field(body, "ApplicationSecret")?,
        })),
        "pushplus" => Ok(Delivery::Pushplus(PushPlusForward { enabled: true, token: secret_field(body, "pptoken")? })),
        "telegram" => Ok(Delivery::Telegram(TelegramForward {
            enabled: true,
            token: secret_field(body, "tgbtoken")?,
            chat_id: chat_field(body)?,
        })),
        "dingtalk" => Ok(Delivery::Dingtalk(DingTalkForward {
            enabled: true,
            token: secret_field(body, "ddbAcctoken")?,
            secret: secret_field(body, "ddbSecret")?,
        })),
        _ => Err("error.forward.channel".into()),
    }
}

fn json_text<'a>(body: &'a serde_json::Value, key: &str) -> &'a str {
    body.get(key).and_then(|item| item.as_str()).unwrap_or("").trim()
}

fn host_field(body: &serde_json::Value, key: &str) -> Result<String, String> {
    let text = json_text(body, key);
    if (1..=253).contains(&text.len())
        && !text.contains("..")
        && text.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '-')
        && !text.starts_with('-')
        && !text.ends_with('-')
        && !text.starts_with('.')
        && !text.ends_with('.')
    {
        Ok(text.to_string())
    } else {
        Err("error.forward.fields".into())
    }
}

fn port_field(body: &serde_json::Value) -> Result<u16, String> {
    let port = if let Some(text) = body.get("smtpport").and_then(|item| item.as_str()) {
        text.trim().parse::<u16>().map_err(|_| "error.forward.fields".to_string())?
    } else if let Some(number) = body.get("smtpport").and_then(|item| item.as_u64()) {
        u16::try_from(number).map_err(|_| "error.forward.fields".to_string())?
    } else {
        return Err("error.forward.fields".into());
    };
    if port == 0 { Err("error.forward.fields".into()) } else { Ok(port) }
}

fn email_field(body: &serde_json::Value, key: &str) -> Result<String, String> {
    let text = json_text(body, key);
    let mut parts = text.split('@');
    let local = parts.next().unwrap_or("");
    let domain = parts.next().unwrap_or("");
    if parts.next().is_some()
        || !(1..=254).contains(&text.len())
        || local.is_empty()
        || !domain.contains('.')
        || text.chars().any(|ch| ch.is_whitespace() || matches!(ch, '<' | '>' | '"' | '\'' | '\\'))
    {
        return Err("error.forward.fields".into());
    }
    Ok(text.to_string())
}

fn secret_field(body: &serde_json::Value, key: &str) -> Result<String, String> {
    let text = json_text(body, key);
    if text.is_empty() || text.len() > 256 || text.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        Err("error.forward.fields".into())
    } else {
        Ok(text.to_string())
    }
}

fn token_field(body: &serde_json::Value, key: &str, max: usize) -> Result<String, String> {
    let text = json_text(body, key);
    if text.is_empty()
        || text.len() > max
        || text.chars().any(|ch| ch.is_control() || ch.is_whitespace() || !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'))
    {
        Err("error.forward.fields".into())
    } else {
        Ok(text.to_string())
    }
}

fn digits_field(body: &serde_json::Value, key: &str) -> Result<String, String> {
    let text = json_text(body, key);
    if text.is_empty() || text.len() > 20 || !text.chars().all(|ch| ch.is_ascii_digit()) {
        Err("error.forward.fields".into())
    } else {
        Ok(text.to_string())
    }
}

fn chat_field(body: &serde_json::Value) -> Result<String, String> {
    let text = json_text(body, "tgbchatid");
    let bare = text.strip_prefix('@').or_else(|| text.strip_prefix('-')).unwrap_or(text);
    if text.is_empty() || text.len() > 64 || bare.is_empty() || !bare.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
        Err("error.forward.fields".into())
    } else {
        Ok(text.to_string())
    }
}

fn display_time(timestamp: &str) -> String {
    timestamp.replace('T', " ").replace("+08:00", " ").replace("+08", " ")
}

fn send_email(email: &EmailForward, title: &str, body: &str) -> Result<(), String> {
    let from: Mailbox = format!("MiFiPanel <{}>", email.from).parse().map_err(|_| "invalid sender".to_string())?;
    let to: Mailbox = email.to.parse().map_err(|_| "invalid recipient".to_string())?;
    let message = Message::builder()
        .from(from)
        .to(to)
        .subject(title.to_string())
        .header(ContentType::TEXT_PLAIN)
        .body(body.to_string())
        .map_err(|err| err.to_string())?;
    let account = if email.account.is_empty() { email.from.clone() } else { email.account.clone() };
    let creds = Credentials::new(account, email.secret.clone());
    let tls = TlsParameters::new(email.smtp_host.clone()).map_err(|err| err.to_string())?;
    let builder = SmtpTransport::relay(&email.smtp_host).map_err(|err| err.to_string())?;
    let builder = if email.smtp_port == 465 {
        builder.port(email.smtp_port).tls(Tls::Wrapper(tls))
    } else {
        builder.port(email.smtp_port).tls(Tls::Required(tls))
    };
    builder
        .credentials(creds)
        .timeout(Some(std::time::Duration::from_secs(20)))
        .build()
        .send(&message)
        .map(|_| ())
        .map_err(|err| err.to_string())
}

#[derive(Deserialize)]
struct WxToken {
    errcode: i32,
    errmsg: String,
    access_token: Option<String>,
}

#[derive(Deserialize)]
struct WxResult {
    errcode: i32,
    errmsg: String,
}

fn send_wechat(wechat: &WechatForward, title: &str, body: &str) -> Result<(), String> {
    let token_url = format!(
        "https://qyapi.weixin.qq.com/cgi-bin/gettoken?corpid={}&corpsecret={}",
        urlencoding(&wechat.corp_id),
        urlencoding(&wechat.secret)
    );
    let token: WxToken = client().get(&token_url).call().map_err(net_err)?.into_json().map_err(|err| err.to_string())?;
    if token.errcode != 0 {
        return Err(token.errmsg);
    }
    let access = token.access_token.unwrap_or_default();
    let agent: i64 = wechat.agent_id.parse().unwrap_or(0);
    let payload = serde_json::json!({
        "touser": "@all",
        "toparty": "",
        "totag": "",
        "msgtype": "text",
        "agentid": agent,
        "text": { "content": format!("{title}\n{body}") },
        "safe": 0,
        "enable_id_trans": 0,
        "enable_duplicate_check": 0,
        "duplicate_check_interval": 1800
    });
    let result: WxResult = client()
        .post(&format!("https://qyapi.weixin.qq.com/cgi-bin/message/send?access_token={access}"))
        .send_json(payload)
        .map_err(net_err)?
        .into_json()
        .map_err(|err| err.to_string())?;
    if result.errcode != 0 { Err(result.errmsg) } else { Ok(()) }
}

fn send_pushplus(push: &PushPlusForward, title: &str, body: &str) -> Result<(), String> {
    let value: serde_json::Value = client()
        .post("https://www.pushplus.plus/send")
        .send_json(serde_json::json!({
            "token": push.token,
            "title": title,
            "content": body,
            "topic": ""
        }))
        .map_err(net_err)?
        .into_json()
        .map_err(|err| err.to_string())?;
    let ok = match value.get("code") {
        Some(serde_json::Value::Number(number)) => number.as_i64() == Some(200),
        Some(serde_json::Value::String(text)) => text == "200",
        _ => false,
    };
    if ok { Ok(()) } else { Err(value.get("msg").and_then(|item| item.as_str()).unwrap_or("PushPlus failed").to_string()) }
}

fn send_telegram(telegram: &TelegramForward, body: &str) -> Result<(), String> {
    let url = format!(
        "https://api.telegram.org/bot{}/sendMessage?chat_id={}&text={}",
        telegram.token,
        urlencoding(&telegram.chat_id),
        urlencoding(body)
    );
    let value: serde_json::Value = client().get(&url).call().map_err(net_err)?.into_json().map_err(|err| err.to_string())?;
    if value.get("ok").and_then(|item| item.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(value.get("description").and_then(|item| item.as_str()).unwrap_or("Telegram failed").to_string())
    }
}

fn send_dingtalk(ding: &DingTalkForward, body: &str) -> Result<(), String> {
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|err| err.to_string())?.as_millis();
    let sign = ding_sign(timestamp, &ding.secret)?;
    let url = format!(
        "https://oapi.dingtalk.com/robot/send?access_token={}&timestamp={timestamp}&sign={}",
        urlencoding(&ding.token),
        urlencoding(&sign)
    );
    let value: serde_json::Value = client()
        .post(&url)
        .send_json(serde_json::json!({"msgtype": "text", "text": {"content": body}}))
        .map_err(net_err)?
        .into_json()
        .map_err(|err| err.to_string())?;
    if value.get("errcode").and_then(|item| item.as_i64()) == Some(0) {
        Ok(())
    } else {
        Err(value.get("errmsg").and_then(|item| item.as_str()).unwrap_or("DingTalk failed").to_string())
    }
}

fn ding_sign(timestamp: u128, secret: &str) -> Result<String, String> {
    let message = format!("{timestamp}\n{secret}");
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).map_err(|err| err.to_string())?;
    mac.update(message.as_bytes());
    Ok(base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes()))
}

fn urlencoding(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn incoming(sid: &str, when: &str) -> Incoming {
        Incoming { sid: sid.into(), tel: "10086".into(), text: "hello".into(), timestamp: when.into() }
    }

    #[test]
    fn a_reused_sms_number_after_restart_is_still_forwarded() {
        let root = std::env::temp_dir().join(format!("mifipanel-forward-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = Mutex::new(Store::open(root.clone()).unwrap());
        // 同一条短信的通知来两次，只算一次。
        assert!(accept_live(&store, incoming("3", "2026-11-30T03:00:00+08:00")));
        assert!(!accept_live(&store, incoming("3", "2026-11-30T03:00:00+08:00")));
        // 重启后编号又从头数，新短信也拿到 3 号，不能被当成转发过的。
        assert!(accept_live(&store, incoming("3", "2026-11-30T09:30:00+08:00")));
        assert_eq!(store.lock().unwrap().history.len(), 2);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn test_send_rejects_bad_channel_and_fields_without_sending() {
        let body = serde_json::json!({"channel": "fax", "key": "abc"});
        assert_eq!(send_test(&body, "en").unwrap_err(), "error.forward.channel");
        let email = serde_json::json!({
            "channel": "email",
            "smtp": "smtp.example.com",
            "smtpport": "587",
            "key": "",
            "sendEmial": "a@example.com",
            "reciveEmial": "b@example.com"
        });
        assert_eq!(send_test(&email, "zh-CN").unwrap_err(), "error.forward.fields");
        let port = serde_json::json!({
            "channel": "email",
            "smtp": "bad host",
            "smtpport": "0",
            "key": "secret",
            "sendEmial": "a@example.com",
            "reciveEmial": "b@example.com"
        });
        assert_eq!(send_test(&port, "en").unwrap_err(), "error.forward.fields");
    }
}
