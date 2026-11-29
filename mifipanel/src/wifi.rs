use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

const CONN: &str = "mifipanel";

#[derive(Clone, Debug, Serialize)]
pub struct Status {
    pub device: String,
    pub enabled: bool,
    pub ssid: String,
    pub password: String,
    pub security: String,
    pub channel: u32,
    pub hidden: bool,
    pub clients: Vec<Client>,
    pub blacklist: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Client {
    pub mac: String,
    pub ip: String,
    pub name: String,
    pub signal: String,
    pub down: u32,
    pub up: u32,
    pub blocked: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ApForm {
    pub enabled: bool,
    pub ssid: String,
    pub password: String,
    pub security: String,
    pub channel: u32,
    pub hidden: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ClientAction {
    pub mac: String,
    pub action: String,
    pub down: u32,
    pub up: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Saved {
    blacklist: Vec<String>,
    limits: Vec<Limit>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Limit {
    mac: String,
    down: u32,
    up: u32,
}

pub fn status(root: &Path) -> Result<Status, String> {
    let _busy = lock();
    let device = wifi_device()?;
    let saved = load(root);
    let enabled = ap_active();
    let (ssid, password, security, channel, hidden) = read_ap().unwrap_or_else(|_| ("MiFi".into(), String::new(), "wpa2".into(), 0, false));
    let mut clients = if enabled { stations(&device) } else { Vec::new() };
    merge_leases(&device, &mut clients);
    for client in &mut clients {
        if let Some(limit) = saved.limits.iter().find(|item| item.mac == client.mac) {
            client.down = limit.down;
            client.up = limit.up;
        }
        client.blocked = saved.blacklist.iter().any(|item| item == &client.mac);
    }
    if enabled {
        shape(&device, &clients, &saved.limits);
    }
    Ok(Status {
        device,
        enabled,
        ssid,
        password,
        security,
        channel,
        hidden,
        clients,
        blacklist: saved.blacklist,
    })
}

pub fn save(root: &Path, form: &ApForm) -> Result<(), String> {
    let _busy = lock();
    let device = wifi_device()?;
    let ssid = clean_ssid(&form.ssid)?;
    let security = clean_security(&form.security)?;
    let password = clean_password(&security, &form.password)?;
    let channel = clean_channel(form.channel)?;
    ensure_connection(&device, &ssid)?;
    let mut args = vec![
        "connection".into(),
        "modify".into(),
        CONN.into(),
        "connection.interface-name".into(),
        device.clone(),
        "connection.autoconnect".into(),
        if form.enabled { "yes".into() } else { "no".into() },
        "802-11-wireless.ssid".into(),
        ssid,
        "802-11-wireless.mode".into(),
        "ap".into(),
        "802-11-wireless.band".into(),
        "bg".into(),
        "802-11-wireless.hidden".into(),
        if form.hidden { "yes".into() } else { "no".into() },
        "802-11-wireless.channel".into(),
        if channel == 0 { String::new() } else { channel.to_string() },
        "802-11-wireless.powersave".into(),
        "2".into(),
        "ipv4.method".into(),
        "shared".into(),
        "ipv6.method".into(),
        "disabled".into(),
    ];
    if security == "open" {
        args.extend(["802-11-wireless-security.key-mgmt".into(), "none".into()]);
    } else {
        args.extend([
            "802-11-wireless-security.key-mgmt".into(),
            "wpa-psk".into(),
            "802-11-wireless-security.proto".into(),
            "rsn".into(),
            "802-11-wireless-security.pairwise".into(),
            "ccmp".into(),
            "802-11-wireless-security.group".into(),
            "ccmp".into(),
            "802-11-wireless-security.pmf".into(),
            "disable".into(),
            "802-11-wireless-security.psk".into(),
            password,
        ]);
    }
    nm(&args)?;
    if form.enabled {
        let _ = nm(&["radio".into(), "wifi".into(), "on".into()]);
        nm(&["connection".into(), "up".into(), CONN.into()])?;
    } else if ap_active() {
        let _ = nm(&["connection".into(), "down".into(), CONN.into()]);
    }
    apply_nft(&device, &load(root).blacklist);
    Ok(())
}

pub fn act(root: &Path, action: &ClientAction) -> Result<(), String> {
    let _busy = lock();
    let mac = normalize_mac(&action.mac).ok_or_else(|| "error.wifi.mac".to_string())?;
    let device = wifi_device()?;
    let mut saved = load(root);
    match action.action.as_str() {
        "kick" => kick(&device, &mac)?,
        "block" => {
            if !saved.blacklist.iter().any(|item| item == &mac) {
                saved.blacklist.push(mac.clone());
            }
            store(root, &saved)?;
            apply_nft(&device, &saved.blacklist);
            let _ = kick(&device, &mac);
        }
        "unblock" => {
            saved.blacklist.retain(|item| item != &mac);
            store(root, &saved)?;
            apply_nft(&device, &saved.blacklist);
        }
        "limit" => {
            if action.down > 100_000 || action.up > 100_000 {
                return Err("error.wifi.rate".into());
            }
            saved.limits.retain(|item| item.mac != mac);
            if action.down > 0 || action.up > 0 {
                saved.limits.push(Limit { mac, down: action.down, up: action.up });
            }
            store(root, &saved)?;
            let mut clients = stations(&device);
            merge_leases(&device, &mut clients);
            shape(&device, &clients, &saved.limits);
        }
        _ => return Err("error.wifi.action".into()),
    }
    Ok(())
}

pub fn restore(root: &Path) {
    let _busy = lock();
    let Ok(device) = wifi_device() else { return };
    let saved = load(root);
    apply_nft(&device, &saved.blacklist);
    if ap_active() {
        let mut clients = stations(&device);
        merge_leases(&device, &mut clients);
        shape(&device, &clients, &saved.limits);
    }
}

fn ensure_connection(device: &str, ssid: &str) -> Result<(), String> {
    if connection_exists() {
        return Ok(());
    }
    nm(&[
        "connection".into(),
        "add".into(),
        "type".into(),
        "wifi".into(),
        "ifname".into(),
        device.into(),
        "con-name".into(),
        CONN.into(),
        "autoconnect".into(),
        "no".into(),
        "ssid".into(),
        ssid.into(),
        "802-11-wireless.mode".into(),
        "ap".into(),
        "ipv4.method".into(),
        "shared".into(),
        "ipv6.method".into(),
        "disabled".into(),
    ])?;
    Ok(())
}

fn connection_exists() -> bool {
    nm(&["-t".into(), "-f".into(), "NAME".into(), "connection".into(), "show".into()])
        .map(|text| text.lines().any(|line| line.trim() == CONN))
        .unwrap_or(false)
}

fn ap_active() -> bool {
    nm(&["-t".into(), "-f".into(), "NAME".into(), "connection".into(), "show".into(), "--active".into()])
        .map(|text| text.lines().any(|line| line.trim() == CONN))
        .unwrap_or(false)
}

fn read_ap() -> Result<(String, String, String, u32, bool), String> {
    let text = nm(&[
        "-s".into(),
        "-t".into(),
        "-f".into(),
        "802-11-wireless.ssid,802-11-wireless.hidden,802-11-wireless.channel,802-11-wireless-security.key-mgmt,802-11-wireless-security.psk".into(),
        "connection".into(),
        "show".into(),
        CONN.into(),
    ])?;
    let mut ssid = String::new();
    let mut hidden = false;
    let mut channel = 0u32;
    let mut security = "wpa2".to_string();
    let mut password = String::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        match key.trim() {
            "802-11-wireless.ssid" => ssid = value.to_string(),
            "802-11-wireless.hidden" => hidden = value == "yes",
            "802-11-wireless.channel" => channel = value.parse().unwrap_or(0),
            "802-11-wireless-security.key-mgmt" => {
                security = if value == "wpa-psk" { "wpa2".into() } else { "open".into() };
            }
            "802-11-wireless-security.psk" if value != "--" => password = value.to_string(),
            _ => {}
        }
    }
    if ssid.is_empty() {
        ssid = "MiFi".into();
    }
    Ok((ssid, password, security, channel, hidden))
}

fn wifi_device() -> Result<String, String> {
    let text = nm(&["-t".into(), "-f".into(), "DEVICE,TYPE".into(), "device".into()])?;
    for line in text.lines() {
        let mut parts = line.split(':');
        let name = parts.next().unwrap_or("").trim();
        let kind = parts.next().unwrap_or("").trim();
        if kind == "wifi" && valid_iface(name) {
            return Ok(name.to_string());
        }
    }
    Err("error.wifi.device".into())
}

fn stations(device: &str) -> Vec<Client> {
    let text = run("wpa_cli", &["-i".into(), device.into(), "all_sta".into()]).unwrap_or_default();
    parse_stations(&text)
}

fn merge_leases(device: &str, clients: &mut Vec<Client>) {
    let mut leases = Vec::new();
    for dir in ["/var/lib/NetworkManager", "/run/NetworkManager"] {
        let Ok(entries) = fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("dnsmasq") && name.ends_with(".leases") {
                if let Ok(text) = fs::read_to_string(entry.path()) {
                    leases.extend(parse_leases(&text));
                }
            }
        }
    }
    if let Ok(text) = run("ip", &["neigh".into(), "show".into(), "dev".into(), device.into()]) {
        leases.extend(parse_neigh(&text));
    }
    for (mac, ip, name) in leases {
        if let Some(client) = clients.iter_mut().find(|item| item.mac == mac) {
            if client.ip.is_empty() && !ip.is_empty() {
                client.ip = ip;
            }
            if client.name.is_empty() && !name.is_empty() && name != "*" {
                client.name = name;
            }
        } else if !ip.is_empty() {
            clients.push(Client {
                mac,
                ip,
                name: if name == "*" { String::new() } else { name },
                signal: String::new(),
                down: 0,
                up: 0,
                blocked: false,
            });
        }
    }
}

fn kick(device: &str, mac: &str) -> Result<(), String> {
    let text = run("wpa_cli", &["-i".into(), device.into(), "deauthenticate".into(), mac.into()])?;
    if text.to_ascii_lowercase().contains("fail") {
        return Err("error.wifi.kick".into());
    }
    Ok(())
}

fn apply_nft(device: &str, blacklist: &[String]) {
    let _ = run("nft", &["delete".into(), "table".into(), "inet".into(), "mifipanel".into()]);
    if blacklist.is_empty() {
        return;
    }
    let mut script = String::from("table inet mifipanel {\n  chain input {\n    type filter hook input priority -10; policy accept;\n");
    for mac in blacklist {
        script.push_str(&format!("    iifname \"{device}\" ether saddr {mac} drop\n"));
    }
    script.push_str("  }\n  chain forward {\n    type filter hook forward priority -10; policy accept;\n");
    for mac in blacklist {
        script.push_str(&format!("    ether saddr {mac} drop\n    ether daddr {mac} drop\n"));
    }
    script.push_str("  }\n}\n");
    let mut child = Command::new("nft");
    child.args(["-f", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let Ok(mut child) = child.spawn() else { return };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(script.as_bytes());
    }
    let _ = child.wait();
}

fn shape(device: &str, clients: &[Client], limits: &[Limit]) {
    let rules: Vec<(String, u32, u32)> = limits
        .iter()
        .filter_map(|limit| {
            let ip = clients.iter().find(|client| client.mac == limit.mac && is_ipv4(&client.ip)).map(|client| client.ip.clone())?;
            if limit.down == 0 && limit.up == 0 {
                return None;
            }
            Some((ip, limit.down, limit.up))
        })
        .take(32)
        .collect();
    let _ = run("tc", &["qdisc".into(), "del".into(), "dev".into(), device.into(), "root".into()]);
    let _ = run("tc", &["qdisc".into(), "del".into(), "dev".into(), device.into(), "ingress".into()]);
    if rules.is_empty() {
        return;
    }
    if rules.iter().any(|(_, down, _)| *down > 0) {
        let _ = run("tc", &["qdisc".into(), "replace".into(), "dev".into(), device.into(), "root".into(), "handle".into(), "1:".into(), "htb".into(), "default".into(), "1".into()]);
        let _ = run("tc", &["class".into(), "replace".into(), "dev".into(), device.into(), "parent".into(), "1:".into(), "classid".into(), "1:1".into(), "htb".into(), "rate".into(), "1000mbit".into()]);
    }
    if rules.iter().any(|(_, _, up)| *up > 0) {
        let _ = run("tc", &["qdisc".into(), "replace".into(), "dev".into(), device.into(), "handle".into(), "ffff:".into(), "ingress".into()]);
    }
    for (index, (ip, down, up)) in rules.iter().enumerate() {
        let pref = (index + 1).to_string();
        if *down > 0 {
            let class = format!("1:{}", 20 + index);
            let rate = format!("{}kbit", down.saturating_mul(8));
            let _ = run("tc", &["class".into(), "replace".into(), "dev".into(), device.into(), "parent".into(), "1:".into(), "classid".into(), class.clone(), "htb".into(), "rate".into(), rate.clone(), "ceil".into(), rate]);
            let _ = run("tc", &["filter".into(), "replace".into(), "dev".into(), device.into(), "protocol".into(), "ip".into(), "parent".into(), "1:".into(), "prio".into(), pref.clone(), "u32".into(), "match".into(), "ip".into(), "dst".into(), format!("{ip}/32"), "flowid".into(), class]);
        }
        if *up > 0 {
            let rate = format!("{}kbit", up.saturating_mul(8));
            let _ = run("tc", &["filter".into(), "replace".into(), "dev".into(), device.into(), "parent".into(), "ffff:".into(), "protocol".into(), "ip".into(), "prio".into(), pref, "u32".into(), "match".into(), "ip".into(), "src".into(), format!("{ip}/32"), "police".into(), "rate".into(), rate, "burst".into(), "64kb".into(), "drop".into()]);
        }
    }
}

fn load(root: &Path) -> Saved {
    let path = state_path(root);
    let Ok(text) = fs::read_to_string(path) else { return Saved::default() };
    serde_json::from_str(&text).unwrap_or_default()
}

fn store(root: &Path, saved: &Saved) -> Result<(), String> {
    if let Some(parent) = state_path(root).parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let text = serde_json::to_string_pretty(saved).map_err(|err| err.to_string())?;
    fs::write(state_path(root), text).map_err(|err| err.to_string())
}

fn state_path(root: &Path) -> PathBuf {
    root.join("wifi.json")
}

fn nm(args: &[String]) -> Result<String, String> {
    run(nmcli_bin(), args)
}

fn nmcli_bin() -> &'static str {
    if Path::new("/usr/bin/nmcli").exists() { "/usr/bin/nmcli" } else { "nmcli" }
}

fn run(bin: &str, args: &[String]) -> Result<String, String> {
    let output = Command::new(bin).args(args).env("LANG", "C").output().map_err(|err| format!("error.wifi.start|{err}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let text = if stdout.trim().is_empty() { stderr.trim().to_string() } else { stdout.trim().to_string() };
    if output.status.success() {
        Ok(text)
    } else if text.is_empty() {
        Err("error.wifi.fail".into())
    } else {
        Err(text.chars().take(240).collect())
    }
}

fn lock() -> std::sync::MutexGuard<'static, ()> {
    static WIFI: Mutex<()> = Mutex::new(());
    WIFI.lock().unwrap_or_else(|err| err.into_inner())
}

pub(crate) fn clean_ssid(value: &str) -> Result<String, String> {
    let ssid = value.trim();
    if ssid.is_empty() || ssid.len() > 32 || ssid.starts_with('-') || ssid.chars().any(|ch| ch.is_control()) {
        return Err("error.wifi.ssid".into());
    }
    Ok(ssid.to_string())
}

pub(crate) fn clean_security(value: &str) -> Result<String, String> {
    match value {
        "open" | "wpa2" => Ok(value.to_string()),
        _ => Err("error.wifi.security".into()),
    }
}

pub(crate) fn clean_password(security: &str, value: &str) -> Result<String, String> {
    if security == "open" {
        return Ok(String::new());
    }
    let password = value.trim();
    if password.len() < 8 || password.len() > 63 || password.starts_with('-') || password.chars().any(|ch| ch.is_control()) {
        return Err("error.wifi.password".into());
    }
    Ok(password.to_string())
}

pub(crate) fn clean_channel(value: u32) -> Result<u32, String> {
    if value <= 13 { Ok(value) } else { Err("error.wifi.channel".into()) }
}

pub(crate) fn normalize_mac(value: &str) -> Option<String> {
    let bytes: Vec<&str> = value.trim().split(':').collect();
    if bytes.len() != 6 || !bytes.iter().all(|part| part.len() == 2 && part.chars().all(|ch| ch.is_ascii_hexdigit())) {
        return None;
    }
    Some(bytes.join(":").to_ascii_uppercase())
}

fn valid_iface(name: &str) -> bool {
    !name.is_empty() && name.len() <= 15 && name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

fn is_ipv4(value: &str) -> bool {
    let parts: Vec<&str> = value.split('.').collect();
    parts.len() == 4 && parts.iter().all(|part| part.parse::<u8>().is_ok())
}

pub(crate) fn parse_stations(text: &str) -> Vec<Client> {
    let mut out = Vec::new();
    let mut current: Option<Client> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.eq_ignore_ascii_case("FAIL") {
            continue;
        }
        if let Some(mac) = normalize_mac(line) {
            if let Some(client) = current.take() {
                out.push(client);
            }
            current = Some(Client { mac, ip: String::new(), name: String::new(), signal: String::new(), down: 0, up: 0, blocked: false });
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            if key == "signal" {
                if let Some(client) = current.as_mut() {
                    client.signal = format!("{value} dBm");
                }
            }
        }
    }
    if let Some(client) = current {
        out.push(client);
    }
    out
}

pub(crate) fn parse_leases(text: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let Some(mac) = normalize_mac(parts[1]) else { continue };
        if !is_ipv4(parts[2]) {
            continue;
        }
        out.push((mac, parts[2].to_string(), parts[3].to_string()));
    }
    out
}

pub(crate) fn parse_neigh(text: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let Some(ip) = parts.first() else { continue };
        if !is_ipv4(ip) {
            continue;
        }
        let Some(pos) = parts.iter().position(|part| *part == "lladdr") else { continue };
        let Some(mac) = parts.get(pos + 1).and_then(|value| normalize_mac(value)) else { continue };
        out.push((mac, (*ip).to_string(), String::new()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_ap_fields_and_clients() {
        assert_eq!(clean_ssid("  MiFi  ").unwrap(), "MiFi");
        assert!(clean_ssid("").is_err());
        assert!(clean_ssid("-bad").is_err());
        assert_eq!(clean_security("wpa2").unwrap(), "wpa2");
        assert!(clean_security("wep").is_err());
        assert!(clean_password("wpa2", "short").is_err());
        assert_eq!(clean_password("open", "ignored").unwrap(), "");
        assert_eq!(clean_channel(0).unwrap(), 0);
        assert!(clean_channel(14).is_err());
        assert_eq!(normalize_mac("aa:bb:cc:dd:ee:ff").unwrap(), "AA:BB:CC:DD:EE:FF");
        assert!(normalize_mac("aa-bb-cc-dd-ee-ff").is_none());
        let stations = parse_stations("AA:BB:CC:DD:EE:FF\nsignal=-47\nrx_bytes=10\n\nFAIL\n");
        assert_eq!(stations.len(), 1);
        assert_eq!(stations[0].signal, "-47 dBm");
        let leases = parse_leases("1700 aa:bb:cc:dd:ee:ff 10.42.0.15 phone *\n");
        assert_eq!(leases, vec![("AA:BB:CC:DD:EE:FF".into(), "10.42.0.15".into(), "phone".into())]);
        let neigh = parse_neigh("10.42.0.15 dev wlan0 lladdr aa:bb:cc:dd:ee:ff REACHABLE\n");
        assert_eq!(neigh[0].0, "AA:BB:CC:DD:EE:FF");
    }
}
