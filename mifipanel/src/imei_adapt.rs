//! 按设备选择 IMEI 读写方案。确认过的方案记在数据目录，下次启动直接用。
//! 外部文件 `/usr/local/share/mifipanel/imei-schemes.json` 或 `MIFIPANEL_IMEI_SCHEMES` 可以替换内置清单。

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::Deserialize;

const EMBEDDED: &str = include_str!("../imei-schemes.json");
const PROBE: Duration = Duration::from_millis(1200);
const COMMIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    None,
    Read,
    Runtime,
    Nv,
}

impl Level {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "nv" => Some(Self::Nv),
            "runtime" => Some(Self::Runtime),
            "read" => Some(Self::Read),
            "none" => Some(Self::None),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Read => "read",
            Self::Runtime => "runtime",
            Self::Nv => "nv",
        }
    }

    fn writable(self) -> bool {
        matches!(self, Self::Runtime | Self::Nv)
    }
}

#[derive(Clone)]
struct Active {
    id: String,
    level: Level,
    ctrl: String,
    port: String,
    endpoint: String,
    item: u16,
    spc: String,
    transport: String,
    reads: Vec<String>,
    write: String,
}

impl Active {
    const fn empty() -> Self {
        Self {
            id: String::new(),
            level: Level::None,
            ctrl: String::new(),
            port: String::new(),
            endpoint: String::new(),
            item: 550,
            spc: String::new(),
            transport: String::new(),
            reads: Vec::new(),
            write: String::new(),
        }
    }
}

static ACTIVE: Mutex<Active> = Mutex::new(Active::empty());

#[derive(Clone, Deserialize)]
struct Scheme {
    id: String,
    family: String,
    level: String,
    transport: String,
    #[serde(default)]
    generic: bool,
    #[serde(default)]
    compatible: Vec<String>,
    #[serde(default)]
    models: Vec<String>,
    #[serde(default = "default_endpoint")]
    endpoint: String,
    #[serde(default = "default_item")]
    nv_item: u16,
    #[serde(default = "default_spc")]
    spc: String,
    #[serde(default)]
    read: Vec<String>,
    #[serde(default)]
    write: String,
}

fn default_endpoint() -> String {
    "DIAG".into()
}

fn default_item() -> u16 {
    crate::imei::NV_ITEM_IMEI
}

fn default_spc() -> String {
    "000000".into()
}

#[derive(Clone, Default)]
struct Device {
    model: String,
    compatible: Vec<String>,
    rpmsg: Vec<String>,
    diag: Vec<String>,
    at: Vec<String>,
    qmi: bool,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Record {
    fingerprint: String,
    catalog: u64,
    id: String,
    level: String,
    ctrl: String,
    port: String,
    endpoint: String,
    item: u16,
    spc: String,
    transport: String,
    #[serde(default)]
    reads: Vec<String>,
    #[serde(default)]
    write: String,
}

pub fn prepare(root: &Path) {
    #[cfg(target_os = "linux")]
    {
        prepare_linux(root);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = root;
    }
}

pub fn can_write() -> bool {
    ACTIVE.lock().unwrap_or_else(|err| err.into_inner()).level.writable()
}

pub fn can_show() -> bool {
    ACTIVE.lock().unwrap_or_else(|err| err.into_inner()).level != Level::None
}

pub fn read_current() -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        let active = ACTIVE.lock().unwrap_or_else(|err| err.into_inner()).clone();
        if active.level == Level::None {
            return Err("error.imei.noread".into());
        }
        match read_active(&active, COMMIT) {
            Ok(imei) => {
                crate::imei::remember(&imei);
                Ok(imei)
            }
            Err(err) => match crate::imei::read_qmi() {
                Ok(imei) => {
                    crate::imei::remember(&imei);
                    Ok(imei)
                }
                Err(_) => Err(err),
            },
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("error.imei.device".into())
    }
}

/// 只用识别出的方案读，不退回 QMI。开机服务靠它确认 DIAG 端点已经建好。
pub fn read_direct() -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        let active = ACTIVE.lock().unwrap_or_else(|err| err.into_inner()).clone();
        if active.level == Level::None {
            return Err("error.imei.noread".into());
        }
        read_active(&active, COMMIT)
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("error.imei.device".into())
    }
}

pub fn commit(imei: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let active = ACTIVE.lock().unwrap_or_else(|err| err.into_inner()).clone();
        if !active.level.writable() {
            return Err("error.imei.unsupported".into());
        }
        let current = read_active(&active, COMMIT).unwrap_or_default();
        let force = std::env::var("IMEITOOL_FORCE").ok().as_deref() == Some("1");
        if current != imei || force {
            write_active(&active, imei, COMMIT)?;
            if active.level == Level::Nv {
                crate::imei::reregister();
            }
        }
        crate::imei::store_conf(imei)?;
        crate::imei::remember(imei);
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = imei;
        Err("error.imei.writeDevice".into())
    }
}

#[cfg(target_os = "linux")]
fn prepare_linux(root: &Path) {
    let (text, hash) = catalog_text();
    let Ok(schemes) = parse_schemes(&text) else {
        eprintln!("IMEI 方案清单无法解析");
        install(Active::empty());
        return;
    };
    let device = scan_device();
    let fingerprint = fingerprint(&device);
    if let Some(saved) = load_record(root) {
        if saved.level != "none" && saved.fingerprint == fingerprint && saved.catalog == hash {
            let mut active = active_from_record(&saved);
            // 以前记下的"能写"，也要方案库里登记了这台机型才算数。
            if active.level.writable() && !schemes.iter().any(|item| item.id == active.id && specific_match(item, &device)) {
                active.level = Level::Read;
            }
            if let Ok(imei) = read_active(&active, COMMIT) {
                crate::imei::remember(&imei);
                install(active);
                eprintln!("IMEI 方案：{}，能力：{}", saved.id, saved.level);
                return;
            }
            // 这台机器上已经验证过的方案，一次读失败不去重新探测：重新探测要往基带回写号码。
            // 节点编号开机时可能会变，所以只读着把同类节点挨个试一遍。
            let scheme_slots = match active.transport.as_str() {
                "rpmsg-diag" => sort_ctrls(device.rpmsg.clone()),
                "tty-hdlc" => device.diag.clone(),
                "at" => device.at.clone(),
                _ => Vec::new(),
            };
            for slot in scheme_slots {
                let mut moved = active.clone();
                if moved.transport == "rpmsg-diag" { moved.ctrl = slot } else { moved.port = slot }
                if let Ok(imei) = read_active(&moved, COMMIT) {
                    crate::imei::remember(&imei);
                    save_record(root, &fingerprint, hash, &moved);
                    eprintln!("IMEI 方案：{}，能力：{}（节点已更新）", saved.id, saved.level);
                    install(moved);
                    return;
                }
            }
            eprintln!("IMEI 方案 {} 这次没读到号码，基带可能还没就绪，先沿用", saved.id);
            install(active);
            return;
        }
    }
    let chosen = probe(&schemes, &device);
    if let Ok(imei) = read_active(&chosen, COMMIT) {
        crate::imei::remember(&imei);
    }
    save_record(root, &fingerprint, hash, &chosen);
    let id = if chosen.id.is_empty() { "无".into() } else { chosen.id.clone() };
    eprintln!("IMEI 方案：{id}，能力：{}", chosen.level.as_str());
    install(chosen);
}

fn install(active: Active) {
    *ACTIVE.lock().unwrap_or_else(|err| err.into_inner()) = active;
}

fn catalog_text() -> (String, u64) {
    let mut paths = Vec::new();
    if let Ok(path) = std::env::var("MIFIPANEL_IMEI_SCHEMES") {
        paths.push(PathBuf::from(path));
    }
    paths.push(PathBuf::from("/usr/local/share/mifipanel/imei-schemes.json"));
    for path in paths {
        if let Ok(text) = fs::read_to_string(&path) {
            if parse_schemes(&text).is_ok() {
                return (text.clone(), digest(&text));
            }
            eprintln!("IMEI 方案清单 {} 无法解析，改用内置清单", path.display());
        }
    }
    (EMBEDDED.to_string(), digest(EMBEDDED))
}

fn parse_schemes(text: &str) -> Result<Vec<Scheme>, ()> {
    #[derive(Deserialize)]
    struct File {
        schemes: Vec<Scheme>,
    }
    let file: File = serde_json::from_str(text).map_err(|_| ())?;
    if file.schemes.is_empty() || file.schemes.iter().any(|item| item.id.is_empty() || Level::parse(&item.level).is_none()) {
        return Err(());
    }
    Ok(file.schemes)
}

pub fn catalog_version() -> String {
    version_in(&catalog_text().0)
}

pub fn install_catalog(text: &str) -> Result<String, String> {
    parse_schemes(text).map_err(|_| "error.scheme".to_string())?;
    let version = version_in(text);
    let path = PathBuf::from("/usr/local/share/mifipanel/imei-schemes.json");
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| "error.scheme".to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text).map_err(|_| "error.scheme".to_string())?;
    fs::rename(&tmp, &path).map_err(|_| "error.scheme".to_string())?;
    Ok(version)
}

fn version_in(text: &str) -> String {
    #[derive(Deserialize)]
    struct File { #[serde(default)] version: String }
    let version = serde_json::from_str::<File>(text).map(|file| file.version).unwrap_or_default();
    let version = version.trim().to_string();
    if version.is_empty() { "1.0".into() } else { version }
}

fn probe(schemes: &[Scheme], device: &Device) -> Active {
    let mut best: Option<Active> = None;
    for scheme in order_schemes(schemes, device) {
        let declared = allowed_level(scheme, device);
        if best.as_ref().map(|item| item.level == Level::Runtime).unwrap_or(false) && declared != Level::Nv {
            continue;
        }
        if best.is_some() && declared == Level::Read {
            continue;
        }
        let Some(active) = exercise(scheme, device) else { continue };
        if active.level == Level::Nv {
            return active;
        }
        if active.level == Level::Runtime || best.is_none() {
            best = Some(active);
        }
    }
    best.unwrap_or_else(Active::empty)
}

/// 这台设备上这个方案最多能用到哪一级。
/// 只有方案库里写明适配本机型（compatible 或 models 对得上）的方案才允许写；
/// 通用方案和别的机型的方案只读，探测时不往基带写任何东西。
fn allowed_level(scheme: &Scheme, device: &Device) -> Level {
    let declared = Level::parse(&scheme.level).unwrap_or(Level::None);
    if declared.writable() && (scheme.generic || !specific_match(scheme, device)) {
        Level::Read
    } else {
        declared
    }
}

fn exercise(scheme: &Scheme, device: &Device) -> Option<Active> {
    Level::parse(&scheme.level)?;
    let declared = allowed_level(scheme, device);
    for slot in slots(scheme, device) {
        let mut active = active_from_scheme(scheme, &slot);
        let Ok(current) = read_active(&active, PROBE) else { continue };
        if !declared.writable() || (scheme.transport == "at" && scheme.write.is_empty()) {
            active.level = Level::Read;
            return Some(active);
        }
        if write_active(&active, &current, PROBE).is_ok() || write_active(&active, &current, PROBE).is_ok() {
            active.level = declared;
            return Some(active);
        }
    }
    None
}

fn slots(scheme: &Scheme, device: &Device) -> Vec<String> {
    match scheme.transport.as_str() {
        "rpmsg-diag" => sort_ctrls(device.rpmsg.clone()),
        "tty-hdlc" => device.diag.clone(),
        "at" => device.at.clone(),
        "qmi" => vec![String::new()],
        _ => Vec::new(),
    }
}

fn sort_ctrls(mut ctrls: Vec<String>) -> Vec<String> {
    ctrls.sort();
    ctrls.sort_by_key(|path| if path.ends_with("rpmsg_ctrl2") { 0 } else { 1 });
    ctrls
}

fn active_from_scheme(scheme: &Scheme, slot: &str) -> Active {
    let (ctrl, port) = match scheme.transport.as_str() {
        "rpmsg-diag" => (slot.to_string(), String::new()),
        "tty-hdlc" | "at" => (String::new(), slot.to_string()),
        _ => (String::new(), String::new()),
    };
    Active {
        id: scheme.id.clone(),
        level: Level::parse(&scheme.level).unwrap_or(Level::None),
        ctrl,
        port,
        endpoint: scheme.endpoint.clone(),
        item: scheme.nv_item,
        spc: scheme.spc.clone(),
        transport: scheme.transport.clone(),
        reads: scheme.read.clone(),
        write: scheme.write.clone(),
    }
}

fn active_from_record(record: &Record) -> Active {
    Active {
        id: record.id.clone(),
        level: Level::parse(&record.level).unwrap_or(Level::None),
        ctrl: record.ctrl.clone(),
        port: record.port.clone(),
        endpoint: record.endpoint.clone(),
        item: record.item,
        spc: record.spc.clone(),
        transport: record.transport.clone(),
        reads: record.reads.clone(),
        write: record.write.clone(),
    }
}

#[cfg(target_os = "linux")]
fn read_active(active: &Active, timeout: Duration) -> Result<String, String> {
    if active.level == Level::None && active.transport.is_empty() {
        return Err("error.imei.noread".into());
    }
    let imei = match active.transport.as_str() {
        "rpmsg-diag" => crate::imei::diag_read(&active.ctrl, &active.endpoint, active.item, timeout)?,
        "tty-hdlc" => hdlc_read(&active.port, active.item, timeout)?,
        "qmi" => crate::imei::read_qmi()?,
        "at" => at_read(&active.port, &active.reads, timeout)?,
        _ => return Err("error.imei.noread".into()),
    };
    crate::imei::validate(&imei)?;
    Ok(imei)
}

#[cfg(not(target_os = "linux"))]
fn read_active(active: &Active, timeout: Duration) -> Result<String, String> {
    let _ = (active, timeout);
    Err("error.imei.device".into())
}

#[cfg(target_os = "linux")]
fn write_active(active: &Active, imei: &str, timeout: Duration) -> Result<(), String> {
    crate::imei::validate(imei)?;
    let got = match active.transport.as_str() {
        "rpmsg-diag" => crate::imei::diag_write(&active.ctrl, &active.endpoint, active.item, imei, &active.spc, timeout)?,
        "tty-hdlc" => hdlc_write(&active.port, active.item, imei, &active.spc, timeout)?,
        "at" => at_write(&active.port, &active.write, &active.reads, imei, timeout)?,
        _ => return Err("error.imei.unsupported".into()),
    };
    if got != imei {
        return Err("error.imei.mismatch".into());
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn write_active(active: &Active, imei: &str, timeout: Duration) -> Result<(), String> {
    let _ = (active, imei, timeout);
    Err("error.imei.writeDevice".into())
}

fn order_schemes<'a>(schemes: &'a [Scheme], device: &Device) -> Vec<&'a Scheme> {
    let families = matched_families(schemes, device);
    let mut ranked: Vec<(u8, u8, usize, &Scheme)> = Vec::new();
    for (index, scheme) in schemes.iter().enumerate() {
        let Some(tier) = scheme_tier(scheme, device, &families) else { continue };
        let level = match scheme.level.as_str() {
            "nv" => 0,
            "runtime" => 1,
            "read" => 2,
            _ => continue,
        };
        ranked.push((tier, level, index, scheme));
    }
    ranked.sort_by_key(|item| (item.0, item.1, item.2));
    ranked.into_iter().map(|item| item.3).collect()
}

fn matched_families(schemes: &[Scheme], device: &Device) -> BTreeSet<String> {
    schemes.iter().filter(|scheme| transport_present(scheme, device) && specific_match(scheme, device)).map(|scheme| scheme.family.clone()).collect()
}

fn scheme_tier(scheme: &Scheme, device: &Device, families: &BTreeSet<String>) -> Option<u8> {
    if !transport_present(scheme, device) {
        return None;
    }
    if specific_match(scheme, device) {
        return Some(0);
    }
    if !scheme.generic && !scheme.family.is_empty() && families.contains(&scheme.family) {
        return Some(1);
    }
    if scheme.generic {
        return Some(2);
    }
    Some(3)
}

fn specific_match(scheme: &Scheme, device: &Device) -> bool {
    let compatible = scheme.compatible.iter().any(|needle| !needle.is_empty() && device.compatible.iter().any(|item| item.contains(needle)));
    let model = scheme.models.iter().any(|needle| !needle.is_empty() && device.model.contains(needle));
    compatible || model
}

fn transport_present(scheme: &Scheme, device: &Device) -> bool {
    match scheme.transport.as_str() {
        "rpmsg-diag" => !device.rpmsg.is_empty(),
        "tty-hdlc" => !device.diag.is_empty(),
        "at" => !device.at.is_empty(),
        "qmi" => device.qmi,
        _ => false,
    }
}

fn fingerprint(device: &Device) -> String {
    format!("{}\n{}", device.model, device.compatible.join("\n"))
}

fn digest(text: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash
}

fn record_path(root: &Path) -> PathBuf {
    root.join("imei-scheme.json")
}

fn load_record(root: &Path) -> Option<Record> {
    let text = fs::read_to_string(record_path(root)).ok()?;
    serde_json::from_str(&text).ok()
}

fn save_record(root: &Path, fingerprint: &str, catalog: u64, active: &Active) {
    let record = Record {
        fingerprint: fingerprint.to_string(),
        catalog,
        id: active.id.clone(),
        level: active.level.as_str().to_string(),
        ctrl: active.ctrl.clone(),
        port: active.port.clone(),
        endpoint: active.endpoint.clone(),
        item: active.item,
        spc: active.spc.clone(),
        transport: active.transport.clone(),
        reads: active.reads.clone(),
        write: active.write.clone(),
    };
    if fs::create_dir_all(root).is_err() {
        return;
    }
    if let Ok(text) = serde_json::to_vec_pretty(&record) {
        let _ = crate::store::write_atomic(&record_path(root), &text);
    }
}

#[cfg(target_os = "linux")]
fn scan_device() -> Device {
    let mut device = Device { model: read_text("/proc/device-tree/model"), compatible: split_zero("/proc/device-tree/compatible"), ..Device::default() };
    if let Ok(entries) = fs::read_dir("/dev") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("rpmsg_ctrl") {
                device.rpmsg.push(format!("/dev/{name}"));
            } else if name.contains("qmi") || name.starts_with("cdc-wdm") {
                device.qmi = true;
            }
        }
    }
    device.rpmsg = sort_ctrls(device.rpmsg);
    if let Ok(entries) = fs::read_dir("/sys/class/tty") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with("ttyUSB") && !name.starts_with("ttyACM") {
                continue;
            }
            let kind = tty_kind(&entry.path());
            let node = format!("/dev/{name}");
            if kind == "diag" {
                device.diag.push(node);
            } else if kind == "at" {
                device.at.push(node);
            }
        }
    }
    device.diag.sort();
    device.at.sort();
    device
}

#[cfg(target_os = "linux")]
fn tty_kind(sysfs: &Path) -> &'static str {
    let mut text = String::new();
    for relative in ["device/interface", "device/../interface"] {
        if let Ok(value) = fs::read_to_string(sysfs.join(relative)) {
            text.push_str(&value.to_ascii_lowercase());
        }
    }
    if text.contains("diag") || text.contains("qcdm") {
        "diag"
    } else if text.contains("at") || text.contains("modem") || text.contains("pcui") {
        "at"
    } else {
        ""
    }
}

#[cfg(target_os = "linux")]
fn read_text(path: &str) -> String {
    fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).trim_matches('\0').trim().to_string()).unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn split_zero(path: &str) -> Vec<String> {
    fs::read(path)
        .map(|bytes| bytes.split(|byte| *byte == 0).filter(|item| !item.is_empty()).map(|item| String::from_utf8_lossy(item).trim().to_string()).filter(|item| !item.is_empty()).collect())
        .unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn hdlc_read(port: &str, item: u16, timeout: Duration) -> Result<String, String> {
    let _guard = crate::imei::DIAG_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    hdlc_read_locked(port, item, timeout)
}

#[cfg(target_os = "linux")]
fn hdlc_read_locked(port: &str, item: u16, timeout: Duration) -> Result<String, String> {
    let payload = hdlc_exchange(port, &crate::imei::nv_request(crate::imei::DIAG_NV_READ, item, &[]), timeout)?;
    let data = crate::imei::nv_response_data(&payload, crate::imei::DIAG_NV_READ)?;
    let imei = crate::imei::nv550_to_imei(&data).ok_or_else(|| "error.imei.parse".to_string())?;
    crate::imei::validate(&imei)?;
    Ok(imei)
}

#[cfg(target_os = "linux")]
fn hdlc_write(port: &str, item: u16, imei: &str, spc: &str, timeout: Duration) -> Result<String, String> {
    let _guard = crate::imei::DIAG_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    if !spc.is_empty() {
        let packet = crate::imei::spc_request(spc);
        let confirmed = (0..2).any(|_| hdlc_exchange(port, &packet, timeout).map(|resp| crate::imei::spc_confirmed(&resp)).unwrap_or(false));
        if !confirmed {
            eprintln!("基带没有确认解锁，这次不写 IMEI");
            return Err("error.imei.unlock".into());
        }
    }
    let payload = hdlc_exchange(port, &crate::imei::nv_request(crate::imei::DIAG_NV_WRITE, item, &crate::imei::imei_to_nv550(imei)), timeout)?;
    crate::imei::nv_response_data(&payload, crate::imei::DIAG_NV_WRITE)?;
    hdlc_read_locked(port, item, timeout)
}

#[cfg(target_os = "linux")]
fn hdlc_exchange(port: &str, payload: &[u8], timeout: Duration) -> Result<Vec<u8>, String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let mut file = fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_RDWR | libc::O_NOCTTY | libc::O_NONBLOCK).open(port).map_err(|_| "error.imei.diag".to_string())?;
    configure_tty(file.as_raw_fd());
    file.write_all(&hdlc_encode(payload)).map_err(|_| "error.imei.diag".to_string())?;
    let deadline = std::time::Instant::now() + timeout;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while std::time::Instant::now() < deadline {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match read_fd(file.as_raw_fd(), &mut file, &mut chunk, left) {
            Ok(0) => break,
            Ok(size) => {
                buf.extend_from_slice(&chunk[..size]);
                if let Some(frame) = hdlc_frames(&buf).into_iter().find(|item| item.first() == payload.first()) {
                    return Ok(frame);
                }
            }
            Err(_) => {}
        }
    }
    Err("error.imei.diag".into())
}

fn read_fd(fd: i32, file: &mut fs::File, buf: &mut [u8], timeout: Duration) -> std::io::Result<usize> {
    #[cfg(target_os = "linux")]
    {
        use std::io::Read;
        let mut poll = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let rc = unsafe { libc::poll(&mut poll, 1, timeout.as_millis().min(2_000_000_000) as i32) };
        if rc == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout"));
        }
        if rc < 0 {
            return Err(std::io::Error::last_os_error());
        }
        return file.read(buf);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (fd, file, buf, timeout);
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "device"))
    }
}

#[cfg(target_os = "linux")]
fn configure_tty(fd: i32) {
    unsafe {
        let mut termios: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(fd, &mut termios) != 0 {
            return;
        }
        libc::cfmakeraw(&mut termios);
        libc::cfsetispeed(&mut termios, libc::B115200);
        libc::cfsetospeed(&mut termios, libc::B115200);
        termios.c_cflag |= libc::CLOCAL | libc::CREAD;
        libc::tcsetattr(fd, libc::TCSANOW, &termios);
        libc::tcflush(fd, libc::TCIOFLUSH);
    }
}

fn hdlc_encode(payload: &[u8]) -> Vec<u8> {
    let crc = crc16_x25(payload);
    let mut body = payload.to_vec();
    body.push(crc as u8);
    body.push((crc >> 8) as u8);
    let mut out = vec![0x7e];
    for byte in body {
        match byte {
            0x7e => out.extend_from_slice(&[0x7d, 0x5e]),
            0x7d => out.extend_from_slice(&[0x7d, 0x5d]),
            other => out.push(other),
        }
    }
    out.push(0x7e);
    out
}

fn hdlc_frames(stream: &[u8]) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    let mut raw = Vec::new();
    let mut started = false;
    let mut escape = false;
    for &byte in stream {
        if byte == 0x7e {
            if started && !raw.is_empty() {
                if let Some(payload) = hdlc_payload(&raw) {
                    frames.push(payload);
                }
            }
            raw.clear();
            started = true;
            escape = false;
            continue;
        }
        if !started {
            continue;
        }
        if escape {
            raw.push(byte ^ 0x20);
            escape = false;
        } else if byte == 0x7d {
            escape = true;
        } else {
            raw.push(byte);
        }
    }
    frames
}

fn hdlc_payload(frame: &[u8]) -> Option<Vec<u8>> {
    if frame.len() < 3 {
        return None;
    }
    let (data, crc_bytes) = frame.split_at(frame.len() - 2);
    let expect = u16::from(crc_bytes[0]) | (u16::from(crc_bytes[1]) << 8);
    if crc16_x25(data) != expect {
        return None;
    }
    Some(data.to_vec())
}

fn crc16_x25(data: &[u8]) -> u16 {
    let mut crc = 0xffffu16;
    for &byte in data {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0x8408;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

#[cfg(target_os = "linux")]
fn at_read(port: &str, commands: &[String], timeout: Duration) -> Result<String, String> {
    let commands = if commands.is_empty() { vec!["AT+CGSN".to_string(), "AT+GSN".to_string()] } else { commands.to_vec() };
    for command in commands {
        if let Ok(text) = at_command(port, &command, timeout) {
            if let Some(imei) = imei_in_text(&text) {
                return Ok(imei);
            }
        }
    }
    Err("error.imei.noread".into())
}

#[cfg(target_os = "linux")]
fn at_write(port: &str, template: &str, commands: &[String], imei: &str, timeout: Duration) -> Result<String, String> {
    if !template.contains("{imei}") || template.contains('\n') || template.contains('\r') {
        return Err("error.imei.unsupported".into());
    }
    let command = template.replace("{imei}", imei);
    let text = at_command(port, &command, timeout)?;
    if text.to_ascii_uppercase().contains("ERROR") {
        return Err("error.imei.unsupported".into());
    }
    at_read(port, commands, timeout)
}

#[cfg(target_os = "linux")]
fn at_command(port: &str, command: &str, timeout: Duration) -> Result<String, String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let _guard = crate::imei::DIAG_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    let mut file = fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_RDWR | libc::O_NOCTTY | libc::O_NONBLOCK).open(port).map_err(|_| "error.imei.diag".to_string())?;
    configure_tty(file.as_raw_fd());
    file.write_all(format!("{command}\r").as_bytes()).map_err(|_| "error.imei.diag".to_string())?;
    let deadline = std::time::Instant::now() + timeout;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 512];
    while std::time::Instant::now() < deadline {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match read_fd(file.as_raw_fd(), &mut file, &mut chunk, left.min(Duration::from_millis(200))) {
            Ok(0) => break,
            Ok(size) => {
                buf.extend_from_slice(&chunk[..size]);
                let text = String::from_utf8_lossy(&buf);
                let upper = text.to_ascii_uppercase();
                if upper.contains("OK") || upper.contains("ERROR") {
                    return Ok(text.to_string());
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::TimedOut => continue,
            Err(_) => break,
        }
    }
    if buf.is_empty() { Err("error.imei.noread".into()) } else { Ok(String::from_utf8_lossy(&buf).to_string()) }
}

fn imei_in_text(text: &str) -> Option<String> {
    let digits: Vec<char> = text.chars().filter(|ch| ch.is_ascii_digit()).collect();
    if digits.len() < 15 {
        return None;
    }
    let text: String = digits.into_iter().collect();
    for start in 0..=text.len() - 15 {
        let candidate = &text[start..start + 15];
        if crate::imei::validate(candidate).is_ok() {
            return Some(candidate.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_and_hdlc_roundtrip() {
        assert_eq!(crc16_x25(b"123456789"), 0x906e);
        let payload = b"\x26\x26\x02";
        let encoded = hdlc_encode(payload);
        assert_eq!(encoded.first(), Some(&0x7e));
        assert_eq!(encoded.last(), Some(&0x7e));
        let frames = hdlc_frames(&encoded);
        assert_eq!(frames, vec![payload.to_vec()]);
    }

    #[test]
    fn embedded_catalog_orders_this_board_before_generic_reads() {
        let schemes = parse_schemes(EMBEDDED).unwrap();
        let device = Device {
            model: "UFI003".into(),
            compatible: vec!["qcom,msm8916".into()],
            rpmsg: vec!["/dev/rpmsg_ctrl0".into(), "/dev/rpmsg_ctrl2".into()],
            diag: vec!["/dev/ttyUSB0".into()],
            at: vec!["/dev/ttyUSB1".into()],
            qmi: true,
        };
        let ids: Vec<&str> = order_schemes(&schemes, &device).into_iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, vec!["qcom-rpmsg-diag-nv550", "qcom-tty-hdlc-nv550", "qmi-read", "at-read", "mtk-at-egmr"]);
    }

    #[test]
    fn qmi_only_device_uses_the_generic_reader() {
        let schemes = parse_schemes(EMBEDDED).unwrap();
        let device = Device { model: "other".into(), qmi: true, ..Device::default() };
        let ids: Vec<&str> = order_schemes(&schemes, &device).into_iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, vec!["qmi-read"]);
    }

    #[test]
    fn only_schemes_listed_for_this_model_may_write() {
        let schemes = parse_schemes(EMBEDDED).unwrap();
        let by_id = |id: &str| schemes.iter().find(|item| item.id == id).unwrap();
        let listed = Device {
            model: "UFI003".into(),
            compatible: vec!["qcom,msm8916".into()],
            rpmsg: vec!["/dev/rpmsg_ctrl2".into()],
            diag: vec!["/dev/ttyUSB0".into()],
            at: vec!["/dev/ttyUSB1".into()],
            qmi: true,
        };
        assert!(allowed_level(by_id("qcom-rpmsg-diag-nv550"), &listed) == Level::Nv);
        assert!(allowed_level(by_id("qcom-tty-hdlc-nv550"), &listed) == Level::Nv);
        // 这台不是联发科，联发科的写法只能读。
        assert!(allowed_level(by_id("mtk-at-egmr"), &listed) == Level::Read);
        assert!(allowed_level(by_id("at-read"), &listed) == Level::Read);
        // 没登记过的高通机型：同一族的方案也不试写。
        let unknown = Device { model: "Other".into(), compatible: vec!["qcom,msm8953".into()], ..listed.clone() };
        for scheme in &schemes {
            assert!(!allowed_level(scheme, &unknown).writable(), "{} 不该在没登记的机型上写", scheme.id);
        }
        // 写着 generic 的方案，即使 compatible 对上了也只读。
        let mut generic = by_id("qcom-rpmsg-diag-nv550").clone();
        generic.generic = true;
        assert!(allowed_level(&generic, &listed) == Level::Read);
    }

    #[test]
    fn at_text_keeps_a_valid_imei() {
        assert_eq!(imei_in_text("\r\n490154203237518\r\nOK\r\n").as_deref(), Some("490154203237518"));
        assert_eq!(imei_in_text("12345"), None);
    }
}
