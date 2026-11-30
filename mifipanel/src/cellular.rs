//! 飞行模式、SIM PIN、网络模式和蜂窝拨号。流量统计在 traffic.rs。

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
        if on {
            drop_wan();
        } else {
            // 射频回来后要等注册，不让开关接口等着，放到后台补拨。
            std::thread::spawn(|| {
                for _ in 0..12 {
                    std::thread::sleep(std::time::Duration::from_secs(5));
                    maintain_wan();
                    if wan_view().state == "activated" {
                        break;
                    }
                }
            });
        }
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

/// 蜂窝数据连接的名字。镜像里的配置和面板创建的是同一个。
const WAN_NAME: &str = "cellular";
const WAN_UUID: &str = "6f0c2a14-7e3b-4d58-9a1e-2b8c5d0e4f17";
#[cfg(target_os = "linux")]
const WAN_FILE: &str = "/etc/NetworkManager/system-connections/cellular.nmconnection";

#[cfg(target_os = "linux")]
static WAN_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WanProfile {
    pub enabled: bool,
    pub apn: String,
    pub ip: String,
    pub user: String,
    pub password: String,
    pub uuid: String,
}

impl Default for WanProfile {
    fn default() -> Self {
        Self {
            enabled: true,
            apn: String::new(),
            ip: "ipv4v6".into(),
            user: String::new(),
            password: String::new(),
            uuid: WAN_UUID.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct WanView {
    pub enabled: bool,
    pub state: String,
    pub ip: String,
}

impl Default for WanView {
    fn default() -> Self {
        Self { enabled: false, state: "unavailable".into(), ip: String::new() }
    }
}

/// APN 留空时不写 apn，由网络下发默认接入点。不开 auto-config：它要靠运营商资料库，
/// 镜像里没有这个库时直接拨号失败。
pub(crate) fn render_profile(profile: &WanProfile) -> String {
    let on = if profile.enabled { "true" } else { "false" };
    let mut gsm = String::from("auto-config=false\n");
    if !profile.apn.is_empty() {
        gsm.push_str(&format!("apn={}\n", keyfile_escape(&profile.apn)));
        if !profile.user.is_empty() {
            gsm.push_str(&format!("username={}\n", keyfile_escape(&profile.user)));
        }
        // 没有密码时标成不需要，否则填了用户名的连接会一直等密码。
        if profile.password.is_empty() {
            gsm.push_str("password-flags=4\n");
        } else {
            gsm.push_str(&format!("password={}\npassword-flags=0\n", keyfile_escape(&profile.password)));
        }
    }
    let (v4, v6) = match profile.ip.as_str() {
        "ipv4" => ("auto", "disabled"),
        "ipv6" => ("disabled", "auto"),
        _ => ("auto", "auto"),
    };
    format!("[connection]\nid={WAN_NAME}\nuuid={}\ntype=gsm\nautoconnect={on}\n\n[gsm]\n{gsm}\n[ipv4]\nmethod={v4}\n\n[ipv6]\naddr-gen-mode=default\nmethod={v6}\n\n[proxy]\n", profile.uuid)
}

pub(crate) fn parse_profile(text: &str) -> WanProfile {
    let mut profile = WanProfile::default();
    let mut section = String::new();
    let mut v4 = String::new();
    let mut v6 = String::new();
    for raw in text.lines() {
        let raw = raw.trim_end_matches('\r');
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].to_string();
            continue;
        }
        // 值只去掉等号后面的空白，结尾的空格是值的一部分（密码里可能有）。
        let Some((key, value)) = raw.trim_start().split_once('=') else { continue };
        let value = keyfile_unescape(value.trim_start());
        let value = value.as_str();
        match (section.as_str(), key.trim()) {
            ("connection", "uuid") if !value.is_empty() => profile.uuid = value.to_string(),
            ("connection", "autoconnect") => profile.enabled = !matches!(value, "false" | "no" | "0"),
            ("gsm", "apn") => profile.apn = value.to_string(),
            ("gsm", "username") => profile.user = value.to_string(),
            ("gsm", "password") => profile.password = value.to_string(),
            ("ipv4", "method") => v4 = value.to_string(),
            ("ipv6", "method") => v6 = value.to_string(),
            _ => {}
        }
    }
    profile.ip = match (v4.as_str(), v6.as_str()) {
        ("disabled", _) => "ipv6".into(),
        (_, "disabled") => "ipv4".into(),
        _ => "ipv4v6".into(),
    };
    profile
}

/// 网络管理器的配置文件读值时会吃掉开头的空格，开头的空格要写成 \s，反斜杠要写成 \\。
fn keyfile_escape(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('\t', "\\t");
    match escaped.strip_prefix(' ') {
        Some(rest) => format!("\\s{rest}"),
        None => escaped,
    }
}

fn keyfile_unescape(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// 读 `nmcli -t -f GENERAL.STATE,IP4.ADDRESS,IP6.ADDRESS connection show cellular` 的输出。
/// 连接没激活时没有 GENERAL.STATE 这一行，算未连接。地址优先给 IPv4。
pub(crate) fn parse_show(text: &str) -> (&'static str, String) {
    let mut state = "disconnected";
    let mut v4 = String::new();
    let mut v6 = String::new();
    for raw in text.lines() {
        let line = strip_color(raw.trim());
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim().replace('\\', "");
        let addr = value.split('/').next().unwrap_or("").trim().to_string();
        if key == "GENERAL.STATE" {
            state = match value.as_str() {
                "activated" => "activated",
                "activating" | "deactivating" => "activating",
                _ => "disconnected",
            };
        } else if key.starts_with("IP4.ADDRESS") && v4.is_empty() {
            v4 = addr;
        } else if key.starts_with("IP6.ADDRESS") && v6.is_empty() {
            v6 = addr;
        }
    }
    if state != "activated" {
        return (state, String::new());
    }
    (state, if v4.is_empty() { v6 } else { v4 })
}

/// `nmcli -t -f TYPE,STATE device` 里有一台空闲的 gsm 设备，说明基带已经交给网络管理器、可以拨号。
pub(crate) fn gsm_idle(text: &str) -> bool {
    text.lines().any(|raw| strip_color(raw.trim()) == "gsm:disconnected")
}

fn strip_color(text: &str) -> String {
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

/// 缺连接配置就补上；该连着却没连上、基带已经注册时再拨一次。
/// 网络管理器自己会在开机和断线时自动拨号，这里兜住它重试几次后放弃的情况。
pub fn maintain_wan() {
    #[cfg(target_os = "linux")]
    maintain_wan_linux();
}

pub fn wan_view() -> WanView {
    #[cfg(target_os = "linux")]
    {
        query_wan()
    }
    #[cfg(not(target_os = "linux"))]
    {
        WanView::default()
    }
}

/// 打开时先记下开关再拨号。拨不上（没信号、飞行模式）也算保存成功，之后由网络管理器和巡检接着拨。
pub fn set_wan(on: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        set_wan_linux(on)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = on;
        Err("error.cell.wan".into())
    }
}

/// 首页保存 APN 之后，把同一份设置写进网络管理器并重拨。APN 留空则由网络下发。
/// `modem_changed` 表示基带 1 号配置刚被改过，要重新附着一次。
pub fn sync_wan(apn: &str, ip: &str, user: &str, password: &str, modem_changed: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        sync_wan_linux(apn, ip, user, password, modem_changed)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (apn, ip, user, password, modem_changed);
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn maintain_wan_linux() {
    let _guard = WAN_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    if !nmcli_ready() {
        return;
    }
    if !std::path::Path::new(WAN_FILE).is_file() && !nm_has_cellular() {
        if write_profile(&WanProfile::default()).is_err() || load_profile().is_err() {
            return;
        }
        clear_wan_cache();
    }
    if !read_profile().enabled {
        return;
    }
    let state = query_wan_uncached().state;
    if airplane_desired() {
        // 飞行模式是直接对基带下的命令，网络管理器不知道射频关了，会一直卡在“连接中”。
        if state != "disconnected" {
            let _ = nmcli(&["-c", "no", "connection", "down", WAN_NAME], std::time::Duration::from_secs(15));
            clear_wan_cache();
        }
        return;
    }
    if matches!(state.as_str(), "activated" | "activating") {
        return;
    }
    let idle = nmcli_text(&["-c", "no", "-t", "-f", "TYPE,STATE", "device"], std::time::Duration::from_secs(5))
        .map(|text| gsm_idle(&text))
        .unwrap_or(false);
    if !idle || !registered() {
        return;
    }
    adopt_modem_apn();
    let _ = nmcli(&["-c", "no", "-w", "40", "connection", "up", WAN_NAME], std::time::Duration::from_secs(45));
    mmcli::invalidate_radio();
    clear_wan_cache();
}

/// 基带 1 号配置同时是 LTE 附着用的接入点。它里面存着 APN 时，基带不接受空 APN 拨号
/// （null-apn-disallowed），所以连接配置没写 APN 就照抄基带的。
#[cfg(target_os = "linux")]
fn adopt_modem_apn() {
    let mut profile = read_profile();
    if !profile.apn.is_empty() {
        return;
    }
    let Ok(modem) = crate::radio_adapt::apn_get() else { return };
    if modem.apn.is_empty() {
        return;
    }
    profile.apn = modem.apn;
    profile.user = modem.user;
    profile.password = modem.password;
    profile.ip = modem.ip;
    if write_profile(&profile).is_ok() {
        let _ = load_profile();
    }
}

#[cfg(target_os = "linux")]
fn drop_wan() {
    if nmcli_ready() {
        let _ = nmcli(&["-c", "no", "connection", "down", WAN_NAME], std::time::Duration::from_secs(15));
        clear_wan_cache();
    }
}

/// 关开一次射频，让基带断开后重新附着网络。飞行模式开着就不动：射频本来就关着，关掉飞行模式时自然会重新附着。
#[cfg(target_os = "linux")]
pub(crate) fn cycle_radio() {
    let _air = AIR_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    if airplane_desired() {
        return;
    }
    let Some(node) = qmi_node() else { return };
    let _ = set_operating(&node, true);
    if set_operating(&node, false).is_err() {
        let _ = set_operating(&node, false);
    }
    mmcli::invalidate_radio();
}

/// 改过基带 1 号配置后让基带用新的接入点重新附着，再等它注册回来。
/// 不这样做的话，改回空 APN 时基带还挂在旧接入点上，空 APN 拨号会被拒绝。
#[cfg(target_os = "linux")]
fn reattach() {
    if airplane_desired() {
        return;
    }
    cycle_radio();
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_secs(2));
        if registered() {
            break;
        }
    }
    mmcli::invalidate_radio();
}

#[cfg(target_os = "linux")]
fn registered() -> bool {
    let Ok(modem) = mmcli::active_modem() else { return false };
    let Ok(text) = mmcli::run(&["-m".into(), modem.to_string(), "-K".into()]) else { return false };
    matches!(mmcli::facts_from_kv(&text).registration.as_str(), "home" | "roaming")
}

#[cfg(target_os = "linux")]
fn set_wan_linux(on: bool) -> Result<(), String> {
    let _guard = WAN_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    if !nmcli_ready() {
        return Err("error.cell.wan".into());
    }
    let mut profile = read_profile();
    profile.enabled = on;
    write_profile(&profile)?;
    load_profile()?;
    if on {
        if !airplane_desired() {
            let _ = nmcli(&["-c", "no", "-w", "40", "connection", "up", WAN_NAME], std::time::Duration::from_secs(45));
        }
    } else {
        let _ = nmcli(&["-c", "no", "connection", "down", WAN_NAME], std::time::Duration::from_secs(15));
    }
    mmcli::invalidate_radio();
    clear_wan_cache();
    Ok(())
}

#[cfg(target_os = "linux")]
fn sync_wan_linux(apn: &str, ip: &str, user: &str, password: &str, modem_changed: bool) -> Result<(), String> {
    let _guard = WAN_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    if !nmcli_ready() {
        return Err("error.cell.wan".into());
    }
    let old = read_profile();
    let mut profile = old.clone();
    profile.apn = apn.trim().to_string();
    profile.ip = if matches!(ip, "ipv4" | "ipv6" | "ipv4v6") { ip.to_string() } else { "ipv4v6".into() };
    profile.user = user.trim().to_string();
    profile.password = password.to_string();
    // 基带和连接配置都没变而且已经连着，就不断开重拨。
    if !modem_changed && profile == old && query_wan_uncached().state == "activated" {
        return Ok(());
    }
    write_profile(&profile)?;
    load_profile()?;
    clear_wan_cache();
    if airplane_desired() {
        return Ok(());
    }
    if profile.enabled {
        let _ = nmcli(&["-c", "no", "connection", "down", WAN_NAME], std::time::Duration::from_secs(15));
    }
    if modem_changed {
        reattach();
    }
    if !profile.enabled {
        return Ok(());
    }
    let result = nmcli(&["-c", "no", "-w", "40", "connection", "up", WAN_NAME], std::time::Duration::from_secs(45));
    mmcli::invalidate_radio();
    clear_wan_cache();
    result
}

#[cfg(target_os = "linux")]
fn read_profile() -> WanProfile {
    std::fs::read_to_string(WAN_FILE).map(|text| parse_profile(&text)).unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn write_profile(profile: &WanProfile) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let dir = std::path::Path::new("/etc/NetworkManager/system-connections");
    std::fs::create_dir_all(dir).map_err(|_| "error.cell.wan".to_string())?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(WAN_FILE)
        .map_err(|_| "error.cell.wan".to_string())?;
    file.write_all(render_profile(profile).as_bytes()).map_err(|_| "error.cell.wan".to_string())?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn load_profile() -> Result<(), String> {
    nmcli(&["connection", "load", WAN_FILE], std::time::Duration::from_secs(8))
}

#[cfg(target_os = "linux")]
fn nm_has_cellular() -> bool {
    nmcli_text(&["-c", "no", "-t", "-f", "NAME", "connection", "show"], std::time::Duration::from_secs(5))
        .map(|text| text.lines().any(|line| strip_color(line).trim() == WAN_NAME))
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn nmcli_ready() -> bool {
    std::path::Path::new("/usr/bin/nmcli").is_file()
}

#[cfg(target_os = "linux")]
fn nmcli(args: &[&str], limit: std::time::Duration) -> Result<(), String> {
    nmcli_text(args, limit).map(|_| ())
}

#[cfg(target_os = "linux")]
fn nmcli_text(args: &[&str], limit: std::time::Duration) -> Result<String, String> {
    let mut cmd = std::process::Command::new("/usr/bin/nmcli");
    cmd.args(args).env("LANG", "C");
    let output = mmcli::output_within(cmd, limit).map_err(|_| "error.cell.wan".to_string())?;
    let text = strip_color(&format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)));
    if output.status.success() {
        Ok(text.trim().to_string())
    } else {
        eprintln!("cellular: {}", text.trim().chars().take(180).collect::<String>());
        Err("error.cell.wan".into())
    }
}

#[cfg(target_os = "linux")]
struct WanSlot {
    at: std::time::Instant,
    view: WanView,
}

#[cfg(target_os = "linux")]
static WAN_CACHE: Mutex<Option<WanSlot>> = Mutex::new(None);

/// 首页每 2 秒采样一次，这里缓存 5 秒，免得每次都跑 nmcli。
#[cfg(target_os = "linux")]
fn query_wan() -> WanView {
    {
        let slot = WAN_CACHE.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(slot) = slot.as_ref() {
            if slot.at.elapsed() < std::time::Duration::from_secs(5) {
                return slot.view.clone();
            }
        }
    }
    let view = query_wan_uncached();
    *WAN_CACHE.lock().unwrap_or_else(|err| err.into_inner()) = Some(WanSlot { at: std::time::Instant::now(), view: view.clone() });
    view
}

#[cfg(target_os = "linux")]
fn clear_wan_cache() {
    *WAN_CACHE.lock().unwrap_or_else(|err| err.into_inner()) = None;
}

#[cfg(target_os = "linux")]
fn query_wan_uncached() -> WanView {
    if !nmcli_ready() {
        return WanView::default();
    }
    let text = nmcli_text(
        &["-c", "no", "-t", "-f", "GENERAL.STATE,IP4.ADDRESS,IP6.ADDRESS", "connection", "show", WAN_NAME],
        std::time::Duration::from_secs(5),
    )
    .unwrap_or_default();
    let (state, ip) = parse_show(&text);
    WanView { enabled: read_profile().enabled, state: state.into(), ip }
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

    #[test]
    fn default_cellular_profile_autoconnects_with_network_apn() {
        let text = render_profile(&WanProfile::default());
        let shipped = include_str!("../../image/debian/UFI003_MB_V02/cellular.nmconnection").replace("\r\n", "\n");
        assert_eq!(text, shipped);
        assert_eq!(parse_profile(&text), WanProfile::default());
        assert!(text.contains("autoconnect=true\n"));
        assert!(text.contains("auto-config=false\n"));
        assert!(!text.contains("apn="));
        // nmcli 改写过的文件不写 autoconnect，默认就是自动连接。
        let rewritten = "[connection]\nid=cellular\nuuid=2fee917b-d2cf-4985-8a25-7a1f1d63c648\ntype=gsm\n\n[gsm]\n\n[ipv4]\nmethod=auto\n";
        let parsed = parse_profile(rewritten);
        assert!(parsed.enabled);
        assert_eq!(parsed.apn, "");
        assert_eq!(parsed.uuid, "2fee917b-d2cf-4985-8a25-7a1f1d63c648");
    }

    #[test]
    fn explicit_apn_roundtrips_and_selects_ip_family() {
        let profile = WanProfile {
            enabled: false,
            apn: "ctnet".into(),
            ip: "ipv4".into(),
            user: "ctnet@mycdma.cn".into(),
            password: "vnet.mobi".into(),
            uuid: "2fee917b-d2cf-4985-8a25-7a1f1d63c648".into(),
        };
        let text = render_profile(&profile);
        assert!(text.contains("auto-config=false\n"));
        assert!(text.contains("autoconnect=false\n"));
        assert!(text.contains("method=disabled\n"));
        assert_eq!(parse_profile(&text), profile);
        let spaced = WanProfile { password: " pw it's 1 ".into(), ..profile.clone() };
        let text = render_profile(&spaced);
        assert!(text.contains("\npassword=\\spw it's 1 \n"));
        assert_eq!(parse_profile(&text), spaced);
        assert_eq!(parse_profile(&text.replace('\n', "\r\n")), spaced);
        let open = render_profile(&WanProfile { password: String::new(), ..profile.clone() });
        assert!(open.contains("password-flags=4\n"));
        assert!(!open.contains("password="));
        assert_eq!(parse_profile(&open).password, "");
    }

    #[test]
    fn nmcli_show_and_device_output_are_read_from_real_samples() {
        let active = "GENERAL.STATE:activated\nIP4.ADDRESS[1]:10.21.196.156/29\nIP6.ADDRESS[1]:240e:47c:56f0:f0e:69f6:b853:f50a:42fd/64\n";
        assert_eq!(parse_show(active), ("activated", "10.21.196.156".to_string()));
        let v6 = "GENERAL.STATE:activated\nIP6.ADDRESS[1]:240e\\:47c\\:56f0::1/64\n";
        assert_eq!(parse_show(v6), ("activated", "240e:47c:56f0::1".to_string()));
        assert_eq!(parse_show("GENERAL.STATE:activating\n"), ("activating", String::new()));
        assert_eq!(parse_show(""), ("disconnected", String::new()));
        let devices = "ethernet:connected\nbridge:connected (externally)\nloopback:connected (externally)\n\u{1b}[31mgsm:disconnected\u{1b}[0m\nwifi:unmanaged\n";
        assert!(gsm_idle(devices));
        assert!(!gsm_idle("gsm:unavailable\n"));
        assert!(!gsm_idle("gsm:connected\n"));
    }
}
