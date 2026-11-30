//! 短信转发记录。只记渠道和结果，不记短信正文，也不记密钥。

use crate::store::write_atomic;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const LOG_MAX: usize = 300;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Record {
    #[serde(default)]
    pub time: String,
    #[serde(default)]
    pub tel: String,
    #[serde(default)]
    pub channel: String,
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub saved_id: String,
}

pub fn path(root: &Path) -> PathBuf {
    root.join("forward-log.json")
}

fn gate() -> std::sync::MutexGuard<'static, ()> {
    static GATE: Mutex<()> = Mutex::new(());
    GATE.lock().unwrap_or_else(|err| err.into_inner())
}

pub fn list(root: &Path) -> Vec<Record> {
    let _busy = gate();
    let mut items = load(root);
    items.reverse();
    items
}

pub fn clear(root: &Path) -> Result<(), String> {
    let _busy = gate();
    save(root, &[])
}

/// 同一条短信、同一个渠道只留一行。更新后算作最新的一条，超出上限时从最旧的开始丢。
/// 已经成功的记录不会被后来的失败盖掉：自动重试和手动重试可能交错完成。
pub fn upsert(root: &Path, mut record: Record) -> Result<(), String> {
    record.reason = sanitize_reason(&record.reason);
    record.tel = clip(&record.tel, 32);
    record.time = clip(&record.time, 32);
    record.saved_id = clip(&record.saved_id, 240);
    record.channel = record.channel.trim().to_string();
    if !known_channel(&record.channel) || record.saved_id.is_empty() {
        return Err("error.forward.channel".into());
    }
    let _busy = gate();
    let mut items = load(root);
    if let Some(index) = items.iter().position(|item| item.saved_id == record.saved_id && item.channel == record.channel) {
        let found = items.remove(index);
        if found.ok || record.ok {
            record.ok = true;
            record.reason.clear();
            record.attempts = record.attempts.max(found.attempts);
            if record.time.is_empty() {
                record.time = found.time;
            }
        } else if record.attempts < found.attempts {
            record = found;
        }
    }
    items.push(record);
    if items.len() > LOG_MAX {
        let extra = items.len() - LOG_MAX;
        items.drain(..extra);
    }
    save(root, &items)
}

pub fn now_text() -> String {
    #[cfg(unix)]
    {
        local_now().unwrap_or_else(|| utc_text(unix_now()))
    }
    #[cfg(not(unix))]
    {
        utc_text(unix_now())
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|item| item.as_secs() as i64).unwrap_or(0)
}

#[cfg(unix)]
fn local_now() -> Option<String> {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return None;
        }
        Some(format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        ))
    }
}

pub fn utc_text(secs: i64) -> String {
    let secs = secs.max(0) as u64;
    let days = secs / 86400;
    let tod = secs % 86400;
    let hour = tod / 3600;
    let minute = (tod % 3600) / 60;
    let second = tod % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
}

/// Howard Hinnant 的公历换算。只用于记录上的显示时间。
fn civil_from_days(days: u64) -> (i32, u32, u32) {
    let z = days as i64 + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    (year as i32, month as u32, day as u32)
}

fn known_channel(channel: &str) -> bool {
    matches!(channel, "email" | "wechat" | "pushplus" | "telegram" | "dingtalk")
}

fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn load(root: &Path) -> Vec<Record> {
    let path = path(root);
    let Ok(text) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn save(root: &Path, items: &[Record]) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(items).map_err(|_| "error.sms.fail".to_string())?;
    write_atomic(&path(root), &bytes).map_err(|_| "error.sms.fail".to_string())
}

/// 失败原因给页面和记录用。完整地址、Token、密钥不能留下来。
pub fn sanitize_reason(raw: &str) -> String {
    let flat: String = raw.chars().map(|ch| if ch.is_control() || ch == '|' { ' ' } else { ch }).collect();
    let trimmed = flat.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(code) = http_status(trimmed) {
        return format!("HTTP {code}");
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("timed out") || lower.contains("timeout") || lower.contains("timedout") {
        return "timeout".into();
    }
    let stripped = redact_long_tokens(&redact_params(&strip_urls(trimmed)));
    let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return "failed".into();
    }
    collapsed.chars().take(80).collect()
}

fn http_status(text: &str) -> Option<String> {
    let rest = text.strip_prefix("HTTP ").or_else(|| text.strip_prefix("http "))?;
    let digits: String = rest.trim().chars().take_while(|ch| ch.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let tail = rest.trim();
    if tail.len() != digits.len() {
        return None;
    }
    Some(digits)
}

fn strip_urls(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    loop {
        let lower = rest.to_ascii_lowercase();
        let http = lower.find("http://");
        let https = lower.find("https://");
        let pos = match (http, https) {
            (Some(left), Some(right)) => Some(left.min(right)),
            (Some(left), None) => Some(left),
            (None, Some(right)) => Some(right),
            (None, None) => None,
        };
        let Some(pos) = pos else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let skip = if after.len() >= 8 && after[..8].eq_ignore_ascii_case("https://") { 8 } else { 7 };
        let tail = &after[skip.min(after.len())..];
        let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
        rest = &tail[end..];
    }
    out
}

fn redact_params(text: &str) -> String {
    let keys = ["access_token", "corpsecret", "secret", "token", "password", "sign"];
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = text.to_ascii_lowercase().chars().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < chars.len() {
        let mut matched = false;
        for key in keys {
            let key_chars: Vec<char> = key.chars().collect();
            let end = index + key_chars.len();
            if end < chars.len()
                && lower[index..end] == key_chars[..]
                && (index == 0 || !is_token_char(chars[index - 1]))
                && (chars[end] == '=' || chars[end] == ':')
            {
                let mut next = end + 1;
                if next < chars.len() && (chars[next] == '"' || chars[next] == '\'') {
                    next += 1;
                }
                while next < chars.len()
                    && chars[next] != '&'
                    && chars[next] != '"'
                    && chars[next] != '\''
                    && !chars[next].is_whitespace()
                    && chars[next] != ','
                    && chars[next] != '}'
                {
                    next += 1;
                }
                out.push_str("***");
                index = next;
                matched = true;
                break;
            }
        }
        if !matched {
            out.push(chars[index]);
            index += 1;
        }
    }
    out
}

fn redact_long_tokens(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < chars.len() {
        if is_token_char(chars[index]) {
            let start = index;
            while index < chars.len() && is_token_char(chars[index]) {
                index += 1;
            }
            let word: String = chars[start..index].iter().collect();
            let digits = word.chars().any(|ch| ch.is_ascii_digit());
            if word.len() >= 24 || (digits && word.len() >= 16) {
                out.push_str("***");
            } else {
                out.push_str(&word);
            }
        } else {
            out.push(chars[index]);
            index += 1;
        }
    }
    out
}

fn is_token_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("mifipanel-flog-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn record(saved_id: &str, channel: &str, attempts: u32, ok: bool, reason: &str) -> Record {
        Record {
            time: format!("2026-11-30 00:00:{attempts:02}"),
            tel: "10086".into(),
            channel: channel.into(),
            ok,
            reason: reason.into(),
            attempts,
            saved_id: saved_id.into(),
        }
    }

    #[test]
    fn log_caps_at_300_and_updates_in_place() {
        let root = temp_root("cap");
        for index in 0..300 {
            upsert(&root, record(&format!("id-{index}"), "email", 1, false, "HTTP 401")).unwrap();
        }
        assert_eq!(load(&root).len(), 300);
        upsert(&root, record("id-0", "email", 2, false, "timeout")).unwrap();
        upsert(&root, record("id-300", "email", 1, false, "HTTP 500")).unwrap();
        let items = load(&root);
        assert_eq!(items.len(), 300);
        assert!(items.iter().any(|item| item.saved_id == "id-0" && item.attempts == 2 && item.reason == "timeout"));
        assert!(items.iter().all(|item| item.saved_id != "id-1"));
        assert_eq!(items.last().map(|item| item.saved_id.as_str()), Some("id-300"));
        let json = fs::read_to_string(path(&root)).unwrap();
        assert!(!json.contains("\"text\""));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn success_is_not_replaced_by_a_later_failure() {
        let root = temp_root("keep-ok");
        upsert(&root, record("id", "telegram", 1, true, "")).unwrap();
        upsert(&root, record("id", "telegram", 2, false, "HTTP 401")).unwrap();
        let items = load(&root);
        assert_eq!(items.len(), 1);
        assert!(items[0].ok);
        assert!(items[0].reason.is_empty());
        assert_eq!(items[0].attempts, 2);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reason_hides_url_token_and_timeout() {
        assert_eq!(sanitize_reason("HTTP 401"), "HTTP 401");
        assert_eq!(sanitize_reason("connection timed out"), "timeout");
        assert_eq!(sanitize_reason("invalid credential"), "invalid credential");
        let leaked = sanitize_reason(
            "https://api.telegram.org/bot123456:ABCDEFGHIJKLMNOPQRSTUVWXYZ012345/sendMessage token=1234567890ABCDEFGHIJ",
        );
        assert!(!leaked.to_ascii_lowercase().contains("telegram"));
        assert!(!leaked.contains("ABCDEFGHIJKLMNOPQRSTUVWXYZ"));
        assert!(!leaked.contains("http"));
        assert!(!leaked.contains('|'));
    }

    #[test]
    fn utc_text_is_stable() {
        assert_eq!(utc_text(0), "1970-01-01 00:00:00");
        assert_eq!(utc_text(1_763_000_000), "2025-11-13 02:13:20");
    }
}
