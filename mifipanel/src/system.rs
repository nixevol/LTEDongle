//! 系统设置：首次向导、备份与恢复出厂、升级、时间、访问控制、登录用户名。
//! 运行时数据一律不 unwrap。Linux 专用命令只在 Linux 上执行，参数不经过 shell。

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(target_os = "linux")]
use std::process::Command;

const PREFS_FILE: &str = "system.json";
const MAX_BACKUP: usize = 2 * 1024 * 1024;
const MAX_FILE: usize = 1024 * 1024;
pub const MAX_IMAGE: usize = 32 * 1024 * 1024;
#[cfg(target_os = "linux")]
const BIN_PATH: &str = "/usr/local/bin/mifipanel";
#[cfg(target_os = "linux")]
const NFT_SCRIPT: &str = "/run/mifipanel/access.nft";

static PREFS: Mutex<()> = Mutex::new(());
#[cfg(target_os = "linux")]
static ACCESS: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Prefs {
    #[serde(default)]
    pub setup_done: bool,
    #[serde(default)]
    pub wan: bool,
    #[serde(default)]
    pub ssh: bool,
    #[serde(default)]
    pub timezone: String,
}

pub struct SetupForm {
    pub skip: bool,
    pub password: String,
    pub confirm: String,
    pub ssid: String,
    pub wifi_password: String,
}

pub struct SetupPlan {
    pub skip: bool,
    pub password: Option<String>,
    pub ssid: Option<String>,
    pub wifi_password: Option<String>,
}

pub struct Clock {
    pub time: String,
    pub timezone: String,
    pub syncing: bool,
    pub zones: Vec<String>,
}

pub fn load_prefs(root: &Path) -> Prefs {
    let Ok(bytes) = fs::read(root.join(PREFS_FILE)) else { return Prefs::default() };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

pub fn setup_done(root: &Path) -> bool {
    load_prefs(root).setup_done
}

fn save_prefs(root: &Path, prefs: &Prefs) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|_| "error.system.save".to_string())?;
    let text = serde_json::to_vec(prefs).map_err(|_| "error.system.save".to_string())?;
    crate::store::write_atomic(&root.join(PREFS_FILE), &text).map_err(|_| "error.system.save".to_string())
}

fn update_prefs(root: &Path, change: impl FnOnce(&mut Prefs)) -> Result<(), String> {
    let _guard = PREFS.lock().unwrap_or_else(|err| err.into_inner());
    let mut prefs = load_prefs(root);
    change(&mut prefs);
    save_prefs(root, &prefs)
}

pub fn mark_setup_done(root: &Path) -> Result<(), String> {
    update_prefs(root, |prefs| prefs.setup_done = true)
}

pub fn plan_setup(form: &SetupForm) -> Result<SetupPlan, String> {
    if form.skip {
        return Ok(SetupPlan { skip: true, password: None, ssid: None, wifi_password: None });
    }
    let password = form.password.trim();
    let confirm = form.confirm.trim();
    let password = if password.is_empty() && confirm.is_empty() {
        None
    } else if password.is_empty() || confirm.is_empty() {
        return Err("error.password.empty".into());
    } else if password != confirm {
        return Err("error.password.mismatch".into());
    } else {
        Some(password.to_string())
    };
    let ssid_raw = form.ssid.trim();
    let ssid = if ssid_raw.is_empty() { None } else { Some(crate::wifi::clean_ssid(ssid_raw)?) };
    let wifi_raw = form.wifi_password.trim();
    let wifi_password = if wifi_raw.is_empty() { None } else { Some(crate::wifi::clean_password("wpa2", wifi_raw)?) };
    Ok(SetupPlan { skip: false, password, ssid, wifi_password })
}

pub fn as_key(err: String) -> String {
    if err.starts_with("error.") { err } else { "error.wifi.fail".into() }
}

pub fn current_ssid(root: &Path) -> String {
    crate::wifi::status(root).ok().map(|item| item.ssid).unwrap_or_default()
}

pub fn username_ok(name: &str) -> bool {
    let name = name.trim();
    (1..=32).contains(&name.len()) && name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-')
}

/// 改的是配置里的用户名。登录比对用的就是这个字段，见 store::check_password。
pub fn change_username(store: &mut crate::store::Store, username: &str, password: &str) -> Result<bool, String> {
    let username = username.trim();
    if !username_ok(username) {
        return Err("error.system.user".into());
    }
    if password.is_empty() {
        return Err("error.password.empty".into());
    }
    let current = store.settings.username.clone();
    if !store.check_password(&current, password) {
        return Err("error.password.old".into());
    }
    if current == username {
        return Ok(false);
    }
    store.settings.username = username.to_string();
    store.save_settings().map_err(|_| "error.system.save".to_string())?;
    Ok(true)
}

pub fn reset_memory(store: &mut crate::store::Store) -> Result<(), String> {
    store.settings.username = "admin".into();
    store.settings.password_hash = crate::store::hash_password("admin");
    store.settings.email = crate::store::EmailForward {
        enabled: false,
        smtp_host: String::new(),
        smtp_port: 587,
        account: String::new(),
        secret: String::new(),
        from: String::new(),
        to: String::new(),
    };
    store.settings.wechat = crate::store::WechatForward {
        enabled: false,
        corp_id: String::new(),
        agent_id: String::new(),
        secret: String::new(),
    };
    store.settings.pushplus = crate::store::PushPlusForward::default();
    store.settings.telegram = crate::store::TelegramForward::default();
    store.settings.dingtalk = crate::store::DingTalkForward::default();
    store.history.clear();
    store.forwarded.clear();
    store.save_settings().map_err(|_| "error.system.factory".to_string())
}

pub fn reload_store(store: &mut crate::store::Store) -> Result<(), String> {
    let loaded = crate::store::Store::open(store.root().to_path_buf()).map_err(|_| "error.system.restore".to_string())?;
    store.settings = loaded.settings;
    store.history = loaded.history;
    store.forwarded = loaded.forwarded;
    Ok(())
}

/// 数据目录里不算配置的文件：探测结果、运行时生成的名单、短信历史和转发去重记录、USB 网卡的还原标记。
/// 备份不带走它们，导入也不接受。
const STATE_FILES: [&str; 7] = ["imei-scheme.json", "radio-scheme.json", "hostapd.deny", "hostapd.accept", "smssaved.json", "forwarded.json", "usb-nic.mode"];

pub fn config_name_ok(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 || name.starts_with('.') {
        return false;
    }
    if name.ends_with("-state.json") || name.ends_with("-log.json") || name.ends_with(".tmp") || name.ends_with(".bad") || STATE_FILES.contains(&name) {
        return false;
    }
    if name.contains("..") || name.contains('/') || name.contains('\\') {
        return false;
    }
    name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-')
}

pub fn export_backup(root: &Path) -> Result<Vec<u8>, String> {
    let mut names = Vec::new();
    let rd = fs::read_dir(root).map_err(|_| "error.system.backup".to_string())?;
    for entry in rd.flatten() {
        let Some(name) = entry.file_name().to_str().map(|item| item.to_string()) else { continue };
        if !config_name_ok(&name) {
            continue;
        }
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_file() {
            names.push(name);
        }
    }
    names.sort();
    let mut files = serde_json::Map::new();
    for name in names {
        let Ok(bytes) = fs::read(root.join(&name)) else { continue };
        if bytes.len() > MAX_FILE || bytes.contains(&0) {
            continue;
        }
        if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            if value.is_object() || value.is_array() {
                files.insert(name, value);
                continue;
            }
        }
        // 语言、ADB 开关这类配置不是 JSON 对象，放进备份时包成 JSON 字符串。
        if name.ends_with(".json") {
            continue;
        }
        let Ok(text) = String::from_utf8(bytes) else { continue };
        files.insert(name, serde_json::Value::String(text));
    }
    let out = serde_json::to_vec_pretty(&serde_json::json!({"files": files})).map_err(|_| "error.system.backup".to_string())?;
    if out.len() > MAX_BACKUP {
        return Err("error.system.size".into());
    }
    Ok(out)
}

pub fn parse_backup(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    if bytes.is_empty() || bytes.len() > MAX_BACKUP {
        return Err("error.system.size".into());
    }
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| "error.system.json".to_string())?;
    let files = value.get("files").and_then(|item| item.as_object()).ok_or_else(|| "error.system.json".to_string())?;
    if files.len() > 128 {
        return Err("error.system.size".into());
    }
    let mut out = Vec::new();
    for (name, item) in files {
        if !config_name_ok(name) {
            return Err("error.system.name".into());
        }
        let encoded = if item.is_object() || item.is_array() {
            serde_json::to_vec(item).map_err(|_| "error.system.json".to_string())?
        } else if let Some(text) = item.as_str() {
            if name.ends_with(".json") || text.as_bytes().contains(&0) {
                return Err("error.system.json".into());
            }
            text.as_bytes().to_vec()
        } else {
            return Err("error.system.json".into());
        };
        if encoded.len() > MAX_FILE {
            return Err("error.system.size".into());
        }
        out.push((name.clone(), encoded));
    }
    Ok(out)
}

pub fn write_backup(root: &Path, files: &[(String, Vec<u8>)]) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|_| "error.system.restore".to_string())?;
    for (name, bytes) in files {
        if !config_name_ok(name) {
            return Err("error.system.name".into());
        }
        if name.ends_with(".json") {
            let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| "error.system.json".to_string())?;
            if !value.is_object() && !value.is_array() {
                return Err("error.system.json".into());
            }
        } else if bytes.contains(&0) {
            return Err("error.system.json".into());
        }
        let path = root.join(name);
        if path.parent() != Some(root) {
            return Err("error.system.name".into());
        }
        crate::store::write_atomic(&path, bytes).map_err(|_| "error.system.restore".to_string())?;
    }
    Ok(())
}

/// 导入配置。原始 IMEI 属于这台设备，不跟着备份走：别的设备导出的备份不能把它盖掉。
pub fn restore_backup(root: &Path, files: &[(String, Vec<u8>)]) -> Result<(), String> {
    let original = crate::imei::load_plan(root).original;
    write_backup(root, files)?;
    if files.iter().any(|item| item.0 == "imei.json") {
        crate::imei::update_plan(root, |plan| plan.original = original.clone()).map_err(|_| "error.system.restore".to_string())?;
    }
    Ok(())
}

/// 删掉数据目录里的文件，再用 update_plan 把原始 IMEI 写回去。其它计划字段恢复默认。
pub fn factory_files(root: &Path) -> Result<(), String> {
    let captured = crate::imei::load_plan(root).original;
    wipe_files(root)?;
    crate::imei::update_plan(root, |plan| {
        let keep = if crate::imei::validate(&captured).is_ok() {
            captured.clone()
        } else if crate::imei::validate(&plan.original).is_ok() {
            plan.original.clone()
        } else {
            String::new()
        };
        *plan = crate::imei::Plan::default();
        plan.original = keep;
    }).map_err(|_| "error.system.factory".to_string())
}

fn wipe_files(root: &Path) -> Result<(), String> {
    let rd = fs::read_dir(root).map_err(|_| "error.system.factory".to_string())?;
    for entry in rd.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            continue;
        }
        // 这个标记记着 USB 网卡原来的地址设置。留着它，热点重新应用时才能把 USB 后台地址还原回去。
        if entry.file_name() == "usb-nic.mode" {
            continue;
        }
        fs::remove_file(entry.path()).map_err(|_| "error.system.factory".to_string())?;
    }
    Ok(())
}

pub fn elf_ok(bytes: &[u8]) -> bool {
    if bytes.len() < 64 || bytes.len() > MAX_IMAGE {
        return false;
    }
    if bytes[0] != 0x7f || &bytes[1..4] != b"ELF" || bytes[4] != 2 || bytes[5] != 1 {
        return false;
    }
    let kind = u16::from_le_bytes([bytes[16], bytes[17]]);
    if kind != 2 && kind != 3 {
        return false;
    }
    let machine = u16::from_le_bytes([bytes[18], bytes[19]]);
    machine == 183
}

const MAX_WEB_FILE: usize = 8 * 1024 * 1024;
const MAX_WEB_TOTAL: usize = 24 * 1024 * 1024;
const MAX_OFFLINE_FILE: usize = 8 * 1024 * 1024;
const MAX_OFFLINE_TOTAL: usize = 16 * 1024 * 1024;
const MAX_ZIP_ENTRIES: usize = 4000;

/// 一次升级要用到的内容。
pub struct Package {
    pub elf: Vec<u8>,
    /// 页面文件：相对 web 目录的路径（正斜杠）和内容。
    pub web: Vec<(String, Vec<u8>)>,
    pub radio: Option<String>,
    pub imei: Option<String>,
    /// 离线程序：文件名和内容。只更新面板、不刷系统时，热点和终端靠它们。
    pub offline: Vec<(String, Vec<u8>)>,
}

struct ZipEntry {
    name: String,
    local: usize,
    comp: usize,
    uncomp: usize,
    method: u16,
    encrypted: bool,
}

/// 上传的可以是面板程序本身，也可以是发布压缩包：程序、页面、方案库和 offline 里的离线程序。
/// 外面可以套一层目录。离线程序只按文件名写到面板自己的目录，不接受子目录。
pub fn read_package(bytes: &[u8]) -> Result<Package, String> {
    if bytes.is_empty() || bytes.len() > MAX_IMAGE {
        return Err("error.system.size".into());
    }
    if !(bytes.len() >= 2 && bytes[0] == b'P' && bytes[1] == b'K') {
        return if elf_ok(bytes) {
            Ok(Package { elf: bytes.to_vec(), web: Vec::new(), radio: None, imei: None, offline: Vec::new() })
        } else {
            Err("error.system.elf".into())
        };
    }
    let entries = zip_entries(bytes)?;
    let mut root: Option<String> = None;
    let mut binary: Option<&ZipEntry> = None;
    for entry in &entries {
        if let Some(prefix) = package_root(&entry.name) {
            if binary.is_some() {
                return Err("error.system.zip".into());
            }
            root = Some(prefix.to_string());
            binary = Some(entry);
        }
    }
    let (Some(root), Some(binary)) = (root, binary) else { return Err("error.system.zip".into()) };
    let elf = zip_read(bytes, binary, MAX_IMAGE)?;
    if !elf_ok(&elf) {
        return Err("error.system.elf".into());
    }
    let web_prefix = format!("{root}web/");
    let radio_name = format!("{root}radio-schemes.json");
    let imei_name = format!("{root}imei-schemes.json");
    let offline_prefix = format!("{root}offline/");
    let mut web = Vec::new();
    let mut total = 0usize;
    let mut offline_total = 0usize;
    let mut radio = None;
    let mut imei = None;
    let mut offline = Vec::new();
    for entry in &entries {
        if entry.name.ends_with('/') {
            continue;
        }
        if let Some(rel) = entry.name.strip_prefix(&web_prefix) {
            if !web_rel_ok(rel) {
                return Err("error.system.zip".into());
            }
            let data = zip_read(bytes, entry, MAX_WEB_FILE)?;
            total += data.len();
            if total > MAX_WEB_TOTAL {
                return Err("error.system.size".into());
            }
            web.push((rel.to_string(), data));
        } else if let Some(name) = entry.name.strip_prefix(&offline_prefix) {
            if !offline_name_ok(name) {
                return Err("error.system.zip".into());
            }
            let data = zip_read(bytes, entry, MAX_OFFLINE_FILE)?;
            offline_total += data.len();
            if offline_total > MAX_OFFLINE_TOTAL {
                return Err("error.system.size".into());
            }
            offline.push((name.to_string(), data));
        } else if entry.name == radio_name {
            radio = String::from_utf8(zip_read(bytes, entry, MAX_FILE)?).ok();
        } else if entry.name == imei_name {
            imei = String::from_utf8(zip_read(bytes, entry, MAX_FILE)?).ok();
        }
    }
    Ok(Package { elf, web, radio, imei, offline })
}

/// offline 里只放文件，不放子目录。名字和页面文件用同一套字符限制。
pub fn offline_name_ok(name: &str) -> bool {
    !name.contains('/') && name_part_ok(name)
}

/// 面板程序在压缩包里的位置决定包的根：直接放在最外层，或者只套一层目录。
fn package_root(name: &str) -> Option<&str> {
    if name == "mifipanel" {
        return Some("");
    }
    let dir = name.strip_suffix("/mifipanel")?;
    if dir.is_empty() || dir.contains('/') || !name_part_ok(dir) {
        return None;
    }
    Some(&name[..dir.len() + 1])
}

fn name_part_ok(part: &str) -> bool {
    !part.is_empty()
        && part.len() <= 100
        && !part.starts_with('.')
        && part.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-')
}

pub fn web_rel_ok(rel: &str) -> bool {
    !rel.is_empty() && rel.len() <= 240 && rel.split('/').count() <= 10 && rel.split('/').all(name_part_ok)
}

fn zip_entries(bytes: &[u8]) -> Result<Vec<ZipEntry>, String> {
    let bad = || "error.system.zip".to_string();
    let eocd = find_eocd(bytes).ok_or_else(bad)?;
    let count = read_u16(bytes, eocd + 10).ok_or_else(bad)? as usize;
    let offset = read_u32(bytes, eocd + 16).ok_or_else(bad)?;
    if count == 0 || count == usize::from(u16::MAX) || count > MAX_ZIP_ENTRIES || offset == u32::MAX {
        return Err(bad());
    }
    let mut cursor = offset as usize;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        if bytes.get(cursor..cursor + 4) != Some(&[0x50, 0x4b, 0x01, 0x02][..]) {
            return Err(bad());
        }
        let flags = read_u16(bytes, cursor + 8).ok_or_else(bad)?;
        let method = read_u16(bytes, cursor + 10).ok_or_else(bad)?;
        let comp = read_u32(bytes, cursor + 20).ok_or_else(bad)? as usize;
        let uncomp = read_u32(bytes, cursor + 24).ok_or_else(bad)? as usize;
        let name_len = read_u16(bytes, cursor + 28).ok_or_else(bad)? as usize;
        let extra_len = read_u16(bytes, cursor + 30).ok_or_else(bad)? as usize;
        let comment_len = read_u16(bytes, cursor + 32).ok_or_else(bad)? as usize;
        let local = read_u32(bytes, cursor + 42).ok_or_else(bad)? as usize;
        let name_at = cursor + 46;
        let name_end = name_at + name_len;
        let raw = bytes.get(name_at..name_end).ok_or_else(bad)?;
        // Windows 自带的压缩工具会把目录分隔符写成反斜杠。
        let name = String::from_utf8_lossy(raw).replace('\\', "/");
        out.push(ZipEntry { name, local, comp, uncomp, method, encrypted: flags & 1 != 0 });
        cursor = name_end + extra_len + comment_len;
    }
    Ok(out)
}

/// 长度以目录里记的为准，解出来的内容不超过 limit。
fn zip_read(bytes: &[u8], entry: &ZipEntry, limit: usize) -> Result<Vec<u8>, String> {
    let bad = || "error.system.zip".to_string();
    if entry.encrypted || (entry.method != 0 && entry.method != 8) {
        return Err(bad());
    }
    if entry.uncomp > limit || entry.comp > MAX_IMAGE {
        return Err("error.system.size".into());
    }
    let local = entry.local;
    if bytes.get(local..local + 4) != Some(&[0x50, 0x4b, 0x03, 0x04][..]) {
        return Err(bad());
    }
    let name_len = read_u16(bytes, local + 26).ok_or_else(bad)? as usize;
    let extra_len = read_u16(bytes, local + 28).ok_or_else(bad)? as usize;
    let data_at = local + 30 + name_len + extra_len;
    let data_end = data_at.checked_add(entry.comp).ok_or_else(bad)?;
    let data = bytes.get(data_at..data_end).ok_or_else(bad)?;
    if entry.method == 0 {
        if data.len() > limit {
            return Err("error.system.size".into());
        }
        return Ok(data.to_vec());
    }
    let mut limited = flate2::read::DeflateDecoder::new(data).take(limit as u64 + 1);
    let mut out = Vec::new();
    limited.read_to_end(&mut out).map_err(|_| bad())?;
    if out.len() > limit {
        return Err("error.system.size".into());
    }
    Ok(out)
}

/// 把升级包里的离线文件写到面板数据目录旁。可执行程序（没有扩展名的，例如 ttyd）标成 755。
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn install_offline(dir: &Path, files: &[(String, Vec<u8>)]) -> Result<(), String> {
    if files.is_empty() {
        return Ok(());
    }
    fs::create_dir_all(dir).map_err(|_| "error.system.upgrade".to_string())?;
    for (name, data) in files {
        if !offline_name_ok(name) {
            return Err("error.system.zip".into());
        }
        let path = dir.join(name);
        crate::store::write_atomic(&path, data).map_err(|_| "error.system.upgrade".to_string())?;
        if !name.contains('.') {
            mark_exec(&path).map_err(|_| "error.system.upgrade".to_string())?;
        }
    }
    Ok(())
}

/// 把升级包里的页面文件写进 web 目录。路径在读包时已经查过，这里再查一遍。
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn install_web(web: &Path, files: &[(String, Vec<u8>)]) -> Result<(), String> {
    for (rel, data) in files {
        if !web_rel_ok(rel) {
            return Err("error.system.zip".into());
        }
        let mut path = web.to_path_buf();
        for part in rel.split('/') {
            path.push(part);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|_| "error.system.upgrade".to_string())?;
        }
        crate::store::write_atomic(&path, data).map_err(|_| "error.system.upgrade".to_string())?;
    }
    Ok(())
}

fn find_eocd(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < 22 {
        return None;
    }
    let start = bytes.len().saturating_sub(22 + 65535);
    let mut index = bytes.len() - 22;
    loop {
        if bytes[index] == 0x50 && bytes[index + 1] == 0x4b && bytes[index + 2] == 0x05 && bytes[index + 3] == 0x06 {
            return Some(index);
        }
        if index <= start {
            return None;
        }
        index -= 1;
    }
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let slice = bytes.get(at..at + 2)?;
    let mut buf = [0u8; 2];
    buf.copy_from_slice(slice);
    Some(u16::from_le_bytes(buf))
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at + 4)?;
    let mut buf = [0u8; 4];
    buf.copy_from_slice(slice);
    Some(u32::from_le_bytes(buf))
}

/// 先把新文件写到旁边并同步，备份旧文件后再替换。校验失败就把备份换回去。
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn install_verified(dest: &Path, bytes: &[u8], verify: &mut dyn FnMut(&Path) -> Result<String, String>) -> Result<String, String> {
    if bytes.len() > MAX_IMAGE {
        return Err("error.system.size".into());
    }
    let incoming = side(dest, ".new");
    let backup = side(dest, ".bak");
    crate::store::write_atomic(&incoming, bytes).map_err(|_| "error.system.upgrade".to_string())?;
    mark_exec(&incoming).map_err(|_| "error.system.upgrade".to_string())?;
    if verify(&incoming).is_err() {
        let _ = fs::remove_file(&incoming);
        return Err("error.system.elf".into());
    }
    if dest.is_file() && (fs::copy(dest, &backup).is_err() || sync_path(&backup).is_err()) {
        let _ = fs::remove_file(&incoming);
        return Err("error.system.upgrade".into());
    }
    if replace_file(&incoming, dest).is_err() {
        let _ = fs::remove_file(&incoming);
        return Err("error.system.upgrade".into());
    }
    if mark_exec(dest).is_err() {
        return Err("error.system.upgrade".into());
    }
    match verify(dest) {
        Ok(version) => Ok(version),
        Err(_) => {
            if backup.is_file() {
                let _ = fs::copy(&backup, dest);
                let _ = sync_path(dest);
                let _ = mark_exec(dest);
            } else {
                let _ = fs::remove_file(dest);
            }
            Err("error.system.rollback".into())
        }
    }
}

fn side(dest: &Path, suffix: &str) -> PathBuf {
    let name = dest.file_name().and_then(|item| item.to_str()).unwrap_or("mifipanel");
    dest.with_file_name(format!("{name}{suffix}"))
}

fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        fs::rename(from, to)
    }
    #[cfg(not(unix))]
    {
        if to.exists() {
            fs::remove_file(to)?;
        }
        fs::rename(from, to)
    }
}

fn sync_path(path: &Path) -> std::io::Result<()> {
    let file = fs::OpenOptions::new().write(true).open(path)?;
    file.sync_all()
}

fn mark_exec(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// 先换程序并确认新程序能跑，再换页面文件和方案库。程序没换成，其它都不动。
pub fn upgrade_image(bytes: &[u8], web: &Path) -> Result<String, String> {
    let package = read_package(bytes)?;
    #[cfg(target_os = "linux")]
    {
        let version = install_verified(Path::new(BIN_PATH), &package.elf, &mut probe_version)?;
        install_web(web, &package.web)?;
        if let Some(text) = &package.radio {
            let _ = crate::radio_adapt::install_catalog(text);
        }
        if let Some(text) = &package.imei {
            let _ = crate::imei_adapt::install_catalog(text);
        }
        install_offline(Path::new("/usr/local/share/mifipanel/offline"), &package.offline)?;
        Ok(version)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (package, web);
        Err("error.system.device".into())
    }
}

#[cfg(target_os = "linux")]
fn probe_version(path: &Path) -> Result<String, String> {
    let mut cmd = Command::new(path);
    cmd.arg("--version");
    let output = crate::mmcli::output_within(cmd, std::time::Duration::from_secs(15)).map_err(|_| "error.system.rollback".to_string())?;
    if !output.status.success() {
        return Err("error.system.rollback".into());
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() || text.len() > 32 || text.chars().any(|ch| !ch.is_ascii() || ch.is_control()) {
        return Err("error.system.rollback".into());
    }
    Ok(text)
}

pub fn schedule_restart() {
    #[cfg(target_os = "linux")]
    {
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(800));
            let mut cmd = Command::new("systemctl");
            cmd.args(["restart", "mifipanel"]);
            let _ = crate::mmcli::output_within(cmd, std::time::Duration::from_secs(20));
        });
    }
}

pub fn epoch_arg(raw: i64) -> Result<String, String> {
    let secs = if raw > 10_000_000_000 || raw < -10_000_000_000 { raw / 1000 } else { raw };
    if !(1_577_836_800..=4_102_444_800).contains(&secs) {
        return Err("error.system.time".into());
    }
    Ok(format!("@{secs}"))
}

pub fn set_clock(raw: i64) -> Result<(), String> {
    let arg = epoch_arg(raw)?;
    #[cfg(target_os = "linux")]
    {
        set_clock_linux(&arg)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = arg;
        Err("error.system.device".into())
    }
}

#[cfg(target_os = "linux")]
fn set_clock_linux(arg: &str) -> Result<(), String> {
    // 直接设时间，不去开关自动对时：那一开一关在这块板子上要好几秒，设进去的时间就慢了这么多。
    // 自动对时照常留着，联上网以后它会再校准。
    let mut cmd = Command::new(date_bin());
    cmd.args(["-u", "-s", arg]);
    let output = crate::mmcli::output_within(cmd, std::time::Duration::from_secs(15)).map_err(|_| "error.system.time".to_string())?;
    if output.status.success() { Ok(()) } else { Err("error.system.time".into()) }
}

#[cfg(target_os = "linux")]
fn date_bin() -> &'static str {
    if Path::new("/bin/date").is_file() { "/bin/date" } else { "date" }
}

#[cfg(target_os = "linux")]
fn timedatectl_bin() -> &'static str {
    if Path::new("/usr/bin/timedatectl").is_file() { "/usr/bin/timedatectl" } else { "timedatectl" }
}

pub fn zone_name_ok(name: &str) -> bool {
    if name.is_empty() || name.len() > 80 || name.starts_with('/') || name.contains('\\') || name.contains("..") {
        return false;
    }
    name.split('/').all(|part| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && !part.starts_with('.')
            && part.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '+' || ch == '.')
    })
}

pub fn zone_path(root: &Path, name: &str) -> Option<PathBuf> {
    if !zone_name_ok(name) {
        return None;
    }
    let path = root.join(name);
    let root_real = root.canonicalize().ok()?;
    let path_real = path.canonicalize().ok()?;
    if path_real.starts_with(&root_real) && path_real.is_file() { Some(path) } else { None }
}

pub fn load_zones(root: &Path) -> Vec<String> {
    let primary = root.join("zone1970.tab");
    let tab = if primary.is_file() { primary } else { root.join("zone.tab") };
    let Ok(text) = fs::read_to_string(tab) else { return Vec::new() };
    let mut zones = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split('\t');
        let _country = parts.next();
        let _coord = parts.next();
        let Some(name) = parts.next() else { continue };
        let name = name.trim();
        if zone_path(root, name).is_some() {
            zones.push(name.to_string());
        }
        if zones.len() >= 800 {
            break;
        }
    }
    zones.sort();
    zones.dedup();
    zones
}

fn cached_zones() -> Vec<String> {
    static CACHE: OnceLock<Vec<String>> = OnceLock::new();
    CACHE.get_or_init(|| load_zones(Path::new("/usr/share/zoneinfo"))).clone()
}

fn zone_exists(name: &str) -> bool {
    zone_path(Path::new("/usr/share/zoneinfo"), name).is_some()
}

pub fn set_timezone(root: &Path, name: &str) -> Result<(), String> {
    let name = name.trim();
    if !zone_exists(name) {
        return Err("error.system.zone".into());
    }
    let old = load_prefs(root);
    update_prefs(root, |prefs| prefs.timezone = name.to_string())?;
    if let Err(err) = apply_timezone_os(name) {
        let _ = update_prefs(root, |prefs| prefs.timezone = old.timezone.clone());
        if !old.timezone.is_empty() {
            let _ = apply_timezone_os(&old.timezone);
        }
        return Err(err);
    }
    Ok(())
}

fn apply_timezone_os(name: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let mut cmd = Command::new(timedatectl_bin());
        cmd.args(["set-timezone", name]);
        let output = crate::mmcli::output_within(cmd, std::time::Duration::from_secs(15)).map_err(|_| "error.system.zone".to_string())?;
        if output.status.success() { Ok(()) } else { Err("error.system.zone".into()) }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = name;
        Ok(())
    }
}

pub fn read_clock(root: &Path) -> Clock {
    let (mut zone, syncing) = parse_timedatectl(&timedatectl_show());
    if zone.is_empty() {
        let saved = load_prefs(root).timezone;
        if zone_name_ok(&saved) {
            zone = saved;
        }
    }
    let mut zones = cached_zones();
    if !zone.is_empty() && !zones.iter().any(|item| item == &zone) {
        zones.push(zone.clone());
        zones.sort();
    }
    Clock { time: format_local_now(), timezone: zone, syncing, zones }
}

pub fn parse_timedatectl(text: &str) -> (String, bool) {
    let mut zone = String::new();
    let mut syncing = false;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim();
        match key.trim() {
            "Timezone" if zone_name_ok(value) => zone = value.to_string(),
            // 看的是"已经和网络时间对上"，不是"对时服务开着"。设备没联网时服务开着也对不上。
            "NTPSynchronized" => syncing = value == "yes",
            _ => {}
        }
    }
    (zone, syncing)
}

fn timedatectl_show() -> String {
    #[cfg(target_os = "linux")]
    {
        let mut cmd = Command::new(timedatectl_bin());
        cmd.args(["show", "-p", "Timezone", "-p", "NTP", "-p", "NTPSynchronized"]);
        match crate::mmcli::output_within(cmd, std::time::Duration::from_secs(8)) {
            Ok(output) => String::from_utf8_lossy(&output.stdout).into_owned(),
            Err(_) => String::new(),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        String::new()
    }
}

fn format_local_now() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|item| item.as_secs() as i64).unwrap_or(0);
    format_local(secs)
}

fn format_local(secs: i64) -> String {
    #[cfg(unix)]
    {
        let stamp = secs as libc::time_t;
        let mut tm = unsafe { std::mem::zeroed::<libc::tm>() };
        let ptr = unsafe { libc::localtime_r(&stamp, &mut tm) };
        if ptr.is_null() {
            return format_utc(secs);
        }
        format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec)
    }
    #[cfg(not(unix))]
    {
        format_utc(secs)
    }
}

fn format_utc(secs: i64) -> String {
    if secs < 0 {
        return String::new();
    }
    let secs = secs as u64;
    let days = (secs / 86400) as i64;
    let tod = secs % 86400;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}", tod / 3600, (tod % 3600) / 60, tod % 60)
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    if month <= 2 {
        year += 1;
    }
    (year, month, day)
}

pub fn iface_ok(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    name.len() <= 15 && name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-')
}

pub fn allowed_ifaces(extra: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for name in ["lo", "br-lan", "usb0"] {
        push_iface(&mut out, name);
    }
    for name in extra {
        push_iface(&mut out, name);
    }
    if out.is_empty() {
        out.push("lo".into());
    }
    out
}

fn push_iface(out: &mut Vec<String>, name: &str) {
    if iface_ok(name) && !out.iter().any(|item| item == name) {
        out.push(name.to_string());
    }
}

fn bridge_ifaces() -> Vec<String> {
    let Ok(rd) = fs::read_dir("/sys/class/net/br-lan/brif") else { return Vec::new() };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        if let Some(name) = entry.file_name().to_str() {
            if iface_ok(name) {
                out.push(name.to_string());
            }
        }
    }
    out.sort();
    out
}

/// 外网开关关掉时，80 只放行 lo、br-lan、usb0 和 br-lan 的桥端口。
/// SSH 关掉时整端口拒绝；SSH 开着且外网也开着时，不按网卡拒绝 22。
/// 不碰 table ip mifipanel_wan。
pub fn access_script(wan: bool, ssh: bool, ifaces: &[String]) -> Option<String> {
    let mut rules = Vec::new();
    if !wan {
        rules.push(format!("    iifname != {{ {} }} tcp dport 80 reject", iface_set(ifaces)));
    }
    if !ssh {
        rules.push("    tcp dport 22 reject".to_string());
    } else if !wan {
        rules.push(format!("    iifname != {{ {} }} tcp dport 22 reject", iface_set(ifaces)));
    }
    if rules.is_empty() {
        return None;
    }
    Some(format!(
        "table inet mifipanel_access {{\n  chain input {{\n    type filter hook input priority 0; policy accept;\n{}\n  }}\n}}\n",
        rules.join("\n")
    ))
}

fn iface_set(ifaces: &[String]) -> String {
    ifaces.iter().map(|name| format!("\"{name}\"")).collect::<Vec<_>>().join(", ")
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_ssh_units(text: &str) -> Vec<&'static str> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut columns = line.split_whitespace();
        let name = columns.next().unwrap_or("");
        // 别名不是真正的单元，对它开关会报错，还会把别名链接删掉。
        if columns.next() == Some("alias") {
            continue;
        }
        if name == "ssh.service" && !out.contains(&"ssh") {
            out.push("ssh");
        }
        if name == "sshd.service" && !out.contains(&"sshd") {
            out.push("sshd");
        }
    }
    out
}

pub fn set_access(root: &Path, wan: bool, ssh: bool) -> Result<(), String> {
    let old = load_prefs(root);
    update_prefs(root, |prefs| {
        prefs.wan = wan;
        prefs.ssh = ssh;
    })?;
    if let Err(err) = apply_access_os(wan, ssh) {
        let _ = update_prefs(root, |prefs| {
            prefs.wan = old.wan;
            prefs.ssh = old.ssh;
        });
        let _ = apply_access_os(old.wan, old.ssh);
        return Err(err);
    }
    Ok(())
}

pub fn apply_access_os(wan: bool, ssh: bool) -> Result<(), String> {
    let script = access_script(wan, ssh, &allowed_ifaces(&bridge_ifaces()));
    #[cfg(target_os = "linux")]
    {
        enforce_access(ssh, script)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (wan, ssh, script);
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn enforce_access(ssh_on: bool, script: Option<String>) -> Result<(), String> {
    let _guard = ACCESS.lock().unwrap_or_else(|err| err.into_inner());
    let _ = run_program("nft", &["delete", "table", "inet", "mifipanel_access"]);
    if let Some(script) = script {
        fs::create_dir_all("/run/mifipanel").map_err(|_| "error.system.access".to_string())?;
        crate::store::write_atomic(Path::new(NFT_SCRIPT), script.as_bytes()).map_err(|_| "error.system.access".to_string())?;
        run_program("nft", &["-f", NFT_SCRIPT])?;
    }
    apply_ssh(ssh_on)
}

#[cfg(target_os = "linux")]
fn run_program(program: &str, args: &[&str]) -> Result<(), String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    let output = crate::mmcli::output_within(cmd, std::time::Duration::from_secs(20)).map_err(|_| "error.system.access".to_string())?;
    if output.status.success() { Ok(()) } else { Err("error.system.access".into()) }
}

#[cfg(target_os = "linux")]
fn apply_ssh(enable: bool) -> Result<(), String> {
    let listed = ssh_unit_list();
    let found = parse_ssh_units(&listed);
    // 没列出单元时两个名字都试一遍；关闭时一个都没有也算成功。
    let known = !found.is_empty();
    let units: Vec<&str> = if known { found } else { vec!["ssh", "sshd"] };
    let mut done = false;
    for unit in units {
        let verb = if enable { "enable" } else { "disable" };
        if run_program("systemctl", &[verb, "--now", unit]).is_ok() {
            done = true;
        }
    }
    if done || (!enable && !known) { Ok(()) } else { Err("error.system.access".into()) }
}

#[cfg(target_os = "linux")]
fn ssh_unit_list() -> String {
    let mut cmd = Command::new("systemctl");
    cmd.args(["list-unit-files", "ssh.service", "sshd.service", "--no-legend", "--no-pager"]);
    match crate::mmcli::output_within(cmd, std::time::Duration::from_secs(15)) {
        Ok(output) => String::from_utf8_lossy(&output.stdout).into_owned(),
        Err(_) => String::new(),
    }
}

pub fn apply_boot(root: &Path) {
    let prefs = load_prefs(root);
    if !prefs.timezone.is_empty() && zone_exists(&prefs.timezone) {
        if apply_timezone_os(&prefs.timezone).is_err() {
            #[cfg(target_os = "linux")]
            eprintln!("时区没能应用");
        }
    }
    if apply_access_os(prefs.wan, prefs.ssh).is_err() {
        #[cfg(target_os = "linux")]
        eprintln!("访问控制没能应用");
    }
}

pub fn reapply_saved(root: &Path) {
    apply_boot(root);
    #[cfg(target_os = "linux")]
    {
        crate::settings::restore(root);
        crate::usb::prepare(root);
        crate::wifi::restore(root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn scratch() -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("mifipanel-system-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn username_rules() {
        assert!(username_ok("admin"));
        assert!(username_ok("A.b_c-1"));
        assert!(username_ok(&"a".repeat(32)));
        assert!(!username_ok(""));
        assert!(!username_ok(" "));
        assert!(!username_ok("a b"));
        assert!(!username_ok("中文"));
        assert!(!username_ok(&"a".repeat(33)));
        assert!(!username_ok("a/b"));
    }

    #[test]
    fn username_roundtrip_uses_the_stored_name() {
        let dir = scratch();
        let mut store = crate::store::Store::open(dir.clone()).unwrap();
        assert!(change_username(&mut store, "ops.user", "admin").unwrap());
        assert!(store.check_password("ops.user", "admin"));
        assert!(!store.check_password("admin", "admin"));
        assert!(!change_username(&mut store, "other", "nope").is_ok());
        assert_eq!(change_username(&mut store, "ops.user", "admin").unwrap(), false);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn setup_plan_skips_blank_fields_and_rejects_bad_ones() {
        let skip = plan_setup(&SetupForm {
            skip: true,
            password: "x".into(),
            confirm: "y".into(),
            ssid: "???".into(),
            wifi_password: "short".into(),
        }).unwrap();
        assert!(skip.skip);
        assert!(skip.password.is_none());
        let empty = plan_setup(&SetupForm {
            skip: false,
            password: "  ".into(),
            confirm: String::new(),
            ssid: String::new(),
            wifi_password: String::new(),
        }).unwrap();
        assert!(empty.password.is_none() && empty.ssid.is_none() && empty.wifi_password.is_none());
        let mismatch = plan_setup(&SetupForm { skip: false, password: "a".into(), confirm: "b".into(), ssid: String::new(), wifi_password: String::new() });
        assert!(matches!(mismatch, Err(ref err) if err == "error.password.mismatch"));
        assert!(plan_setup(&SetupForm { skip: false, password: String::new(), confirm: String::new(), ssid: "ok".into(), wifi_password: "short".into() }).is_err());
        let ready = plan_setup(&SetupForm {
            skip: false,
            password: "next".into(),
            confirm: "next".into(),
            ssid: "MiFi".into(),
            wifi_password: "123456789".into(),
        }).unwrap();
        assert_eq!(ready.password.as_deref(), Some("next"));
        assert_eq!(ready.ssid.as_deref(), Some("MiFi"));
        assert_eq!(ready.wifi_password.as_deref(), Some("123456789"));
    }

    #[test]
    fn clock_stamp_is_only_at_and_digits() {
        assert_eq!(epoch_arg(1_700_000_000).unwrap(), "@1700000000");
        assert_eq!(epoch_arg(1_700_000_000_000).unwrap(), "@1700000000");
        let arg = epoch_arg(1_700_000_000).unwrap();
        assert!(arg.chars().all(|ch| ch == '@' || ch.is_ascii_digit()));
        assert!(epoch_arg(10).is_err());
        assert!(epoch_arg(-1).is_err());
        assert_eq!(format_utc(0), "1970-01-01 00:00:00");
        assert_eq!(format_utc(1_700_000_000), "2023-11-14 22:13:20");
    }

    #[test]
    fn timedatectl_text_and_zone_names() {
        let (zone, synced) = parse_timedatectl("Timezone=Asia/Shanghai\nNTP=yes\nNTPSynchronized=no\n");
        assert_eq!(zone, "Asia/Shanghai");
        assert!(!synced);
        let (_, synced) = parse_timedatectl("Timezone=Asia/Shanghai\nNTP=yes\nNTPSynchronized=yes\n");
        assert!(synced);
        let (bad_zone, off) = parse_timedatectl("NTP=no\nTimezone=../etc/passwd\n");
        assert!(bad_zone.is_empty());
        assert!(!off);
        assert!(zone_name_ok("Asia/Shanghai"));
        assert!(zone_name_ok("Etc/GMT+8"));
        assert!(!zone_name_ok("../etc/passwd"));
        assert!(!zone_name_ok("Asia/../../etc/passwd"));
        assert!(!zone_name_ok("/etc/localtime"));
        assert!(!zone_name_ok("Asia/Shang hai"));
        let root = scratch();
        fs::create_dir_all(root.join("Asia")).unwrap();
        fs::write(root.join("Asia/Shanghai"), b"x").unwrap();
        fs::write(root.join("zone.tab"), b"# comment\nCN\t+3114+12128\tAsia/Shanghai\tBeijing\nXX\t+0000+00000\t../etc/passwd\n").unwrap();
        assert_eq!(load_zones(&root), vec!["Asia/Shanghai".to_string()]);
        assert!(zone_path(&root, "Asia/Shanghai").is_some());
        assert!(zone_path(&root, "../Asia/Shanghai").is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn firewall_script_follows_the_two_switches() {
        let ifaces = allowed_ifaces(&["wlan0".into(), "bad;rm".into(), "-eth0".into(), "eth0".into()]);
        assert_eq!(ifaces, vec!["lo", "br-lan", "usb0", "wlan0", "eth0"]);
        assert!(access_script(true, true, &ifaces).is_none());
        let wan_on = access_script(true, false, &ifaces).unwrap();
        assert!(wan_on.contains("tcp dport 22 reject"));
        assert!(!wan_on.contains("dport 80"));
        assert!(!wan_on.contains("mifipanel_wan"));
        assert!(!wan_on.contains("bad;rm"));
        let ssh_on = access_script(false, true, &ifaces).unwrap();
        assert!(ssh_on.contains("tcp dport 80 reject"));
        assert!(ssh_on.contains("tcp dport 22 reject"));
        assert!(ssh_on.contains("\"lo\", \"br-lan\", \"usb0\", \"wlan0\", \"eth0\""));
        let closed = access_script(false, false, &ifaces).unwrap();
        let port22: Vec<_> = closed.lines().filter(|line| line.contains("22")).collect();
        assert_eq!(port22.len(), 1);
        assert!(!port22[0].contains("iifname"));
        assert!(closed.contains("table inet mifipanel_access"));
        assert!(!closed.contains("mifipanel_wan"));
    }

    #[test]
    fn ssh_unit_names_are_only_ssh_or_sshd() {
        let units = parse_ssh_units("ssh.service disabled enabled\nsshd.service alias -\nfoo.service enabled enabled\n");
        assert_eq!(units, vec!["ssh"]);
        assert_eq!(parse_ssh_units("sshd.service enabled enabled\n"), vec!["sshd"]);
        assert!(parse_ssh_units("unit files listed\n").is_empty());
    }

    #[test]
    fn backup_skips_state_logs_and_non_json() {
        let dir = scratch();
        fs::write(dir.join("wifi.json"), b"{\"a\":1}").unwrap();
        fs::write(dir.join("traffic-state.json"), b"{\"n\":1}").unwrap();
        fs::write(dir.join("forward-log.json"), b"[]").unwrap();
        fs::write(dir.join("language"), b"zh-CN").unwrap();
        fs::write(dir.join("note.txt"), b"hi").unwrap();
        let bytes = export_backup(&dir).unwrap();
        let files = parse_backup(&bytes).unwrap();
        let names: Vec<&str> = files.iter().map(|item| item.0.as_str()).collect();
        assert!(names.contains(&"wifi.json"));
        assert!(names.contains(&"language"));
        assert!(!names.iter().any(|name| name.ends_with("-state.json") || name.ends_with("-log.json")));
        let language = files.iter().find(|item| item.0 == "language").unwrap();
        assert_eq!(language.1, b"zh-CN");
        assert!(parse_backup(b"not-json").is_err());
        assert!(parse_backup(br#"{"files":{"../x.json":{}}}"#).is_err());
        assert!(parse_backup(br#"{"files":{"a-state.json":{}}}"#).is_err());
        assert!(parse_backup(br#"{"files":{"a-log.json":[]}}"#).is_err());
        assert!(parse_backup(br#"{"files":{"ok.json":"text"}}"#).is_err());
        let other = scratch();
        write_backup(&other, &files).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(other.join("wifi.json")).unwrap()).unwrap();
        assert_eq!(saved["a"], 1);
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&other);
    }

    #[test]
    fn backup_leaves_probe_results_and_sms_history_behind() {
        let dir = scratch();
        for name in ["imei-scheme.json", "radio-scheme.json", "smssaved.json", "forwarded.json"] {
            fs::write(dir.join(name), b"{}").unwrap();
        }
        fs::write(dir.join("hostapd.deny"), b"aa:bb:cc:dd:ee:ff\n").unwrap();
        fs::write(dir.join("usb-nic.mode"), b"usb-failsafe\nshared\n").unwrap();
        fs::write(dir.join("wifi.json"), b"{\"a\":1}").unwrap();
        let files = parse_backup(&export_backup(&dir).unwrap()).unwrap();
        let names: Vec<&str> = files.iter().map(|item| item.0.as_str()).collect();
        assert_eq!(names, vec!["wifi.json"]);
        assert!(parse_backup(br#"{"files":{"smssaved.json":[]}}"#).is_err());
        assert!(parse_backup(br#"{"files":{"usb-nic.mode":"x"}}"#).is_err());
        // 恢复出厂时这个标记要留到热点重新应用之后。
        factory_files(&dir).unwrap();
        assert!(dir.join("usb-nic.mode").exists());
        assert!(!dir.join("wifi.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_keeps_this_devices_original_imei() {
        let dir = scratch();
        let mine = "490154203237518";
        let theirs = "356938035643809";
        crate::imei::update_plan(&dir, |plan| plan.original = mine.into()).unwrap();
        let incoming = serde_json::json!({"original": theirs, "enabled": true, "list": [theirs]});
        restore_backup(&dir, &[("imei.json".into(), serde_json::to_vec(&incoming).unwrap())]).unwrap();
        let plan = crate::imei::load_plan(&dir);
        assert_eq!(plan.original, mine);
        assert!(plan.enabled);
        assert_eq!(plan.list, vec![theirs.to_string()]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn factory_keeps_original_imei_and_drops_configs() {
        let dir = scratch();
        let imei = "490154203237518";
        let plan = serde_json::json!({"original": imei, "list": [imei], "enabled": true, "history": [{"at":"x","from":imei,"to":imei,"mode":"random","ok":true,"message":""}]});
        fs::write(dir.join("imei.json"), serde_json::to_vec(&plan).unwrap()).unwrap();
        fs::write(dir.join("settings.json"), br#"{"username":"admin"}"#).unwrap();
        fs::write(dir.join("traffic-state.json"), b"{}").unwrap();
        fs::write(dir.join("system.json"), br#"{"setup_done":true,"wan":true}"#).unwrap();
        factory_files(&dir).unwrap();
        let loaded = crate::imei::load_plan(&dir);
        assert_eq!(loaded.original, imei);
        assert!(loaded.list.is_empty());
        assert!(!loaded.enabled);
        assert!(loaded.history.is_empty());
        assert!(!dir.join("settings.json").exists());
        assert!(!dir.join("traffic-state.json").exists());
        assert!(!dir.join("system.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn factory_does_not_invent_an_original() {
        let dir = scratch();
        fs::write(dir.join("imei.json"), br#"{"original":"abc","enabled":true}"#).unwrap();
        factory_files(&dir).unwrap();
        let loaded = crate::imei::load_plan(&dir);
        assert!(loaded.original.is_empty());
        assert!(!loaded.enabled);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reset_memory_returns_admin() {
        let dir = scratch();
        let mut store = crate::store::Store::open(dir.clone()).unwrap();
        store.settings.username = "bob".into();
        store.set_password("secret-pass").unwrap();
        reset_memory(&mut store).unwrap();
        assert!(store.check_password("admin", "admin"));
        assert!(!store.check_password("bob", "secret-pass"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn upgrade_takes_the_binary_or_the_release_zip() {
        let good = elf_header(183, 2, 3);
        assert!(elf_ok(&good));
        assert!(!elf_ok(&elf_header(62, 2, 2)));
        assert!(!elf_ok(&elf_header(183, 1, 2)));
        assert!(!elf_ok(&elf_header(183, 2, 4)));
        let mut huge = good.clone();
        huge.resize(MAX_IMAGE + 1, 0);
        assert!(!elf_ok(&huge));
        // 直接上传程序本身。
        let bare = read_package(&good).unwrap();
        assert_eq!(bare.elf, good);
        assert!(bare.web.is_empty());
        assert_eq!(read_package(b"not-an-elf").err().as_deref(), Some("error.system.elf"));
        // 只有程序的压缩包，存储和压缩两种方式。
        assert_eq!(read_package(&zip_many(&[("mifipanel", &good, false)])).unwrap().elf, good);
        assert_eq!(read_package(&zip_many(&[("mifipanel", &good, true)])).unwrap().elf, good);
        // 打包脚本做出来的发布包：套一层目录，Windows 把分隔符写成反斜杠。
        let en = br#"{"nav":{"home":"Home"}}"#;
        let radio = br#"{"version":"1.2","schemes":[]}"#;
        let release = zip_many(&[
            ("panel\\mifipanel", &good, true),
            ("panel\\web\\i18n\\locales\\en.json", en, true),
            ("panel\\web\\layuimini\\api\\init.json", b"{}", false),
            ("panel\\mifipanel.service", b"[Unit]", false),
            ("panel\\radio-schemes.json", radio, false),
            ("panel\\offline\\hostapd_2.10-24_arm64.deb", b"deb", false),
            ("panel\\offline\\ttyd", b"ttyd-bin", false),
        ]);
        let package = read_package(&release).unwrap();
        assert_eq!(package.elf, good);
        let names: Vec<&str> = package.web.iter().map(|item| item.0.as_str()).collect();
        assert_eq!(names, vec!["i18n/locales/en.json", "layuimini/api/init.json"]);
        assert_eq!(package.web[0].1, en);
        assert_eq!(package.radio.as_deref(), Some(std::str::from_utf8(radio).unwrap()));
        assert!(package.imei.is_none());
        let offline: Vec<&str> = package.offline.iter().map(|item| item.0.as_str()).collect();
        assert_eq!(offline, vec!["hostapd_2.10-24_arm64.deb", "ttyd"]);
        assert_eq!(package.offline[1].1, b"ttyd-bin");
        let offline_dir = scratch();
        install_offline(&offline_dir, &package.offline).unwrap();
        assert_eq!(fs::read(offline_dir.join("hostapd_2.10-24_arm64.deb")).unwrap(), b"deb");
        assert_eq!(fs::read(offline_dir.join("ttyd")).unwrap(), b"ttyd-bin");
        assert!(install_offline(&offline_dir, &[("../ttyd".into(), b"x".to_vec())]).is_err());
        assert!(read_package(&zip_many(&[("mifipanel", &good, false), ("offline/nested/ttyd", b"x", false)])).is_err());
        // 页面文件只落在 web 目录里面。
        let dir = scratch();
        install_web(&dir, &package.web).unwrap();
        assert_eq!(fs::read(dir.join("i18n").join("locales").join("en.json")).unwrap(), en);
        assert!(install_web(&dir, &[("../evil".into(), b"x".to_vec())]).is_err());
        assert!(!dir.parent().unwrap().join("evil").exists());
        let _ = fs::remove_dir_all(&dir);
        // 不合规的包整个拒绝。
        assert!(read_package(&zip_many(&[("readme.txt", b"hello", false)])).is_err());
        assert!(read_package(&zip_many(&[("a/b/mifipanel", &good, false)])).is_err());
        assert!(read_package(&zip_many(&[("mifipanel", &good, false), ("panel/mifipanel", &good, false)])).is_err());
        assert!(read_package(&zip_many(&[("mifipanel", &good, false), ("web/../../etc/passwd", b"x", false)])).is_err());
        assert!(read_package(&zip_many(&[("mifipanel", &good, false), ("web/.hidden", b"x", false)])).is_err());
        assert!(read_package(&zip_many(&[("mifipanel", b"not elf at all, but long enough to pass the size check............", false)])).is_err());
        assert!(web_rel_ok("layuimini/lib/layui-v2.5.5/css/layui.css"));
        assert!(!web_rel_ok("/etc/passwd"));
        assert!(!web_rel_ok("a//b"));
        assert!(!web_rel_ok("a b"));
    }

    #[test]
    fn upgrade_rolls_back_when_the_new_file_fails() {
        let dir = scratch();
        let dest = dir.join("mifipanel");
        fs::write(&dest, b"old").unwrap();
        let calls = std::cell::Cell::new(0);
        let err = install_verified(&dest, b"new", &mut |_path| {
            let n = calls.get() + 1;
            calls.set(n);
            if n == 1 { Ok("1".into()) } else { Err("error.system.rollback".into()) }
        }).unwrap_err();
        assert_eq!(err, "error.system.rollback");
        assert_eq!(fs::read(&dest).unwrap(), b"old");
        assert_eq!(fs::read(dir.join("mifipanel.bak")).unwrap(), b"old");
        let ok = install_verified(&dest, b"newer", &mut |_| Ok("0.9".into())).unwrap();
        assert_eq!(ok, "0.9");
        assert_eq!(fs::read(&dest).unwrap(), b"newer");
        let early = install_verified(&dest, b"bad", &mut |_| Err("error.system.elf".into())).unwrap_err();
        assert_eq!(early, "error.system.elf");
        assert_eq!(fs::read(&dest).unwrap(), b"newer");
        let _ = fs::remove_dir_all(&dir);
    }

    fn elf_header(machine: u16, class: u8, kind: u8) -> Vec<u8> {
        let mut bytes = vec![0u8; 64];
        bytes[0..4].copy_from_slice(b"\x7fELF");
        bytes[4] = class;
        bytes[5] = 1;
        bytes[16] = kind;
        bytes[18] = (machine & 0xff) as u8;
        bytes[19] = (machine >> 8) as u8;
        bytes
    }

    /// 测试用的压缩包：每项是（名字，内容，是否压缩）。
    fn zip_many(items: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, payload, deflate) in items {
            let name = name.as_bytes();
            let (method, data): (u16, Vec<u8>) = if *deflate {
                let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                encoder.write_all(payload).unwrap();
                (8, encoder.finish().unwrap())
            } else {
                (0, payload.to_vec())
            };
            let local_at = out.len() as u32;
            out.extend_from_slice(&0x04034b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name);
            out.extend_from_slice(&data);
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
            central.extend_from_slice(&local_at.to_le_bytes());
            central.extend_from_slice(name);
        }
        let central_at = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x06054b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(items.len() as u16).to_le_bytes());
        out.extend_from_slice(&(items.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&central_at.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }
}
