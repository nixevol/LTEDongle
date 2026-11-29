use serde::{Deserialize, Serialize};
use std::fs;
#[cfg(target_os = "linux")]
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const NV_ITEM_IMEI: u16 = 550;
const DIAG_NV_READ: u8 = 0x26;
const DIAG_NV_WRITE: u8 = 0x27;
const DIAG_SPC: u8 = 0x41;

static CACHE: Mutex<String> = Mutex::new(String::new());
static DIAG_LOCK: Mutex<()> = Mutex::new(());

pub fn cached() -> String {
    CACHE.lock().expect("IMEI 缓存").clone()
}

pub fn remember(imei: &str) {
    if !imei.is_empty() {
        *CACHE.lock().expect("IMEI 缓存") = imei.to_string();
    }
}

pub fn refresh_cache() {
    if let Ok(imei) = read() {
        remember(&imei);
    }
}

pub fn validate(imei: &str) -> Result<(), String> {
    if imei.len() != 15 || !imei.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("error.imei.length".into());
    }
    let digits: Vec<u8> = imei.bytes().map(|byte| byte - b'0').collect();
    let expect = luhn_digit(&digits[..14]);
    if digits[14] != expect {
        return Err(format!("error.imei.check|{expect}"));
    }
    Ok(())
}

pub fn random_like(current: &str) -> String {
    let tac: String = if current.len() >= 8 && current.as_bytes()[..8].iter().all(|byte| byte.is_ascii_digit()) {
        current[..8].to_string()
    } else {
        "86000000".into()
    };
    let mut body = tac;
    let tick = SystemTime::now().duration_since(UNIX_EPOCH).map(|item| item.as_nanos()).unwrap_or(1);
    let mut state = tick ^ 0x9E37_79B9_7F4A_7C15;
    for _ in 0..6 {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        body.push(char::from(b'0' + (state % 10) as u8));
    }
    let digits: Vec<u8> = body.bytes().map(|byte| byte - b'0').collect();
    body.push(char::from(b'0' + luhn_digit(&digits)));
    body
}

pub fn read() -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        if std::path::Path::new("/dev/rpmsg_ctrl2").exists() {
            let _guard = DIAG_LOCK.lock().expect("DIAG 锁");
            if let Ok(mut port) = open_diag() {
                if let Ok(data) = nv_read(&mut port, NV_ITEM_IMEI) {
                    if let Some(imei) = nv550_to_imei(&data) {
                        if validate(&imei).is_ok() {
                            return Ok(imei);
                        }
                    }
                }
            }
        }
        read_qmi()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("error.imei.device".into())
    }
}

#[cfg(target_os = "linux")]
fn read_qmi() -> Result<String, String> {
    let device = qmi_device().ok_or_else(|| "error.imei.noread".to_string())?;
    let output = std::process::Command::new("qmicli")
        .args(["-d", &device, "--dms-get-ids", "--device-open-proxy"])
        .output()
        .map_err(|_| "error.imei.noread".to_string())?;
    let text = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let imei = parse_imei_line(&text).ok_or_else(|| "error.imei.noread".to_string())?;
    validate(&imei)?;
    Ok(imei)
}

fn parse_imei_line(text: &str) -> Option<String> {
    for line in text.lines() {
        if !line.to_ascii_lowercase().contains("imei") {
            continue;
        }
        let digits: String = line.chars().filter(|ch| ch.is_ascii_digit()).collect();
        if digits.len() == 15 {
            return Some(digits);
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn qmi_device() -> Option<String> {
    let mut found = Vec::new();
    let entries = std::fs::read_dir("/dev").ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.contains("qmi") || name.starts_with("cdc-wdm") {
            found.push(format!("/dev/{name}"));
        }
    }
    found.sort();
    found.into_iter().next()
}

pub fn save(imei: &str) -> Result<(), String> {
    validate(imei)?;
    #[cfg(target_os = "linux")]
    {
        let _guard = DIAG_LOCK.lock().expect("DIAG 锁");
        let mut port = open_diag()?;
        let current = nv_read(&mut port, NV_ITEM_IMEI).ok().and_then(|data| nv550_to_imei(&data));
        let force = std::env::var("IMEITOOL_FORCE").ok().as_deref() == Some("1");
        if current.as_deref() != Some(imei) || force {
            spc_unlock(&mut port);
            nv_write(&mut port, NV_ITEM_IMEI, &imei_to_nv550(imei))?;
            let got = nv_read(&mut port, NV_ITEM_IMEI).and_then(|data| nv550_to_imei(&data).ok_or_else(|| "error.imei.parse".to_string()))?;
            if got != imei {
                return Err("error.imei.mismatch".into());
            }
            drop(port);
            restart_modemmanager();
        }
        let path = conf_path();
        fs::write(&path, format!("{imei}\n")).map_err(|_| "error.imei.save".to_string())?;
        remember(imei);
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = imei;
        Err("error.imei.writeDevice".into())
    }
}

pub fn invoked_as_tool() -> bool {
    let args: Vec<String> = std::env::args().collect();
    let name = args.first().and_then(|path| std::path::Path::new(path).file_name()).and_then(|name| name.to_str()).unwrap_or("");
    name.starts_with("imeitool") || args.get(1).map(|item| item == "imeitool").unwrap_or(false)
}

pub fn cli() -> i32 {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(|item| item == "imeitool").unwrap_or(false) {
        args.remove(0);
    }
    let cmd = args.first().map(String::as_str).unwrap_or("");
    match cmd {
        "read" => match read() {
            Ok(imei) => {
                println!("{imei}");
                0
            }
            Err(err) => {
                eprintln!("{err}");
                1
            }
        },
        "save" => {
            let imei = if let Some(value) = args.get(1) {
                value.trim().to_string()
            } else {
                fs::read_to_string(conf_path()).unwrap_or_default().trim().to_string()
            };
            if validate(&imei).is_err() {
                eprintln!("usage: imeitool save <15-digit IMEI>\n  or write the IMEI to {} and run imeitool save", conf_path().display());
                return 2;
            }
            match save(&imei) {
                Ok(()) => {
                    println!("{imei}");
                    0
                }
                Err(err) => {
                    eprintln!("{err}");
                    1
                }
            }
        }
        _ => {
            eprintln!("imeitool - read or write the baseband IMEI\n\nusage:\n  imeitool read\n  imeitool save <15-digit IMEI>");
            2
        }
    }
}

fn conf_path() -> PathBuf {
    std::env::var("IMEITOOL_CONF").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("/etc/imei.conf"))
}

fn luhn_digit(body: &[u8]) -> u8 {
    let mut sum = 0u32;
    for (index, digit) in body.iter().rev().enumerate() {
        let mut value = u32::from(*digit);
        if index % 2 == 0 {
            value *= 2;
            if value > 9 {
                value -= 9;
            }
        }
        sum += value;
    }
    ((10 - (sum % 10)) % 10) as u8
}

fn imei_to_nv550(imei: &str) -> Vec<u8> {
    let digits: Vec<u8> = imei.bytes().map(|byte| byte - b'0').collect();
    let mut nv = vec![0x08, (digits[0] << 4) | 0x0A];
    for index in 0..7 {
        nv.push((digits[2 + index * 2] << 4) | digits[1 + index * 2]);
    }
    nv
}

fn nv550_to_imei(nv: &[u8]) -> Option<String> {
    if nv.len() < 9 || nv[0] != 0x08 {
        return None;
    }
    let mut text = String::new();
    text.push(char::from(b'0' + (nv[1] >> 4)));
    for byte in &nv[2..=8] {
        text.push(char::from(b'0' + (byte & 0x0F)));
        text.push(char::from(b'0' + (byte >> 4)));
    }
    if text.len() < 15 {
        return None;
    }
    Some(text[..15].to_string())
}

#[cfg(target_os = "linux")]
fn restart_modemmanager() {
    let script = Path::new("/etc/init.d/modemmanager");
    if script.is_file() {
        let _ = std::process::Command::new(script).arg("restart").status();
        return;
    }
    let _ = std::process::Command::new("systemctl").args(["restart", "ModemManager"]).status();
}

pub fn schedule_reboot() {
    #[cfg(target_os = "linux")]
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(800));
        let _ = std::process::Command::new("systemctl").args(["reboot"]).status();
    });
}

#[cfg(target_os = "linux")]
struct DiagPort {
    file: std::fs::File,
}

#[cfg(target_os = "linux")]
fn open_diag() -> Result<DiagPort, String> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let before = rpmsg_nodes();
    if !std::path::Path::new("/dev/rpmsg_ctrl2").exists() {
        return Err("error.imei.diag".into());
    }
    let ctrl = fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_RDWR).open("/dev/rpmsg_ctrl2").map_err(|_| "error.imei.diag".to_string())?;
    let mut info = RpmsgEptInfo { name: [0; 32], src: 0xFFFF_FFFF, dst: 0xFFFF_FFFF };
    info.name[..4].copy_from_slice(b"DIAG");
    let rc = unsafe { libc::ioctl(ctrl.as_raw_fd(), 0x4028_b501, &info) };
    drop(ctrl);
    if rc != 0 {
        return Err("error.imei.diag".into());
    }
    let mut dev = String::new();
    for _ in 0..20 {
        for node in rpmsg_nodes() {
            if !before.contains(&node) {
                dev = node;
            }
        }
        if !dev.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    if dev.is_empty() {
        return Err("error.imei.diag".into());
    }
    let mut file = fs::OpenOptions::new().read(true).write(true).open(&dev).map_err(|_| "error.imei.diag".to_string())?;
    let mut buf = [0u8; 4096];
    let _ = read_timeout(file.as_raw_fd(), &mut file, &mut buf, Duration::from_millis(200));
    Ok(DiagPort { file })
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct RpmsgEptInfo {
    name: [u8; 32],
    src: u32,
    dst: u32,
}

#[cfg(target_os = "linux")]
fn rpmsg_nodes() -> Vec<String> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir("/dev") else { return found };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("rpmsg") && !name.contains("ctrl") && name[5..].chars().all(|ch| ch.is_ascii_digit()) {
            found.push(entry.path().to_string_lossy().to_string());
        }
    }
    found.sort();
    found
}

#[cfg(target_os = "linux")]
fn read_timeout(fd: i32, file: &mut std::fs::File, buf: &mut [u8], timeout: Duration) -> std::io::Result<usize> {
    let mut poll = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    let rc = unsafe { libc::poll(&mut poll, 1, timeout.as_millis() as i32) };
    if rc == 0 {
        return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout"));
    }
    if rc < 0 {
        return Err(std::io::Error::last_os_error());
    }
    file.read(buf)
}

#[cfg(target_os = "linux")]
fn diag_cmd(port: &mut DiagPort, packet: &[u8], timeout: Duration) -> Result<Vec<u8>, String> {
    use std::os::unix::io::AsRawFd;
    port.file.write_all(packet).map_err(|err| err.to_string())?;
    let deadline = std::time::Instant::now() + timeout;
    let mut buf = [0u8; 8192];
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Err("error.imei.diag".into());
        }
        let size = read_timeout(port.file.as_raw_fd(), &mut port.file, &mut buf, left).map_err(|err| err.to_string())?;
        let mut resp = buf[..size].to_vec();
        if resp.len() > 1 && resp[0] != packet[0] && resp[1] == packet[0] {
            resp.remove(0);
        }
        if resp.is_empty() || resp[0] != packet[0] {
            continue;
        }
        if packet[0] == 0x4B && packet.len() >= 4 && resp.len() >= 4 {
            let want = packet[2] as u16 | ((packet[3] as u16) << 8);
            let got = resp[2] as u16 | ((resp[3] as u16) << 8);
            if got != want {
                continue;
            }
        }
        if resp.len() <= packet.len() && resp == packet[..resp.len()] {
            continue;
        }
        if resp.len() >= 4 && *resp.last().unwrap_or(&0) == 0x7e {
            resp.truncate(resp.len() - 3);
        }
        return Ok(resp);
    }
}

#[cfg(target_os = "linux")]
fn nv_read(port: &mut DiagPort, item: u16) -> Result<Vec<u8>, String> {
    let mut packet = vec![0u8; 133];
    packet[0] = DIAG_NV_READ;
    packet[1] = item as u8;
    packet[2] = (item >> 8) as u8;
    let mut resp = diag_cmd(port, &packet, Duration::from_secs(5)).map_err(|_| "error.imei.diag".to_string())?;
    if resp.len() >= 2 && resp[0] != DIAG_NV_READ && resp[1] == DIAG_NV_READ {
        resp.remove(0);
    }
    if resp.len() < 133 {
        return Err("error.imei.diag".into());
    }
    let status = resp[131] as u16 | ((resp[132] as u16) << 8);
    if resp[0] != DIAG_NV_READ || status != 0 {
        return Err("error.imei.diag".into());
    }
    Ok(resp[3..131].to_vec())
}

#[cfg(target_os = "linux")]
fn nv_write(port: &mut DiagPort, item: u16, data: &[u8]) -> Result<(), String> {
    let mut packet = vec![0u8; 133];
    packet[0] = DIAG_NV_WRITE;
    packet[1] = item as u8;
    packet[2] = (item >> 8) as u8;
    let copy = data.len().min(128);
    packet[3..3 + copy].copy_from_slice(&data[..copy]);
    let mut resp = diag_cmd(port, &packet, Duration::from_secs(5)).map_err(|_| "error.imei.diag".to_string())?;
    if resp.len() >= 2 && resp[0] != DIAG_NV_WRITE && resp[1] == DIAG_NV_WRITE {
        resp.remove(0);
    }
    if resp.len() < 133 {
        return Err("error.imei.diag".into());
    }
    let status = resp[131] as u16 | ((resp[132] as u16) << 8);
    if resp[0] != DIAG_NV_WRITE || status != 0 {
        return Err("error.imei.diag".into());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn spc_unlock(port: &mut DiagPort) {
    let mut packet = vec![0u8; 8];
    packet[0] = DIAG_SPC;
    packet[1..7].copy_from_slice(b"000000");
    let resp = diag_cmd(port, &packet, Duration::from_secs(5));
    if resp.as_ref().map(|item| item.len() >= 2 && item[1] == 1).unwrap_or(false) {
        return;
    }
    eprintln!("SPC unlock was not confirmed; the write will still be attempted.");
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Change {
    pub at: String,
    pub from: String,
    pub to: String,
    pub mode: String,
    pub ok: bool,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plan {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "one")]
    pub every: u32,
    #[serde(default = "day_unit")]
    pub unit: String,
    #[serde(default = "random_mode")]
    pub mode: String,
    #[serde(default)]
    pub list: Vec<String>,
    #[serde(default)]
    pub cursor: usize,
    #[serde(default)]
    pub next_unix: u64,
    #[serde(default)]
    pub history: Vec<Change>,
    #[serde(default)]
    pub uses: std::collections::BTreeMap<String, u32>,
    // 第一次从基带读到的号码。之后写入不再覆盖，用来在卡片上显示并可对照复原。
    #[serde(default)]
    pub original: String,
    #[serde(default)]
    pub reboot: bool,
}

fn one() -> u32 { 1 }
fn day_unit() -> String { "day".into() }
fn random_mode() -> String { "random".into() }

impl Default for Plan {
    fn default() -> Self {
        Self { enabled: false, every: 1, unit: day_unit(), mode: random_mode(), list: Vec::new(), cursor: 0, next_unix: 0, history: Vec::new(), uses: std::collections::BTreeMap::new(), original: String::new(), reboot: false }
    }
}

pub fn load_plan(root: &Path) -> Plan {
    fs::read(root.join("imei.json")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// 基带没有单独的出厂号码接口，当前读数会随写入改变。只在还没有原始号码时记下这一次，之后不再覆盖。
pub fn ensure_original(plan: &mut Plan, current: &str) -> bool {
    if validate(&plan.original).is_ok() {
        return false;
    }
    if validate(current).is_ok() {
        plan.original = current.to_string();
        return true;
    }
    false
}

pub fn capture_original(root: &Path) {
    let mut plan = load_plan(root);
    if validate(&plan.original).is_ok() {
        return;
    }
    let Ok(current) = read() else { return };
    if ensure_original(&mut plan, &current) {
        let _ = store_plan(root, &plan);
    }
}

pub fn store_plan(root: &Path, plan: &Plan) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|err| err.to_string())?;
    let text = serde_json::to_vec_pretty(plan).map_err(|err| err.to_string())?;
    fs::write(root.join("imei.json"), text).map_err(|err| err.to_string())
}

pub fn apply_change(root: &Path, mode: &str, chosen: Option<String>) -> Result<String, String> {
    let current = read().unwrap_or_default();
    let target = match chosen {
        Some(value) => value,
        None => random_like(&current),
    };
    validate(&target)?;
    let changed = current != target;
    let mut plan = load_plan(root);
    ensure_original(&mut plan, &current);
    let result = save(&target);
    plan.history.insert(0, Change {
        at: now_text(),
        from: if current.is_empty() { "-".into() } else { current },
        to: target.clone(),
        mode: mode.into(),
        ok: result.is_ok(),
        message: result.as_ref().err().cloned().unwrap_or_default(),
    });
    plan.history.truncate(50);
    if result.is_ok() {
        remember(&target);
        *plan.uses.entry(target.clone()).or_insert(0) += 1;
    }
    let _ = store_plan(root, &plan);
    if result.is_ok() && changed && plan.reboot {
        schedule_reboot();
    }
    result.map(|_| target)
}

pub fn due_target(plan: &Plan, current: &str) -> Option<String> {
    if !plan.enabled {
        return None;
    }
    match plan.mode.as_str() {
        "list" => {
            if plan.list.is_empty() {
                None
            } else {
                Some(plan.list[plan.cursor % plan.list.len()].clone())
            }
        }
        _ => Some(random_like(current)),
    }
}

pub fn mark_advanced(plan: &mut Plan, now: u64) {
    if plan.mode == "list" && !plan.list.is_empty() {
        plan.cursor = (plan.cursor + 1) % plan.list.len();
    }
    plan.next_unix = now + interval_seconds(plan.every, &plan.unit);
}

pub fn interval_seconds(every: u32, unit: &str) -> u64 {
    let every = u64::from(every.max(1));
    match unit {
        "minute" => 60 * every,
        "hour" => 3600 * every,
        "week" => 7 * 86400 * every,
        "month" => 30 * 86400 * every,
        "year" => 365 * 86400 * every,
        _ => 86400 * every,
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|item| item.as_secs()).unwrap_or(0)
}

fn now_text() -> String {
    let seconds = now_unix() as libc::time_t;
    #[cfg(target_os = "linux")]
    {
        let mut tm = unsafe { std::mem::zeroed::<libc::tm>() };
        if !unsafe { libc::localtime_r(&seconds, &mut tm) }.is_null() {
            return format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec);
        }
    }
    let _ = seconds;
    now_unix().to_string()
}

pub async fn supervise(root: PathBuf) {
    loop {
        tokio::time::sleep(Duration::from_secs(20)).await;
        let mut plan = load_plan(&root);
        if !plan.enabled {
            continue;
        }
        let now = now_unix();
        if plan.next_unix == 0 {
            plan.next_unix = now + interval_seconds(plan.every, &plan.unit);
            let _ = store_plan(&root, &plan);
            continue;
        }
        if now < plan.next_unix {
            continue;
        }
        let current = cached();
        let target = due_target(&plan, &current);
        let mode = plan.mode.clone();
        let Some(target) = target else {
            plan.history.insert(0, Change { at: now_text(), from: current, to: "-".into(), mode, ok: false, message: "error.imei.listEmpty".into() });
            plan.history.truncate(50);
            plan.next_unix = now + interval_seconds(plan.every, &plan.unit);
            let _ = store_plan(&root, &plan);
            continue;
        };
        let root_for_apply = root.clone();
        let mode_for_apply = mode.clone();
        let applied = tokio::task::spawn_blocking(move || apply_change(&root_for_apply, &mode_for_apply, Some(target))).await;
        let mut plan = load_plan(&root);
        match applied {
            Ok(Ok(_)) => mark_advanced(&mut plan, now_unix()),
            Ok(Err(_)) => plan.next_unix = now_unix() + interval_seconds(plan.every, &plan.unit),
            Err(_) => continue,
        }
        let _ = store_plan(&root, &plan);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nv_roundtrip_and_luhn() {
        let body = [4u8, 9, 0, 1, 5, 4, 2, 0, 3, 2, 3, 7, 5, 1];
        let check = luhn_digit(&body);
        let mut imei = body.iter().map(|digit| char::from(b'0' + digit)).collect::<String>();
        imei.push(char::from(b'0' + check));
        assert_eq!(imei.len(), 15);
        assert!(validate(&imei).is_ok());
        let nv = imei_to_nv550(&imei);
        assert_eq!(nv550_to_imei(&nv).as_deref(), Some(imei.as_str()));
        let random = random_like(&imei);
        assert!(validate(&random).is_ok());
        assert_eq!(&random[..8], &imei[..8]);
        assert_eq!(parse_imei_line("IMEI: '490154203237518'\n").as_deref(), Some("490154203237518"));
    }

    #[test]
    fn original_stays_at_the_first_baseband_value() {
        let body = [4u8, 9, 0, 1, 5, 4, 2, 0, 3, 2, 3, 7, 5, 1];
        let mut first = body.iter().map(|digit| char::from(b'0' + digit)).collect::<String>();
        first.push(char::from(b'0' + luhn_digit(&body)));
        let mut plan = Plan::default();
        assert!(ensure_original(&mut plan, &first));
        assert_eq!(plan.original, first);
        plan.history.push(Change {
            at: "later".into(),
            from: first.clone(),
            to: "490154203237526".into(),
            mode: "random".into(),
            ok: true,
            message: String::new(),
        });
        assert!(!ensure_original(&mut plan, "490154203237526"));
        assert_eq!(plan.original, first);
    }
}
