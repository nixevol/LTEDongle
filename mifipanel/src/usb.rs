//! USB 网卡（RNDIS）和 ADB 开关。
//! Windows 只认带 OS 描述符的 RNDIS。描述符要在 UDC 解绑后写，写完一定重新绑定。

use std::fs;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

const GADGET: &str = "/sys/kernel/config/usb_gadget/g1";
#[cfg(target_os = "linux")]
const FALLBACK_UDC: &str = "ci_hdrc.0";
#[cfg(target_os = "linux")]
const COMPOSITE_PRODUCT: &str = "0x4ee9";

static TICKET: AtomicU64 = AtomicU64::new(0);
static APPLY: Mutex<()> = Mutex::new(());
static WATCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn prepare(root: &Path) {
    if !gadget_present() {
        return;
    }
    watch_udc();
    let enabled = enabled(root);
    if needs_change(enabled) {
        schedule(enabled, Duration::from_secs(3));
    } else {
        thread::spawn(|| {
            thread::sleep(Duration::from_secs(2));
            restore_usb_lan();
        });
    }
}

pub fn enabled(root: &Path) -> bool {
    match fs::read_to_string(root.join("usb-adb")) {
        Ok(text) => text.trim() != "0",
        Err(_) => true,
    }
}

pub fn set_enabled(root: &Path, on: bool) -> Result<(), String> {
    if !gadget_present() {
        return Err("error.adb".into());
    }
    crate::store::write_atomic(&root.join("usb-adb"), if on { b"1\n" } else { b"0\n" }).map_err(|_| "error.adb".to_string())?;
    schedule(on, Duration::from_millis(800));
    Ok(())
}

fn schedule(on: bool, delay: Duration) {
    let ticket = TICKET.fetch_add(1, Ordering::SeqCst) + 1;
    thread::spawn(move || {
        thread::sleep(delay);
        if TICKET.load(Ordering::SeqCst) != ticket {
            return;
        }
        let _busy = APPLY.lock().unwrap_or_else(|err| err.into_inner());
        if TICKET.load(Ordering::SeqCst) != ticket {
            return;
        }
        if let Err(err) = apply(on) {
            eprintln!("USB 网卡：{err}");
        }
    });
}

fn gadget_present() -> bool {
    Path::new(GADGET).is_dir()
}

#[cfg(not(target_os = "linux"))]
fn restore_usb_lan() {}

#[cfg(target_os = "linux")]
fn restore_usb_lan() {
    if Path::new("/var/lib/mifipanel/usb-nic.mode").exists() {
        return;
    }
    for _ in 0..8 {
        if Path::new("/sys/class/net/usb0").exists() {
            break;
        }
        thread::sleep(Duration::from_millis(250));
    }
    if !Path::new("/sys/class/net/usb0").exists() {
        return;
    }
    let has_addr = Command::new("ip")
        .args(["-4", "-o", "addr", "show", "dev", "usb0"])
        .output()
        .ok()
        .map(|out| String::from_utf8_lossy(&out.stdout).contains("inet"))
        .unwrap_or(false);
    if has_addr {
        return;
    }
    let _ = Command::new("nmcli").args(["device", "set", "usb0", "managed", "yes"]).status();
    let _ = Command::new("nmcli").args(["-w", "12", "connection", "up", "usb-failsafe"]).status();
}

#[cfg(not(target_os = "linux"))]
fn watch_udc() {}

#[cfg(not(target_os = "linux"))]
fn needs_change(_on: bool) -> bool {
    false
}

#[cfg(not(target_os = "linux"))]
fn apply(_on: bool) -> Result<(), String> {
    Err("error.adb".into())
}

#[cfg(target_os = "linux")]
fn needs_change(on: bool) -> bool {
    let gadget = PathBuf::from(GADGET);
    let Some(config) = find_config(&gadget) else { return false };
    let Some(rndis) = find_rndis(&gadget) else { return false };
    let id = sys_text(&rndis.join("os_desc/interface.rndis/compatible_id"));
    let sub = sys_text(&rndis.join("os_desc/interface.rndis/sub_compatible_id"));
    let class = sys_text(&gadget.join("bDeviceClass"));
    !id.starts_with("RNDIS")
        || !sub.starts_with("5162001")
        || !is_iad(&class)
        || !product_ok(&gadget)
        || !rndis_class_ok(&rndis)
        || adb_linked(&config) != on
}

#[cfg(target_os = "linux")]
fn apply(on: bool) -> Result<(), String> {
    let gadget = PathBuf::from(GADGET);
    let config = find_config(&gadget).ok_or_else(|| "error.adb".to_string())?;
    let rndis = find_rndis(&gadget).ok_or_else(|| "error.adb".to_string())?;
    if !needs_change(on) {
        return Ok(());
    }
    let udc_file = gadget.join("UDC");
    let mut udc = sys_text(&udc_file);
    if udc.is_empty() {
        udc = FALLBACK_UDC.into();
    }
    if on {
        // adbd 要先跑起来把描述符写好，USB 才绑得回去。放在解绑之前做，USB 断开的时间最短。
        let _ = Command::new("systemctl").args(["start", "adbd"]).status();
    }
    let _ = fs::write(&udc_file, "\n");
    if !sys_text(&udc_file).is_empty() {
        let _ = fs::write(&udc_file, "");
    }
    let guard = Rebind { file: udc_file, name: udc };
    let _ = fs::write(rndis.join("os_desc/interface.rndis/compatible_id"), "RNDIS");
    let _ = fs::write(rndis.join("os_desc/interface.rndis/sub_compatible_id"), "5162001");
    let _ = fs::write(rndis.join("class"), "e0");
    let _ = fs::write(rndis.join("subclass"), "01");
    let _ = fs::write(rndis.join("protocol"), "03");
    let _ = fs::write(gadget.join("idProduct"), COMPOSITE_PRODUCT);
    let _ = fs::write(gadget.join("bDeviceClass"), "0xEF");
    let _ = fs::write(gadget.join("bDeviceSubClass"), "0x02");
    let _ = fs::write(gadget.join("bDeviceProtocol"), "0x01");
    let _ = fs::write(gadget.join("os_desc/use"), "1");
    if on {
        if !adb_linked(&config) {
            let _ = std::os::unix::fs::symlink("../../functions/ffs.adb", config.join("adb"));
        }
    } else {
        let _ = fs::remove_file(config.join("adb"));
    }
    drop(guard);
    if !on {
        let _ = Command::new("systemctl").args(["stop", "adbd"]).status();
    }
    thread::sleep(Duration::from_millis(800));
    restore_usb_lan();
    eprintln!("USB 网卡已更新，ADB {}", if on { "开启" } else { "关闭" });
    Ok(())
}

#[cfg(target_os = "linux")]
struct Rebind {
    file: PathBuf,
    name: String,
}

#[cfg(target_os = "linux")]
impl Drop for Rebind {
    fn drop(&mut self) {
        let _ = fs::write(&self.file, format!("{}\n", self.name));
        thread::sleep(Duration::from_millis(400));
        if sys_text(&self.file).is_empty() {
            let _ = fs::write(&self.file, format!("{}\n", self.name));
        }
    }
}

#[cfg(target_os = "linux")]
fn find_config(gadget: &Path) -> Option<PathBuf> {
    let configs = gadget.join("configs");
    for name in ["c1.1", "c.1"] {
        let path = configs.join(name);
        if path.is_dir() {
            return Some(path);
        }
    }
    fs::read_dir(configs).ok()?.flatten().map(|entry| entry.path()).find(|path| path.is_dir())
}

#[cfg(target_os = "linux")]
fn find_rndis(gadget: &Path) -> Option<PathBuf> {
    fs::read_dir(gadget.join("functions")).ok()?.flatten().map(|entry| entry.path()).find(|path| {
        path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("rndis."))
    })
}

#[cfg(target_os = "linux")]
fn adb_linked(config: &Path) -> bool {
    fs::symlink_metadata(config.join("adb")).is_ok()
}

#[cfg(target_os = "linux")]
fn is_iad(text: &str) -> bool {
    let text = text.trim().to_ascii_lowercase();
    text == "0xef" || text == "239" || text == "ef"
}

#[cfg(target_os = "linux")]
fn product_ok(gadget: &Path) -> bool {
    let id = sys_text(&gadget.join("idProduct")).to_ascii_lowercase();
    id == "0x4ee9" || id == "4ee9"
}

#[cfg(target_os = "linux")]
fn rndis_class_ok(rndis: &Path) -> bool {
    let class = sys_text(&rndis.join("class")).to_ascii_lowercase();
    let sub = sys_text(&rndis.join("subclass")).to_ascii_lowercase();
    let proto = sys_text(&rndis.join("protocol")).to_ascii_lowercase();
    matches!(class.as_str(), "e0" | "0xe0" | "224")
        && matches!(sub.as_str(), "01" | "1" | "0x01")
        && matches!(proto.as_str(), "03" | "3" | "0x03")
}

/// USB 掉了绑定就接回去。面板自己正在改 USB 配置时不插手，否则会在改到一半时抢先绑回去。
#[cfg(target_os = "linux")]
fn watch_udc() {
    if WATCH.swap(true, Ordering::SeqCst) {
        return;
    }
    thread::spawn(|| {
        let file = PathBuf::from(GADGET).join("UDC");
        loop {
            thread::sleep(Duration::from_secs(2));
            let _idle = match APPLY.try_lock() {
                Ok(guard) => guard,
                Err(std::sync::TryLockError::Poisoned(err)) => err.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => continue,
            };
            if file.is_file() && sys_text(&file).is_empty() {
                let _ = fs::write(&file, format!("{FALLBACK_UDC}\n"));
            }
        }
    });
}

#[cfg(target_os = "linux")]
fn sys_text(path: &Path) -> String {
    fs::read(path)
        .map(|bytes| {
            String::from_utf8_lossy(&bytes)
                .chars()
                .filter(|ch| *ch != '\0' && !ch.is_whitespace())
                .collect()
        })
        .unwrap_or_default()
}
