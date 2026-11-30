use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Serialize)]
pub struct Metrics {
    pub load1: f64,
    pub load_percent: f64,
    pub load_text: String,
    pub cores: u32,
    pub physical_cores: u32,
    pub cpu_model: String,
    pub cpu_mhz: f64,
    pub cpu: f64,
    pub cpu_user: f64,
    pub cpu_system: f64,
    pub cpu_nice: f64,
    pub cpu_iowait: f64,
    pub cpu_irq: f64,
    pub cpu_softirq: f64,
    pub cpu_idle_percent: f64,
    pub cpu_steal: f64,
    pub cpu_used_cores: f64,
    pub cpu_cores: Vec<CoreUsage>,
    pub cpu_top: Vec<ProcUsage>,
    pub ram_used: u64,
    pub ram_total: u64,
    pub ram_free: u64,
    pub ram_available: u64,
    pub ram_shared: u64,
    pub ram_cached: u64,
    pub ram_percent: f64,
    pub ram_top: Vec<ProcUsage>,
    pub disk_used: u64,
    pub disk_total: u64,
    pub disk_free: u64,
    pub disk_percent: f64,
    pub disk_mount: String,
    pub disk_source: String,
    pub disk_fstype: String,
    pub inode_total: u64,
    pub inode_used: u64,
    pub inode_free: u64,
    pub inode_percent: f64,
    pub nics: Vec<String>,
    pub net: BTreeMap<String, NicStat>,
    pub disk_read_rate: f64,
    pub disk_write_rate: f64,
    pub disk_io_ops: f64,
    pub disk_io_ms: f64,
    pub serial: String,
    pub os_name: String,
    pub kernel: String,
    pub arch: String,
    pub boot_time: String,
    pub uptime: String,
    pub uptime_seconds: u64,
    pub imei: String,
    pub imei_show: bool,
    pub net_bands: bool,
    pub net_apn: bool,
    pub sim_operator: String,
    pub sim_number: String,
    pub sim_access: crate::mmcli::Access,
    pub sim_neighbors: Vec<crate::mmcli::Neighbor>,
    /// 注册状态代码，首页翻译成标签。取值见 `mmcli::classify_link`。
    pub sim_reg: String,
    pub sim_data: bool,
    pub sim_ip: String,
    pub sim_seconds: u64,
    pub sim_present: bool,
    pub sim_modes: bool,
    /// 飞行模式开关显示保存的期望，不跟着基带滞后的瞬时状态来回跳。
    pub sim_airplane: bool,
    /// 数据开关是用户期望。state 为 activated / activating / disconnected / unavailable。
    pub wan_enabled: bool,
    pub wan_state: String,
    pub wan_ip: String,
}

#[derive(Clone, Serialize)]
pub struct NicStat {
    pub rx_rate: f64,
    pub tx_rate: f64,
    pub rx_total: u64,
    pub tx_total: u64,
}

#[derive(Clone, Serialize)]
pub struct CoreUsage {
    pub name: String,
    pub percent: f64,
}

#[derive(Clone, Serialize)]
pub struct ProcUsage {
    pub pid: i32,
    pub name: String,
    pub percent: f64,
    pub memory: u64,
}

pub fn sample() -> Result<Metrics, String> {
    #[cfg(target_os = "linux")]
    {
        linux_sample()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("error.metrics.device".into())
    }
}

#[cfg(target_os = "linux")]
fn linux_sample() -> Result<Metrics, String> {
    use std::sync::Mutex;
    use std::time::Instant;

    struct Prev {
        at: Instant,
        cpu_idle: u64,
        cpu_total: u64,
        cpu_parts: [u64; 8],
        cores: Vec<(u64, u64)>,
        procs: BTreeMap<i32, u64>,
        net: BTreeMap<String, (u64, u64)>,
        disk_read: u64,
        disk_write: u64,
        disk_ops: u64,
        disk_ms: u64,
    }

    static PREV: Mutex<Option<Prev>> = Mutex::new(None);

    let info = read_cpuinfo();
    let load1 = read_load();
    let load_percent = if info.logical == 0 { 0.0 } else { load1 / f64::from(info.logical) * 100.0 };
    let ram = read_ram()?;
    let disk = read_disk()?;
    let cpu_now = read_cpu()?;
    let cpu_idle = cpu_now.idle;
    let cpu_total = cpu_now.total;
    let cpu_parts = cpu_now.parts;
    let core_now = cpu_now.cores;
    let procs_now = read_procs();
    let net_now = read_net();
    let disk_io = read_disk_io();
    let now = Instant::now();

    let mut prev = PREV.lock().expect("性能采样锁");
    let (cpu, cpu_cores, cpu_top, cpu_shares, net, disk_read_rate, disk_write_rate, disk_io_ops, disk_io_ms) = if let Some(old) = prev.as_ref() {
        let seconds = now.saturating_duration_since(old.at).as_secs_f64().max(0.001);
        let cpu_delta = cpu_total.saturating_sub(old.cpu_total);
        let idle_delta = cpu_idle.saturating_sub(old.cpu_idle);
        let cpu = if cpu_delta == 0 { 0.0 } else { cpu_delta.saturating_sub(idle_delta) as f64 / cpu_delta as f64 * 100.0 };
        let cpu_shares = std::array::from_fn(|index| {
            if cpu_delta == 0 { 0.0 } else { cpu_parts[index].saturating_sub(old.cpu_parts[index]) as f64 / cpu_delta as f64 * 100.0 }
        });
        let mut cpu_cores = Vec::new();
        for (index, (idle, total)) in core_now.iter().enumerate() {
            let (old_idle, old_total) = old.cores.get(index).copied().unwrap_or((*idle, *total));
            let delta = total.saturating_sub(old_total);
            let idle_d = idle.saturating_sub(old_idle);
            let percent = if delta == 0 { 0.0 } else { delta.saturating_sub(idle_d) as f64 / delta as f64 * 100.0 };
            cpu_cores.push(CoreUsage { name: format!("CPU-{index}"), percent });
        }
        let mut ranked = Vec::new();
        for (pid, ticks, _, _) in &procs_now {
            let old_ticks = old.procs.get(pid).copied().unwrap_or(*ticks);
            let delta = ticks.saturating_sub(old_ticks);
            let percent = if cpu_delta == 0 { 0.0 } else { delta as f64 / cpu_delta as f64 * 100.0 * f64::from(info.logical) };
            ranked.push((*pid, percent));
        }
        ranked.sort_by(|left, right| right.1.partial_cmp(&left.1).unwrap_or(std::cmp::Ordering::Equal));
        let details: BTreeMap<i32, (String, u64)> = procs_now.iter().map(|(pid, _, name, rss)| (*pid, (name.clone(), *rss))).collect();
        let cpu_top = ranked.into_iter().take(5).map(|(pid, percent)| {
            let (name, memory) = details.get(&pid).cloned().unwrap_or_default();
            ProcUsage { pid, name, percent, memory }
        }).collect();
        let mut net = BTreeMap::new();
        let mut rx_all = 0.0;
        let mut tx_all = 0.0;
        let mut rx_total_all = 0u64;
        let mut tx_total_all = 0u64;
        for (name, (rx, tx)) in &net_now {
            let (old_rx, old_tx) = old.net.get(name).copied().unwrap_or((*rx, *tx));
            let rx_rate = rx.saturating_sub(old_rx) as f64 / seconds;
            let tx_rate = tx.saturating_sub(old_tx) as f64 / seconds;
            if name != "lo" {
                rx_all += rx_rate;
                tx_all += tx_rate;
                rx_total_all = rx_total_all.saturating_add(*rx);
                tx_total_all = tx_total_all.saturating_add(*tx);
            }
            net.insert(name.clone(), NicStat { rx_rate, tx_rate, rx_total: *rx, tx_total: *tx });
        }
        net.insert("all".into(), NicStat { rx_rate: rx_all, tx_rate: tx_all, rx_total: rx_total_all, tx_total: tx_total_all });
        let read_rate = disk_io.read.saturating_sub(old.disk_read) as f64 / seconds;
        let write_rate = disk_io.write.saturating_sub(old.disk_write) as f64 / seconds;
        let op_delta = disk_io.ops.saturating_sub(old.disk_ops);
        let time_delta = disk_io.millis.saturating_sub(old.disk_ms);
        let io_ops = op_delta as f64 / seconds;
        let io_ms = if op_delta == 0 { 0.0 } else { time_delta as f64 / op_delta as f64 };
        (cpu, cpu_cores, cpu_top, cpu_shares, net, read_rate, write_rate, io_ops, io_ms)
    } else {
        let cpu_cores = (0..core_now.len()).map(|index| CoreUsage { name: format!("CPU-{index}"), percent: 0.0 }).collect();
        let mut net = BTreeMap::new();
        let mut rx_total_all = 0u64;
        let mut tx_total_all = 0u64;
        for (name, (rx, tx)) in &net_now {
            if name != "lo" {
                rx_total_all = rx_total_all.saturating_add(*rx);
                tx_total_all = tx_total_all.saturating_add(*tx);
            }
            net.insert(name.clone(), NicStat { rx_rate: 0.0, tx_rate: 0.0, rx_total: *rx, tx_total: *tx });
        }
        net.insert("all".into(), NicStat { rx_rate: 0.0, tx_rate: 0.0, rx_total: rx_total_all, tx_total: tx_total_all });
        (0.0, cpu_cores, Vec::new(), [0.0; 8], net, 0.0, 0.0, 0.0, 0.0)
    };
    let proc_ticks = procs_now.iter().map(|(pid, ticks, _, _)| (*pid, *ticks)).collect();
    *prev = Some(Prev {
        at: now,
        cpu_idle,
        cpu_total,
        cpu_parts,
        cores: core_now,
        procs: proc_ticks,
        net: net_now,
        disk_read: disk_io.read,
        disk_write: disk_io.write,
        disk_ops: disk_io.ops,
        disk_ms: disk_io.millis,
    });
    drop(prev);

    let mut ram_ranked: Vec<ProcUsage> = procs_now.iter().map(|(pid, _, name, rss)| ProcUsage {
        pid: *pid,
        name: name.clone(),
        percent: percent(*rss, ram.total),
        memory: *rss,
    }).collect();
    ram_ranked.sort_by(|left, right| right.percent.partial_cmp(&left.percent).unwrap_or(std::cmp::Ordering::Equal));
    ram_ranked.truncate(5);
    let nics = net.keys().filter(|name| name.as_str() != "all" && name.as_str() != "lo").cloned().collect();
    let system = read_uname();
    let times = read_times();
    let radio = crate::mmcli::radio(modem_index());
    let wan = crate::cellular::wan_view();
    Ok(Metrics {
        load1,
        load_percent,
        load_text: load_text(load_percent).into(),
        cores: info.logical,
        physical_cores: info.physical,
        cpu_model: info.model,
        cpu_mhz: info.mhz,
        cpu,
        cpu_user: cpu_shares[0],
        cpu_system: cpu_shares[2],
        cpu_nice: cpu_shares[1],
        cpu_iowait: cpu_shares[4],
        cpu_irq: cpu_shares[5],
        cpu_softirq: cpu_shares[6],
        cpu_idle_percent: cpu_shares[3],
        cpu_steal: cpu_shares[7],
        cpu_used_cores: cpu / 100.0 * f64::from(info.logical),
        cpu_cores,
        cpu_top,
        ram_used: ram.used,
        ram_total: ram.total,
        ram_free: ram.free,
        ram_available: ram.available,
        ram_shared: ram.shared,
        ram_cached: ram.cached,
        ram_percent: percent(ram.used, ram.total),
        ram_top: ram_ranked,
        disk_used: disk.used,
        disk_total: disk.total,
        disk_free: disk.free,
        disk_percent: disk.percent,
        disk_mount: disk.mount,
        disk_source: disk.source,
        disk_fstype: disk.fstype,
        inode_total: disk.inode_total,
        inode_used: disk.inode_used,
        inode_free: disk.inode_free,
        inode_percent: disk.inode_percent,
        nics,
        net,
        disk_read_rate,
        disk_write_rate,
        disk_io_ops,
        disk_io_ms,
        serial: read_serial(),
        os_name: read_os(),
        kernel: system.0,
        arch: system.1,
        boot_time: times.0,
        uptime: times.1,
        uptime_seconds: times.2,
        imei: if crate::imei::can_show() { crate::imei::cached() } else { String::new() },
        imei_show: crate::imei::can_show(),
        net_bands: crate::radio_adapt::net_bands(),
        net_apn: crate::radio_adapt::net_apn(),
        sim_operator: radio.operator,
        sim_number: radio.number,
        sim_access: radio.access,
        sim_neighbors: radio.neighbors,
        sim_reg: radio.link.reg,
        sim_data: radio.link.data,
        sim_ip: radio.link.ip,
        sim_seconds: radio.link.seconds,
        sim_present: radio.link.sim,
        sim_modes: radio.link.modes,
        sim_airplane: crate::cellular::airplane_desired(),
        wan_enabled: wan.enabled,
        wan_state: wan.state,
        wan_ip: wan.ip,
    })
}

#[cfg(target_os = "linux")]
fn read_serial() -> String {
    let root = std::path::Path::new("/sys/kernel/config/usb_gadget");
    let Ok(gadgets) = std::fs::read_dir(root) else { return "-".into() };
    for gadget in gadgets.flatten() {
        let Ok(langs) = std::fs::read_dir(gadget.path().join("strings")) else { continue };
        for lang in langs.flatten() {
            let Ok(text) = std::fs::read_to_string(lang.path().join("serialnumber")) else { continue };
            let serial = text.trim().trim_matches('\0').to_string();
            if !serial.is_empty() {
                return serial;
            }
        }
    }
    "-".into()
}

#[cfg(target_os = "linux")]
fn read_os() -> String {
    let Ok(text) = std::fs::read_to_string("/etc/os-release") else { return "-".into() };
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("PRETTY_NAME=") {
            let name = value.trim().trim_matches('"').trim().to_string();
            if !name.is_empty() {
                return name;
            }
        }
    }
    "-".into()
}

#[cfg(target_os = "linux")]
fn read_uname() -> (String, String) {
    let mut uts = unsafe { std::mem::zeroed::<libc::utsname>() };
    if unsafe { libc::uname(&mut uts) } != 0 {
        return ("-".into(), "-".into());
    }
    (c_chars(&uts.release), c_chars(&uts.machine))
}

#[cfg(target_os = "linux")]
fn c_chars(bytes: &[libc::c_char]) -> String {
    let text = unsafe { std::ffi::CStr::from_ptr(bytes.as_ptr()) }.to_string_lossy();
    let text = text.trim();
    if text.is_empty() { "-".into() } else { text.to_string() }
}

#[cfg(target_os = "linux")]
fn read_times() -> (String, String, u64) {
    let seconds = std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|text| text.split_whitespace().next().and_then(|item| item.parse::<f64>().ok()))
        .unwrap_or(0.0) as u64;
    let boot = std::time::SystemTime::now().checked_sub(std::time::Duration::from_secs(seconds));
    (boot.map(format_local).unwrap_or_else(|| "-".into()), format_duration(seconds), seconds)
}

#[cfg(target_os = "linux")]
fn modem_index() -> u32 {
    std::env::var("MIFIPANEL_MODEM").ok().and_then(|text| text.parse().ok()).unwrap_or(0)
}

#[cfg(target_os = "linux")]
fn format_local(time: std::time::SystemTime) -> String {
    let seconds = time.duration_since(std::time::UNIX_EPOCH).map(|item| item.as_secs() as libc::time_t).unwrap_or(0);
    let mut tm = unsafe { std::mem::zeroed::<libc::tm>() };
    if unsafe { libc::localtime_r(&seconds, &mut tm) }.is_null() {
        return "-".into();
    }
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec)
}

#[cfg(target_os = "linux")]
fn format_duration(total: u64) -> String {
    let days = total / 86400;
    let hours = (total % 86400) / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    let mut parts = Vec::new();
    if days > 0 {
        parts.push(format!("{days}d"));
    }
    parts.push(format!("{hours}h"));
    parts.push(format!("{minutes}m"));
    parts.push(format!("{seconds}s"));
    parts.join(" ")
}

#[cfg(target_os = "linux")]
fn load_text(percent: f64) -> &'static str {
    if percent < 30.0 { "smooth" } else if percent < 70.0 { "normal" } else if percent < 90.0 { "slow" } else { "busy" }
}

#[cfg(target_os = "linux")]
fn percent(used: u64, total: u64) -> f64 {
    if total == 0 { 0.0 } else { used as f64 / total as f64 * 100.0 }
}

#[cfg(target_os = "linux")]
struct CpuInfo {
    model: String,
    mhz: f64,
    logical: u32,
    physical: u32,
}

#[cfg(target_os = "linux")]
fn read_cpuinfo() -> CpuInfo {
    let text = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let mut model = String::new();
    let mut mhz = 0.0;
    let mut implementer = String::new();
    let mut part = String::new();
    let mut logical = 0u32;
    let mut cores_field = 0u32;
    let mut pairs = std::collections::BTreeSet::new();
    let mut physical = String::new();
    let mut core = String::new();
    for line in text.lines() {
        if line.is_empty() {
            if !physical.is_empty() || !core.is_empty() {
                pairs.insert((physical.clone(), core.clone()));
            }
            physical.clear();
            core.clear();
            continue;
        }
        let Some((key, value)) = line.split_once(':') else { continue };
        let key = key.trim();
        let value = value.trim();
        match key {
            "processor" => logical += 1,
            "model name" | "Hardware" if model.is_empty() => model = value.to_string(),
            "cpu MHz" if mhz == 0.0 => mhz = value.parse().unwrap_or(0.0),
            "cpu cores" if cores_field == 0 => cores_field = value.parse().unwrap_or(0),
            "physical id" => physical = value.to_string(),
            "core id" => core = value.to_string(),
            "CPU implementer" if implementer.is_empty() => implementer = value.to_string(),
            "CPU part" if part.is_empty() => part = value.to_string(),
            _ => {}
        }
    }
    if !physical.is_empty() || !core.is_empty() {
        pairs.insert((physical, core));
    }
    let physical_count = if !pairs.is_empty() { pairs.len() as u32 } else if cores_field > 0 { cores_field } else { logical };
    if mhz == 0.0 {
        mhz = read_cpufreq_mhz();
    }
    if model.is_empty() {
        model = arm_cpu_name(&implementer, &part).unwrap_or_else(read_board_model);
    }
    if model.is_empty() {
        model = "CPU".into();
    }
    CpuInfo { model, mhz, logical: logical.max(1), physical: physical_count.max(1) }
}

#[cfg(target_os = "linux")]
fn read_cpufreq_mhz() -> f64 {
    for path in [
        "/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq",
        "/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_cur_freq",
        "/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq",
    ] {
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Ok(khz) = text.trim().parse::<f64>() {
                if khz > 0.0 {
                    return khz / 1000.0;
                }
            }
        }
    }
    0.0
}

#[cfg(target_os = "linux")]
fn arm_cpu_name(implementer: &str, part: &str) -> Option<String> {
    let core = match part.trim().to_ascii_lowercase().as_str() {
        "0xd03" => "Cortex-A53",
        "0xd04" => "Cortex-A35",
        "0xd05" => "Cortex-A55",
        "0xd07" => "Cortex-A57",
        "0xd08" => "Cortex-A72",
        "0xd09" => "Cortex-A73",
        "0xd0a" => "Cortex-A75",
        "0xd0b" => "Cortex-A76",
        "0xd0c" => "Neoverse-N1",
        "0xd0d" => "Cortex-A77",
        "0xd41" => "Cortex-A78",
        "0xd44" => "Cortex-X1",
        "0xd47" => "Cortex-A710",
        _ => return None,
    };
    let vendor = match implementer.trim().to_ascii_lowercase().as_str() {
        "0x51" => "Qualcomm",
        "0x48" => "HiSilicon",
        _ => "ARM",
    };
    Some(format!("{vendor} {core}"))
}

#[cfg(target_os = "linux")]
fn read_board_model() -> String {
    std::fs::read("/proc/device-tree/model")
        .ok()
        .map(|bytes| String::from_utf8_lossy(&bytes).trim_matches('\0').trim().to_string())
        .filter(|text| !text.is_empty())
        .unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn read_load() -> f64 {
    std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|text| text.split_whitespace().next().and_then(|item| item.parse().ok()))
        .unwrap_or(0.0)
}

#[cfg(target_os = "linux")]
struct CpuNow {
    parts: [u64; 8],
    idle: u64,
    total: u64,
    cores: Vec<(u64, u64)>,
}

#[cfg(target_os = "linux")]
fn read_cpu() -> Result<CpuNow, String> {
    let text = std::fs::read_to_string("/proc/stat").map_err(|err| err.to_string())?;
    let mut parts = [0u64; 8];
    let mut seen = false;
    let mut cores = Vec::new();
    for line in text.lines() {
        if !line.starts_with("cpu") {
            break;
        }
        let numbers: Vec<u64> = line.split_whitespace().skip(1).filter_map(|item| item.parse().ok()).collect();
        if numbers.len() < 4 {
            continue;
        }
        let mut fields = [0u64; 8];
        for index in 0..8 {
            fields[index] = numbers.get(index).copied().unwrap_or(0);
        }
        let idle = fields[3] + fields[4];
        let total = fields.iter().sum();
        if line.starts_with("cpu ") {
            parts = fields;
            seen = true;
        } else {
            cores.push((idle, total));
        }
    }
    let total = parts.iter().sum();
    if !seen || total == 0 {
        return Err("error.metrics.cpu".into());
    }
    Ok(CpuNow { idle: parts[3] + parts[4], total, parts, cores })
}

#[cfg(target_os = "linux")]
struct RamInfo {
    used: u64,
    total: u64,
    free: u64,
    available: u64,
    shared: u64,
    cached: u64,
}

#[cfg(target_os = "linux")]
fn read_ram() -> Result<RamInfo, String> {
    let text = std::fs::read_to_string("/proc/meminfo").map_err(|err| err.to_string())?;
    let mut values = BTreeMap::new();
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else { continue };
        values.insert(key.to_string(), kilobytes(rest).saturating_mul(1024));
    }
    let total = *values.get("MemTotal").unwrap_or(&0);
    if total == 0 {
        return Err("error.metrics.ram".into());
    }
    let free = *values.get("MemFree").unwrap_or(&0);
    let available = *values.get("MemAvailable").unwrap_or(&free);
    let shared = *values.get("Shmem").unwrap_or(&0);
    let cached = values.get("Buffers").copied().unwrap_or(0).saturating_add(values.get("Cached").copied().unwrap_or(0));
    Ok(RamInfo { used: total.saturating_sub(available), total, free, available, shared, cached })
}

#[cfg(target_os = "linux")]
fn kilobytes(text: &str) -> u64 {
    text.split_whitespace().next().and_then(|item| item.parse().ok()).unwrap_or(0)
}

#[cfg(target_os = "linux")]
struct DiskInfo {
    used: u64,
    total: u64,
    free: u64,
    percent: f64,
    mount: String,
    source: String,
    fstype: String,
    inode_total: u64,
    inode_used: u64,
    inode_free: u64,
    inode_percent: f64,
}

#[cfg(target_os = "linux")]
fn read_disk() -> Result<DiskInfo, String> {
    let mut stat = unsafe { std::mem::zeroed::<libc::statvfs>() };
    let path = std::ffi::CString::new("/").map_err(|err| err.to_string())?;
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return Err("error.metrics.disk".into());
    }
    let block = stat.f_frsize as u64;
    let total = stat.f_blocks.saturating_mul(block);
    let free_blocks = stat.f_bfree.saturating_mul(block);
    let available = stat.f_bavail.saturating_mul(block);
    let used = total.saturating_sub(free_blocks);
    let (source, fstype) = read_mount();
    let inode_total = stat.f_files;
    let inode_free = stat.f_ffree;
    let inode_used = inode_total.saturating_sub(inode_free);
    Ok(DiskInfo {
        used,
        total,
        free: available,
        percent: percent(used, used.saturating_add(available)),
        mount: "/".into(),
        source,
        fstype,
        inode_total,
        inode_used,
        inode_free,
        inode_percent: percent(inode_used, inode_total),
    })
}

#[cfg(target_os = "linux")]
fn read_mount() -> (String, String) {
    let Ok(text) = std::fs::read_to_string("/proc/mounts") else { return ("-".into(), "-".into()) };
    let mut found = ("-".into(), "-".into());
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(source) = parts.next() else { continue };
        let Some(mount) = parts.next() else { continue };
        let Some(fstype) = parts.next() else { continue };
        if mount == "/" {
            found = (source.to_string(), fstype.to_string());
        }
    }
    found
}

#[cfg(target_os = "linux")]
fn read_net() -> BTreeMap<String, (u64, u64)> {
    let mut found = BTreeMap::new();
    let Ok(text) = std::fs::read_to_string("/proc/net/dev") else { return found };
    for line in text.lines().skip(2) {
        let Some((name, rest)) = line.split_once(':') else { continue };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let numbers: Vec<u64> = rest.split_whitespace().filter_map(|item| item.parse().ok()).collect();
        if numbers.len() >= 9 {
            found.insert(name.to_string(), (numbers[0], numbers[8]));
        }
    }
    found
}

#[cfg(target_os = "linux")]
struct DiskIo {
    read: u64,
    write: u64,
    ops: u64,
    millis: u64,
}

#[cfg(target_os = "linux")]
fn read_disk_io() -> DiskIo {
    let Ok(text) = std::fs::read_to_string("/proc/diskstats") else {
        return DiskIo { read: 0, write: 0, ops: 0, millis: 0 };
    };
    let mut found = DiskIo { read: 0, write: 0, ops: 0, millis: 0 };
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 14 || !whole_disk(fields[2]) {
            continue;
        }
        let reads: u64 = fields[3].parse().unwrap_or(0);
        let read_ms: u64 = fields[6].parse().unwrap_or(0);
        let writes: u64 = fields[7].parse().unwrap_or(0);
        let sectors_read: u64 = fields[5].parse().unwrap_or(0);
        let sectors_written: u64 = fields[9].parse().unwrap_or(0);
        let write_ms: u64 = fields[10].parse().unwrap_or(0);
        found.read = found.read.saturating_add(sectors_read.saturating_mul(512));
        found.write = found.write.saturating_add(sectors_written.saturating_mul(512));
        found.ops = found.ops.saturating_add(reads.saturating_add(writes));
        found.millis = found.millis.saturating_add(read_ms.saturating_add(write_ms));
    }
    found
}

#[cfg(target_os = "linux")]
#[cfg(target_os = "linux")]
fn whole_disk(name: &str) -> bool {
    if name.starts_with("loop") || name.starts_with("ram") || name.starts_with("fd") || name.starts_with("sr") {
        return false;
    }
    if let Some(rest) = name.strip_prefix("mmcblk") {
        return !rest.contains('p');
    }
    if name.starts_with("nvme") {
        return !name.contains('p');
    }
    if name.starts_with("sd") || name.starts_with("vd") || name.starts_with("hd") || name.starts_with("xvd") {
        return !name.chars().last().unwrap_or('a').is_ascii_digit();
    }
    false
}

#[cfg(target_os = "linux")]
fn read_procs() -> Vec<(i32, u64, String, u64)> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else { return found };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid_text) = name.to_str() else { continue };
        let Ok(pid) = pid_text.parse::<i32>() else { continue };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else { continue };
        let Some(end) = stat.rfind(')') else { continue };
        let fields: Vec<&str> = stat[end + 1..].split_whitespace().collect();
        if fields.len() < 22 {
            continue;
        }
        let utime: u64 = fields[11].parse().unwrap_or(0);
        let stime: u64 = fields[12].parse().unwrap_or(0);
        let rss_pages: u64 = fields[21].parse().unwrap_or(0);
        let comm = std::fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
        found.push((pid, utime.saturating_add(stime), comm.trim().to_string(), rss_pages.saturating_mul(4096)));
    }
    found
}
