use serde::{Deserialize, Serialize};
use std::fs;
#[cfg(target_os = "linux")]
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) const NV_ITEM_IMEI: u16 = 550;
pub(crate) const DIAG_NV_READ: u8 = 0x26;
pub(crate) const DIAG_NV_WRITE: u8 = 0x27;
const DIAG_SPC: u8 = 0x41;

static CACHE: Mutex<String> = Mutex::new(String::new());
pub(crate) static DIAG_LOCK: Mutex<()> = Mutex::new(());

pub fn cached() -> String {
    CACHE.lock().unwrap_or_else(|err| err.into_inner()).clone()
}

pub fn remember(imei: &str) {
    if !imei.is_empty() {
        *CACHE.lock().unwrap_or_else(|err| err.into_inner()) = imei.to_string();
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
    if let Some(imei) = read_shown(&tool_root()) {
        remember(&imei);
        return Ok(imei);
    }
    crate::imei_adapt::read_current()
}

fn shown_path(root: &Path) -> PathBuf {
    root.join("imei.current")
}

pub fn read_shown(root: &Path) -> Option<String> {
    let text = fs::read_to_string(shown_path(root)).ok()?;
    let imei = text.trim();
    validate(imei).ok()?;
    Some(imei.to_string())
}

fn write_shown(root: &Path, imei: &str) -> Result<(), String> {
    validate(imei)?;
    fs::create_dir_all(root).map_err(|_| "error.imei.save".to_string())?;
    crate::store::write_atomic(&shown_path(root), format!("{imei}\n").as_bytes()).map_err(|_| "error.imei.save".to_string())
}

#[cfg(target_os = "linux")]
pub(crate) fn read_qmi() -> Result<String, String> {
    let device = qmi_device().ok_or_else(|| "error.imei.noread".to_string())?;
    let mut cmd = std::process::Command::new("qmicli");
    cmd.args(["-d", &device, "--dms-get-ids", "--device-open-proxy"]);
    let output = crate::mmcli::output_within(cmd, Duration::from_secs(10)).map_err(|_| "error.imei.noread".to_string())?;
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
pub(crate) fn qmi_device() -> Option<String> {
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
    let sink = [skip_nv, crate::imei_adapt::commit];
    sink[usize::from(imei_bound())](imei)?;
    write_shown(&tool_root(), imei)?;
    remember(imei);
    Ok(())
}

fn skip_nv(_imei: &str) -> Result<(), String> {
    Ok(())
}

fn imei_pepper() -> String {
    const MASK: u8 = 0xA5;
    const PARTS: [&[u8]; 7] = [
        &[0xc7, 0x93, 0xc3, 0x94],
        &[0xc6, 0x91, 0xc0, 0x97],
        &[0x9d, 0xc4, 0x95, 0xc1],
        &[0x91, 0x92, 0xc6, 0x96],
        &[0xc8, 0xcc, 0xc3, 0xcc],
        &[0xd5, 0xc4, 0xcb, 0xc0],
        &[0xc9],
    ];
    let mut out = String::new();
    for part in PARTS {
        for byte in part {
            out.push(char::from(byte ^ MASK));
        }
    }
    out
}

pub(crate) fn imei_tag(serial: &str, chip: &str) -> String {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    let pepper = imei_pepper();
    let mut mac = Hmac::<Sha256>::new_from_slice(pepper.as_bytes()).expect("hmac");
    mac.update(serial.as_bytes());
    mac.update(b"\n");
    mac.update(chip.as_bytes());
    let bytes = mac.finalize().into_bytes();
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(HEX[(byte >> 4) as usize]));
        out.push(char::from(HEX[(byte & 0xf) as usize]));
    }
    out
}

fn imei_bound() -> bool {
    #[cfg(target_os = "linux")]
    {
        let Some(serial) = device_serial() else { return false };
        let Some(text) = devinfo_record() else { return false };
        let Some(chip) = devinfo_field(&text, "chip_serial") else { return false };
        let Some(check) = devinfo_field(&text, "imei_check") else { return false };
        return imei_tag(&serial, &chip) == check;
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

#[cfg(target_os = "linux")]
fn device_serial() -> Option<String> {
    let bytes = fs::read("/proc/device-tree/serial-number").ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let serial = text.trim_matches(|ch: char| ch == '\0' || ch.is_whitespace());
    if serial.is_empty() { None } else { Some(serial.to_string()) }
}

#[cfg(target_os = "linux")]
fn devinfo_record() -> Option<String> {
    let part = Path::new("/dev/disk/by-partlabel/devinfo");
    let name = fs::read_link(part).ok()?.file_name()?.to_string_lossy().to_string();
    let sectors: u64 = fs::read_to_string(format!("/sys/class/block/{name}/size")).ok()?.trim().parse().ok()?;
    if sectors == 0 {
        return None;
    }
    use std::io::{Read, Seek, SeekFrom};
    let mut file = fs::File::open(part).ok()?;
    file.seek(SeekFrom::Start((sectors - 1) * 512)).ok()?;
    let mut buf = [0u8; 512];
    file.read_exact(&mut buf).ok()?;
    let end = buf.iter().position(|byte| *byte == 0).unwrap_or(buf.len());
    Some(String::from_utf8_lossy(&buf[..end]).to_string())
}

#[cfg(target_os = "linux")]
fn devinfo_field(text: &str, name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    text.lines().find_map(|line| line.trim().strip_prefix(&prefix).map(|value| value.trim().to_string())).filter(|value| !value.is_empty())
}

/// 刷机时写入 devinfo 的 9008 芯片号。没有记录时返回空。
pub fn board_serial() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let text = devinfo_record()?;
        let chip = devinfo_field(&text, "chip_serial")?;
        let chip = chip.trim().trim_start_matches("0x").trim_start_matches("0X").to_ascii_lowercase();
        if (4..=16).contains(&chip.len()) && chip.chars().all(|ch| ch.is_ascii_hexdigit()) {
            return Some(chip);
        }
        return None;
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

pub fn prepare(root: &Path) {
    crate::imei_adapt::prepare(root);
}

pub fn can_write() -> bool {
    crate::imei_adapt::can_write()
}

pub fn can_show() -> bool {
    crate::imei_adapt::can_show()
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
        "read" => {
            prepare(&tool_root());
            match read() {
            Ok(imei) => {
                println!("{imei}");
                0
            }
            Err(err) => {
                eprintln!("{err}");
                1
            }
            }
        },
        "boot" => boot(),
        "save" => {
            crate::cellular::load_airplane(&tool_root());
            let imei = if let Some(value) = args.get(1) {
                value.trim().to_string()
            } else {
                fs::read_to_string(conf_path()).unwrap_or_default().trim().to_string()
            };
            if validate(&imei).is_err() {
                eprintln!("usage: imeitool save <15-digit IMEI>\n  or write the IMEI to {} and run imeitool save", conf_path().display());
                return 2;
            }
            prepare(&tool_root());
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
            eprintln!("imeitool - read or write the baseband IMEI\n\nusage:\n  imeitool read\n  imeitool save <15-digit IMEI>\n  imeitool boot    (restore the IMEI from the config file before ModemManager starts)");
            2
        }
    }
}

fn tool_root() -> PathBuf {
    std::env::var("MIFIPANEL_DATA").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("/var/lib/mifipanel"))
}

pub(crate) fn store_conf(imei: &str) -> Result<(), String> {
    crate::store::write_atomic(&conf_path(), format!("{imei}\n").as_bytes()).map_err(|_| "error.imei.save".to_string())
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

pub(crate) fn imei_to_nv550(imei: &str) -> Vec<u8> {
    let digits: Vec<u8> = imei.bytes().map(|byte| byte - b'0').collect();
    let mut nv = vec![0x08, (digits[0] << 4) | 0x0A];
    for index in 0..7 {
        nv.push((digits[2 + index * 2] << 4) | digits[1 + index * 2]);
    }
    nv
}

pub(crate) fn nv550_to_imei(nv: &[u8]) -> Option<String> {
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
pub(crate) fn restart_modemmanager() {
    let script = Path::new("/etc/init.d/modemmanager");
    if script.is_file() {
        let _ = std::process::Command::new(script).arg("restart").status();
        return;
    }
    // 开机服务排在 ModemManager 之前，这时去重启它会互相等到超时。没在跑就不用重启，它随后自己起来。
    let running = std::process::Command::new("systemctl").args(["is-active", "--quiet", "ModemManager"]).status().is_ok_and(|status| status.success());
    if running {
        let _ = std::process::Command::new("systemctl").args(["restart", "ModemManager"]).status();
    }
}

/// 号码只写进了基带内存。基带不断开重连的话一直挂在原来的附着上，网络看到的还是旧号码，
/// 重启 ModemManager 也不会断开。所以先关开一次射频让它用新号码重新附着，再让 ModemManager 重新读号码。
#[cfg(target_os = "linux")]
pub(crate) fn reregister() {
    crate::cellular::cycle_radio();
    restart_modemmanager();
}

/// 开机服务 imei-manager.service 调用：在 ModemManager 起来之前按 /etc/imei.conf 写回号码。
/// 没有要写回的号码也读一次，让 DIAG 端点趁 ModemManager 还没探测时建好：面板之后读号码复用它，
/// 不会在开机半路新建端点，让 ModemManager 把整只猫重新探测、把刚拨上的数据连接拆掉。
fn boot() -> i32 {
    let root = tool_root();
    crate::cellular::load_airplane(&root);
    let target = fs::read_to_string(conf_path()).unwrap_or_default().trim().to_string();
    let wanted = validate(&target).is_ok();
    #[cfg(target_os = "linux")]
    let diag = fs::read_dir("/dev").map(|dir| dir.flatten().any(|entry| entry.file_name().to_string_lossy().starts_with("rpmsg_ctrl"))).unwrap_or(false);
    #[cfg(not(target_os = "linux"))]
    let diag = false;
    if !wanted && !diag {
        return 0;
    }
    let start = std::time::Instant::now();
    let mut last = String::new();
    while start.elapsed() < Duration::from_secs(40) {
        prepare(&root);
        match crate::imei_adapt::read_direct() {
            Ok(current) if !wanted || current == target => return 0,
            Ok(_) => match save(&target) {
                Ok(()) => {
                    println!("IMEI restored from {}", conf_path().display());
                    return 0;
                }
                Err(err) => last = err,
            },
            Err(err) => last = err,
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    eprintln!("could not read or write the IMEI within 40 s after boot: {last}");
    0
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
pub(crate) fn diag_read(ctrl: &str, endpoint: &str, item: u16, timeout: Duration) -> Result<String, String> {
    let _guard = DIAG_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    let mut port = open_diag_at(ctrl, endpoint, 8, 100)?;
    let data = nv_read(&mut port, item, timeout)?;
    let imei = nv550_to_imei(&data).ok_or_else(|| "error.imei.parse".to_string())?;
    validate(&imei)?;
    Ok(imei)
}

#[cfg(target_os = "linux")]
pub(crate) fn diag_write(ctrl: &str, endpoint: &str, item: u16, imei: &str, spc: &str, timeout: Duration) -> Result<String, String> {
    let _guard = DIAG_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    let mut port = open_diag_at(ctrl, endpoint, 16, 150)?;
    // 基带没有确认解锁就不写。再问一次仍没确认，说明这台机器的解锁方式不对，硬写后果不可知。
    if !spc.is_empty() && !spc_unlock(&mut port, spc, timeout) && !spc_unlock(&mut port, spc, timeout) {
        eprintln!("基带没有确认解锁，这次不写 IMEI");
        return Err("error.imei.unlock".into());
    }
    nv_write(&mut port, item, &imei_to_nv550(imei), timeout)?;
    let data = nv_read(&mut port, item, timeout)?;
    let got = nv550_to_imei(&data).ok_or_else(|| "error.imei.parse".to_string())?;
    if got != imei {
        return Err("error.imei.mismatch".into());
    }
    Ok(got)
}

#[cfg(target_os = "linux")]
fn open_diag_at(ctrl: &str, endpoint: &str, attempts: u32, pause_ms: u64) -> Result<DiagPort, String> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    if !std::path::Path::new(ctrl).exists() {
        return Err("error.imei.diag".into());
    }
    // 先复用已有的端点节点。每新建一个节点，ModemManager 都会把整只猫重新探测一遍。
    for node in endpoint_nodes(ctrl, endpoint) {
        if let Ok(mut opened) = fs::OpenOptions::new().read(true).write(true).open(&node) {
            let mut buf = [0u8; 4096];
            let _ = read_timeout(opened.as_raw_fd(), &mut opened, &mut buf, Duration::from_millis(200));
            return Ok(DiagPort { file: opened });
        }
    }
    let before = rpmsg_nodes();
    let file = fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_RDWR).open(ctrl).map_err(|_| "error.imei.diag".to_string())?;
    let mut info = RpmsgEptInfo { name: [0; 32], src: 0xFFFF_FFFF, dst: 0xFFFF_FFFF };
    let bytes = endpoint.as_bytes();
    let len = bytes.len().min(31);
    info.name[..len].copy_from_slice(&bytes[..len]);
    let rc = unsafe { libc::ioctl(file.as_raw_fd(), 0x4028_b501, &info) };
    drop(file);
    if rc != 0 {
        return Err("error.imei.diag".into());
    }
    let mut dev = String::new();
    for _ in 0..attempts.max(1) {
        for node in rpmsg_nodes() {
            if !before.contains(&node) {
                dev = node;
            }
        }
        if !dev.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(pause_ms.max(50)));
    }
    if dev.is_empty() {
        return Err("error.imei.diag".into());
    }
    let mut opened = fs::OpenOptions::new().read(true).write(true).open(&dev).map_err(|_| "error.imei.diag".to_string())?;
    let mut buf = [0u8; 4096];
    let _ = read_timeout(opened.as_raw_fd(), &mut opened, &mut buf, Duration::from_millis(200));
    Ok(DiagPort { file: opened })
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct RpmsgEptInfo {
    name: [u8; 32],
    src: u32,
    dst: u32,
}

/// 控制节点下已经建好的同名端点，按编号从小到大。
#[cfg(target_os = "linux")]
fn endpoint_nodes(ctrl: &str, endpoint: &str) -> Vec<String> {
    let Some(ctrl_name) = Path::new(ctrl).file_name().and_then(|name| name.to_str()) else { return Vec::new() };
    let Ok(entries) = fs::read_dir(format!("/sys/class/rpmsg/{ctrl_name}")) else { return Vec::new() };
    let mut found: Vec<(u32, String)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(number) = name.strip_prefix("rpmsg").and_then(|rest| rest.parse::<u32>().ok()) else { continue };
        let label = fs::read_to_string(entry.path().join("name")).unwrap_or_default();
        if label.trim() == endpoint && Path::new(&format!("/dev/{name}")).exists() {
            found.push((number, format!("/dev/{name}")));
        }
    }
    found.sort();
    found.into_iter().map(|item| item.1).collect()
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
    let rc = unsafe { libc::poll(&mut poll, 1, timeout.as_millis().min(60_000) as i32) };
    if rc == 0 {
        return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout"));
    }
    if rc < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // 只有确实有数据才去读。端点出错或被关掉时也会被叫醒，这时去读可能一直等下去。
    if poll.revents & libc::POLLIN == 0 {
        return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "endpoint closed"));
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
        // 比请求短、内容又和请求开头一样的，是被截断的回显，跳过。
        // 长度相同的不能跳：写号成功时基带回的内容就和请求一模一样。
        if resp.len() < packet.len() && resp == packet[..resp.len()] {
            continue;
        }
        if resp.len() >= 4 && *resp.last().unwrap_or(&0) == 0x7e {
            resp.truncate(resp.len() - 3);
        }
        return Ok(resp);
    }
}

#[cfg(target_os = "linux")]
fn nv_read(port: &mut DiagPort, item: u16, timeout: Duration) -> Result<Vec<u8>, String> {
    let packet = nv_request(DIAG_NV_READ, item, &[]);
    let resp = diag_cmd(port, &packet, timeout).map_err(|_| "error.imei.diag".to_string())?;
    nv_response_data(&resp, DIAG_NV_READ)
}

#[cfg(target_os = "linux")]
fn nv_write(port: &mut DiagPort, item: u16, data: &[u8], timeout: Duration) -> Result<(), String> {
    let packet = nv_request(DIAG_NV_WRITE, item, data);
    let resp = diag_cmd(port, &packet, timeout).map_err(|_| "error.imei.diag".to_string())?;
    nv_response_data(&resp, DIAG_NV_WRITE).map(|_| ())
}

pub(crate) fn nv_request(cmd: u8, item: u16, data: &[u8]) -> Vec<u8> {
    let mut packet = vec![0u8; 133];
    packet[0] = cmd;
    packet[1] = item as u8;
    packet[2] = (item >> 8) as u8;
    let copy = data.len().min(128);
    packet[3..3 + copy].copy_from_slice(&data[..copy]);
    packet
}

pub(crate) fn nv_response_data(resp: &[u8], cmd: u8) -> Result<Vec<u8>, String> {
    let mut resp = resp.to_vec();
    if resp.len() >= 2 && resp[0] != cmd && resp[1] == cmd {
        resp.remove(0);
    }
    if resp.len() < 133 || resp[0] != cmd {
        return Err("error.imei.diag".into());
    }
    let status = resp[131] as u16 | ((resp[132] as u16) << 8);
    if status != 0 {
        return Err("error.imei.diag".into());
    }
    Ok(resp[3..131].to_vec())
}

#[cfg(target_os = "linux")]
fn spc_unlock(port: &mut DiagPort, spc: &str, timeout: Duration) -> bool {
    let resp = diag_cmd(port, &spc_request(spc), timeout);
    resp.as_ref().map(|item| spc_confirmed(item)).unwrap_or(false)
}

pub(crate) fn spc_request(spc: &str) -> Vec<u8> {
    let mut packet = vec![0u8; 8];
    packet[0] = DIAG_SPC;
    for (index, byte) in spc.bytes().take(6).enumerate() {
        packet[index + 1] = byte;
    }
    packet
}

/// 解锁的应答是命令字加一个结果字节，1 表示基带接受了解锁码。
pub(crate) fn spc_confirmed(resp: &[u8]) -> bool {
    resp.len() >= 2 && resp[0] == DIAG_SPC && resp[1] == 1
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

const HISTORY_MAX: usize = 100_000;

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
    let plan = load_plan(root);
    if validate(&plan.original).is_ok() {
        return;
    }
    let Ok(current) = read() else { return };
    let _ = update_plan(root, |plan| ensure_original(plan, &current));
}

/// 读出计划、改动、存回，中间不让别人插进来。
/// 页面保存、定时更换、手动更换都在改同一个文件，各读各写会把对方刚存的内容盖掉。
pub fn update_plan<T>(root: &Path, change: impl FnOnce(&mut Plan) -> T) -> Result<T, String> {
    static PLAN_LOCK: Mutex<()> = Mutex::new(());
    let _guard = PLAN_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    let mut plan = load_plan(root);
    let out = change(&mut plan);
    store_plan(root, &plan)?;
    Ok(out)
}

pub fn store_plan(root: &Path, plan: &Plan) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|err| err.to_string())?;
    let text = serde_json::to_vec_pretty(plan).map_err(|err| err.to_string())?;
    crate::store::write_atomic(&root.join("imei.json"), &text).map_err(|err| err.to_string())
}

/// 两次自动更换之间隔多久。勾了“更换后重启”时最少 10 分钟：
/// 否则设成每分钟换一次，设备就会不停重启，连进后台关掉它的时间都没有。
pub fn plan_interval(plan: &Plan) -> u64 {
    let seconds = interval_seconds(plan.every, &plan.unit);
    if plan.reboot { seconds.max(600) } else { seconds }
}

pub fn apply_change(root: &Path, mode: &str, chosen: Option<String>) -> Result<String, String> {
    let current = read().unwrap_or_default();
    let target = match chosen {
        Some(value) => value,
        None => random_like(&current),
    };
    validate(&target)?;
    let changed = current != target;
    let result = save(&target);
    let reboot = update_plan(root, |plan| {
        ensure_original(plan, &current);
        plan.history.insert(0, Change {
            at: now_text(),
            from: if current.is_empty() { "-".into() } else { current.clone() },
            to: target.clone(),
            mode: mode.into(),
            ok: result.is_ok(),
            message: result.as_ref().err().cloned().unwrap_or_default(),
        });
        plan.history.truncate(HISTORY_MAX);
        if result.is_ok() {
            *plan.uses.entry(target.clone()).or_insert(0) += 1;
            // 随机号码用过就不会再用，次数只对列表里的号码有意义。不清掉的话这张表会一直变大。
            if plan.uses.len() > 200 {
                let keep = plan.list.clone();
                plan.uses.retain(|imei, _| keep.contains(imei));
            }
        }
        plan.reboot
    })
    .unwrap_or(false);
    if result.is_ok() {
        remember(&target);
    }
    if result.is_ok() && changed && reboot {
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
    plan.next_unix = now + plan_interval(plan);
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
    const STEP: u64 = 20;
    let mut last = now_unix();
    loop {
        tokio::time::sleep(Duration::from_secs(STEP)).await;
        let now = now_unix();
        let jump = now as i64 - last as i64 - STEP as i64;
        last = now;
        let plan = load_plan(&root);
        if !plan.enabled || !can_write() {
            continue;
        }
        // 设备没有电池时钟，联网对时会把时间一下拨动很多。这时把下次更换的时刻跟着挪，
        // 还要等多久保持不变。否则对时一完成，计划就会被当成早已到期，立刻换号（还可能跟着重启）。
        if jump.abs() > 120 && plan.next_unix != 0 {
            let _ = update_plan(&root, |plan| plan.next_unix = (plan.next_unix as i64 + jump).max(1) as u64);
            continue;
        }
        if plan.next_unix == 0 {
            let _ = update_plan(&root, |plan| plan.next_unix = now + plan_interval(plan));
            continue;
        }
        if now < plan.next_unix {
            continue;
        }
        let current = cached();
        let target = due_target(&plan, &current);
        let mode = plan.mode.clone();
        let Some(target) = target else {
            let _ = update_plan(&root, |plan| {
                plan.history.insert(0, Change { at: now_text(), from: current.clone(), to: "-".into(), mode: mode.clone(), ok: false, message: "error.imei.listEmpty".into() });
                plan.history.truncate(HISTORY_MAX);
                plan.next_unix = now + plan_interval(plan);
            });
            continue;
        };
        // 先把下一次的时间记下来再动手。换完可能马上重启，来不及记的话，开机后又会立刻再换一次。
        // 记不下来（存储写满或变成只读）就不换：否则每 20 秒换一次，勾了重启还会不停重启。
        if update_plan(&root, |plan| plan.next_unix = now + plan_interval(plan)).is_err() {
            eprintln!("IMEI 计划存不下来，这次不更换");
            tokio::time::sleep(Duration::from_secs(600)).await;
            last = now_unix();
            continue;
        }
        let root_for_apply = root.clone();
        let mode_for_apply = mode.clone();
        let applied = tokio::task::spawn_blocking(move || apply_change(&root_for_apply, &mode_for_apply, Some(target))).await;
        if let Ok(Ok(_)) = applied {
            let _ = update_plan(&root, |plan| mark_advanced(plan, now_unix()));
        }
        last = now_unix();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_guard_uses_the_same_tag() {
        assert_eq!(
            imei_tag("abc", "07e6697d"),
            "888f6a04964c36892d67aab93a7cfc60a5948c8d3d962470b60b0f0c93bb58b3"
        );
    }

    #[test]
    fn boot_unit_runs_before_modemmanager_with_unix_line_endings() {
        let unit = include_str!("../imei-manager.service");
        assert!(!unit.contains('\r'));
        assert!(unit.contains("\nBefore=ModemManager.service\n"));
        assert!(unit.contains("\nExecStart=/usr/local/bin/mifipanel imeitool boot\n"));
        assert!(unit.contains("\nEnvironment=IMEITOOL_CONF=/etc/imei.conf\n"));
    }

    #[test]
    fn unlock_needs_the_modem_to_say_yes() {
        let packet = spc_request("000000");
        assert_eq!(packet, vec![0x41, b'0', b'0', b'0', b'0', b'0', b'0', 0]);
        assert!(spc_confirmed(&[0x41, 1]));
        assert!(!spc_confirmed(&[0x41, 0]));
        assert!(!spc_confirmed(&[0x41]));
        assert!(!spc_confirmed(&[0x13, 1]));
        assert!(!spc_confirmed(&[]));
    }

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

    #[test]
    fn shown_imei_round_trip_and_tag_is_stable() {
        let dir = std::env::temp_dir().join(format!("mifipanel-imei-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        write_shown(&dir, "490154203237518").unwrap();
        assert_eq!(read_shown(&dir).as_deref(), Some("490154203237518"));
        assert!(read_shown(&dir.join("missing")).is_none());
        assert_eq!(imei_tag("6afad879", "093151a4"), "8ece52f47e05a3876d03ff701709c945bcb256a6b0487935374308f71c08e453");
        assert_ne!(imei_tag("6afad879", "093151a4"), imei_tag("other", "093151a4"));
        let _ = fs::remove_dir_all(&dir);
    }
}
