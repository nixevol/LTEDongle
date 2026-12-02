use std::io::Read;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use super::command;

#[derive(Clone, Debug)]
pub struct AdbDevice {
    pub serial: String,
    pub transport: String,
    pub chip: String,
    pub port: String,
    pub cores: String,
    pub memory: String,
    pub disk: String,
    pub system: String,
    pub marked: String,
    pub host: String,
    pub board_model: String,
    pub mark_chip: String,
    pub panel_version: String,
    pub status: String,
    /// 停在 fastboot，不是已经进了系统的 ADB。
    pub bootloader: bool,
    /// 这次刷新已经从设备读到硬件信息。版本另查，避免查版本失败时把整行丢掉。
    pub probed: bool,
}

pub fn list_devices() -> Vec<AdbDevice> {
    let _guard = adb_lock();
    let text = match adb_output(&["devices", "-l"]) {
        Ok(text) => text,
        Err(_) => return Vec::new(),
    };
    let mut found = Vec::new();
    for line in text.lines().skip(1) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(serial) = parts.next() else { continue };
        let Some(state) = parts.next() else { continue };
        if state == "device" || state == "unauthorized" || state == "offline" || state == "authorizing" {
            let transport = line
                .split_whitespace()
                .find_map(|part| part.strip_prefix("transport_id:"))
                .unwrap_or("")
                .to_string();
            found.push((serial.to_string(), state.to_string(), transport));
        }
    }
    found
        .into_iter()
        .map(|(serial, state, transport)| {
            let mut device = if state == "device" {
                probe(&serial, &transport).unwrap_or_else(|_| AdbDevice::bare(serial.clone(), transport.clone()))
            } else {
                let mut device = AdbDevice::bare(serial.clone(), transport.clone());
                device.marked = match state.as_str() {
                    "unauthorized" => "未授权".into(),
                    "authorizing" => "正在连接".into(),
                    _ => "离线".into(),
                };
                device
            };
            if device.port.is_empty() {
                device.port = windows_port(&serial);
            }
            device
        })
        .collect()
}

impl AdbDevice {
    fn bare(serial: String, transport: String) -> Self {
        Self {
            serial,
            transport,
            chip: String::new(),
            port: String::new(),
            cores: String::new(),
            memory: String::new(),
            disk: String::new(),
            system: String::new(),
            marked: "未标记".into(),
            host: String::new(),
            board_model: String::new(),
            mark_chip: String::new(),
            panel_version: String::new(),
            status: String::new(),
            bootloader: false,
            probed: false,
        }
    }
}

pub fn list_bootloaders() -> Vec<AdbDevice> {
    fastboot_serials()
        .into_iter()
        .map(|serial| AdbDevice {
            serial,
            transport: String::new(),
            chip: String::new(),
            port: String::new(),
            cores: String::new(),
            memory: String::new(),
            disk: String::new(),
            system: String::new(),
            marked: String::new(),
            host: String::new(),
            board_model: String::new(),
            mark_chip: String::new(),
            panel_version: String::new(),
            status: "bootloader模式".into(),
            bootloader: true,
            probed: false,
        })
        .collect()
}

fn chip_from_devinfo(device: &AdbDevice) -> Result<String, String> {
    let text = shell(device, &devinfo_script())?;
    let chip_serial = devinfo_chip(&text);
    if chip_serial.len() < 4
        || chip_serial.len() > 16
        || !chip_serial.chars().all(|ch| ch.is_ascii_hexdigit())
    {
        return Err("devinfo 里没有芯片号".into());
    }
    Ok(chip_serial)
}

pub fn read_chip(device: &AdbDevice) -> Result<String, String> {
    let _guard = adb_lock();
    chip_from_devinfo(device)
}

pub fn mark(device: &AdbDevice, _chip_serial: &str, _model_id: &str) -> Result<String, String> {
    let _guard = adb_lock();
    let chip_serial = chip_from_devinfo(device)?;
    // gc 每次开机都把序列号写成 0123456789。开机脚本会再改一次并重新绑定 USB，
    // 当前这条 ADB 里如果直接改，传输会被一起掐断。服务留到下次开机，序列号已经正确时它不会再解绑。
    shell(device, &install_serial_service())?;
    Ok(chip_serial)
}

fn install_serial_service() -> String {
    r#"
mkdir -p /usr/local/sbin /etc/systemd/system
cat > /usr/local/sbin/flasher-serial.sh << 'EOF'
#!/bin/sh
part=/dev/disk/by-partlabel/devinfo
if [ ! -b "$part" ]; then
  exit 0
fi
sz=$(blockdev --getsz "$part" 2>/dev/null || echo 0)
if [ "$sz" -le 0 ]; then
  exit 0
fi
chip=$(dd if="$part" bs=512 skip=$((sz - 1)) count=1 status=none 2>/dev/null | tr -d '\000' | sed -n 's/^chip_serial=//p' | head -n 1)
echo "$chip" | grep -Eq '^[0-9A-Fa-f]{4,16}$' || exit 0
gadget=/sys/kernel/config/usb_gadget/g1
strings=$gadget/strings/0x409
i=0
while [ ! -d "$strings" ] && [ "$i" -lt 20 ]; do
  sleep 0.5
  i=$((i + 1))
done
if [ ! -d "$strings" ]; then
  exit 0
fi
current=$(cat "$strings/serialnumber" 2>/dev/null || true)
if [ "$current" = "$chip" ]; then
  exit 0
fi
udc=$(cat "$gadget/UDC" 2>/dev/null || true)
rebind() {
  if [ -n "$udc" ]; then
    now=$(cat "$gadget/UDC" 2>/dev/null || true)
    if [ -z "$now" ]; then
      echo "$udc" > "$gadget/UDC" || true
    fi
  fi
}
trap rebind EXIT
if [ -n "$udc" ]; then
  echo > "$gadget/UDC" || exit 0
fi
sleep 0.2
if ! echo "$chip" > "$strings/serialnumber"; then
  exit 0
fi
exit 0
EOF
chmod 755 /usr/local/sbin/flasher-serial.sh
cat > /etc/systemd/system/flasher-serial.service << 'EOF'
[Unit]
Description=Apply chip serial to USB gadget
After=openstick-gc-startup.service

[Service]
Type=oneshot
ExecStart=/usr/local/sbin/flasher-serial.sh

[Install]
WantedBy=multi-user.target
EOF
chmod 644 /etc/systemd/system/flasher-serial.service
systemctl daemon-reload
systemctl enable flasher-serial.service
"#
    .into()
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

fn imei_tag(serial: &str, chip: &str) -> String {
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

pub fn bind_imei(device: &AdbDevice, chip_serial: &str) -> Result<(), String> {
    if chip_serial.len() < 4 || chip_serial.len() > 16 || !chip_serial.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err("没有芯片号，不能写 IMEI 校验".into());
    }
    let _guard = adb_lock();
    let serial = shell(device, "tr -d '\\000\\r\\n' < /proc/device-tree/serial-number")?;
    let serial = serial.trim();
    if serial.is_empty() {
        return Err("没有读到开机序列号".into());
    }
    let check = imei_tag(serial, chip_serial);
    shell(device, &bind_imei_script(&check))?;
    Ok(())
}

fn bind_imei_script(check: &str) -> String {
    format!(
        r#"
check='{check}'
printf '%s' "$check" | grep -Eq '^[0-9a-fA-F]{{64}}$' || exit 1
part=/dev/disk/by-partlabel/devinfo
[ -b "$part" ] || exit 1
sz=$(blockdev --getsz "$part" 2>/dev/null || echo 0)
[ "$sz" -gt 0 ] || exit 1
data=$(dd if="$part" bs=512 skip=$((sz - 1)) count=1 status=none 2>/dev/null | tr -d '\000')
tmp=$(mktemp)
dd if=/dev/zero of="$tmp" bs=512 count=1 status=none
{{
  printf '%s\n' "$data" | grep -v '^imei_check=' | sed '/^$/d'
  printf 'imei_check=%s\n' "$check"
}} | dd of="$tmp" bs=512 conv=notrunc status=none
dd if="$tmp" of="$part" bs=512 seek=$((sz - 1)) conv=notrunc status=none
rm -f "$tmp"
"#
    )
}

pub fn reboot(device: &AdbDevice) -> Result<(), String> {
    let _guard = adb_lock();
    shell(device, "reboot")?;
    Ok(())
}

fn probe(serial: &str, transport: &str) -> Result<AdbDevice, String> {
    let script = r#"
printf 'CHIP=%s\n' "$(cat /sys/bus/soc/devices/soc0/machine 2>/dev/null)"
printf 'CORES=%s\n' "$(grep -c ^processor /proc/cpuinfo 2>/dev/null)"
printf 'MEM=%s\n' "$(awk '/MemTotal/ {print $2}' /proc/meminfo 2>/dev/null)"
printf 'DISK=%s\n' "$(cat /sys/block/mmcblk0/size 2>/dev/null)"
printf 'OS=%s\n' "$(. /etc/os-release 2>/dev/null; printf '%s' "$PRETTY_NAME")"
part=/dev/disk/by-partlabel/devinfo
if [ -b "$part" ]; then
  sz=$(blockdev --getsz "$part" 2>/dev/null || echo 0)
  if [ "$sz" -gt 0 ]; then
    data=$(dd if="$part" bs=512 skip=$((sz-1)) count=1 status=none 2>/dev/null | tr -d '\000')
    printf 'DEVINFO_CHIP=%s\n' "$(printf '%s\n' "$data" | sed -n 's/^chip_serial=//p' | head -n 1)"
  fi
fi
printf 'HOST=%s\n' "$(hostname 2>/dev/null)"
printf 'MODEL=%s\n' "$(tr -d '\000' < /proc/device-tree/model 2>/dev/null)"
"#;
    let text = shell_on(serial, transport, script)?;
    let mut device = AdbDevice::bare(serial.to_string(), transport.to_string());
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim();
        match key {
            "CHIP" => device.chip = value.to_string(),
            "CORES" => device.cores = value.to_string(),
            "MEM" => device.memory = format_kb(value),
            "DISK" => device.disk = format_sectors(value),
            "OS" => device.system = value.to_string(),
            "HOST" => device.host = value.to_string(),
            "MODEL" => device.board_model = value.to_string(),
            "DEVINFO_CHIP" => device.mark_chip = value.to_string(),
            _ => {}
        }
    }
    if device.mark_chip.is_empty() {
        device.marked = "无记录".into();
    } else if device.serial.eq_ignore_ascii_case(&device.mark_chip) {
        device.marked = "已标记".into();
    } else {
        device.marked = "未标记".into();
    }
    device.probed = true;
    Ok(device)
}

fn devinfo_script() -> String {
    r#"
part=/dev/disk/by-partlabel/devinfo
if [ ! -b "$part" ]; then
  printf 'DEVINFO_CHIP=\n'
  exit 0
fi
sz=$(blockdev --getsz "$part" 2>/dev/null || echo 0)
data=$(dd if="$part" bs=512 skip=$((sz-1)) count=1 status=none 2>/dev/null | tr -d '\000')
printf 'DEVINFO_CHIP=%s\n' "$(printf '%s\n' "$data" | sed -n 's/^chip_serial=//p' | head -n 1)"
"#
    .into()
}

fn devinfo_chip(text: &str) -> String {
    text.lines()
        .find_map(|line| line.trim().strip_prefix("DEVINFO_CHIP="))
        .unwrap_or("")
        .trim()
        .to_string()
}

fn shell(device: &AdbDevice, script: &str) -> Result<String, String> {
    shell_on(&device.serial, &device.transport, script)
}

fn shell_on(serial: &str, transport: &str, script: &str) -> Result<String, String> {
    // 把脚本作为 adb shell 的参数执行。用 stdin 喂给交互式 shell 时，命令跑完进程也不退出。
    let mut cmd = command("adb");
    if !transport.is_empty() {
        cmd.arg("-t").arg(transport);
    } else {
        cmd.arg("-s").arg(serial);
    }
    let mut child = cmd
        .arg("shell")
        .arg(script)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("无法启动 adb：{err}"))?;
    let mut stdout = child.stdout.take();
    let started = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|err| err.to_string())? {
            let mut text = String::new();
            if let Some(out) = stdout.as_mut() {
                let _ = out.read_to_string(&mut text);
            }
            if status.success() {
                return Ok(text);
            }
            return Err(if text.trim().is_empty() { "adb 命令失败".into() } else { text });
        }
        if started.elapsed() > Duration::from_secs(12) {
            let _ = child.kill();
            return Err("adb 命令超时".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn adb_output(args: &[&str]) -> Result<String, String> {
    let output = command("adb").args(args).output().map_err(|err| err.to_string())?;
    if !output.status.success() && output.stdout.is_empty() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn windows_port(serial: &str) -> String {
    if serial.is_empty() || serial.contains(['\'', '"', ';', '&']) {
        return String::new();
    }
    let script = r#"
Get-PnpDevice -PresentOnly | Where-Object { $_.InstanceId -like ('*' + $env:FLASHER_ADB + '*') } | ForEach-Object {
  try {
    $p = Get-PnpDeviceProperty -InstanceId $_.InstanceId -KeyName DEVPKEY_Device_LocationInfo
    $loc = [string]$p.Data
    if ($loc) { Write-Output $loc }
  } catch {}
}
"#;
    let output = command("powershell")
        .args(["-NoProfile", "-Command", script])
        .env("FLASHER_ADB", serial)
        .output();
    let Ok(output) = output else { return String::new() };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_string()
}

fn format_kb(text: &str) -> String {
    let Ok(kb) = text.trim().parse::<u64>() else { return String::new() };
    format_bytes(kb * 1024)
}

fn format_sectors(text: &str) -> String {
    let Ok(sectors) = text.trim().parse::<u64>() else { return String::new() };
    format_bytes(sectors * 512)
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let value = bytes as f64;
    let (scaled, unit) = if value >= GB {
        (value / GB, "GB")
    } else if value >= MB {
        (value / MB, "MB")
    } else if value >= KB {
        (value / KB, "KB")
    } else {
        return format!("{bytes}B");
    };
    if scaled >= 100.0 || (scaled - scaled.round()).abs() < 0.05 {
        format!("{scaled:.0}{unit}")
    } else {
        format!("{scaled:.1}{unit}")
    }
}

pub fn install_panel(device: &AdbDevice, report: &dyn Fn(&str)) -> Result<(), String> {
    let bundle = panel_bundle()?;
    let _guard = adb_lock();
    report("正在传程序");
    shell(device, "mkdir -p /usr/local/bin /usr/local/share/mifipanel/web /usr/local/share/mifipanel/offline /etc/systemd/system /tmp")?;
    push(device, &bundle.bin, "/tmp/mifipanel.new")?;
    report("正在传页面");
    push(device, &bundle.web, "/usr/local/share/mifipanel/")?;
    push(device, &bundle.service, "/etc/systemd/system/mifipanel.service")?;
    if let Some(path) = &bundle.radio {
        push(device, path, "/usr/local/share/mifipanel/radio-schemes.json")?;
    }
    if let Some(path) = &bundle.imei {
        push(device, path, "/usr/local/share/mifipanel/imei-schemes.json")?;
    }
    if !bundle.offline.iter().any(|path| path.file_name().and_then(|item| item.to_str()) == Some("ttyd")) {
        return Err("未找到终端程序 ttyd".into());
    }
    for path in &bundle.offline {
        let Some(name) = path.file_name().and_then(|item| item.to_str()) else { continue };
        if name.contains('/') || name.contains('\\') || name.contains("..") {
            continue;
        }
        push(device, path, &format!("/usr/local/share/mifipanel/offline/{name}"))?;
    }
    report("正在启动服务");
    shell(device, install_service_script())?;
    Ok(())
}

pub fn track_key(device: &AdbDevice) -> String {
    if device.serial.is_empty() {
        format!("#{}", device.transport)
    } else {
        device.serial.clone()
    }
}

pub fn read_panel_version(device: &AdbDevice) -> Option<String> {
    let _guard = adb_lock();
    match shell_on(&device.serial, &device.transport, version_script()) {
        Ok(text) => Some(panel_version_text(&text)),
        Err(_) => None,
    }
}

fn install_service_script() -> &'static str {
    // 系统里已经有 ttyd 就不动它。没有就用刚传上去的离线程序装到 /usr/local/bin。
    r#"systemctl stop mifipanel.service >/dev/null 2>&1 || true
mv /tmp/mifipanel.new /usr/local/bin/mifipanel && chmod 755 /usr/local/bin/mifipanel && chmod 644 /etc/systemd/system/mifipanel.service || exit 1
chmod 755 /usr/local/share/mifipanel/offline/ttyd || exit 1
if [ ! -x /usr/local/bin/ttyd ] && [ ! -x /usr/bin/ttyd ]; then
  cp /usr/local/share/mifipanel/offline/ttyd /usr/local/bin/ttyd && chmod 755 /usr/local/bin/ttyd || exit 1
fi
systemctl daemon-reload && systemctl enable mifipanel.service && systemctl restart mifipanel.service
"#
}

fn version_script() -> &'static str {
    // 文件优先。没有再问程序。空输出当成未安装；命令失败由调用方决定要不要改界面。
    r#"panel=$(cat /run/mifipanel/version 2>/dev/null | tr -d '\r' | head -n 1)
if [ -z "$panel" ]; then
  panel=$(/usr/local/bin/mifipanel --version 2>/dev/null | tr -d '\r' | head -n 1)
fi
printf '%s' "$panel"
"#
}

fn panel_version_text(raw: &str) -> String {
    let line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    if line.is_empty() {
        return "未安装".into();
    }
    let lower = line.to_ascii_lowercase();
    if lower.contains("not found") || lower.contains("no such") || lower.contains("inaccessible") {
        return "未安装".into();
    }
    line.chars().filter(|ch| !ch.is_control()).take(32).collect()
}

fn adb_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|err| err.into_inner())
}

struct PanelBundle {
    bin: std::path::PathBuf,
    web: std::path::PathBuf,
    service: std::path::PathBuf,
    radio: Option<std::path::PathBuf>,
    imei: Option<std::path::PathBuf>,
    offline: Vec<std::path::PathBuf>,
}

fn panel_bundle() -> Result<PanelBundle, String> {
    let mut roots = Vec::new();
    if let Ok(path) = std::env::var("MIFIPANEL_DIST") {
        roots.push(std::path::PathBuf::from(path));
    }
    let app = super::app_dir();
    roots.push(app.join("panel"));
    roots.push(app.join("..").join("mifipanel"));
    roots.push(std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("mifipanel"));
    for root in roots {
        let bin = if root.join("mifipanel").is_file() {
            root.join("mifipanel")
        } else {
            root.join("target").join("aarch64-unknown-linux-gnu").join("release").join("mifipanel")
        };
        let web = root.join("web");
        let service = root.join("mifipanel.service");
        if bin.is_file() && web.is_dir() && service.is_file() {
            let offline_dir = root.join("offline");
            let offline = std::fs::read_dir(&offline_dir).ok().map(|entries| {
                let mut files: Vec<_> = entries.flatten().map(|entry| entry.path()).filter(|path| path.is_file()).collect();
                files.sort();
                files
            }).unwrap_or_default();
            return Ok(PanelBundle {
                bin,
                web,
                service,
                radio: root.join("radio-schemes.json").is_file().then(|| root.join("radio-schemes.json")),
                imei: root.join("imei-schemes.json").is_file().then(|| root.join("imei-schemes.json")),
                offline,
            });
        }
    }
    Err("未找到 MiFiPanel 安装文件".into())
}

pub fn enter_edl(device: &AdbDevice) -> Result<(), String> {
    let before = fastboot_serials();
    {
        let _guard = adb_lock();
        adb_reboot(device, "bootloader")?;
    }
    let serial = match wait_fastboot(&device.serial, &before, Duration::from_secs(30)) {
        Ok(serial) => serial,
        Err(err) => {
            let _guard = adb_lock();
            let _ = adb_reboot(device, "");
            return Err(format!("进入 9008 失败：{err}"));
        }
    };
    enter_edl_fastboot(&serial)
}

pub fn reboot_fastboot(serial: &str) -> Result<(), String> {
    fastboot_output(serial, &["reboot"]).map(|_| ())
}

pub fn enter_edl_fastboot(serial: &str) -> Result<(), String> {
    if fastboot_oem_entered(serial, "edl") || fastboot_oem_entered(serial, "reboot-edl") {
        return Ok(());
    }
    let _ = fastboot_output(serial, &["reboot"]);
    Err("进入 9008 失败，已重启回系统".into())
}

fn adb_reboot(device: &AdbDevice, target: &str) -> Result<(), String> {
    let mut cmd = command("adb");
    if !device.transport.is_empty() {
        cmd.arg("-t").arg(&device.transport);
    } else if !device.serial.is_empty() {
        cmd.arg("-s").arg(&device.serial);
    }
    cmd.arg("reboot");
    if !target.is_empty() {
        cmd.arg(target);
    }
    let output = cmd.output().map_err(|err| format!("无法启动 adb：{err}"))?;
    if output.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&output.stderr);
    let err = err.trim();
    Err(if err.is_empty() { "adb 重启失败".into() } else { err.chars().take(180).collect() })
}

fn wait_fastboot(adb_serial: &str, before: &[String], limit: Duration) -> Result<String, String> {
    let started = std::time::Instant::now();
    loop {
        let now = fastboot_serials();
        if let Some(serial) = now.iter().find(|serial| serial.eq_ignore_ascii_case(adb_serial)) {
            return Ok(serial.clone());
        }
        if let Some(serial) = now.iter().find(|serial| !before.iter().any(|old| old.eq_ignore_ascii_case(serial))) {
            return Ok(serial.clone());
        }
        if started.elapsed() > limit {
            return Err("没有进入 bootloader".into());
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

fn fastboot_serials() -> Vec<String> {
    let Ok(output) = command("fastboot").arg("devices").output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let serial = parts.next()?.trim();
            let state = parts.next()?.trim();
            if serial.is_empty() || state != "fastboot" {
                None
            } else {
                Some(serial.to_string())
            }
        })
        .collect()
}

fn fastboot_oem_entered(serial: &str, name: &str) -> bool {
    match fastboot_output(serial, &["oem", name]) {
        Ok(_) => true,
        Err(text) if fastboot_unknown(&text) || text.starts_with("无法启动 fastboot") => false,
        Err(_) => !fastboot_serials().iter().any(|item| item.eq_ignore_ascii_case(serial)),
    }
}

fn fastboot_output(serial: &str, args: &[&str]) -> Result<String, String> {
    let output = command("fastboot").arg("-s").arg(serial).args(args).output().map_err(|err| format!("无法启动 fastboot：{err}"))?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    if output.status.success() && !fastboot_unknown(&text) {
        return Ok(text);
    }
    Err(text)
}

fn fastboot_unknown(text: &str) -> bool {
    text.to_ascii_lowercase().contains("unknown command")
}

fn push(device: &AdbDevice, local: &std::path::Path, remote: &str) -> Result<(), String> {
    let mut cmd = command("adb");
    if !device.transport.is_empty() {
        cmd.arg("-t").arg(&device.transport);
    } else {
        cmd.arg("-s").arg(&device.serial);
    }
    let output = cmd.arg("push").arg(local).arg(remote).output().map_err(|err| format!("无法启动 adb：{err}"))?;
    if output.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&output.stderr);
    let err = err.trim();
    if err.is_empty() { Err("传输 MiFiPanel 失败".into()) } else { Err(err.chars().take(180).collect()) }
}

#[cfg(test)]
mod tests {
    use super::{fastboot_unknown, panel_version_text};

    #[test]
    fn unknown_fastboot_command_is_rejected() {
        assert!(fastboot_unknown("FAILED (remote: 'unknown command')\n"));
        assert!(!fastboot_unknown("OKAY [  0.003s]\n"));
    }

    #[test]
    fn version_text_keeps_number() {
        assert_eq!(panel_version_text("0.9\n"), "0.9");
        assert_eq!(panel_version_text("  0.9\r\n"), "0.9");
    }

    #[test]
    fn version_text_missing_is_uninstalled() {
        assert_eq!(panel_version_text(""), "未安装");
        assert_eq!(panel_version_text("\n"), "未安装");
        assert_eq!(panel_version_text("sh: /usr/local/bin/mifipanel: not found\n"), "未安装");
    }

    /// 真机检查，平时不跑。接上设备后：
    /// `$env:FLASHER_LIVE_SERIAL = "<adb 序列号>"; cargo test -- --ignored live_install`
    /// 会用 flasher\panel 里的文件给这台设备重装一遍面板。
    #[test]
    #[ignore]
    fn live_install_reports_progress_and_version() {
        let serial = std::env::var("FLASHER_LIVE_SERIAL").expect("先设置 FLASHER_LIVE_SERIAL");
        let device = super::list_devices().into_iter().find(|item| item.serial == serial).expect("没有找到这台设备");
        assert!(device.probed, "没读到设备信息");
        let steps = std::sync::Mutex::new(Vec::new());
        super::install_panel(&device, &|text| steps.lock().unwrap().push(text.to_string())).expect("安装失败");
        assert_eq!(*steps.lock().unwrap(), vec!["正在传程序", "正在传页面", "正在启动服务"]);
        std::thread::sleep(std::time::Duration::from_secs(5));
        let version = super::read_panel_version(&device).expect("没读到版本");
        println!("chip={} system={} marked={} version={version}", device.chip, device.system, device.marked);
        assert!(version.chars().next().is_some_and(|ch| ch.is_ascii_digit()), "版本号不对：{version}");
    }

    #[test]
    fn install_script_uses_bundled_ttyd_when_missing() {
        let script = super::install_service_script();
        assert!(script.contains("[ ! -x /usr/local/bin/ttyd ] && [ ! -x /usr/bin/ttyd ]"));
        assert!(script.contains("cp /usr/local/share/mifipanel/offline/ttyd /usr/local/bin/ttyd"));
    }

    #[test]
    fn version_script_reads_file_before_binary() {
        let script = super::version_script();
        let file = script.find("/run/mifipanel/version").expect("version file");
        let bin = script.find("/usr/local/bin/mifipanel --version").expect("binary");
        assert!(file < bin);
    }
}

