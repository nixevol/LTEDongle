//! 短信的批量删除、自动清理，以及转发失败后的内存重试。
//! 重试队列不落盘：面板重启后不再重试，记录停在失败。

use crate::forward_log::{self, Record};
use crate::http::AppState;
use crate::store::write_atomic;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

pub const BATCH_MAX: usize = 200;

static NOTIFY: OnceLock<Arc<Notify>> = OnceLock::new();
static STARTED: OnceLock<()> = OnceLock::new();
static KEEP_SOON: AtomicBool = AtomicBool::new(false);

struct Memory {
    jobs: Vec<RetryJob>,
    inflight: HashSet<(String, String)>,
    deletes: Vec<DeleteReq>,
}

struct RetryJob {
    saved_id: String,
    tel: String,
    text: String,
    title: String,
    body: String,
    channel: String,
    /// 已经尝试过的次数。下一次等待按这个次数算。
    attempts: u32,
    due: Instant,
}

struct DeleteReq {
    saved_id: String,
    tel: String,
    text: String,
}

#[derive(Clone, Debug)]
pub struct ChannelAttempt {
    pub channel: String,
    pub ok: bool,
}

#[derive(Clone, Debug)]
pub struct LiveForward {
    pub saved_id: String,
    pub tel: String,
    pub text: String,
    pub title: String,
    pub body: String,
    pub attempts: Vec<ChannelAttempt>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanSettings {
    pub mode: String,
    pub keep: u32,
}

impl Default for CleanSettings {
    fn default() -> Self {
        Self { mode: "off".into(), keep: 20 }
    }
}

pub fn start(app: Arc<AppState>) {
    let notify = NOTIFY.get_or_init(|| Arc::new(Notify::new())).clone();
    if STARTED.set(()).is_err() {
        return;
    }
    tokio::spawn(async move {
        // 开机先等一会儿：基带往往还没起来，马上删会空跑。之后用单调时钟，对时跳变不会连着触发。
        let mut next_keep = Instant::now() + Duration::from_secs(20);
        loop {
            let due = take_due();
            if !due.is_empty() {
                let worker = Arc::clone(&app);
                let _ = tokio::task::spawn_blocking(move || {
                    for job in due {
                        run_job(&worker, job);
                    }
                })
                .await;
            }
            let deletes = take_deletes();
            if !deletes.is_empty() {
                let worker = Arc::clone(&app);
                let _ = tokio::task::spawn_blocking(move || {
                    for req in deletes {
                        delete_forwarded(&worker, &req.saved_id, &req.tel, &req.text);
                    }
                })
                .await;
            }
            let keep_now = KEEP_SOON.swap(false, Ordering::Relaxed) || Instant::now() >= next_keep;
            if keep_now {
                let worker = Arc::clone(&app);
                let _ = tokio::task::spawn_blocking(move || apply_keep(&worker)).await;
                next_keep = Instant::now() + Duration::from_secs(600);
            }
            let wait = next_wait(next_keep);
            if wait.is_zero() {
                if take_due_empty() && !delete_pending() && Instant::now() < next_keep && !KEEP_SOON.load(Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                continue;
            }
            tokio::select! {
                _ = notify.notified() => {}
                _ = tokio::time::sleep(wait) => {}
            }
        }
    });
}

pub fn on_received() {
    KEEP_SOON.store(true, Ordering::Relaxed);
    poke();
}

pub fn on_live(batch: LiveForward) {
    KEEP_SOON.store(true, Ordering::Relaxed);
    let failed: Vec<String> = batch.attempts.iter().filter(|item| !item.ok).map(|item| item.channel.clone()).collect();
    let all_ok = !batch.attempts.is_empty() && failed.is_empty();
    {
        let mut mem = memory();
        for channel in failed {
            if mem.jobs.len() >= 400 {
                eprintln!("sms retry queue full");
                break;
            }
            if let Some(wait) = retry_wait_secs(1) {
                mem.jobs.push(RetryJob {
                    saved_id: batch.saved_id.clone(),
                    tel: batch.tel.clone(),
                    text: batch.text.clone(),
                    title: batch.title.clone(),
                    body: batch.body.clone(),
                    channel,
                    attempts: 1,
                    due: Instant::now() + Duration::from_secs(wait),
                });
            }
        }
        if all_ok && mem.deletes.len() < 100 {
            mem.deletes.push(DeleteReq { saved_id: batch.saved_id.clone(), tel: batch.tel.clone(), text: batch.text.clone() });
        }
    }
    poke();
}

pub fn manual_retry(app: &AppState, saved_id: &str, channel: &str) -> Result<(), String> {
    let raw = saved_id.to_string();
    let saved_id = parse_history_ids(std::slice::from_ref(&raw))?.pop().ok_or("error.sms.id")?;
    if !crate::forward::known_channel(channel) {
        return Err("error.forward.channel".into());
    }
    let (item, settings, lang) = {
        let store = app.store.lock().unwrap_or_else(|err| err.into_inner());
        let item = store.history.iter().find(|row| row.sid == saved_id).cloned();
        (item, store.settings.clone(), crate::forward::language(store.root()))
    };
    let Some(item) = item else {
        return Err("error.sms.history".into());
    };
    {
        let mut mem = memory();
        mem.jobs.retain(|job| !(job.saved_id == saved_id && job.channel == channel));
    }
    let when = saved_stamp(&saved_id, &item.tel);
    let (title, body) = crate::forward::compose_notice(&lang, &item.tel, &when, &item.text);
    let result = crate::forward::send_named(&settings, channel, &title, &body);
    let previous = forward_log::list(&app.data).into_iter().find(|row| row.saved_id == saved_id && row.channel == channel).map(|row| row.attempts).unwrap_or(0);
    let (ok, reason) = match result {
        Ok(()) => (true, String::new()),
        Err(reason) => (false, reason),
    };
    let _ = forward_log::upsert(&app.data, Record {
        time: forward_log::now_text(),
        tel: item.tel.clone(),
        channel: channel.to_string(),
        ok,
        reason: reason.clone(),
        attempts: previous.saturating_add(1),
        saved_id: saved_id.clone(),
    });
    if ok {
        delete_forwarded(app, &saved_id, &item.tel, &item.text);
        Ok(())
    } else {
        Err(format!("error.forward.retry|{reason}"))
    }
}

pub fn normalize_clean(mode: &str, keep: Option<u32>) -> Result<CleanSettings, &'static str> {
    let mode = match mode {
        "off" | "forward" | "keep" => mode,
        _ => return Err("error.sms.cleanMode"),
    };
    let keep = keep.unwrap_or(20);
    if !(1..=100).contains(&keep) {
        return Err("error.sms.cleanKeep");
    }
    Ok(CleanSettings { mode: mode.to_string(), keep })
}

pub fn load_clean(root: &Path) -> CleanSettings {
    let Ok(text) = std::fs::read_to_string(root.join("sms-clean.json")) else {
        return CleanSettings::default();
    };
    let Ok(value) = serde_json::from_str::<CleanSettings>(&text) else {
        return CleanSettings::default();
    };
    normalize_clean(&value.mode, Some(value.keep)).unwrap_or_default()
}

pub fn save_clean(root: &Path, clean: &CleanSettings) -> Result<(), String> {
    let clean = normalize_clean(&clean.mode, Some(clean.keep)).map_err(|err| err.to_string())?;
    let bytes = serde_json::to_vec_pretty(&clean).map_err(|_| "error.sms.fail".to_string())?;
    write_atomic(&root.join("sms-clean.json"), &bytes).map_err(|_| "error.sms.fail".to_string())
}

pub fn parse_modem_ids(ids: &[String]) -> Result<Vec<String>, &'static str> {
    if ids.is_empty() {
        return Err("error.sms.emptyIds");
    }
    if ids.len() > BATCH_MAX {
        return Err("error.sms.tooMany");
    }
    let mut out = Vec::new();
    for id in ids {
        let id = id.trim();
        if id.is_empty() || id.len() > 12 || !id.chars().all(|ch| ch.is_ascii_digit()) {
            return Err("error.sms.id");
        }
        out.push(id.to_string());
    }
    Ok(out)
}

pub fn parse_history_ids(ids: &[String]) -> Result<Vec<String>, &'static str> {
    if ids.is_empty() {
        return Err("error.sms.emptyIds");
    }
    if ids.len() > BATCH_MAX {
        return Err("error.sms.tooMany");
    }
    let mut out = Vec::new();
    for id in ids {
        let id = id.trim();
        if !valid_history_id(id) {
            return Err("error.sms.id");
        }
        out.push(id.to_string());
    }
    Ok(out)
}

pub fn parse_kind(kind: &str) -> Result<&'static str, &'static str> {
    match kind {
        "received" | "sent" | "draft" => Ok(match kind {
            "received" => "received",
            "sent" => "sent",
            _ => "draft",
        }),
        _ => Err("error.sms.kind"),
    }
}

pub fn public_error(err: String) -> String {
    if err.starts_with("error.") { err } else { "error.mmcli.fail".into() }
}

pub fn delete_on_modem(modem: u32, ids: &[String]) -> (usize, usize) {
    let mut seen = Vec::new();
    let mut success = 0usize;
    let mut failed = 0usize;
    for id in ids {
        if seen.iter().any(|item: &String| item == id) {
            continue;
        }
        seen.push(id.clone());
        match crate::mmcli::delete_sms(modem, id) {
            Ok(()) => success += 1,
            Err(_) => failed += 1,
        }
    }
    (success, failed)
}

pub fn clear_on_modem(modem: u32, kind: &str) -> Result<(usize, usize), String> {
    let mut success = 0usize;
    let mut failed = 0usize;
    // 单次请求最多删 200 条。收信箱更多时继续列出再删，删不动就停，避免空转。
    for _ in 0..20 {
        let listed = crate::mmcli::list_sms(modem).map_err(public_error)?;
        let mut ids: Vec<String> = listed
            .into_iter()
            .filter(|(sid, state)| crate::mmcli::category(state) == Some(kind) && !sid.is_empty() && sid.chars().all(|ch| ch.is_ascii_digit()))
            .map(|(sid, _)| sid)
            .collect();
        if ids.is_empty() {
            break;
        }
        ids.sort_by_key(|id| id.parse::<u64>().unwrap_or(0));
        if ids.len() > BATCH_MAX {
            ids.truncate(BATCH_MAX);
        }
        let (ok, bad) = delete_on_modem(modem, &ids);
        success += ok;
        failed += bad;
        if ok == 0 {
            break;
        }
    }
    Ok((success, failed))
}

/// 编号从小到大删，直到只剩 keep 条。keep 为 0 时一条都不删，避免坏配置把收信箱清空。
pub fn ids_to_drop(ids: &[u64], keep: usize) -> Vec<u64> {
    if keep == 0 {
        return Vec::new();
    }
    let mut sorted = ids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    if sorted.len() <= keep {
        return Vec::new();
    }
    sorted.truncate(sorted.len() - keep);
    sorted
}

fn run_job(app: &AppState, job: RetryJob) {
    let settings = app.store.lock().unwrap_or_else(|err| err.into_inner()).settings.clone();
    let pair = (job.saved_id.clone(), job.channel.clone());
    if !crate::forward::is_enabled(&settings, &job.channel) {
        clear_inflight(&pair);
        delete_forwarded(app, &job.saved_id, &job.tel, &job.text);
        return;
    }
    let result = crate::forward::send_named(&settings, &job.channel, &job.title, &job.body);
    let attempts = job.attempts.saturating_add(1);
    let (ok, reason) = match result {
        Ok(()) => (true, String::new()),
        Err(reason) => {
            eprintln!("sms forward retry failed: {} {reason}", job.channel);
            (false, reason)
        }
    };
    let _ = forward_log::upsert(&app.data, Record {
        time: forward_log::now_text(),
        tel: job.tel.clone(),
        channel: job.channel.clone(),
        ok,
        reason,
        attempts,
        saved_id: job.saved_id.clone(),
    });
    clear_inflight(&pair);
    if !ok {
        if let Some(wait) = retry_wait_secs(attempts) {
            let mut mem = memory();
            if mem.jobs.len() < 400 {
                mem.jobs.push(RetryJob { attempts, due: Instant::now() + Duration::from_secs(wait), ..job });
            }
        }
        return;
    }
    delete_forwarded(app, &job.saved_id, &job.tel, &job.text);
}

fn delete_forwarded(app: &AppState, saved_id: &str, tel: &str, text: &str) {
    if load_clean(&app.data).mode != "forward" || busy(saved_id) {
        return;
    }
    let settings = app.store.lock().unwrap_or_else(|err| err.into_inner()).settings.clone();
    let enabled = crate::forward::enabled_channel_names(&settings);
    if enabled.is_empty() {
        return;
    }
    let rows = forward_log::list(&app.data);
    let ready = enabled.iter().all(|channel| rows.iter().any(|row| row.saved_id == saved_id && row.channel == *channel && row.ok));
    if !ready {
        return;
    }
    let Some(sid) = modem_sid(saved_id) else {
        return;
    };
    // 编号在基带重启后会重用。对不上号码和正文就不动，避免删掉另一条短信。
    let _busy = app.modem_lock.lock().unwrap_or_else(|err| err.into_inner());
    let Ok(modem) = crate::mmcli::active_modem() else {
        return;
    };
    let Ok(sms) = crate::mmcli::read_sms(modem, &sid) else {
        return;
    };
    if crate::mmcli::category(&sms.state) != Some("received") || sms.tel.trim() != tel.trim() || !same_message(&sms.text, text) {
        return;
    }
    if crate::mmcli::delete_sms(modem, &sid).is_err() {
        eprintln!("forwarded sms delete failed: {sid}");
    }
}

fn apply_keep(app: &AppState) {
    let clean = load_clean(&app.data);
    if clean.mode != "keep" {
        return;
    }
    let keep = clean.keep.clamp(1, 100) as usize;
    let _busy = app.modem_lock.lock().unwrap_or_else(|err| err.into_inner());
    let Ok(modem) = crate::mmcli::active_modem() else {
        return;
    };
    let Ok(listed) = crate::mmcli::list_sms(modem) else {
        return;
    };
    let ids: Vec<u64> = listed
        .into_iter()
        .filter_map(|(sid, state)| {
            if crate::mmcli::category(&state) == Some("received") {
                sid.parse().ok()
            } else {
                None
            }
        })
        .collect();
    for id in ids_to_drop(&ids, keep) {
        if crate::mmcli::delete_sms(modem, &id.to_string()).is_err() {
            eprintln!("sms keep trim failed: {id}");
        }
    }
}

fn memory() -> std::sync::MutexGuard<'static, Memory> {
    static MEMORY: OnceLock<Mutex<Memory>> = OnceLock::new();
    MEMORY
        .get_or_init(|| Mutex::new(Memory { jobs: Vec::new(), inflight: HashSet::new(), deletes: Vec::new() }))
        .lock()
        .unwrap_or_else(|err| err.into_inner())
}

fn poke() {
    if let Some(notify) = NOTIFY.get() {
        notify.notify_one();
    }
}

fn take_due() -> Vec<RetryJob> {
    let now = Instant::now();
    let mut mem = memory();
    let jobs = std::mem::take(&mut mem.jobs);
    let mut due = Vec::new();
    let mut later = Vec::new();
    for job in jobs {
        if job.due <= now {
            mem.inflight.insert((job.saved_id.clone(), job.channel.clone()));
            due.push(job);
        } else {
            later.push(job);
        }
    }
    mem.jobs = later;
    due
}

fn take_due_empty() -> bool {
    let now = Instant::now();
    !memory().jobs.iter().any(|job| job.due <= now)
}

fn take_deletes() -> Vec<DeleteReq> {
    std::mem::take(&mut memory().deletes)
}

fn delete_pending() -> bool {
    !memory().deletes.is_empty()
}

fn clear_inflight(pair: &(String, String)) {
    memory().inflight.remove(pair);
}

fn busy(saved_id: &str) -> bool {
    let mem = memory();
    mem.jobs.iter().any(|job| job.saved_id == saved_id) || mem.inflight.iter().any(|(id, _)| id == saved_id)
}

fn next_wait(next_keep: Instant) -> Duration {
    if KEEP_SOON.load(Ordering::Relaxed) || delete_pending() {
        return Duration::ZERO;
    }
    let now = Instant::now();
    let mut wait = next_keep.saturating_duration_since(now);
    if let Some(due) = memory().jobs.iter().map(|job| job.due).min() {
        wait = wait.min(due.saturating_duration_since(now));
    }
    wait
}

/// 第 1 次失败后再等 30 秒，第 2 次后再等 2 分钟，第 3 次后再等 10 分钟。第 4 次仍失败就停止。
fn retry_wait_secs(attempts_done: u32) -> Option<u64> {
    match attempts_done {
        1 => Some(30),
        2 => Some(120),
        3 => Some(600),
        _ => None,
    }
}

fn saved_stamp(saved_id: &str, tel: &str) -> String {
    let marker = format!("_{tel}_");
    match saved_id.find(&marker) {
        Some(pos) => saved_id[..pos].trim().to_string(),
        None => String::new(),
    }
}

fn same_message(left: &str, right: &str) -> bool {
    left.replace("\r\n", "\n").trim() == right.replace("\r\n", "\n").trim()
}

fn modem_sid(saved_id: &str) -> Option<String> {
    let tail = saved_id.rsplit('_').next().unwrap_or("");
    if !tail.is_empty() && tail.len() <= 12 && tail.chars().all(|ch| ch.is_ascii_digit()) {
        Some(tail.to_string())
    } else {
        None
    }
}

fn valid_history_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 240 && !id.contains('/') && !id.contains('\\') && id.chars().all(|ch| !ch.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_waits_are_30s_2min_10min_then_stop() {
        assert_eq!(retry_wait_secs(1), Some(30));
        assert_eq!(retry_wait_secs(2), Some(120));
        assert_eq!(retry_wait_secs(3), Some(600));
        assert_eq!(retry_wait_secs(0), None);
        assert_eq!(retry_wait_secs(4), None);
    }

    #[test]
    fn keep_n_drops_the_smallest_ids() {
        assert_eq!(ids_to_drop(&[10, 3, 8, 1, 5], 3), vec![1, 3]);
        assert_eq!(ids_to_drop(&[2, 9, 4], 1), vec![2, 4]);
        assert_eq!(ids_to_drop(&[5, 1], 2), Vec::<u64>::new());
        assert_eq!(ids_to_drop(&[4, 4, 2, 9], 2), vec![2]);
        assert_eq!(ids_to_drop(&[1, 2, 3], 0), Vec::<u64>::new());
        assert_eq!(ids_to_drop(&[], 20), Vec::<u64>::new());
    }

    #[test]
    fn batch_ids_reject_empty_non_numeric_and_over_200() {
        assert_eq!(parse_modem_ids(&[]), Err("error.sms.emptyIds"));
        assert_eq!(parse_modem_ids(&["12".into(), "x".into()]), Err("error.sms.id"));
        assert_eq!(parse_modem_ids(&["12 3".into()]), Err("error.sms.id"));
        assert_eq!(parse_modem_ids(&["/1".into()]), Err("error.sms.id"));
        assert_eq!(parse_modem_ids(&[" 15 ".into()]).unwrap(), vec!["15".to_string()]);
        let mut many: Vec<String> = (1..=200).map(|n| n.to_string()).collect();
        assert!(parse_modem_ids(&many).is_ok());
        many.push("201".into());
        assert_eq!(parse_modem_ids(&many), Err("error.sms.tooMany"));
        assert_eq!(parse_kind("received"), Ok("received"));
        assert_eq!(parse_kind("sent"), Ok("sent"));
        assert_eq!(parse_kind("draft"), Ok("draft"));
        assert_eq!(parse_kind("inbox"), Err("error.sms.kind"));
        assert!(parse_history_ids(&["2026-11-30 03:00:00 _10086_3".into()]).is_ok());
        assert_eq!(parse_history_ids(&["../etc/passwd".into()]), Err("error.sms.id"));
        assert_eq!(parse_history_ids(&["a/b".into()]), Err("error.sms.id"));
        assert_eq!(parse_history_ids(&[]), Err("error.sms.emptyIds"));
        assert_eq!(normalize_clean("keep", Some(20)).unwrap(), CleanSettings { mode: "keep".into(), keep: 20 });
        assert_eq!(normalize_clean("keep", Some(0)), Err("error.sms.cleanKeep"));
        assert_eq!(normalize_clean("nope", Some(20)), Err("error.sms.cleanMode"));
        assert_eq!(modem_sid("2026-11-30 03:00:00 _10086_3").as_deref(), Some("3"));
    }
}
