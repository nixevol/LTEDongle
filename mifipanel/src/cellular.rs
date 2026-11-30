//! 飞行模式、SIM PIN 和网络模式。流量统计在 traffic.rs。

#[path = "traffic.rs"]
pub(crate) mod traffic;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crate::mmcli::{self, ModeChoice};

static DESIRED: AtomicBool = AtomicBool::new(false);
static LOADED: AtomicBool = AtomicBool::new(false);
static AIR_LOCK: Mutex<()> = Mutex::new(());

#[cfg(target_os = "linux")]
struct Presence {
    node: String,
    desired: bool,
    done: bool,
    fails: u32,
    /// 上一次确认对齐的时刻。飞行模式开着时隔一阵再看一眼。
    at: Option<std::time::Instant>,
}

#[cfg(target_os = "linux")]
static PRESENCE: Mutex<Presence> = Mutex::new(Presence { node: String::new(), desired: false, done: false, fails: 0, at: None });

/// 飞行模式开着时，每隔这么久核对一次射频是不是真的还关着。
/// ModemManager 重新启用基带时会把射频打开，它自己并不知道我们关过。
#[cfg(target_os = "linux")]
const AIR_RECHECK: std::time::Duration = std::time::Duration::from_secs(60);

#[cfg(target_os = "linux")]
const AIR_TRIES: u32 = 12;

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn airplane_desired() -> bool {
    DESIRED.load(Ordering::Relaxed)
}

pub fn load_airplane(root: &Path) {
    DESIRED.store(read_airplane(root), Ordering::Relaxed);
    LOADED.store(true, Ordering::Relaxed);
}

fn read_airplane(root: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(root.join("airplane.json")) else { return false };
    #[derive(serde::Deserialize)]
    struct File {
        #[serde(default)]
        on: bool,
    }
    serde_json::from_str::<File>(&text).map(|file| file.on).unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn write_airplane(root: &Path, on: bool) -> Result<(), String> {
    let bytes = serde_json::to_vec(&serde_json::json!({ "on": on })).map_err(|_| "error.cell.air".to_string())?;
    crate::store::write_atomic(&root.join("airplane.json"), &bytes).map_err(|_| "error.cell.air".to_string())
}

pub fn set_airplane(root: &Path, on: bool) -> Result<(), String> {
    let _guard = AIR_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    #[cfg(target_os = "linux")]
    {
        let node = qmi_node().ok_or_else(|| "error.cell.modem".to_string())?;
        if let Err(err) = set_operating(&node, on) {
            // 没确认切过去就拨回原来的状态。否则页面上是关的，射频却可能已经停了。
            let _ = qmi_action(&node, operating_action(!on));
            return Err(err);
        }
        if let Err(err) = write_airplane(root, on) {
            let _ = set_operating(&node, !on);
            return Err(err);
        }
        DESIRED.store(on, Ordering::Relaxed);
        mark_done(&node, on);
        mmcli::invalidate_radio();
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (root, on);
        Err("error.cell.air".into())
    }
}

/// 基带出现后，只在实际射频和保存的期望不一致时发命令。已经对齐就不再碰；
/// 飞行模式开着时每分钟只读一次状态核对。
pub fn reconcile_airplane(root: &Path) {
    let _guard = AIR_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    if !LOADED.load(Ordering::Relaxed) {
        DESIRED.store(read_airplane(root), Ordering::Relaxed);
        LOADED.store(true, Ordering::Relaxed);
    }
    #[cfg(target_os = "linux")]
    {
        let desired = DESIRED.load(Ordering::Relaxed);
        let Some(node) = qmi_node() else {
            clear_presence();
            return;
        };
        if presence_done(&node, desired) || presence_gave_up(&node, desired) {
            return;
        }
        match read_operating(&node) {
            Some(actual) if actual == desired => mark_done(&node, desired),
            Some(_) => match set_operating(&node, desired) {
                Ok(()) => {
                    mark_done(&node, desired);
                    mmcli::invalidate_radio();
                }
                Err(_) => note_fail(&node, desired),
            },
            None => note_fail(&node, desired),
        }
    }
}

#[cfg(target_os = "linux")]
fn mark_done(node: &str, desired: bool) {
    let mut slot = PRESENCE.lock().unwrap_or_else(|err| err.into_inner());
    *slot = Presence { node: node.to_string(), desired, done: true, fails: 0, at: Some(std::time::Instant::now()) };
}

#[cfg(target_os = "linux")]
fn clear_presence() {
    let mut slot = PRESENCE.lock().unwrap_or_else(|err| err.into_inner());
    *slot = Presence { node: String::new(), desired: false, done: false, fails: 0, at: None };
}

#[cfg(target_os = "linux")]
fn presence_done(node: &str, desired: bool) -> bool {
    let slot = PRESENCE.lock().unwrap_or_else(|err| err.into_inner());
    if !(slot.done && slot.node == node && slot.desired == desired) {
        return false;
    }
    // 射频该开着的时候不用回头看；该关着的时候到点再核对一次。
    !desired || slot.at.is_some_and(|at| at.elapsed() < AIR_RECHECK)
}

#[cfg(target_os = "linux")]
fn presence_gave_up(node: &str, desired: bool) -> bool {
    let slot = PRESENCE.lock().unwrap_or_else(|err| err.into_inner());
    !slot.done && slot.node == node && slot.desired == desired && slot.fails >= AIR_TRIES
}

#[cfg(target_os = "linux")]
fn note_fail(node: &str, desired: bool) {
    let mut slot = PRESENCE.lock().unwrap_or_else(|err| err.into_inner());
    let fails = if slot.node == node && slot.desired == desired { slot.fails.saturating_add(1) } else { 1 };
    *slot = Presence { node: node.to_string(), desired, done: false, fails, at: None };
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct PinView {
    pub present: bool,
    pub enabled: Option<bool>,
    pub lock: String,
    pub pin_retries: Option<u32>,
    pub puk_retries: Option<u32>,
}

impl Default for PinView {
    fn default() -> Self {
        Self { present: false, enabled: None, lock: "none".into(), pin_retries: None, puk_retries: None }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pin1 {
    pub enabled: Option<bool>,
    pub lock: &'static str,
    pub pin_retries: Option<u32>,
    pub puk_retries: Option<u32>,
}

impl Pin1 {
    fn unknown() -> Self {
        Self { enabled: None, lock: "none", pin_retries: None, puk_retries: None }
    }
}

pub(crate) fn pin_status() -> Result<PinView, String> {
    let modem = mmcli::active_modem().map_err(|_| "error.cell.modem".to_string())?;
    let text = mmcli::run(&["-m".into(), modem.to_string(), "-K".into()]).map_err(|_| "error.cell.modem".to_string())?;
    let facts = mmcli::facts_from_kv(&text);
    if !mmcli::sim_present(&facts) {
        return Ok(PinView::default());
    }
    let retries = mmcli::parse_unlock_retries(&text);
    let qmi = read_pin1();
    let lock = merge_lock(&facts.unlock, &facts.state, qmi.lock);
    let enabled = if lock != "none" { Some(true) } else { qmi.enabled };
    Ok(PinView {
        present: true,
        enabled,
        lock,
        pin_retries: retries.pin.or(qmi.pin_retries),
        puk_retries: retries.puk.or(qmi.puk_retries),
    })
}

pub(crate) fn pin_action(action: &str, pin: &str, next: &str, puk: &str, confirmed: bool) -> Result<(), String> {
    if action.len() > 16 || pin.len() > 8 || next.len() > 8 || puk.len() > 8 {
        return Err(if action == "puk" { "error.cell.puk" } else { "error.cell.pin" }.into());
    }
    let status = pin_status()?;
    if !status.present {
        return Err("error.cell.nosim".into());
    }
    let sim = current_sim()?;
    match action {
        "unlock" => {
            if status.lock != "pin" {
                return Err("error.cell.pinFail".into());
            }
            require_pin(pin)?;
            confirm_tries(status.pin_retries, confirmed)?;
            sim_command(&sim, &[format!("--pin={pin}")])?;
        }
        "enable" => {
            if status.lock != "none" || status.enabled == Some(true) {
                return Err("error.cell.pinFail".into());
            }
            require_pin(pin)?;
            confirm_tries(status.pin_retries, confirmed)?;
            sim_command(&sim, &["--enable-pin".into(), format!("--pin={pin}")])?;
        }
        "disable" => {
            if status.lock != "none" || status.enabled == Some(false) {
                return Err("error.cell.pinFail".into());
            }
            require_pin(pin)?;
            confirm_tries(status.pin_retries, confirmed)?;
            sim_command(&sim, &["--disable-pin".into(), format!("--pin={pin}")])?;
        }
        "change" => {
            if status.lock != "none" || status.enabled == Some(false) {
                return Err("error.cell.pinFail".into());
            }
            require_pin(pin)?;
            require_pin(next)?;
            confirm_tries(status.pin_retries, confirmed)?;
            sim_command(&sim, &[format!("--change-pin={next}"), format!("--pin={pin}")])?;
        }
        "puk" => {
            if status.lock != "puk" {
                return Err("error.cell.pinFail".into());
            }
            if !mmcli::puk_digits(puk) {
                return Err("error.cell.puk".into());
            }
            require_pin(next)?;
            confirm_tries(status.puk_retries, confirmed)?;
            sim_command(&sim, &[format!("--puk={puk}"), format!("--pin={next}")])?;
        }
        _ => return Err("error.cell.pinFail".into()),
    }
    mmcli::invalidate_radio();
    Ok(())
}

fn require_pin(pin: &str) -> Result<(), String> {
    if mmcli::pin_digits(pin) { Ok(()) } else { Err("error.cell.pin".into()) }
}

fn confirm_tries(retries: Option<u32>, confirmed: bool) -> Result<(), String> {
    if retries == Some(0) {
        Err("error.cell.pinFail".into())
    } else if retries == Some(1) && !confirmed {
        Err("error.cell.pinLast".into())
    } else {
        Ok(())
    }
}

fn current_sim() -> Result<String, String> {
    let modem = mmcli::active_modem().map_err(|_| "error.cell.modem".to_string())?;
    let text = mmcli::run(&["-m".into(), modem.to_string(), "-K".into()]).map_err(|_| "error.cell.modem".to_string())?;
    let facts = mmcli::facts_from_kv(&text);
    mmcli::sim_index(&facts.sim).map(|index| index.to_string()).ok_or_else(|| "error.cell.nosim".to_string())
}

fn sim_command(sim: &str, args: &[String]) -> Result<(), String> {
    if !sim.chars().all(|ch| ch.is_ascii_digit()) || sim.is_empty() {
        return Err("error.cell.nosim".into());
    }
    let mut full = vec!["-i".into(), sim.to_string()];
    full.extend(args.iter().cloned());
    match mmcli::run(&full) {
        Ok(text) if text.to_ascii_lowercase().contains("successfully") => Ok(()),
        _ => Err("error.cell.pinFail".into()),
    }
}

pub(crate) fn merge_lock(mm_unlock: &str, mm_state: &str, qmi_lock: &str) -> String {
    let mm = match mm_unlock {
        "sim-puk" => "puk",
        "sim-pin" => "pin",
        _ if mm_state == "locked" => "pin",
        _ => "none",
    };
    if mm == "puk" || qmi_lock == "puk" {
        "puk".into()
    } else if mm == "pin" || qmi_lock == "pin" {
        "pin".into()
    } else {
        "none".into()
    }
}

pub(crate) fn parse_pin1(text: &str) -> Pin1 {
    let state = field(text, "PIN1 state").to_ascii_lowercase();
    let pin_retries = field(text, "PIN1 retries").parse().ok();
    let puk_retries = field(text, "PUK1 retries").parse().ok();
    let (enabled, lock) = match state.as_str() {
        "disabled" => (Some(false), "none"),
        "enabled-verified" => (Some(true), "none"),
        "enabled-not-verified" => (Some(true), "pin"),
        "blocked" | "permanently-blocked" => (Some(true), "puk"),
        _ => (None, "none"),
    };
    Pin1 { enabled, lock, pin_retries, puk_retries }
}

fn read_pin1() -> Pin1 {
    #[cfg(target_os = "linux")]
    {
        let Some(node) = qmi_node() else { return Pin1::unknown() };
        let Ok(text) = qmi_action(&node, "--uim-get-card-status") else { return Pin1::unknown() };
        parse_pin1(&text)
    }
    #[cfg(not(target_os = "linux"))]
    {
        Pin1::unknown()
    }
}

pub(crate) fn mode_list() -> Result<(Vec<ModeChoice>, Option<ModeChoice>), String> {
    let modem = mmcli::active_modem().map_err(|_| "error.cell.modem".to_string())?;
    let text = mmcli::run(&["-m".into(), modem.to_string(), "-K".into()]).map_err(|_| "error.cell.modem".to_string())?;
    let facts = mmcli::facts_from_kv(&text);
    if facts.modes.is_empty() {
        return Err("error.cell.mode".into());
    }
    Ok((facts.modes, facts.current))
}

pub(crate) fn apply_mode(allowed: &[String], preferred: &str) -> Result<(), String> {
    if allowed.len() > 4 || preferred.len() > 8 || allowed.iter().any(|item| item.len() > 8) {
        return Err("error.cell.mode".into());
    }
    let modem = mmcli::active_modem().map_err(|_| "error.cell.modem".to_string())?;
    let text = mmcli::run(&["-m".into(), modem.to_string(), "-K".into()]).map_err(|_| "error.cell.modem".to_string())?;
    let facts = mmcli::facts_from_kv(&text);
    let choice = mmcli::select_mode(&facts.modes, allowed, preferred)?;
    let mut args = vec!["-m".into(), modem.to_string()];
    args.extend(mmcli::mode_args(&choice));
    let out = mmcli::run(&args).map_err(|_| "error.cell.modeFail".to_string())?;
    if !out.to_ascii_lowercase().contains("successfully set current modes") {
        return Err("error.cell.modeFail".into());
    }
    mmcli::invalidate_radio();
    Ok(())
}

pub(crate) fn parse_operating_mode(text: &str) -> Option<bool> {
    match field(text, "Mode").to_ascii_lowercase().as_str() {
        "online" => Some(false),
        "low-power" | "persistent-low-power" | "mode-only-low-power" | "offline" => Some(true),
        _ => None,
    }
}

fn field(text: &str, label: &str) -> String {
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix(label) else { continue };
        let rest = rest.trim_start();
        if !rest.starts_with(':') {
            continue;
        }
        return rest.trim_start_matches(':').trim().trim_matches('\'').trim().to_string();
    }
    String::new()
}

#[cfg(target_os = "linux")]
fn qmi_node() -> Option<String> {
    let preferred = "/dev/wwan0qmi0";
    if node_ok(preferred) && Path::new(preferred).exists() {
        return Some(preferred.into());
    }
    let mut found = Vec::new();
    for entry in std::fs::read_dir("/dev").ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.contains("qmi") || name.starts_with("cdc-wdm") {
            let path = format!("/dev/{name}");
            if node_ok(&path) {
                found.push(path);
            }
        }
    }
    found.sort();
    found.into_iter().next()
}

#[cfg(target_os = "linux")]
fn node_ok(node: &str) -> bool {
    let Some(name) = node.strip_prefix("/dev/") else { return false };
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.')
}

#[cfg(target_os = "linux")]
fn qmi_action(node: &str, action: &str) -> Result<String, String> {
    const ALLOWED: &[&str] = &[
        "--dms-get-operating-mode",
        "--dms-set-operating-mode=low-power",
        "--dms-set-operating-mode=online",
        "--uim-get-card-status",
    ];
    if !node_ok(node) || !ALLOWED.contains(&action) {
        return Err("error.cell.modem".into());
    }
    let mut cmd = std::process::Command::new("qmicli");
    cmd.args(["-d", node, "--device-open-proxy", action]);
    let output = mmcli::output_within(cmd, std::time::Duration::from_secs(12)).map_err(|_| "error.cell.air".to_string())?;
    let text = strip_ansi(&format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)));
    if output.status.success() && !text.to_ascii_lowercase().contains("error:") {
        Ok(text)
    } else {
        Err("error.cell.air".into())
    }
}

#[cfg(target_os = "linux")]
fn read_operating(node: &str) -> Option<bool> {
    parse_operating_mode(&qmi_action(node, "--dms-get-operating-mode").ok()?)
}

#[cfg(target_os = "linux")]
fn set_operating(node: &str, airplane: bool) -> Result<(), String> {
    qmi_action(node, operating_action(airplane))?;
    // 基带收到命令后要一两秒才真的切过去，马上读回还是旧状态。最多等 8 秒。
    for _ in 0..16 {
        if read_operating(node) == Some(airplane) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    Err("error.cell.air".into())
}

#[cfg(target_os = "linux")]
fn operating_action(airplane: bool) -> &'static str {
    if airplane { "--dms-set-operating-mode=low-power" } else { "--dms-set-operating-mode=online" }
}

#[cfg(target_os = "linux")]
fn strip_ansi(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            while let Some(next) = chars.next() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operating_mode_and_pin1_follow_qmicli_text() {
        assert_eq!(parse_operating_mode("\tMode: 'low-power'\n\tHW restricted: 'no'\n"), Some(true));
        assert_eq!(parse_operating_mode("\tMode: 'online'\n"), Some(false));
        assert_eq!(parse_operating_mode("\tMode: 'persistent-low-power'\n"), Some(true));
        assert_eq!(parse_operating_mode("\tMode: 'shutting-down'\n"), None);
        assert_eq!(parse_operating_mode("\tModem: 'online'\n"), None);
        let card = "\
\tPIN1 state: 'enabled-verified'
\tPIN1 retries: '3'
\tPUK1 retries: '10'
\tPIN2 state: 'enabled-not-verified'
\tPIN2 retries: '3'
";
        assert_eq!(
            parse_pin1(card),
            Pin1 { enabled: Some(true), lock: "none", pin_retries: Some(3), puk_retries: Some(10) }
        );
        assert_eq!(parse_pin1("\tPIN1 state: 'disabled'\n").enabled, Some(false));
        assert_eq!(parse_pin1("\tPIN1 state: 'enabled-not-verified'\n").lock, "pin");
        assert_eq!(parse_pin1("\tPIN1 state: 'blocked'\n\tPUK1 retries: '10'\n").lock, "puk");
        assert_eq!(merge_lock("none", "registered", "none"), "none");
        assert_eq!(merge_lock("sim-pin", "locked", "none"), "pin");
        assert_eq!(merge_lock("none", "registered", "puk"), "puk");
        assert_eq!(merge_lock("sim-pin", "locked", "puk"), "puk");
    }

    #[test]
    fn last_pin_try_needs_confirmation_and_is_not_retried() {
        assert!(confirm_tries(Some(3), false).is_ok());
        assert_eq!(confirm_tries(Some(1), false).unwrap_err(), "error.cell.pinLast");
        assert!(confirm_tries(Some(1), true).is_ok());
        assert_eq!(confirm_tries(Some(0), true).unwrap_err(), "error.cell.pinFail");
        assert!(confirm_tries(None, false).is_ok());
        assert!(require_pin("1234").is_ok());
        assert_eq!(require_pin("12").unwrap_err(), "error.cell.pin");
    }
}
