//! 系统设置：版本、定时重启、方案库热更新、开机启动。
//! 发版时同时改 VERSION 和 Cargo.toml 的 version。

use std::fs;
use std::io::Read;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::process::Command;

use serde::{Deserialize, Serialize};

pub const VERSION: &str = "1.3";

const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
#[cfg(target_os = "linux")]
const TIMER: &str = "mifipanel-reboot.timer";
#[cfg(target_os = "linux")]
const SERVICE: &str = "mifipanel-reboot.service";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Schedule {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_time")]
    pub time: String,
    #[serde(default)]
    pub days: Vec<String>,
}

fn default_time() -> String {
    "04:00".into()
}

impl Default for Schedule {
    fn default() -> Self {
        Self { enabled: false, time: default_time(), days: DAYS.iter().map(|day| (*day).to_string()).collect() }
    }
}

pub fn schedule(root: &Path) -> Schedule {
    let path = root.join("reboot.json");
    let Ok(text) = fs::read_to_string(path) else { return Schedule::default() };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn save_schedule(root: &Path, plan: &Schedule) -> Result<Schedule, String> {
    let plan = Schedule {
        enabled: plan.enabled,
        time: check_time(&plan.time)?,
        days: normalize_days(&plan.days)?,
    };
    fs::create_dir_all(root).map_err(|_| "error.time".to_string())?;
    let text = serde_json::to_string(&plan).map_err(|_| "error.time".to_string())?;
    crate::store::write_atomic(&root.join("reboot.json"), text.as_bytes()).map_err(|_| "error.time".to_string())?;
    apply_timer(&plan)?;
    Ok(plan)
}

pub fn restore(root: &Path) {
    let plan = schedule(root);
    if let Err(err) = apply_timer(&plan) {
        eprintln!("定时重启：{err}");
    }
}

pub fn ensure_boot() {
    #[cfg(target_os = "linux")]
    {
        let output = Command::new("systemctl").args(["is-enabled", "mifipanel.service"]).output();
        let enabled = output.as_ref().ok().is_some_and(|item| {
            item.status.success() && String::from_utf8_lossy(&item.stdout).trim().starts_with("enabled")
        });
        if !enabled && Command::new("systemctl").args(["enable", "mifipanel.service"]).status().is_ok() {
            eprintln!("已设置 MiFiPanel 开机启动");
        }
        ensure_imei_unit();
    }
}

/// 基带 IMEI 只存在内存里，每次开机都要在 ModemManager 之前写回，否则网络注册用的是出厂号码。
/// 放在 /etc 下，同名时盖过早期手工装在 /lib 下的那一份，开机只有一个服务去写。
#[cfg(target_os = "linux")]
fn ensure_imei_unit() {
    const UNIT: &str = include_str!("../imei-manager.service");
    const PATH: &str = "/etc/systemd/system/imei-manager.service";
    if !Path::new("/run/systemd/system").is_dir() {
        return;
    }
    if fs::read_to_string(PATH).ok().as_deref() != Some(UNIT) {
        if crate::store::write_atomic(Path::new(PATH), UNIT.as_bytes()).is_err() {
            eprintln!("没能写入 IMEI 开机服务");
            return;
        }
        let _ = Command::new("systemctl").arg("daemon-reload").status();
    }
    let enabled = Command::new("systemctl").args(["is-enabled", "--quiet", "imei-manager.service"]).status().is_ok_and(|status| status.success());
    if !enabled && Command::new("systemctl").args(["enable", "imei-manager.service"]).status().is_ok_and(|status| status.success()) {
        eprintln!("已设置开机写回 IMEI");
    }
}

pub fn install_radio(root: &Path, bytes: &[u8]) -> Result<String, String> {
    let text = unzip_named(bytes, "radio-schemes.json")?;
    let text = String::from_utf8(text).map_err(|_| "error.scheme".to_string())?;
    let version = crate::radio_adapt::install_catalog(&text)?;
    crate::radio_adapt::prepare(root);
    Ok(version)
}

pub fn install_imei(root: &Path, bytes: &[u8]) -> Result<String, String> {
    let text = unzip_named(bytes, "imei-schemes.json")?;
    let text = String::from_utf8(text).map_err(|_| "error.scheme".to_string())?;
    let version = crate::imei_adapt::install_catalog(&text)?;
    crate::imei_adapt::prepare(root);
    Ok(version)
}

fn check_time(value: &str) -> Result<String, String> {
    let value = value.trim();
    let Some((hour, minute)) = value.split_once(':') else { return Err("error.time".into()) };
    if hour.len() != 2 || minute.len() != 2 {
        return Err("error.time".into());
    }
    let hour: u8 = hour.parse().map_err(|_| "error.time".to_string())?;
    let minute: u8 = minute.parse().map_err(|_| "error.time".to_string())?;
    if hour > 23 || minute > 59 {
        return Err("error.time".into());
    }
    Ok(format!("{hour:02}:{minute:02}"))
}

fn normalize_days(days: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    if days.is_empty() {
        return Ok(DAYS.iter().map(|day| (*day).to_string()).collect());
    }
    for day in DAYS {
        if days.iter().any(|item| item == day) {
            out.push(day.to_string());
        }
    }
    if out.len() != days.len() || out.is_empty() {
        return Err("error.days".into());
    }
    Ok(out)
}

fn calendar(plan: &Schedule) -> String {
    if plan.days.len() == 7 {
        format!("*-*-* {}:00", plan.time)
    } else {
        format!("{} *-*-* {}:00", plan.days.join(","), plan.time)
    }
}

fn apply_timer(plan: &Schedule) -> Result<(), String> {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = plan;
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    {
        let unit = PathBuf::from("/etc/systemd/system").join(SERVICE);
        let timer = PathBuf::from("/etc/systemd/system").join(TIMER);
        if !plan.enabled {
            if timer.exists() {
                let _ = Command::new("systemctl").args(["disable", "--now", TIMER]).status();
                let _ = fs::remove_file(&timer);
                let _ = fs::remove_file(&unit);
                let _ = Command::new("systemctl").arg("daemon-reload").status();
            }
            return Ok(());
        }
        // 刚开机 10 分钟内不重启。设备没有电池时钟：错过的定时点，或者联网对时把时间往前一拨，
        // 都会让定时器在开机后马上触发，结果就是刚插上电又自己重启一次。
        let service = "[Unit]\nDescription=MiFiPanel scheduled reboot\n\n[Service]\nType=oneshot\nExecStart=/bin/sh -c 'read up rest < /proc/uptime; [ \"$${up%%%%.*}\" -ge 600 ] && exec systemctl reboot; exit 0'\n";
        let timer_text = format!(
            "[Unit]\nDescription=MiFiPanel scheduled reboot\n\n[Timer]\nOnCalendar={}\nAccuracySec=1min\n\n[Install]\nWantedBy=timers.target\n",
            calendar(plan)
        );
        let same = fs::read_to_string(&unit).map(|text| text == service).unwrap_or(false)
            && fs::read_to_string(&timer).map(|text| text == timer_text).unwrap_or(false);
        if same {
            let _ = Command::new("systemctl").args(["enable", "--now", TIMER]).status();
            return Ok(());
        }
        fs::write(&unit, service).map_err(|_| "error.time".to_string())?;
        fs::write(&timer, timer_text).map_err(|_| "error.time".to_string())?;
        let reload = Command::new("systemctl").arg("daemon-reload").status().map_err(|_| "error.time".to_string())?;
        if !reload.success() {
            return Err("error.time".into());
        }
        let enabled = Command::new("systemctl").args(["enable", "--now", TIMER]).status().map_err(|_| "error.time".to_string())?;
        if !enabled.success() {
            return Err("error.time".into());
        }
        Ok(())
    }
}

pub(crate) fn unzip_named(bytes: &[u8], filename: &str) -> Result<Vec<u8>, String> {
    if bytes.len() < 22 || bytes.len() > 4 * 1024 * 1024 {
        return Err("error.zip".into());
    }
    let eocd = find_eocd(bytes).ok_or_else(|| "error.zip".to_string())?;
    let entries = u16::from_le_bytes([bytes[eocd + 10], bytes[eocd + 11]]) as usize;
    let offset = u32::from_le_bytes(bytes[eocd + 16..eocd + 20].try_into().unwrap()) as usize;
    if entries == 0 || offset >= bytes.len() {
        return Err("error.zip".into());
    }
    let mut cursor = offset;
    let mut found: Option<(usize, usize, usize)> = None;
    for _ in 0..entries {
        if cursor + 46 > bytes.len() || bytes[cursor..cursor + 4] != [0x50, 0x4b, 0x01, 0x02] {
            return Err("error.zip".into());
        }
        let flags = u16::from_le_bytes([bytes[cursor + 8], bytes[cursor + 9]]);
        let method = u16::from_le_bytes([bytes[cursor + 10], bytes[cursor + 11]]);
        let comp = u32::from_le_bytes(bytes[cursor + 20..cursor + 24].try_into().unwrap()) as usize;
        let uncomp = u32::from_le_bytes(bytes[cursor + 24..cursor + 28].try_into().unwrap()) as usize;
        let name_len = u16::from_le_bytes([bytes[cursor + 28], bytes[cursor + 29]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[cursor + 30], bytes[cursor + 31]]) as usize;
        let comment_len = u16::from_le_bytes([bytes[cursor + 32], bytes[cursor + 33]]) as usize;
        let local = u32::from_le_bytes(bytes[cursor + 42..cursor + 46].try_into().unwrap()) as usize;
        let name_at = cursor + 46;
        let name_end = name_at + name_len;
        if name_end > bytes.len() {
            return Err("error.zip".into());
        }
        let name = String::from_utf8_lossy(&bytes[name_at..name_end]);
        let base = name.rsplit(['/', '\\']).next().unwrap_or("");
        if flags & 1 == 0 && base == filename && !name.contains("..") && (method == 0 || method == 8) && uncomp <= 1024 * 1024 && comp <= 1024 * 1024 {
            let rank = name.len();
            if found.as_ref().map(|item| rank < item.0).unwrap_or(true) {
                found = Some((rank, local, comp));
            }
        }
        cursor = name_end + extra_len + comment_len;
    }
    let (_, local, comp) = found.ok_or_else(|| "error.zip".to_string())?;
    inflate_local(bytes, local, comp)
}

fn find_eocd(bytes: &[u8]) -> Option<usize> {
    let start = bytes.len().saturating_sub(22 + 65535);
    let mut index = bytes.len().saturating_sub(22);
    loop {
        if bytes[index..index + 4] == [0x50, 0x4b, 0x05, 0x06] {
            return Some(index);
        }
        if index <= start {
            return None;
        }
        index -= 1;
    }
}

/// 压缩后的长度用目录里记的那个。有些打包工具在文件头里把长度写成 0，真实长度只放在目录里。
fn inflate_local(bytes: &[u8], local: usize, comp: usize) -> Result<Vec<u8>, String> {
    if local + 30 > bytes.len() || bytes[local..local + 4] != [0x50, 0x4b, 0x03, 0x04] {
        return Err("error.zip".into());
    }
    let method = u16::from_le_bytes([bytes[local + 8], bytes[local + 9]]);
    let name_len = u16::from_le_bytes([bytes[local + 26], bytes[local + 27]]) as usize;
    let extra_len = u16::from_le_bytes([bytes[local + 28], bytes[local + 29]]) as usize;
    let data_at = local + 30 + name_len + extra_len;
    let data_end = data_at.checked_add(comp).ok_or_else(|| "error.zip".to_string())?;
    if data_end > bytes.len() {
        return Err("error.zip".into());
    }
    let data = &bytes[data_at..data_end];
    if method == 0 {
        return Ok(data.to_vec());
    }
    // 最多解 1MB：一个很小的压缩包也能解出几个 G，会把设备内存撑爆。
    let mut decoder = flate2::read::DeflateDecoder::new(data).take(1024 * 1024 + 1);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).map_err(|_| "error.zip".to_string())?;
    if out.len() > 1024 * 1024 {
        return Err("error.zip".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_scheme_from_zip() {
        let payload = br#"{"version":"1.2","schemes":[]}"#;
        let zip = stored_zip("radio-schemes.json", payload);
        let text = unzip_named(&zip, "radio-schemes.json").unwrap();
        assert_eq!(text, payload);
        let packed = deflated_zip("dir/imei-schemes.json", payload);
        let text = unzip_named(&packed, "imei-schemes.json").unwrap();
        assert_eq!(text, payload);
    }

    #[test]
    fn checks_reboot_plan() {
        assert_eq!(check_time("4:00").unwrap_or_default(), "");
        assert_eq!(check_time("04:00").unwrap(), "04:00");
        let days = normalize_days(&["Fri".into(), "Mon".into()]).unwrap();
        assert_eq!(days, vec!["Mon".to_string(), "Fri".to_string()]);
        assert!(normalize_days(&["Fun".into()]).is_err());
        let plan = Schedule { enabled: true, time: "04:00".into(), days: DAYS.iter().map(|day| (*day).to_string()).collect() };
        assert_eq!(calendar(&plan), "*-*-* 04:00:00");
    }

    fn stored_zip(name: &str, payload: &[u8]) -> Vec<u8> {
        zip_with(name, payload, 0, payload)
    }

    fn deflated_zip(name: &str, payload: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(payload).unwrap();
        let compressed = encoder.finish().unwrap();
        zip_with(name, payload, 8, &compressed)
    }

    fn zip_with(name: &str, payload: &[u8], method: u16, data: &[u8]) -> Vec<u8> {
        let name = name.as_bytes();
        let mut local = Vec::new();
        local.extend_from_slice(&0x04034b50u32.to_le_bytes());
        local.extend_from_slice(&20u16.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&method.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&0u32.to_le_bytes());
        local.extend_from_slice(&(data.len() as u32).to_le_bytes());
        local.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        local.extend_from_slice(&(name.len() as u16).to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(name);
        local.extend_from_slice(data);
        let mut central = Vec::new();
        central.extend_from_slice(&0x02014b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(name);
        let mut out = local;
        let central_at = out.len() as u32;
        out.extend_from_slice(&central);
        let central_len = (out.len() as u32) - central_at;
        out.extend_from_slice(&0x06054b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&central_len.to_le_bytes());
        out.extend_from_slice(&central_at.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }
}
