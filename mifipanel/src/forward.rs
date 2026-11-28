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
        let saved = store.lock().expect("配置锁");
        (saved.settings.clone(), read_lang(saved.root()))
    };
    let saved_id = if sms.timestamp.is_empty() {
        sms.sid.clone()
    } else {
        format!("{}_{}_{}", display_time(&sms.timestamp), sms.tel, sms.sid)
    };
    {
        let mut saved = store.lock().expect("配置锁");
        let _ = saved.remember(SavedSms { sid: saved_id, tel: sms.tel.clone(), text: sms.text.clone() });
        if saved.already_forwarded(&sms.sid) {
            return false;
        }
        let _ = saved.mark_forwarded(&sms.sid);
    }
    forward_channels(&settings, &sms.tel, &sms.text, &sms.timestamp, &lang);
    true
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

fn forward_channels(settings: &crate::store::Settings, tel: &str, text: &str, timestamp: &str, lang: &str) {
    let when = display_time(timestamp);
    let (title, body) = notice(lang, tel, &when, text);
    if settings.email.enabled {
        if let Err(err) = send_email(&settings.email, &title, &body) {
            eprintln!("email forward failed: {err}");
        }
    }
    if settings.wechat.enabled {
        if let Err(err) = send_wechat(&settings.wechat, &title, &body) {
            eprintln!("wecom forward failed: {err}");
        }
    }
    if settings.pushplus.enabled {
        if let Err(err) = send_pushplus(&settings.pushplus, &title, &body) {
            eprintln!("pushplus forward failed: {err}");
        }
    }
    if settings.telegram.enabled {
        if let Err(err) = send_telegram(&settings.telegram, &body) {
            eprintln!("telegram forward failed: {err}");
        }
    }
    if settings.dingtalk.enabled {
        if let Err(err) = send_dingtalk(&settings.dingtalk, &body) {
            eprintln!("dingtalk forward failed: {err}");
        }
    }
}

fn display_time(timestamp: &str) -> String {
    timestamp.replace('T', " ").replace("+08:00", " ").replace("+08", " ")
}

fn send_email(email: &EmailForward, title: &str, body: &str) -> Result<(), String> {
    let from: Mailbox = format!("SMSForwad <{}>", email.from).parse().map_err(|_| "invalid sender".to_string())?;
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
    builder.credentials(creds).build().send(&message).map(|_| ()).map_err(|err| err.to_string())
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
    let token: WxToken = ureq::get(&token_url).call().map_err(|err| err.to_string())?.into_json().map_err(|err| err.to_string())?;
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
    let result: WxResult = ureq::post(&format!("https://qyapi.weixin.qq.com/cgi-bin/message/send?access_token={access}"))
        .send_json(payload)
        .map_err(|err| err.to_string())?
        .into_json()
        .map_err(|err| err.to_string())?;
    if result.errcode != 0 { Err(result.errmsg) } else { Ok(()) }
}

fn send_pushplus(push: &PushPlusForward, title: &str, body: &str) -> Result<(), String> {
    let value: serde_json::Value = ureq::post("http://www.pushplus.plus/send/")
        .send_json(serde_json::json!({
            "token": push.token,
            "title": title,
            "content": body,
            "topic": ""
        }))
        .map_err(|err| err.to_string())?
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
    let value: serde_json::Value = ureq::get(&url).call().map_err(|err| err.to_string())?.into_json().map_err(|err| err.to_string())?;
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
    let value: serde_json::Value = ureq::post(&url)
        .send_json(serde_json::json!({"msgtype": "text", "text": {"content": body}}))
        .map_err(|err| err.to_string())?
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
