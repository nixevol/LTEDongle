//! 蜂窝网口流量按天累计、月限额和超额后的转发拦截。

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::http::AppState;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Day {
    pub date: String,
    pub rx: u64,
    pub tx: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Month {
    pub month: String,
    pub rx: u64,
    pub tx: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl Date {
    pub(crate) fn key(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    fn month_key(self) -> String {
        format!("{:04}-{:02}", self.year, self.month)
    }

    pub(crate) fn parse(text: &str) -> Option<Date> {
        let mut parts = text.split('-');
        let year = parts.next()?.parse().ok()?;
        let month = parts.next()?.parse().ok()?;
        let day = parts.next()?.parse().ok()?;
        if parts.next().is_some() || !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
            return None;
        }
        Some(Date { year, month, day })
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Ledger {
    pub last: BTreeMap<String, (u64, u64)>,
    pub pending_rx: u64,
    pub pending_tx: u64,
    pub days: Vec<Day>,
    pub months: Vec<Month>,
    pub offset_cycle: String,
    pub offset: i64,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct AlertBook {
    pub warn: Vec<String>,
    pub over: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Quota {
    pub enabled: bool,
    pub amount: u64,
    pub unit: String,
    pub bill_day: u32,
    pub warn_percent: u32,
    pub cutoff: bool,
}

impl Default for Quota {
    fn default() -> Self {
        Self { enabled: false, amount: 10, unit: "GB".into(), bill_day: 1, warn_percent: 90, cutoff: false }
    }
}

pub(crate) fn is_cellular(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("wwan") || name.starts_with("rmnet") || name.starts_with("wwp") || name.starts_with("ppp")
}

pub(crate) fn clock_date(year: i32, month: u32, day: u32) -> Option<Date> {
    if year < 2024 {
        return None;
    }
    Date::parse(&format!("{year:04}-{month:02}-{day:02}"))
}

impl Ledger {
    /// 返回是否有需要落盘的变化。计数器变小视为网卡重建，只把新计数当成本段用量。
    pub(crate) fn ingest(&mut self, counters: &BTreeMap<String, (u64, u64)>, today: Option<Date>) -> bool {
        let mut drx = 0u64;
        let mut dtx = 0u64;
        let mut changed = false;
        for (name, (rx, tx)) in counters {
            if !is_cellular(name) {
                continue;
            }
            if let Some((prev_rx, prev_tx)) = self.last.get(name).copied() {
                drx = drx.saturating_add(if *rx < prev_rx { *rx } else { rx.saturating_sub(prev_rx) });
                dtx = dtx.saturating_add(if *tx < prev_tx { *tx } else { tx.saturating_sub(prev_tx) });
            }
            if self.last.get(name).copied() != Some((*rx, *tx)) {
                self.last.insert(name.clone(), (*rx, *tx));
                changed = true;
            }
        }
        let waiting = today.is_some() && (self.pending_rx > 0 || self.pending_tx > 0);
        if drx == 0 && dtx == 0 && !changed && !waiting {
            return false;
        }
        match today {
            None => {
                self.pending_rx = self.pending_rx.saturating_add(drx);
                self.pending_tx = self.pending_tx.saturating_add(dtx);
            }
            Some(day) => {
                let mut rx = drx;
                let mut tx = dtx;
                if self.pending_rx > 0 || self.pending_tx > 0 {
                    rx = rx.saturating_add(self.pending_rx);
                    tx = tx.saturating_add(self.pending_tx);
                    self.pending_rx = 0;
                    self.pending_tx = 0;
                }
                if rx > 0 || tx > 0 {
                    add_day(&mut self.days, day, rx, tx);
                    add_month(&mut self.months, day, rx, tx);
                    prune_days(&mut self.days);
                    prune_months(&mut self.months);
                }
            }
        }
        true
    }
}

fn add_day(days: &mut Vec<Day>, date: Date, rx: u64, tx: u64) {
    let key = date.key();
    if let Some(day) = days.iter_mut().find(|item| item.date == key) {
        day.rx = day.rx.saturating_add(rx);
        day.tx = day.tx.saturating_add(tx);
    } else {
        days.push(Day { date: key, rx, tx });
    }
}

fn add_month(months: &mut Vec<Month>, date: Date, rx: u64, tx: u64) {
    let key = date.month_key();
    if let Some(month) = months.iter_mut().find(|item| item.month == key) {
        month.rx = month.rx.saturating_add(rx);
        month.tx = month.tx.saturating_add(tx);
    } else {
        months.push(Month { month: key, rx, tx });
    }
}

fn prune_days(days: &mut Vec<Day>) {
    days.sort_by(|left, right| left.date.cmp(&right.date));
    if days.len() > 62 {
        let extra = days.len() - 62;
        days.drain(0..extra);
    }
}

fn prune_months(months: &mut Vec<Month>) {
    months.sort_by(|left, right| left.month.cmp(&right.month));
    if months.len() > 24 {
        let extra = months.len() - 24;
        months.drain(0..extra);
    }
}

pub(crate) fn cycle_start(today: Date, bill_day: u32) -> Date {
    let bill = bill_day.clamp(1, 28);
    if today.day >= bill {
        Date { year: today.year, month: today.month, day: bill }
    } else if today.month == 1 {
        Date { year: today.year - 1, month: 12, day: bill }
    } else {
        Date { year: today.year, month: today.month - 1, day: bill }
    }
}

pub(crate) fn cycle_bytes(days: &[Day], today: Date, bill_day: u32) -> u64 {
    let start = cycle_start(today, bill_day);
    let mut total = 0u64;
    for day in days {
        let Some(date) = Date::parse(&day.date) else { continue };
        if date >= start && date <= today {
            total = total.saturating_add(day.rx).saturating_add(day.tx);
        }
    }
    total
}

pub(crate) fn apply_offset(raw: u64, offset: i64) -> u64 {
    let adjusted = i128::from(raw) + i128::from(offset);
    if adjusted <= 0 {
        0
    } else if adjusted >= i128::from(u64::MAX) {
        u64::MAX
    } else {
        adjusted as u64
    }
}

pub(crate) fn offset_for(raw: u64, desired: u64) -> i64 {
    let delta = i128::from(desired) - i128::from(raw);
    delta.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

pub(crate) fn displayed_used(days: &[Day], today: Date, bill_day: u32, offset_cycle: &str, offset: i64) -> u64 {
    let raw = cycle_bytes(days, today, bill_day);
    if offset_cycle == cycle_start(today, bill_day).key() { apply_offset(raw, offset) } else { raw }
}

pub(crate) fn take_alerts(book: &mut AlertBook, cycle: &str, used: u64, quota: u64, percent: u32) -> (bool, bool) {
    if quota == 0 || cycle.is_empty() || !(1..=100).contains(&percent) {
        return (false, false);
    }
    let threshold = quota.saturating_mul(u64::from(percent)) / 100;
    let mut warn = false;
    let mut over = false;
    if threshold > 0 && used >= threshold && !book.warn.iter().any(|item| item == cycle) {
        book.warn.push(cycle.to_string());
        trim_cycles(&mut book.warn);
        warn = true;
    }
    if used >= quota && !book.over.iter().any(|item| item == cycle) {
        book.over.push(cycle.to_string());
        trim_cycles(&mut book.over);
        over = true;
    }
    (warn, over)
}

fn trim_cycles(items: &mut Vec<String>) {
    if items.len() > 8 {
        let extra = items.len() - 8;
        items.drain(0..extra);
    }
}

pub(crate) fn cutoff_needed(enabled: bool, cutoff: bool, used: u64, quota: u64, clock_ok: bool) -> bool {
    clock_ok && enabled && cutoff && quota > 0 && used >= quota
}

pub(crate) fn should_persist(dirty: bool, elapsed_secs: u64, force: bool) -> bool {
    dirty && (force || elapsed_secs >= 300)
}

pub(crate) fn quota_bytes(amount: u64, unit: &str) -> Option<u64> {
    let factor = match unit {
        "MB" => 1024u64 * 1024,
        "GB" => 1024u64 * 1024 * 1024,
        _ => return None,
    };
    amount.checked_mul(factor)
}

pub(crate) fn validate_quota(enabled: bool, amount: u64, unit: &str, bill_day: u32, warn_percent: u32, cutoff: bool) -> Result<Quota, String> {
    if !matches!(unit, "MB" | "GB") || !(1..=28).contains(&bill_day) || !(50..=99).contains(&warn_percent) || amount == 0 || amount > 1_000_000 {
        return Err("error.cell.quota".into());
    }
    if quota_bytes(amount, unit).is_none() {
        return Err("error.cell.quota".into());
    }
    Ok(Quota { enabled, amount, unit: unit.into(), bill_day, warn_percent, cutoff })
}

pub(crate) fn validate_usage(amount: u64, unit: &str) -> Result<u64, String> {
    if amount > 1_000_000 || !matches!(unit, "MB" | "GB") {
        return Err("error.cell.calibrate".into());
    }
    quota_bytes(amount, unit).ok_or_else(|| "error.cell.calibrate".to_string())
}

pub(crate) fn recent_days(days: &[Day], today: Date) -> Vec<Day> {
    let mut out = Vec::with_capacity(30);
    for back in (0..30).rev() {
        let date = add_days(today, -(back as i64));
        let key = date.key();
        let found = days.iter().find(|item| item.date == key);
        out.push(Day { date: key, rx: found.map(|item| item.rx).unwrap_or(0), tx: found.map(|item| item.tx).unwrap_or(0) });
    }
    out
}

pub(crate) fn add_days(date: Date, delta: i64) -> Date {
    civil_from_days(days_from_civil(date).saturating_add(delta))
}

fn days_from_civil(date: Date) -> i64 {
    let mut year = i64::from(date.year);
    let month = i64::from(date.month);
    let day = i64::from(date.day);
    year -= i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = (year - era * 400) as u64;
    let mp = (if month > 2 { month - 3 } else { month + 9 }) as u64;
    let doy = (153 * mp + 2) / 5 + day as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe as i64 - 719468
}

fn civil_from_days(z: i64) -> Date {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    Date { year: year as i32, month: month as u32, day: day as u32 }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => 0,
    }
}

struct Engine {
    ledger: Ledger,
    alerts: AlertBook,
    quota: Quota,
    dirty: bool,
    last_write: Option<Instant>,
    applied_cutoff: Option<bool>,
    cutoff_fails: u32,
    cutoff_failed_for: Option<bool>,
}

static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);

fn with_engine<T>(root: &Path, f: impl FnOnce(&mut Engine) -> T) -> T {
    let mut guard = ENGINE.lock().unwrap_or_else(|err| err.into_inner());
    if guard.is_none() {
        *guard = Some(Engine::load(root));
    }
    if let Some(engine) = guard.as_mut() {
        f(engine)
    } else {
        let mut engine = Engine::load(root);
        let value = f(&mut engine);
        *guard = Some(engine);
        value
    }
}

impl Engine {
    fn load(root: &Path) -> Self {
        let (ledger, alerts) = load_state(root);
        Self {
            ledger,
            alerts,
            quota: load_quota(root),
            dirty: false,
            last_write: None,
            applied_cutoff: None,
            cutoff_fails: 0,
            cutoff_failed_for: None,
        }
    }

    fn save_state(&mut self, root: &Path, force: bool) {
        let elapsed = self.last_write.map(|at| at.elapsed().as_secs()).unwrap_or(u64::MAX);
        if !should_persist(self.dirty, elapsed, force) {
            return;
        }
        if store_state(root, &self.ledger, &self.alerts) {
            self.dirty = false;
            self.last_write = Some(Instant::now());
        }
    }
}

pub fn tick(app: &Arc<AppState>) {
    let notices = {
        let root = app.data.clone();
        with_engine(&root, |engine| {
            let counters = read_counters();
            let today = local_today();
            if engine.ledger.ingest(&counters, today) {
                engine.dirty = true;
            }
            let mut notices = Vec::new();
            let mut force = false;
            if let Some(today) = today {
                if engine.quota.enabled {
                    let used = displayed_used(&engine.ledger.days, today, engine.quota.bill_day, &engine.ledger.offset_cycle, engine.ledger.offset);
                    let quota = quota_bytes(engine.quota.amount, &engine.quota.unit).unwrap_or(0);
                    let cycle = cycle_start(today, engine.quota.bill_day).key();
                    let (warn, over) = take_alerts(&mut engine.alerts, &cycle, used, quota, engine.quota.warn_percent);
                    if warn {
                        notices.push("warn");
                    }
                    if over {
                        notices.push("over");
                    }
                    if warn || over {
                        engine.dirty = true;
                        force = true;
                    }
                }
                sync_cutoff(engine, &root, today);
            } else if engine.applied_cutoff.is_none() {
                sync_cutoff_flag(engine, false);
            }
            engine.save_state(&root, force);
            notices
        })
    };
    if notices.is_empty() {
        return;
    }
    let lang = read_lang(&app.data);
    for kind in notices {
        let (title, body) = notice_text(&lang, kind);
        let _ = crate::forward::broadcast(&app.store, &title, &body);
    }
}

pub fn status(root: &Path) -> serde_json::Value {
    with_engine(root, |engine| status_of(engine))
}

pub fn save_quota(root: &Path, enabled: bool, amount: u64, unit: &str, bill_day: u32, warn_percent: u32, cutoff: bool) -> Result<(), String> {
    let quota = validate_quota(enabled, amount, unit, bill_day, warn_percent, cutoff)?;
    let bytes = serde_json::to_vec(&serde_json::json!({
        "enabled": quota.enabled,
        "amount": quota.amount,
        "unit": quota.unit,
        "bill_day": quota.bill_day,
        "warn_percent": quota.warn_percent,
        "cutoff": quota.cutoff,
    }))
    .map_err(|_| "error.cell.quota".to_string())?;
    crate::store::write_atomic(&root.join("traffic.json"), &bytes).map_err(|_| "error.cell.quota".to_string())?;
    with_engine(root, |engine| {
        engine.quota = quota;
        engine.cutoff_fails = 0;
        engine.cutoff_failed_for = None;
        if let Some(today) = local_today() {
            sync_cutoff(engine, root, today);
        }
    });
    Ok(())
}

pub fn calibrate(root: &Path, amount: u64, unit: &str) -> Result<(), String> {
    let desired = validate_usage(amount, unit)?;
    let today = local_today().ok_or_else(|| "error.cell.calibrate".to_string())?;
    with_engine(root, |engine| {
        let raw = cycle_bytes(&engine.ledger.days, today, engine.quota.bill_day);
        engine.ledger.offset = offset_for(raw, desired);
        engine.ledger.offset_cycle = cycle_start(today, engine.quota.bill_day).key();
        engine.dirty = true;
        engine.save_state(root, true);
        engine.cutoff_fails = 0;
        engine.cutoff_failed_for = None;
        sync_cutoff(engine, root, today);
    });
    Ok(())
}

fn status_of(engine: &Engine) -> serde_json::Value {
    let today = local_today();
    let (today_rx, today_tx, cycle_used, cycle_start_key, days) = if let Some(today) = today {
        let key = today.key();
        let found = engine.ledger.days.iter().find(|item| item.date == key);
        let used = displayed_used(&engine.ledger.days, today, engine.quota.bill_day, &engine.ledger.offset_cycle, engine.ledger.offset);
        (found.map(|item| item.rx).unwrap_or(0), found.map(|item| item.tx).unwrap_or(0), used, cycle_start(today, engine.quota.bill_day).key(), recent_days(&engine.ledger.days, today))
    } else {
        (0, 0, 0, String::new(), Vec::new())
    };
    let mut months = engine.ledger.months.clone();
    months.sort_by(|left, right| right.month.cmp(&left.month));
    let limit = quota_bytes(engine.quota.amount, &engine.quota.unit).unwrap_or(0);
    serde_json::json!({
        "ok": true,
        "clock_ok": today.is_some(),
        "today_rx": today_rx,
        "today_tx": today_tx,
        "pending_rx": engine.ledger.pending_rx,
        "pending_tx": engine.ledger.pending_tx,
        "cycle_used": cycle_used,
        "cycle_start": cycle_start_key,
        "days": days.iter().map(|item| serde_json::json!({"date": item.date, "rx": item.rx, "tx": item.tx})).collect::<Vec<_>>(),
        "months": months.iter().map(|item| serde_json::json!({"month": item.month, "rx": item.rx, "tx": item.tx})).collect::<Vec<_>>(),
        "quota": {
            "enabled": engine.quota.enabled,
            "amount": engine.quota.amount,
            "unit": engine.quota.unit,
            "bill_day": engine.quota.bill_day,
            "warn_percent": engine.quota.warn_percent,
            "cutoff": engine.quota.cutoff,
            "limit_bytes": limit,
        }
    })
}

fn sync_cutoff(engine: &mut Engine, _root: &Path, today: Date) {
    let used = displayed_used(&engine.ledger.days, today, engine.quota.bill_day, &engine.ledger.offset_cycle, engine.ledger.offset);
    let quota = quota_bytes(engine.quota.amount, &engine.quota.unit).unwrap_or(0);
    let want = cutoff_needed(engine.quota.enabled, engine.quota.cutoff, used, quota, true);
    sync_cutoff_flag(engine, want);
}

fn sync_cutoff_flag(engine: &mut Engine, want: bool) {
    if engine.applied_cutoff == Some(want) {
        return;
    }
    if engine.cutoff_fails >= 3 && engine.cutoff_failed_for == Some(want) {
        return;
    }
    if apply_table(want) {
        engine.applied_cutoff = Some(want);
        engine.cutoff_fails = 0;
        engine.cutoff_failed_for = None;
    } else {
        engine.cutoff_fails = engine.cutoff_fails.saturating_add(1);
        engine.cutoff_failed_for = Some(want);
    }
}

fn apply_table(on: bool) -> bool {
    #[cfg(target_os = "linux")]
    {
        linux_table(on)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = on;
        true
    }
}

#[cfg(target_os = "linux")]
fn linux_table(on: bool) -> bool {
    let _ = nft(&["delete", "table", "inet", "mifipanel_quota"]);
    if !on {
        return true;
    }
    let script = "\
add table inet mifipanel_quota
add chain inet mifipanel_quota forward { type filter hook forward priority 0; policy accept; }
add rule inet mifipanel_quota forward oifname \"wwan*\" drop
add rule inet mifipanel_quota forward oifname \"rmnet*\" drop
add rule inet mifipanel_quota forward oifname \"wwp*\" drop
add rule inet mifipanel_quota forward oifname \"ppp*\" drop
add rule inet mifipanel_quota forward iifname \"wwan*\" drop
add rule inet mifipanel_quota forward iifname \"rmnet*\" drop
add rule inet mifipanel_quota forward iifname \"wwp*\" drop
add rule inet mifipanel_quota forward iifname \"ppp*\" drop
";
    let path = std::env::temp_dir().join("mifipanel-quota.nft");
    if std::fs::write(&path, script).is_err() {
        return false;
    }
    let ok = nft(&["-f", &path.to_string_lossy()]);
    let _ = std::fs::remove_file(&path);
    ok
}

#[cfg(target_os = "linux")]
fn nft(args: &[&str]) -> bool {
    let mut cmd = std::process::Command::new("nft");
    cmd.args(args);
    crate::mmcli::output_within(cmd, std::time::Duration::from_secs(8)).map(|output| output.status.success()).unwrap_or(false)
}

fn read_counters() -> BTreeMap<String, (u64, u64)> {
    #[cfg(target_os = "linux")]
    {
        let mut found = BTreeMap::new();
        let Ok(text) = std::fs::read_to_string("/proc/net/dev") else { return found };
        for line in text.lines().skip(2) {
            let Some((name, rest)) = line.split_once(':') else { continue };
            let name = name.trim();
            if !is_cellular(name) {
                continue;
            }
            let numbers: Vec<u64> = rest.split_whitespace().filter_map(|item| item.parse().ok()).collect();
            if numbers.len() >= 9 {
                found.insert(name.to_string(), (numbers[0], numbers[8]));
            }
        }
        found
    }
    #[cfg(not(target_os = "linux"))]
    {
        BTreeMap::new()
    }
}

fn local_today() -> Option<Date> {
    #[cfg(target_os = "linux")]
    {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as libc::time_t;
        let mut tm = unsafe { std::mem::zeroed::<libc::tm>() };
        if unsafe { libc::localtime_r(&now, &mut tm) }.is_null() {
            return None;
        }
        clock_date(tm.tm_year + 1900, (tm.tm_mon + 1) as u32, tm.tm_mday as u32)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

fn load_quota(root: &Path) -> Quota {
    let Ok(text) = std::fs::read_to_string(root.join("traffic.json")) else { return Quota::default() };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else { return Quota::default() };
    let enabled = value.get("enabled").and_then(|item| item.as_bool()).unwrap_or(false);
    let amount = value.get("amount").and_then(|item| item.as_u64()).unwrap_or(10);
    let unit = value.get("unit").and_then(|item| item.as_str()).unwrap_or("GB");
    let bill = value.get("bill_day").and_then(|item| item.as_u64()).unwrap_or(1) as u32;
    let warn = value.get("warn_percent").and_then(|item| item.as_u64()).unwrap_or(90) as u32;
    let cutoff = value.get("cutoff").and_then(|item| item.as_bool()).unwrap_or(false);
    let unit = if matches!(unit, "MB" | "GB") { unit } else { "GB" };
    let warn = if (50..=99).contains(&warn) { warn } else { 90 };
    validate_quota(enabled, amount.max(1).min(1_000_000), unit, bill.clamp(1, 28), warn, cutoff).unwrap_or_else(|_| Quota::default())
}

fn load_state(root: &Path) -> (Ledger, AlertBook) {
    let Ok(text) = std::fs::read_to_string(root.join("traffic-state.json")) else { return (Ledger::default(), AlertBook::default()) };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else { return (Ledger::default(), AlertBook::default()) };
    let mut ledger = Ledger::default();
    if let Some(ifaces) = value.get("ifaces").and_then(|item| item.as_object()) {
        for (name, pair) in ifaces {
            let Some(pair) = pair.as_array() else { continue };
            let Some(rx) = pair.first().and_then(|item| item.as_u64()) else { continue };
            let Some(tx) = pair.get(1).and_then(|item| item.as_u64()) else { continue };
            if is_cellular(name) {
                ledger.last.insert(name.clone(), (rx, tx));
            }
        }
    }
    ledger.pending_rx = value.get("pending_rx").and_then(|item| item.as_u64()).unwrap_or(0);
    ledger.pending_tx = value.get("pending_tx").and_then(|item| item.as_u64()).unwrap_or(0);
    ledger.offset_cycle = value.get("offset_cycle").and_then(|item| item.as_str()).unwrap_or("").to_string();
    ledger.offset = value.get("offset").and_then(|item| item.as_i64()).unwrap_or(0);
    if let Some(days) = value.get("days").and_then(|item| item.as_array()) {
        for item in days {
            let Some(date) = item.get("date").and_then(|part| part.as_str()) else { continue };
            if Date::parse(date).is_none() {
                continue;
            }
            ledger.days.push(Day {
                date: date.to_string(),
                rx: item.get("rx").and_then(|part| part.as_u64()).unwrap_or(0),
                tx: item.get("tx").and_then(|part| part.as_u64()).unwrap_or(0),
            });
        }
    }
    if let Some(months) = value.get("months").and_then(|item| item.as_array()) {
        for item in months {
            let Some(month) = item.get("month").and_then(|part| part.as_str()) else { continue };
            if Date::parse(&format!("{month}-01")).is_none() {
                continue;
            }
            ledger.months.push(Month {
                month: month.to_string(),
                rx: item.get("rx").and_then(|part| part.as_u64()).unwrap_or(0),
                tx: item.get("tx").and_then(|part| part.as_u64()).unwrap_or(0),
            });
        }
    }
    prune_days(&mut ledger.days);
    prune_months(&mut ledger.months);
    let alerts = AlertBook {
        warn: string_list(value.get("alert_warn")),
        over: string_list(value.get("alert_over")),
    };
    (ledger, alerts)
}

fn string_list(value: Option<&serde_json::Value>) -> Vec<String> {
    value.and_then(|item| item.as_array()).map(|items| items.iter().filter_map(|item| item.as_str().map(|text| text.to_string())).take(8).collect()).unwrap_or_default()
}

fn store_state(root: &Path, ledger: &Ledger, alerts: &AlertBook) -> bool {
    let ifaces: serde_json::Map<String, serde_json::Value> = ledger.last.iter().map(|(name, (rx, tx))| (name.clone(), serde_json::json!([rx, tx]))).collect();
    let body = serde_json::json!({
        "ifaces": ifaces,
        "pending_rx": ledger.pending_rx,
        "pending_tx": ledger.pending_tx,
        "days": ledger.days.iter().map(|item| serde_json::json!({"date": item.date, "rx": item.rx, "tx": item.tx})).collect::<Vec<_>>(),
        "months": ledger.months.iter().map(|item| serde_json::json!({"month": item.month, "rx": item.rx, "tx": item.tx})).collect::<Vec<_>>(),
        "alert_warn": alerts.warn,
        "alert_over": alerts.over,
        "offset_cycle": ledger.offset_cycle,
        "offset": ledger.offset,
    });
    let Ok(bytes) = serde_json::to_vec(&body) else { return false };
    crate::store::write_atomic(&root.join("traffic-state.json"), &bytes).is_ok()
}

fn read_lang(root: &Path) -> String {
    let text = std::fs::read_to_string(root.join("language")).unwrap_or_default();
    match text.trim() {
        "zh-CN" | "zh-TW" | "kk" | "en" => text.trim().to_string(),
        _ => "en".into(),
    }
}

fn notice_text(lang: &str, kind: &str) -> (String, String) {
    match (lang, kind) {
        ("zh-CN", "over") => ("流量已超额".into(), "本周期流量已用完".into()),
        ("zh-CN", _) => ("流量提醒".into(), "本周期流量已达到提醒阈值".into()),
        ("zh-TW", "over") => ("流量已超額".into(), "本週期流量已用完".into()),
        ("zh-TW", _) => ("流量提醒".into(), "本週期流量已達到提醒閾值".into()),
        ("kk", "over") => ("Трафик шегі".into(), "Осы кезеңдегі трафик шегі таусылды".into()),
        ("kk", _) => ("Трафик ескертуі".into(), "Осы кезеңдегі трафик ескерту шегіне жетті".into()),
        (_, "over") => ("Data limit reached".into(), "This billing period has used the full allowance".into()),
        _ => ("Data usage".into(), "This billing period reached the alert threshold".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: i32, month: u32, day: u32) -> Date {
        Date { year, month, day }
    }

    fn counters(name: &str, rx: u64, tx: u64) -> BTreeMap<String, (u64, u64)> {
        let mut map = BTreeMap::new();
        map.insert(name.into(), (rx, tx));
        map
    }

    #[test]
    fn counters_restart_and_cross_days_without_going_negative() {
        let mut ledger = Ledger::default();
        let mut sample = counters("wwan0", 1000, 400);
        sample.insert("eth0".into(), (9_000_000, 9_000_000));
        assert!(ledger.ingest(&sample, Some(date(2026, 11, 30))));
        assert!(ledger.days.is_empty());
        assert!(!ledger.last.contains_key("eth0"));
        sample.insert("wwan0".into(), (1100, 450));
        ledger.ingest(&sample, Some(date(2026, 11, 30)));
        assert_eq!(ledger.days, vec![Day { date: "2026-11-30".into(), rx: 100, tx: 50 }]);
        sample.insert("wwan0".into(), (20, 5));
        ledger.ingest(&sample, Some(date(2026, 11, 30)));
        assert_eq!(ledger.days[0].rx, 120);
        assert_eq!(ledger.days[0].tx, 55);
        sample.insert("rmnet_data0".into(), (30, 10));
        ledger.ingest(&sample, Some(date(2026, 11, 30)));
        sample.insert("rmnet_data0".into(), (60, 20));
        ledger.ingest(&sample, Some(date(2026, 12, 1)));
        assert_eq!(ledger.days.len(), 2);
        assert_eq!(ledger.days[1], Day { date: "2026-12-01".into(), rx: 30, tx: 10 });
        assert_eq!(ledger.months.iter().find(|item| item.month == "2026-11").map(|item| item.rx), Some(120));
        assert_eq!(ledger.months.iter().find(|item| item.month == "2026-12").map(|item| item.rx), Some(30));
    }

    #[test]
    fn unsynced_clock_waits_then_joins_the_real_day() {
        let mut ledger = Ledger::default();
        let sample = counters("ppp0", 500, 50);
        assert!(clock_date(2023, 6, 1).is_none());
        ledger.ingest(&sample, None);
        assert!(ledger.days.is_empty());
        assert_eq!(ledger.pending_rx, 0);
        let later = counters("ppp0", 800, 90);
        ledger.ingest(&later, None);
        assert_eq!((ledger.pending_rx, ledger.pending_tx), (300, 40));
        ledger.ingest(&later, Some(date(2026, 11, 30)));
        assert_eq!((ledger.pending_rx, ledger.pending_tx), (0, 0));
        assert_eq!(ledger.days, vec![Day { date: "2026-11-30".into(), rx: 300, tx: 40 }]);
    }

    #[test]
    fn keeps_sixty_two_days_and_twenty_four_months() {
        let mut ledger = Ledger::default();
        let mut rx = 0u64;
        for index in 0..70 {
            rx += 1;
            let mut sample = counters("wwan0", rx, 0);
            sample.insert("wwp0s1".into(), (index as u64, 0));
            let day = add_days(date(2024, 1, 1), index as i64);
            ledger.ingest(&sample, Some(day));
        }
        assert_eq!(ledger.days.len(), 62);
        assert_eq!(ledger.days.first().map(|item| item.date.as_str()), Some("2024-01-09"));
        assert_eq!(ledger.days.last().map(|item| item.date.as_str()), Some("2024-03-10"));
        assert!(ledger.months.len() <= 24);
    }

    #[test]
    fn billing_cycle_starts_on_the_right_day() {
        assert_eq!(cycle_start(date(2026, 11, 1), 1), date(2026, 11, 1));
        assert_eq!(cycle_start(date(2026, 11, 30), 1), date(2026, 11, 1));
        assert_eq!(cycle_start(date(2026, 11, 3), 5), date(2026, 10, 5));
        assert_eq!(cycle_start(date(2026, 1, 3), 15), date(2025, 12, 15));
        assert_eq!(cycle_start(date(2026, 3, 1), 28), date(2026, 2, 28));
        assert_eq!(cycle_start(date(2024, 3, 1), 29), date(2024, 2, 28));
        let days = vec![
            Day { date: "2026-10-05".into(), rx: 100, tx: 0 },
            Day { date: "2026-11-03".into(), rx: 10, tx: 0 },
            Day { date: "2026-11-05".into(), rx: 40, tx: 7 },
            Day { date: "2026-11-30".into(), rx: 5, tx: 1 },
        ];
        assert_eq!(cycle_bytes(&days, date(2026, 11, 30), 5), 53);
        assert_eq!(cycle_bytes(&days, date(2026, 11, 3), 5), 110);
        assert_eq!(add_days(date(2026, 3, 1), -1), date(2026, 2, 28));
        assert_eq!(add_days(date(2024, 3, 1), -1), date(2024, 2, 29));
        assert_eq!(add_days(date(2026, 1, 1), -1), date(2025, 12, 31));
        assert_eq!(civil_from_days(days_from_civil(date(2026, 11, 30))), date(2026, 11, 30));
    }

    #[test]
    fn alerts_fire_once_per_cycle_and_calibration_is_an_offset() {
        let mut book = AlertBook::default();
        assert_eq!(take_alerts(&mut book, "2026-11-01", 899, 1000, 90), (false, false));
        assert_eq!(take_alerts(&mut book, "2026-11-01", 900, 1000, 90), (true, false));
        assert_eq!(take_alerts(&mut book, "2026-11-01", 950, 1000, 90), (false, false));
        assert_eq!(take_alerts(&mut book, "2026-11-01", 1000, 1000, 90), (false, true));
        assert_eq!(take_alerts(&mut book, "2026-11-01", 1500, 1000, 90), (false, false));
        assert_eq!(take_alerts(&mut book, "2026-12-01", 1500, 1000, 90), (true, true));
        assert_eq!(take_alerts(&mut book, "2026-12-01", 1500, 1000, 90), (false, false));
        assert_eq!(take_alerts(&mut book, "2026-11-01", 1500, 1000, 90), (false, false));
        let mut both = AlertBook::default();
        assert_eq!(take_alerts(&mut both, "2026-11-05", 1000, 1000, 90), (true, true));
        assert_eq!(offset_for(1000, 2500), 1500);
        assert_eq!(apply_offset(1000, 1500), 2500);
        assert_eq!(offset_for(1000, 100), -900);
        assert_eq!(apply_offset(1000, -900), 100);
        assert_eq!(apply_offset(50, -1000), 0);
        let days = vec![Day { date: "2026-11-05".into(), rx: 800, tx: 200 }];
        assert_eq!(displayed_used(&days, date(2026, 11, 30), 5, "2026-11-05", 1500), 2500);
        assert_eq!(displayed_used(&days, date(2026, 11, 30), 5, "2026-10-05", 1500), 1000);
        assert!(!cutoff_needed(true, true, 99, 100, true));
        assert!(cutoff_needed(true, true, 100, 100, true));
        assert!(!cutoff_needed(true, false, 100, 100, true));
        assert!(!cutoff_needed(false, true, 100, 100, true));
        assert!(!cutoff_needed(true, true, 100, 100, false));
        assert!(!should_persist(false, 1000, true));
        assert!(!should_persist(true, 299, false));
        assert!(should_persist(true, 300, false));
        assert!(should_persist(true, 0, true));
        assert_eq!(validate_quota(true, 0, "GB", 1, 90, false).unwrap_err(), "error.cell.quota");
        assert_eq!(validate_quota(true, 10, "TB", 1, 90, false).unwrap_err(), "error.cell.quota");
        assert_eq!(validate_quota(true, 10, "GB", 29, 90, false).unwrap_err(), "error.cell.quota");
        assert_eq!(validate_quota(true, 10, "GB", 1, 49, false).unwrap_err(), "error.cell.quota");
        assert!(validate_quota(false, 10, "MB", 28, 99, true).is_ok());
        assert_eq!(validate_usage(0, "MB").unwrap(), 0);
        assert!(is_cellular("wwan0") && is_cellular("rmnet_data0") && is_cellular("wwp0s20f0u2") && is_cellular("ppp0"));
        assert!(!is_cellular("eth0") && !is_cellular("wlan0") && !is_cellular("lo"));
        assert_eq!(quota_bytes(2, "MB"), Some(2 * 1024 * 1024));
        assert_eq!(notice_text("en", "warn").0, "Data usage");
        assert_eq!(notice_text("zh-CN", "over").0, "流量已超额");
    }
}
