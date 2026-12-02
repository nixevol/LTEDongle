use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

const CONN: &str = "mifipanel";

#[derive(Clone, Debug, Serialize)]
pub struct Status {
    pub supported: bool,
    pub device: String,
    pub enabled: bool,
    pub ssid: String,
    pub password: String,
    pub security: String,
    pub channel: u32,
    pub hidden: bool,
    pub egress: String,
    pub gateway: String,
    pub prefix: u8,
    pub dhcp_start: String,
    pub dhcp_end: String,
    pub radios: Vec<RadioView>,
    pub clients: Vec<Client>,
    pub blacklist: Vec<String>,
    pub max_sta: u32,
    pub dns: Vec<String>,
    pub ttl: u8,
    pub schedule_enabled: bool,
    pub schedule_off: String,
    pub schedule_on: String,
    pub scheduled_off: bool,
    pub acl: String,
    pub whitelist: Vec<String>,
    pub aliases: Vec<Alias>,
    pub reservations: Vec<Reservation>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RadioView {
    pub band: String,
    pub bands: Vec<String>,
    pub iface: String,
    pub enabled: bool,
    pub ssid: String,
    pub password: String,
    pub security: String,
    pub channel: u32,
    pub hidden: bool,
    pub gateway: String,
    pub prefix: u8,
    pub dhcp_start: String,
    pub dhcp_end: String,
    pub qr: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Client {
    pub mac: String,
    pub ip: String,
    pub name: String,
    pub alias: String,
    pub signal: String,
    pub down: u32,
    pub up: u32,
    pub rate_down: u64,
    pub rate_up: u64,
    #[serde(skip)]
    pub rx_bytes: u64,
    #[serde(skip)]
    pub tx_bytes: u64,
    pub blocked: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ApForm {
    #[serde(default)]
    pub egress: String,
    #[serde(default)]
    pub radios: Vec<RadioForm>,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub ssid: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub security: String,
    #[serde(default)]
    pub channel: u32,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub gateway: String,
    #[serde(default)]
    pub prefix: u8,
    #[serde(default)]
    pub dhcp_start: String,
    #[serde(default)]
    pub dhcp_end: String,
    /// 缺省表示沿用已保存的值，避免旧页面把新设置清掉。
    #[serde(default)]
    pub max_sta: Option<u32>,
    #[serde(default)]
    pub dns: Option<Vec<String>>,
    #[serde(default)]
    pub ttl: Option<u32>,
    #[serde(default)]
    pub schedule_enabled: Option<bool>,
    #[serde(default)]
    pub schedule_off: Option<String>,
    #[serde(default)]
    pub schedule_on: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RadioForm {
    pub band: String,
    pub enabled: bool,
    pub ssid: String,
    pub password: String,
    pub security: String,
    pub channel: u32,
    pub hidden: bool,
    #[serde(default)]
    pub gateway: String,
    #[serde(default)]
    pub prefix: u8,
    #[serde(default)]
    pub dhcp_start: String,
    #[serde(default)]
    pub dhcp_end: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ClientAction {
    pub mac: String,
    pub action: String,
    pub down: u32,
    pub up: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Alias {
    pub mac: String,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Reservation {
    pub mac: String,
    pub ip: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct AclBody {
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub mac: String,
    #[serde(default)]
    pub mode: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ReserveBody {
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub mac: String,
    #[serde(default)]
    pub ip: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct AliasBody {
    #[serde(default)]
    pub mac: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default = "cellular_mode")]
    egress: String,
    #[serde(default)]
    gateway: String,
    #[serde(default)]
    prefix: u8,
    #[serde(default)]
    dhcp_start: String,
    #[serde(default)]
    dhcp_end: String,
    #[serde(default)]
    radios: Vec<RadioSaved>,
    #[serde(default)]
    blacklist: Vec<String>,
    #[serde(default)]
    limits: Vec<Limit>,
    #[serde(default = "default_max_sta")]
    max_sta: u32,
    #[serde(default)]
    dns: Vec<String>,
    #[serde(default)]
    ttl: u8,
    #[serde(default)]
    schedule_enabled: bool,
    #[serde(default)]
    schedule_off: String,
    #[serde(default)]
    schedule_on: String,
    #[serde(default = "deny_mode")]
    acl: String,
    #[serde(default)]
    whitelist: Vec<String>,
    #[serde(default)]
    aliases: Vec<Alias>,
    #[serde(default)]
    reservations: Vec<Reservation>,
}

fn default_max_sta() -> u32 {
    16
}

fn deny_mode() -> String {
    "deny".into()
}

pub(crate) const DEFAULT_PASSWORD: &str = "123456789";

fn cellular_mode() -> String {
    "cellular".into()
}

#[derive(Clone, Serialize, Deserialize)]
struct RadioSaved {
    band: String,
    enabled: bool,
    ssid: String,
    password: String,
    security: String,
    channel: u32,
    hidden: bool,
    #[serde(default)]
    gateway: String,
    #[serde(default)]
    prefix: u8,
    #[serde(default)]
    dhcp_start: String,
    #[serde(default)]
    dhcp_end: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Limit {
    mac: String,
    down: u32,
    up: u32,
}

pub fn status(root: &Path) -> Result<Status, String> {
    let _busy = lock();
    let saved = load(root);
    let lan = saved_lan(&saved);
    let hw = crate::hotspot::hardware();
    if hw.is_empty() {
        return Ok(Status {
            supported: false,
            device: String::new(),
            enabled: false,
            ssid: String::new(),
            password: String::new(),
            security: "wpa2".into(),
            channel: 0,
            hidden: false,
            egress: saved.egress,
            gateway: lan.gateway,
            prefix: lan.prefix,
            dhcp_start: lan.dhcp_start,
            dhcp_end: lan.dhcp_end,
            radios: Vec::new(),
            clients: Vec::new(),
            blacklist: saved.blacklist,
            max_sta: saved.max_sta,
            dns: saved.dns,
            ttl: saved.ttl,
            schedule_enabled: saved.schedule_enabled,
            schedule_off: saved.schedule_off,
            schedule_on: saved.schedule_on,
            scheduled_off: false,
            acl: saved.acl,
            whitelist: saved.whitelist,
            aliases: saved.aliases,
            reservations: saved.reservations,
        });
    }
    let radios = radio_views(&saved, &hw);
    let owned = !saved.radios.is_empty();
    let mut clients: Vec<Client> = Vec::new();
    if owned {
        for radio in radios.iter().filter(|radio| radio.enabled) {
            for client in stations(&radio.iface) {
                if !clients.iter().any(|item| item.mac == client.mac) {
                    clients.push(client);
                }
            }
            merge_leases(&radio.iface, &mut clients);
        }
    } else if ap_active() {
        clients = stations(&hw[0].iface);
        merge_leases(&hw[0].iface, &mut clients);
    }
    for client in &mut clients {
        if let Some(limit) = saved.limits.iter().find(|item| item.mac == client.mac) {
            client.down = limit.down;
            client.up = limit.up;
        }
        client.blocked = saved.blacklist.iter().any(|item| item.eq_ignore_ascii_case(&client.mac));
        client.alias = saved.aliases.iter().find(|item| item.mac.eq_ignore_ascii_case(&client.mac)).map(|item| item.name.clone()).unwrap_or_default();
    }
    clients.retain(|client| !client.blocked);
    apply_rates(&mut clients);
    if owned {
        for radio in radios.iter().filter(|radio| radio.enabled) {
            shape(&radio.iface, &clients, &saved.limits);
        }
    } else if ap_active() {
        shape(&hw[0].iface, &clients, &saved.limits);
    }
    let first = radios.first();
    let scheduled_off = radios_enabled(&saved) && transmission_quiet(&saved);
    Ok(Status {
        supported: true,
        device: hw[0].iface.clone(),
        enabled: radios.iter().any(|radio| radio.enabled),
        ssid: first.map(|radio| radio.ssid.clone()).unwrap_or_default(),
        password: first.map(|radio| radio.password.clone()).unwrap_or_default(),
        security: first.map(|radio| radio.security.clone()).unwrap_or_else(|| "wpa2".into()),
        channel: first.map(|radio| radio.channel).unwrap_or(0),
        hidden: first.map(|radio| radio.hidden).unwrap_or(false),
        egress: saved.egress,
        gateway: lan.gateway,
        prefix: lan.prefix,
        dhcp_start: lan.dhcp_start,
        dhcp_end: lan.dhcp_end,
        radios,
        clients,
        blacklist: saved.blacklist.clone(),
        max_sta: saved.max_sta,
        dns: saved.dns.clone(),
        ttl: saved.ttl,
        schedule_enabled: saved.schedule_enabled,
        schedule_off: saved.schedule_off.clone(),
        schedule_on: saved.schedule_on.clone(),
        scheduled_off,
        acl: saved.acl.clone(),
        whitelist: saved.whitelist.clone(),
        aliases: saved.aliases.clone(),
        reservations: saved.reservations.clone(),
    })
}

pub fn save(root: &Path, form: &ApForm) -> Result<(), String> {
    let _busy = lock();
    let hw = crate::hotspot::hardware();
    if hw.is_empty() {
        return Err("error.wifi.device".into());
    }
    crate::hotspot::ensure_daemon()?;
    let egress = clean_egress(if form.egress.is_empty() { "cellular" } else { &form.egress })?;
    let lan = shared_from_form(form)?;
    let radios = normalize(form, &hw, &lan)?;
    let mut seen = Vec::new();
    for (index, radio) in radios.iter().enumerate() {
        if !radio.enabled {
            continue;
        }
        if seen.iter().any(|item| item == &hw[index].iface) {
            return Err("error.wifi.share".into());
        }
        seen.push(hw[index].iface.clone());
    }
    let mut saved = load(root);
    saved.egress = egress;
    saved.gateway = lan.gateway.clone();
    saved.prefix = lan.prefix;
    saved.dhcp_start = lan.dhcp_start.clone();
    saved.dhcp_end = lan.dhcp_end.clone();
    saved.radios = radios;
    merge_optional(&mut saved, form)?;
    store(root, &saved)?;
    if transmission_quiet(&saved) {
        if radio_up(&hw) || crate::hotspot::dhcp_running() {
            let _ = stop_transmission(root, &saved, &hw);
        } else {
            crate::hotspot::clear_ttl();
        }
        return Err("error.wifi.quiet".into());
    }
    apply_saved(root, &saved, &hw)
}

/// 只改热点名称和密码，其它设置保持不变并重新应用（首次使用向导在调用）。None 表示这一项不改。
/// 签名不要改。
pub fn rename(root: &Path, ssid: Option<&str>, password: Option<&str>) -> Result<(), String> {
    let _busy = lock();
    let hw = crate::hotspot::hardware();
    if hw.is_empty() {
        return Err("error.wifi.device".into());
    }
    crate::hotspot::ensure_daemon()?;
    let mut saved = load(root);
    if saved.radios.is_empty() {
        let radios = seed_radios(&hw).ok_or_else(|| "error.wifi.device".to_string())?;
        let lan = default_lan(0);
        saved.radios = radios;
        if saved.gateway.is_empty() {
            saved.gateway = lan.gateway;
            saved.prefix = lan.prefix;
            saved.dhcp_start = lan.dhcp_start;
            saved.dhcp_end = lan.dhcp_end;
        }
    }
    saved.radios = renamed(&saved.radios, ssid, password)?;
    store(root, &saved)?;
    if transmission_quiet(&saved) {
        if radio_up(&hw) || crate::hotspot::dhcp_running() {
            let _ = stop_transmission(root, &saved, &hw);
        }
        return Err("error.wifi.quiet".into());
    }
    apply_saved(root, &saved, &hw)
}

pub fn restart(root: &Path) -> Result<(), String> {
    let _busy = lock();
    let hw = crate::hotspot::hardware();
    if hw.is_empty() {
        return Err("error.wifi.device".into());
    }
    let saved = load(root);
    if transmission_quiet(&saved) && saved.radios.iter().any(|radio| radio.enabled) {
        if radio_up(&hw) || crate::hotspot::dhcp_running() {
            let _ = stop_transmission(root, &saved, &hw);
        }
        return Err("error.wifi.quiet".into());
    }
    if saved.radios.iter().any(|radio| radio.enabled) {
        crate::hotspot::ensure_daemon()?;
        return apply_saved(root, &saved, &hw);
    }
    if !ap_active() {
        return Err("error.wifi.down".into());
    }
    let device = hw[0].iface.clone();
    let _ = nm(&["connection".into(), "down".into(), CONN.into()]);
    let _ = nm(&["radio".into(), "wifi".into(), "on".into()]);
    nm(&["connection".into(), "up".into(), CONN.into()])?;
    apply_nft(&device, &saved.blacklist);
    Ok(())
}

pub fn act(root: &Path, action: &ClientAction) -> Result<(), String> {
    let _busy = lock();
    let mac = normalize_mac(&action.mac).ok_or_else(|| "error.wifi.mac".to_string())?;
    let hw = crate::hotspot::hardware();
    if hw.is_empty() {
        return Err("error.wifi.device".into());
    }
    let device = hw[0].iface.clone();
    let mut saved = load(root);
    let owned = saved.radios.iter().any(|radio| radio.enabled) || hw.iter().any(|item| crate::hotspot::controls(&item.iface));
    match action.action.as_str() {
        "kick" => {
            if !kick_owned(&hw, &mac)? {
                kick(&device, &mac)?;
            }
        }
        "block" => {
            push_mac(&mut saved.blacklist, &mac)?;
            store(root, &saved)?;
            let _ = crate::hotspot::write_deny(root, &saved.blacklist);
            if owned {
                if saved.acl != "accept" {
                    for item in &hw {
                        if crate::hotspot::controls(&item.iface) {
                            let _ = crate::hotspot::deny_mac(&item.iface, &mac, true);
                        }
                    }
                }
                let _ = run("nft", &["delete".into(), "table".into(), "inet".into(), "mifipanel".into()]);
            } else {
                apply_nft(&device, &saved.blacklist);
                let _ = kick(&device, &mac);
            }
        }
        "allow" => {
            push_mac(&mut saved.whitelist, &mac)?;
            store(root, &saved)?;
            let _ = crate::hotspot::write_accept(root, &saved.whitelist);
            if saved.acl == "accept" {
                for item in &hw {
                    if crate::hotspot::controls(&item.iface) {
                        let _ = crate::hotspot::accept_mac(&item.iface, &mac, true);
                    }
                }
            }
        }
        "unblock" => {
            saved.blacklist.retain(|item| item != &mac);
            store(root, &saved)?;
            let _ = crate::hotspot::write_deny(root, &saved.blacklist);
            if owned {
                for item in &hw {
                    if crate::hotspot::controls(&item.iface) {
                        let _ = crate::hotspot::deny_mac(&item.iface, &mac, false);
                    }
                }
            } else {
                apply_nft(&device, &saved.blacklist);
            }
        }
        "limit" => {
            if action.down > 100_000 || action.up > 100_000 {
                return Err("error.wifi.rate".into());
            }
            saved.limits.retain(|item| item.mac != mac);
            if action.down > 0 || action.up > 0 {
                saved.limits.push(Limit { mac: mac.clone(), down: action.down, up: action.up });
            }
            store(root, &saved)?;
            let targets: Vec<String> = if owned {
                hw.iter().filter(|item| crate::hotspot::controls(&item.iface)).map(|item| item.iface.clone()).collect()
            } else {
                vec![device]
            };
            for iface in targets {
                let mut clients = stations(&iface);
                merge_leases(&iface, &mut clients);
                shape(&iface, &clients, &saved.limits);
            }
        }
        _ => return Err("error.wifi.action".into()),
    }
    Ok(())
}

pub fn restore(root: &Path) {
    let _busy = lock();
    if let Err(err) = crate::hotspot::ensure_daemon() {
        eprintln!("热点服务：{err}");
    }
    let hw = crate::hotspot::hardware();
    if hw.is_empty() {
        return;
    }
    let mut saved = load(root);
    if saved.radios.is_empty() {
        if let Some(radios) = seed_radios(&hw) {
            let lan = default_lan(0);
            saved.radios = radios;
            saved.gateway = lan.gateway;
            saved.prefix = lan.prefix;
            saved.dhcp_start = lan.dhcp_start;
            saved.dhcp_end = lan.dhcp_end;
            if let Err(err) = store(root, &saved) {
                eprintln!("保存默认热点失败：{err}");
            }
        }
    }
    let _ = crate::hotspot::write_deny(root, &saved.blacklist);
    if !saved.radios.is_empty() {
        if let Err(err) = apply_saved(root, &saved, &hw) {
            eprintln!("恢复热点失败：{err}");
        }
        return;
    }
    apply_nft(&hw[0].iface, &saved.blacklist);
    if ap_active() {
        let mut clients = stations(&hw[0].iface);
        merge_leases(&hw[0].iface, &mut clients);
        shape(&hw[0].iface, &clients, &saved.limits);
    }
}

pub fn maintain(root: &Path) {
    let _busy = lock();
    let saved = load(root);
    if saved.radios.is_empty() || !radios_enabled(&saved) {
        return;
    }
    let hw = crate::hotspot::hardware();
    if hw.is_empty() {
        return;
    }
    // 只看当前本地时间落不落在关闭时段里，不记上次做过什么，时钟被拨动也不会连着重启。
    if transmission_quiet(&saved) {
        if radio_up(&hw) || crate::hotspot::dhcp_running() {
            if let Err(err) = stop_transmission(root, &saved, &hw) {
                eprintln!("定时关闭热点：{err}");
            }
        } else {
            crate::hotspot::clear_ttl();
        }
        return;
    }
    if !radio_up(&hw) {
        if let Err(err) = apply_saved(root, &saved, &hw) {
            eprintln!("恢复热点失败：{err}");
        }
        return;
    }
    let aps = saved_aps(&saved, &hw);
    let extras = extras_of(&saved);
    if let Err(err) = crate::hotspot::refresh(root, &aps, &saved.egress, &extras) {
        eprintln!("热点出口：{err}");
    }
}

pub fn set_alias(root: &Path, body: &AliasBody) -> Result<(), String> {
    let _busy = lock();
    let mac = normalize_mac(&body.mac).ok_or_else(|| "error.wifi.mac".to_string())?;
    let name = clean_alias(&body.name)?;
    let mut saved = load(root);
    saved.aliases.retain(|item| item.mac != mac);
    if !name.is_empty() {
        if saved.aliases.len() >= 200 {
            return Err("error.wifi.aliasFull".into());
        }
        saved.aliases.push(Alias { mac, name });
    }
    store(root, &saved)
}

pub fn set_acl(root: &Path, body: &AclBody) -> Result<(), String> {
    let _busy = lock();
    let hw = crate::hotspot::hardware();
    let mut saved = load(root);
    match body.action.as_str() {
        "mode" => {
            let mode = match body.mode.as_str() {
                "deny" | "accept" => body.mode.clone(),
                _ => return Err("error.wifi.acl".into()),
            };
            if mode == "accept" && saved.whitelist.is_empty() {
                return Err("error.wifi.whitelist".into());
            }
            if saved.acl == mode {
                return Ok(());
            }
            saved.acl = mode;
            store(root, &saved)?;
            if hw.is_empty() || !radios_enabled(&saved) || transmission_quiet(&saved) {
                return Ok(());
            }
            apply_saved(root, &saved, &hw)
        }
        "add" | "remove" => {
            let list = match body.mode.as_str() {
                "deny" | "accept" => body.mode.as_str(),
                _ => return Err("error.wifi.acl".into()),
            };
            let mac = normalize_mac(&body.mac).ok_or_else(|| "error.wifi.mac".to_string())?;
            let adding = body.action == "add";
            if list == "deny" {
                if adding {
                    push_mac(&mut saved.blacklist, &mac)?;
                } else {
                    saved.blacklist.retain(|item| item != &mac);
                }
            } else if adding {
                push_mac(&mut saved.whitelist, &mac)?;
            } else {
                if saved.acl == "accept" && saved.whitelist.iter().filter(|item| *item != &mac).count() == 0 && saved.whitelist.iter().any(|item| item == &mac) {
                    return Err("error.wifi.whitelist".into());
                }
                saved.whitelist.retain(|item| item != &mac);
            }
            store(root, &saved)?;
            let _ = crate::hotspot::write_deny(root, &saved.blacklist);
            let _ = crate::hotspot::write_accept(root, &saved.whitelist);
            if !hw.is_empty() {
                sync_acl_runtime(&hw, &saved, &mac, adding, list);
            }
            Ok(())
        }
        _ => Err("error.wifi.action".into()),
    }
}

pub fn set_reserve(root: &Path, body: &ReserveBody) -> Result<(), String> {
    let _busy = lock();
    let mut saved = load(root);
    let lan = saved_lan(&saved);
    match body.action.as_str() {
        "add" => {
            let mac = normalize_mac(&body.mac).ok_or_else(|| "error.wifi.mac".to_string())?;
            let others: Vec<(String, String)> = saved
                .reservations
                .iter()
                .filter(|item| item.mac != mac)
                .map(|item| (item.mac.clone(), item.ip.clone()))
                .collect();
            let (mac, ip) = reservation_ok(&lan.gateway, lan.prefix, &mac, &body.ip, &others)?;
            let replacing = saved.reservations.iter().any(|item| item.mac == mac);
            if !replacing && saved.reservations.len() >= 32 {
                return Err("error.wifi.reserveFull".into());
            }
            saved.reservations.retain(|item| item.mac != mac);
            saved.reservations.push(Reservation { mac, ip });
        }
        "remove" => {
            let mac = normalize_mac(&body.mac).ok_or_else(|| "error.wifi.mac".to_string())?;
            saved.reservations.retain(|item| item.mac != mac);
        }
        _ => return Err("error.wifi.action".into()),
    }
    store(root, &saved)?;
    let hw = crate::hotspot::hardware();
    if !hw.is_empty() && radio_up(&hw) && !transmission_quiet(&saved) {
        let aps = saved_aps(&saved, &hw);
        let extras = extras_of(&saved);
        crate::hotspot::reload_dhcp(&aps, &saved.egress, &extras)?;
    }
    Ok(())
}

fn apply_saved(root: &Path, saved: &Saved, hw: &[crate::hotspot::Hw]) -> Result<(), String> {
    let aps = saved_aps(saved, hw);
    let extras = extras_of(saved);
    crate::hotspot::apply(root, &aps, &saved.egress, &saved.blacklist, &extras)?;
    for ap in aps.iter().filter(|ap| ap.enabled) {
        let mut clients = stations(&ap.iface);
        merge_leases(&ap.iface, &mut clients);
        shape(&ap.iface, &clients, &saved.limits);
    }
    for item in hw {
        if !aps.iter().any(|ap| ap.enabled && ap.iface == item.iface) {
            let none_clients: &[Client] = &[];
            let none_limits: &[Limit] = &[];
            shape(&item.iface, none_clients, none_limits);
        }
    }
    Ok(())
}

fn saved_aps(saved: &Saved, hw: &[crate::hotspot::Hw]) -> Vec<crate::hotspot::Ap> {
    let lan = saved_lan(saved);
    saved.radios.iter().enumerate().filter_map(|(index, radio)| {
        let iface = hw.get(index)?.iface.clone();
        if !valid_iface(&iface) {
            return None;
        }
        Some(crate::hotspot::Ap {
            iface,
            band: radio.band.clone(),
            enabled: radio.enabled,
            ssid: radio.ssid.clone(),
            password: radio.password.clone(),
            security: radio.security.clone(),
            channel: radio.channel,
            hidden: radio.hidden,
            gateway: lan.gateway.clone(),
            prefix: lan.prefix,
            mask: lan.mask.clone(),
            dhcp_start: lan.dhcp_start.clone(),
            dhcp_end: lan.dhcp_end.clone(),
            cidr: lan.cidr.clone(),
        })
    }).collect()
}

fn normalize(form: &ApForm, hw: &[crate::hotspot::Hw], lan: &Lan) -> Result<Vec<RadioSaved>, String> {
    let radios = if form.radios.is_empty() {
        let band = hw.first().and_then(|item| item.bands.first()).cloned().unwrap_or_else(|| "2.4".into());
        let lan = default_lan(0);
        vec![RadioForm {
            band,
            enabled: form.enabled,
            ssid: form.ssid.clone(),
            password: form.password.clone(),
            security: if form.security.is_empty() { "wpa2".into() } else { form.security.clone() },
            channel: form.channel,
            hidden: form.hidden,
            gateway: lan.gateway,
            prefix: lan.prefix,
            dhcp_start: lan.dhcp_start,
            dhcp_end: lan.dhcp_end,
        }]
    } else {
        form.radios.clone()
    };
    if radios.len() != hw.len() {
        return Err("error.wifi.device".into());
    }
    let mut out = Vec::new();
    for (radio, item) in radios.iter().zip(hw.iter()) {
        if !item.bands.iter().any(|band| band == &radio.band) {
            return Err("error.wifi.device".into());
        }
        let security = clean_security(&radio.security)?;
        let channel = clean_channel(&radio.band, radio.channel)?;
        out.push(RadioSaved {
            band: radio.band.clone(),
            enabled: radio.enabled,
            ssid: clean_ssid(&radio.ssid)?,
            password: clean_password(&security, &radio.password)?,
            security,
            channel,
            hidden: radio.hidden,
            gateway: lan.gateway.clone(),
            prefix: lan.prefix,
            dhcp_start: lan.dhcp_start.clone(),
            dhcp_end: lan.dhcp_end.clone(),
        });
    }
    Ok(out)
}

fn radio_views(saved: &Saved, hw: &[crate::hotspot::Hw]) -> Vec<RadioView> {
    let multiple = hw.len() > 1;
    let fallback = if saved.radios.is_empty() { Some(seed_identity(read_ap().ok())) } else { None };
    let mut views = Vec::new();
    for (index, item) in hw.iter().enumerate() {
        let stored = saved.radios.get(index);
        let band = stored
            .map(|radio| radio.band.clone())
            .filter(|band| item.bands.iter().any(|item| item == band))
            .unwrap_or_else(|| default_band(hw, index));
        let (mut ssid, password, security, mut channel, hidden, enabled) = if let Some(radio) = stored {
            (radio.ssid.clone(), radio.password.clone(), radio.security.clone(), radio.channel, radio.hidden, radio.enabled)
        } else {
            let (ssid, password, security, channel, hidden) = fallback.clone().unwrap_or_else(|| seed_identity(None));
            (ssid, password, security, channel, hidden, true)
        };
        if stored.is_none() && multiple {
            ssid = with_band_suffix(&ssid, &band);
            if views.iter().any(|view: &RadioView| view.ssid == ssid) {
                ssid = with_band_suffix(&format!("{ssid}{}", index + 1), &band);
            }
        }
        if clean_channel(&band, channel).is_err() {
            channel = 0;
        }
        let security = if security == "open" || security == "wpa2" { security } else { "wpa2".into() };
        let lan = saved_lan(saved);
        let qr = wifi_qr(&ssid, &password, &security, hidden);
        views.push(RadioView {
            band,
            bands: item.bands.clone(),
            iface: item.iface.clone(),
            enabled,
            ssid,
            password,
            security,
            channel,
            hidden,
            gateway: lan.gateway,
            prefix: lan.prefix,
            dhcp_start: lan.dhcp_start,
            dhcp_end: lan.dhcp_end,
            qr,
        });
    }
    views
}

fn default_band(hw: &[crate::hotspot::Hw], index: usize) -> String {
    let bands = &hw[index].bands;
    let mut taken = Vec::new();
    for earlier in 0..index {
        taken.push(default_band(hw, earlier));
    }
    for name in ["2.4", "5", "6"] {
        if bands.iter().any(|band| band == name) && !taken.iter().any(|band| band == name) {
            return name.to_string();
        }
    }
    bands.first().cloned().unwrap_or_else(|| "2.4".into())
}

fn kick_owned(hw: &[crate::hotspot::Hw], mac: &str) -> Result<bool, String> {
    let mut hit = false;
    for item in hw {
        if crate::hotspot::controls(&item.iface) {
            crate::hotspot::kick(&item.iface, mac)?;
            hit = true;
        }
    }
    Ok(hit)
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

fn stations(device: &str) -> Vec<Client> {
    let text = if crate::hotspot::controls(device) {
        crate::hotspot::stations(device)
    } else {
        run("wpa_cli", &["-i".into(), device.into(), "all_sta".into()]).unwrap_or_default()
    };
    parse_stations(&text)
}

fn merge_leases(device: &str, clients: &mut Vec<Client>) {
    let mut leases = Vec::new();
    if let Ok(text) = fs::read_to_string("/run/mifipanel/dnsmasq.leases") {
        leases.extend(parse_leases(&text));
    }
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
    for dev in [device, "br-lan"] {
        if let Ok(text) = run("ip", &["neigh".into(), "show".into(), "dev".into(), dev.into()]) {
            leases.extend(parse_neigh(&text));
        }
    }
    for (mac, ip, name) in leases {
        if let Some(client) = clients.iter_mut().find(|item| item.mac == mac) {
            if client.ip.is_empty() && !ip.is_empty() {
                client.ip = ip;
            }
            if client.name.is_empty() && !name.is_empty() && name != "*" {
                client.name = name;
            }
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
    // 规则没变就不动。页面每 5 秒查一次状态，每次都拆掉重建的话，限速形同虚设，还白跑一堆命令。
    {
        static APPLIED: Mutex<Option<std::collections::HashMap<String, Vec<(String, u32, u32)>>>> = Mutex::new(None);
        let mut applied = APPLIED.lock().unwrap_or_else(|err| err.into_inner());
        let map = applied.get_or_insert_with(std::collections::HashMap::new);
        let present = Path::new("/sys/class/net").join(device).exists();
        if present && map.get(device).map(|old| old == &rules).unwrap_or(false) {
            return;
        }
        if present {
            map.insert(device.to_string(), rules.clone());
        } else {
            map.remove(device);
        }
    }
    let table = rate_table(device);
    let _ = run("nft", &["delete".into(), "table".into(), "ip".into(), table.clone()]);
    if rules.is_empty() {
        return;
    }
    let script = rate_script(&table, &rules);
    let mut child = Command::new("nft");
    child.args(["-f", "-"]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = child.spawn() else { return };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(script.as_bytes());
    }
    if !child.wait().map(|status| status.success()).unwrap_or(false) {
        eprintln!("限速规则没能应用");
    }
}

/// 每张无线网卡一张限速表。表名只能用字母、数字和下划线。
pub(crate) fn rate_table(device: &str) -> String {
    let name: String = device.chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' }).collect();
    format!("mifipanel_rate_{name}")
}

/// 限速用防火墙的速率规则做：超过设定速率的包丢掉。
/// 这块板子的内核没有 tc 的分类器和入口队列，原来按 tc 写的规则一条都下不去。
/// 规则挂在转发链上，只管经设备转发的流量；下行按目的地址，上行按源地址，单位是 KB/s。
pub(crate) fn rate_script(table: &str, rules: &[(String, u32, u32)]) -> String {
    let mut out = format!("table ip {table} {{\n  chain forward {{\n    type filter hook forward priority 10; policy accept;\n");
    for (ip, down, up) in rules {
        if !is_ipv4(ip) {
            continue;
        }
        if *down > 0 {
            out.push_str(&format!("    ip daddr {ip} limit rate over {down} kbytes/second burst {} kbytes drop\n", rate_burst(*down)));
        }
        if *up > 0 {
            out.push_str(&format!("    ip saddr {ip} limit rate over {up} kbytes/second burst {} kbytes drop\n", rate_burst(*up)));
        }
    }
    out.push_str("  }\n}\n");
    out
}

/// 允许的突发量取半秒的流量，最少 32 KB：太小的话下载会一卡一卡的，速度远达不到设定值。
fn rate_burst(rate: u32) -> u32 {
    (rate / 2).max(32)
}

fn load(root: &Path) -> Saved {
    let path = state_path(root);
    let mut saved = fs::read_to_string(path).ok().and_then(|text| serde_json::from_str::<Saved>(&text).ok()).unwrap_or_default();
    if !matches!(saved.egress.as_str(), "cellular" | "auto" | "nic") {
        saved.egress = "cellular".into();
    }
    if !(1..=32).contains(&saved.max_sta) {
        saved.max_sta = 16;
    }
    if !matches!(saved.acl.as_str(), "deny" | "accept") {
        saved.acl = "deny".into();
    }
    saved.dns = clean_dns(&saved.dns).unwrap_or_default();
    saved.blacklist = dedup_macs(saved.blacklist, 64);
    saved.whitelist = dedup_macs(saved.whitelist, 64);
    if saved.acl == "accept" && saved.whitelist.is_empty() {
        saved.acl = "deny".into();
    }
    saved.aliases = sanitize_aliases(saved.aliases);
    saved.reservations = sanitize_reservations(saved.reservations);
    saved
}

fn store(root: &Path, saved: &Saved) -> Result<(), String> {
    if let Some(parent) = state_path(root).parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let text = serde_json::to_string_pretty(saved).map_err(|err| err.to_string())?;
    crate::store::write_atomic(&state_path(root), text.as_bytes()).map_err(|err| err.to_string())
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
    // WPA2 密码只能是 8 到 63 个可打印的英文字符，中文之类的写进去热点会起不来。
    if password.len() < 8 || password.len() > 63 || password.starts_with('-') || !password.chars().all(|ch| ch.is_ascii() && !ch.is_ascii_control()) {
        return Err("error.wifi.password".into());
    }
    Ok(password.to_string())
}

pub(crate) fn clean_channel(band: &str, value: u32) -> Result<u32, String> {
    let ok = if value == 0 {
        true
    } else if band == "5" {
        matches!(value, 36 | 40 | 44 | 48 | 52 | 56 | 60 | 64 | 100 | 104 | 108 | 112 | 116 | 120 | 124 | 128 | 132 | 136 | 140 | 149 | 153 | 157 | 161 | 165)
    } else if band == "6" {
        (1..=233).contains(&value)
    } else {
        value <= 13
    };
    if ok { Ok(value) } else { Err("error.wifi.channel".into()) }
}

pub(crate) fn clean_egress(value: &str) -> Result<String, String> {
    match value {
        "cellular" | "auto" | "nic" => Ok(value.to_string()),
        _ => Err("error.wifi.egress".into()),
    }
}

pub(crate) fn band_suffix(band: &str) -> &'static str {
    match band {
        "5" => "_5G",
        "6" => "_6G",
        _ => "_2.4G",
    }
}

pub(crate) fn with_band_suffix(ssid: &str, band: &str) -> String {
    let suffix = band_suffix(band);
    if ssid.ends_with(suffix) {
        return ssid.to_string();
    }
    let mut room = 32usize.saturating_sub(suffix.len());
    while room > 0 && !ssid.is_char_boundary(room) {
        room -= 1;
    }
    format!("{}{suffix}", &ssid[..room.min(ssid.len())])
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

fn blank_client(mac: String) -> Client {
    Client {
        mac,
        ip: String::new(),
        name: String::new(),
        alias: String::new(),
        signal: String::new(),
        down: 0,
        up: 0,
        rate_down: 0,
        rate_up: 0,
        rx_bytes: 0,
        tx_bytes: 0,
        blocked: false,
    }
}

struct Traffic {
    rx: u64,
    tx: u64,
    at: std::time::Instant,
}

fn apply_rates(clients: &mut [Client]) {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static LAST: Mutex<Option<HashMap<String, Traffic>>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|err| err.into_inner());
    let now = std::time::Instant::now();
    let mut next = HashMap::new();
    for client in clients.iter_mut() {
        if let Some(prev) = last.as_ref().and_then(|map| map.get(&client.mac)) {
            let secs = now.duration_since(prev.at).as_secs_f64();
            if secs >= 0.5 && client.rx_bytes >= prev.rx && client.tx_bytes >= prev.tx {
                client.rate_up = ((client.rx_bytes - prev.rx) as f64 / secs) as u64;
                client.rate_down = ((client.tx_bytes - prev.tx) as f64 / secs) as u64;
            }
        }
        next.insert(client.mac.clone(), Traffic { rx: client.rx_bytes, tx: client.tx_bytes, at: now });
    }
    *last = Some(next);
}

struct Lan {
    gateway: String,
    prefix: u8,
    mask: String,
    dhcp_start: String,
    dhcp_end: String,
    cidr: String,
}

fn default_lan(_index: usize) -> Lan {
    Lan {
        gateway: "192.168.8.1".into(),
        prefix: 24,
        mask: "255.255.255.0".into(),
        dhcp_start: "192.168.8.2".into(),
        dhcp_end: "192.168.8.254".into(),
        cidr: "192.168.8.0/24".into(),
    }
}

fn old_default(radio: &RadioSaved, index: usize) -> bool {
    let host = index.min(200);
    radio.gateway == format!("10.42.{host}.1")
        && (radio.prefix == 0 || radio.prefix == 24)
        && radio.dhcp_start == format!("10.42.{host}.10")
        && radio.dhcp_end == format!("10.42.{host}.250")
}

fn saved_lan(saved: &Saved) -> Lan {
    if !saved.gateway.is_empty() {
        return clean_lan(&saved.gateway, if saved.prefix == 0 { 24 } else { saved.prefix }, &saved.dhcp_start, &saved.dhcp_end)
            .unwrap_or_else(|_| default_lan(0));
    }
    for (index, radio) in saved.radios.iter().enumerate() {
        if !radio.gateway.is_empty() && !old_default(radio, index) {
            return resolved_lan(radio, index);
        }
    }
    default_lan(0)
}

fn shared_from_form(form: &ApForm) -> Result<Lan, String> {
    if !form.gateway.trim().is_empty() {
        return clean_lan(&form.gateway, if form.prefix == 0 { 24 } else { form.prefix }, &form.dhcp_start, &form.dhcp_end);
    }
    if let Some(radio) = form.radios.iter().find(|radio| !radio.gateway.trim().is_empty()) {
        return clean_lan(&radio.gateway, if radio.prefix == 0 { 24 } else { radio.prefix }, &radio.dhcp_start, &radio.dhcp_end);
    }
    Ok(default_lan(0))
}

/// 恢复出厂用：热点回到默认名称和默认密码。系统里以前留下的无线配置不再沿用。
/// 只写配置，不动射频；之后由 restore 应用。
pub fn factory(root: &Path) -> Result<(), String> {
    let _busy = lock();
    let hw = crate::hotspot::hardware();
    let Some(radios) = seed_radios_from(&hw, seed_identity(None)) else { return Ok(()) };
    let lan = default_lan(0);
    let mut saved = Saved { egress: cellular_mode(), max_sta: default_max_sta(), acl: deny_mode(), ..Saved::default() };
    saved.radios = radios;
    saved.gateway = lan.gateway;
    saved.prefix = lan.prefix;
    saved.dhcp_start = lan.dhcp_start;
    saved.dhcp_end = lan.dhcp_end;
    store(root, &saved)
}

fn seed_radios(hw: &[crate::hotspot::Hw]) -> Option<Vec<RadioSaved>> {
    seed_radios_from(hw, seed_identity(read_ap().ok()))
}

fn seed_radios_from(hw: &[crate::hotspot::Hw], identity: (String, String, String, u32, bool)) -> Option<Vec<RadioSaved>> {
    if hw.is_empty() {
        return None;
    }
    let (ssid, password, security, channel, hidden) = identity;
    let multiple = hw.len() > 1;
    let lan = default_lan(0);
    let mut radios = Vec::new();
    let mut used = Vec::new();
    for (index, _) in hw.iter().enumerate() {
        let band = default_band(hw, index);
        let mut name = if multiple { with_band_suffix(&ssid, &band) } else { ssid.clone() };
        if used.iter().any(|item| item == &name) {
            name = with_band_suffix(&format!("{name}{}", index + 1), &band);
        }
        used.push(name.clone());
        let channel = if clean_channel(&band, channel).is_ok() { channel } else { 0 };
        radios.push(RadioSaved {
            band,
            enabled: true,
            ssid: name,
            password: password.clone(),
            security: security.clone(),
            channel,
            hidden,
            gateway: lan.gateway.clone(),
            prefix: lan.prefix,
            dhcp_start: lan.dhcp_start.clone(),
            dhcp_end: lan.dhcp_end.clone(),
        });
    }
    Some(radios)
}

fn resolved_lan(radio: &RadioSaved, index: usize) -> Lan {
    if radio.gateway.is_empty() {
        return default_lan(index);
    }
    clean_lan(&radio.gateway, if radio.prefix == 0 { 24 } else { radio.prefix }, &radio.dhcp_start, &radio.dhcp_end).unwrap_or_else(|_| default_lan(index))
}

fn clean_lan(gateway: &str, prefix: u8, start: &str, end: &str) -> Result<Lan, String> {
    if !(8..=30).contains(&prefix) {
        return Err("error.wifi.lan".into());
    }
    let gw = parse_ip(gateway).ok_or_else(|| "error.wifi.lan".to_string())?;
    let start_ip = parse_ip(start.trim()).ok_or_else(|| "error.wifi.lan".to_string())?;
    let end_ip = parse_ip(end.trim()).ok_or_else(|| "error.wifi.lan".to_string())?;
    let net = network(gw, prefix);
    let bcast = broadcast(gw, prefix);
    let inside = |ip: u32| ip > net && ip < bcast && ip != gw;
    if gw == net || gw == bcast || !inside(start_ip) || !inside(end_ip) || start_ip > end_ip {
        return Err("error.wifi.lan".into());
    }
    Ok(Lan {
        gateway: fmt_ip(gw),
        prefix,
        mask: fmt_ip(mask_bits(prefix)),
        dhcp_start: fmt_ip(start_ip),
        dhcp_end: fmt_ip(end_ip),
        cidr: format!("{}/{}", fmt_ip(net), prefix),
    })
}

#[cfg(test)]
fn auto_pool(gateway: &str, prefix: u8) -> Option<(String, String)> {
    let gw = parse_ip(gateway)?;
    if !(8..=30).contains(&prefix) {
        return None;
    }
    let net = network(gw, prefix);
    let bcast = broadcast(gw, prefix);
    if gw == net || gw == bcast {
        return None;
    }
    let first = net.saturating_add(1);
    let last = bcast.saturating_sub(1);
    if first >= last {
        return None;
    }
    let (start, end) = if gw == first {
        (first.saturating_add(1), last)
    } else if gw == last {
        (first, last.saturating_sub(1))
    } else if gw.saturating_add(1) <= last {
        (gw.saturating_add(1), last)
    } else {
        (first, gw.saturating_sub(1))
    };
    if start > end || start == gw || end == gw {
        return None;
    }
    Some((fmt_ip(start), fmt_ip(end)))
}

fn parse_ip(value: &str) -> Option<u32> {
    let parts: Vec<&str> = value.trim().split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let mut out = 0u32;
    for part in parts {
        if part.is_empty() || part.len() > 3 || (part.len() > 1 && part.starts_with('0')) {
            return None;
        }
        let byte = part.parse::<u8>().ok()?;
        out = (out << 8) | u32::from(byte);
    }
    Some(out)
}

fn fmt_ip(value: u32) -> String {
    format!("{}.{}.{}.{}", value >> 24, (value >> 16) & 255, (value >> 8) & 255, value & 255)
}

fn mask_bits(prefix: u8) -> u32 {
    if prefix == 0 { 0 } else { u32::MAX << (32 - prefix) }
}

fn network(ip: u32, prefix: u8) -> u32 {
    ip & mask_bits(prefix)
}

fn broadcast(ip: u32, prefix: u8) -> u32 {
    network(ip, prefix) | !mask_bits(prefix)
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
            current = Some(blank_client(mac));
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            if let Some(client) = current.as_mut() {
                match key {
                    "signal" => client.signal = format!("{value} dBm"),
                    "rx_bytes" => client.rx_bytes = value.parse().unwrap_or(0),
                    "tx_bytes" => client.tx_bytes = value.parse().unwrap_or(0),
                    _ => {}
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

fn radios_enabled(saved: &Saved) -> bool {
    saved.radios.iter().any(|radio| radio.enabled)
}

fn radio_up(hw: &[crate::hotspot::Hw]) -> bool {
    hw.iter().any(|item| crate::hotspot::controls(&item.iface))
}

fn extras_of(saved: &Saved) -> crate::hotspot::Extras {
    let lan = saved_lan(saved);
    crate::hotspot::Extras {
        max_sta: if (1..=32).contains(&saved.max_sta) { saved.max_sta } else { 16 },
        accept: saved.acl == "accept" && !saved.whitelist.is_empty(),
        whitelist: saved.whitelist.clone(),
        reservations: fitting_reservations(saved, &lan),
        dns: saved.dns.clone(),
        ttl: saved.ttl,
    }
}

fn fitting_reservations(saved: &Saved, lan: &Lan) -> Vec<(String, String)> {
    saved.reservations.iter().filter_map(|item| {
        let ip = parse_ip(&item.ip)?;
        if ip_in_lan(&lan.gateway, lan.prefix, ip) {
            Some((item.mac.clone(), fmt_ip(ip)))
        } else {
            None
        }
    }).take(32).collect()
}

fn stop_transmission(root: &Path, saved: &Saved, hw: &[crate::hotspot::Hw]) -> Result<(), String> {
    let mut aps = saved_aps(saved, hw);
    for ap in &mut aps {
        ap.enabled = false;
    }
    let extras = extras_of(saved);
    crate::hotspot::apply(root, &aps, &saved.egress, &saved.blacklist, &extras)
}

fn merge_optional(saved: &mut Saved, form: &ApForm) -> Result<(), String> {
    if let Some(value) = form.max_sta {
        saved.max_sta = clean_max_sta(value)?;
    }
    if let Some(dns) = &form.dns {
        saved.dns = clean_dns(dns)?;
    }
    if let Some(ttl) = form.ttl {
        saved.ttl = clean_ttl(ttl)?;
    }
    if form.schedule_enabled.is_some() || form.schedule_off.is_some() || form.schedule_on.is_some() {
        let enabled = form.schedule_enabled.unwrap_or(saved.schedule_enabled);
        let off = form.schedule_off.clone().unwrap_or_else(|| saved.schedule_off.clone());
        let on = form.schedule_on.clone().unwrap_or_else(|| saved.schedule_on.clone());
        let (enabled, off, on) = clean_schedule(enabled, &off, &on)?;
        saved.schedule_enabled = enabled;
        saved.schedule_off = off;
        saved.schedule_on = on;
    }
    Ok(())
}

fn renamed(radios: &[RadioSaved], ssid: Option<&str>, password: Option<&str>) -> Result<Vec<RadioSaved>, String> {
    if radios.is_empty() {
        return Err("error.wifi.device".into());
    }
    let mut out = radios.to_vec();
    if let Some(name) = ssid {
        let base = clean_ssid(name)?;
        let multiple = out.len() > 1;
        let mut used = Vec::new();
        for (index, radio) in out.iter_mut().enumerate() {
            let mut next = if multiple { with_band_suffix(&base, &radio.band) } else { base.clone() };
            if used.iter().any(|item| item == &next) {
                next = with_band_suffix(&format!("{next}{}", index + 1), &radio.band);
            }
            let next = clean_ssid(&next)?;
            used.push(next.clone());
            radio.ssid = next;
        }
    }
    if let Some(pw) = password {
        let mut next = Vec::new();
        for radio in &out {
            next.push(clean_password(&radio.security, pw)?);
        }
        for (radio, pw) in out.iter_mut().zip(next) {
            radio.password = pw;
        }
    }
    Ok(out)
}

pub(crate) fn hotspot_name(serial: &str) -> Option<String> {
    let serial = serial.trim().trim_start_matches("0x").trim_start_matches("0X");
    if serial.len() < 4 || serial.len() > 16 || !serial.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    clean_ssid(&format!("MF-{}", serial.to_ascii_lowercase())).ok()
}

/// 没有自定义名称时用 MF- 加 9008 芯片号。读不到芯片号时仍用原来的 UFI003。
pub(crate) fn default_ssid() -> String {
    crate::imei::board_serial().and_then(|serial| hotspot_name(&serial)).unwrap_or_else(|| "UFI003".into())
}

pub(crate) fn seed_identity(read: Option<(String, String, String, u32, bool)>) -> (String, String, String, u32, bool) {
    let fallback = default_ssid();
    let (ssid, password, _security, channel, hidden) = read.unwrap_or_else(|| (fallback.clone(), String::new(), "wpa2".into(), 0, false));
    let mut ssid = clean_ssid(ssid.trim()).unwrap_or_else(|_| fallback.clone());
    // 旧镜像和空配置留下的占位名，换成这台机器自己的默认名。
    if ssid == "UFI003" || ssid == "MiFi" {
        ssid = fallback;
    }
    if let Ok(password) = clean_password("wpa2", password.trim()) {
        return (ssid, password, "wpa2".into(), channel, hidden);
    }
    (ssid, DEFAULT_PASSWORD.into(), "wpa2".into(), channel, hidden)
}

fn transmission_quiet(saved: &Saved) -> bool {
    let Some((year, minute)) = local_civil() else { return false };
    quiet_at(saved.schedule_enabled, &saved.schedule_off, &saved.schedule_on, year, minute)
}

pub(crate) fn quiet_at(enabled: bool, off: &str, on: &str, year: i32, minute: u16) -> bool {
    if !enabled || year < 2024 {
        return false;
    }
    let Some(off_min) = parse_hhmm(off) else { return false };
    let Some(on_min) = parse_hhmm(on) else { return false };
    if off_min == on_min {
        return false;
    }
    if off_min < on_min {
        minute >= off_min && minute < on_min
    } else {
        minute >= off_min || minute < on_min
    }
}

pub(crate) fn parse_hhmm(value: &str) -> Option<u16> {
    let value = value.trim();
    let (hour, minute) = value.split_once(':')?;
    if hour.len() != 2 || minute.len() != 2 || !hour.chars().all(|ch| ch.is_ascii_digit()) || !minute.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let hour = hour.parse::<u16>().ok()?;
    let minute = minute.parse::<u16>().ok()?;
    if hour > 23 || minute > 59 {
        return None;
    }
    Some(hour * 60 + minute)
}

fn local_civil() -> Option<(i32, u16)> {
    #[cfg(unix)]
    {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?;
        unsafe {
            let t = now.as_secs() as libc::time_t;
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&t, &mut tm).is_null() {
                return None;
            }
            if tm.tm_hour < 0 || tm.tm_min < 0 {
                return None;
            }
            let year = i32::from(tm.tm_year) + 1900;
            let minute = u16::try_from(tm.tm_hour).ok()?.saturating_mul(60).saturating_add(u16::try_from(tm.tm_min).unwrap_or(0));
            Some((year, minute))
        }
    }
    #[cfg(not(unix))]
    {
        None
    }
}

pub(crate) fn clean_schedule(enabled: bool, off: &str, on: &str) -> Result<(bool, String, String), String> {
    let off = off.trim();
    let on = on.trim();
    if !enabled && off.is_empty() && on.is_empty() {
        return Ok((false, String::new(), String::new()));
    }
    let off_min = parse_hhmm(off).ok_or_else(|| "error.wifi.schedule".to_string())?;
    let on_min = parse_hhmm(on).ok_or_else(|| "error.wifi.schedule".to_string())?;
    if off_min == on_min {
        return Err("error.wifi.schedule".into());
    }
    Ok((enabled, format!("{:02}:{:02}", off_min / 60, off_min % 60), format!("{:02}:{:02}", on_min / 60, on_min % 60)))
}

pub(crate) fn clean_max_sta(value: u32) -> Result<u32, String> {
    if (1..=32).contains(&value) { Ok(value) } else { Err("error.wifi.maxsta".into()) }
}

pub(crate) fn clean_ttl(value: u32) -> Result<u8, String> {
    if value <= 255 { Ok(value as u8) } else { Err("error.wifi.ttl".into()) }
}

pub(crate) fn clean_dns(values: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for value in values {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        let ip = parse_ip(value).ok_or_else(|| "error.wifi.dns".to_string())?;
        let text = fmt_ip(ip);
        if out.iter().any(|item| item == &text) {
            continue;
        }
        if out.len() >= 2 {
            return Err("error.wifi.dns".into());
        }
        out.push(text);
    }
    Ok(out)
}

pub(crate) fn clean_alias(value: &str) -> Result<String, String> {
    let name: String = value.chars().filter(|ch| !ch.is_control()).collect();
    let name = name.trim();
    if name.chars().count() > 32 {
        return Err("error.wifi.alias".into());
    }
    Ok(name.to_string())
}

pub(crate) fn reservation_ok(gateway: &str, prefix: u8, mac: &str, ip: &str, existing: &[(String, String)]) -> Result<(String, String), String> {
    let mac = normalize_mac(mac).ok_or_else(|| "error.wifi.mac".to_string())?;
    if existing.iter().any(|(item, _)| item == &mac) {
        return Err("error.wifi.reserveDup".into());
    }
    if existing.len() >= 32 {
        return Err("error.wifi.reserveFull".into());
    }
    let addr = parse_ip(ip.trim()).ok_or_else(|| "error.wifi.reserve".to_string())?;
    if !ip_in_lan(gateway, prefix, addr) {
        return Err("error.wifi.reserve".into());
    }
    let text = fmt_ip(addr);
    if existing.iter().any(|(_, item)| item == &text) {
        return Err("error.wifi.reserveDup".into());
    }
    Ok((mac, text))
}

pub(crate) fn ip_in_lan(gateway: &str, prefix: u8, addr: u32) -> bool {
    if !(8..=30).contains(&prefix) {
        return false;
    }
    let Some(gw) = parse_ip(gateway) else { return false };
    let net = network(gw, prefix);
    let bcast = broadcast(gw, prefix);
    addr > net && addr < bcast && addr != gw
}

pub(crate) fn escape_wifi_qr(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        if matches!(ch, '\\' | ';' | ',' | ':' | '"') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub(crate) fn wifi_qr(ssid: &str, password: &str, security: &str, hidden: bool) -> String {
    let hidden = if hidden { "true" } else { "false" };
    let ssid = escape_wifi_qr(ssid);
    if security == "open" {
        format!("WIFI:T:nopass;S:{ssid};H:{hidden};;")
    } else {
        format!("WIFI:T:WPA;S:{ssid};P:{};H:{hidden};;", escape_wifi_qr(password))
    }
}

fn push_mac(list: &mut Vec<String>, mac: &str) -> Result<(), String> {
    if list.iter().any(|item| item == mac) {
        return Ok(());
    }
    if list.len() >= 64 {
        return Err("error.wifi.aclFull".into());
    }
    list.push(mac.to_string());
    Ok(())
}

fn sync_acl_runtime(hw: &[crate::hotspot::Hw], saved: &Saved, mac: &str, add: bool, list: &str) {
    let active = if list == "accept" { saved.acl == "accept" } else { saved.acl != "accept" };
    if !active {
        return;
    }
    for item in hw {
        if !crate::hotspot::controls(&item.iface) {
            continue;
        }
        if list == "accept" {
            let _ = crate::hotspot::accept_mac(&item.iface, mac, add);
        } else {
            let _ = crate::hotspot::deny_mac(&item.iface, mac, add);
        }
    }
}

fn dedup_macs(items: Vec<String>, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let Some(mac) = normalize_mac(&item) else { continue };
        if out.iter().any(|item| item == &mac) {
            continue;
        }
        if out.len() >= limit {
            break;
        }
        out.push(mac);
    }
    out
}

fn sanitize_aliases(items: Vec<Alias>) -> Vec<Alias> {
    let mut out = Vec::new();
    for item in items {
        let Some(mac) = normalize_mac(&item.mac) else { continue };
        let Ok(name) = clean_alias(&item.name) else { continue };
        if name.is_empty() || out.iter().any(|item: &Alias| item.mac == mac) {
            continue;
        }
        if out.len() >= 200 {
            break;
        }
        out.push(Alias { mac, name });
    }
    out
}

fn sanitize_reservations(items: Vec<Reservation>) -> Vec<Reservation> {
    let mut out = Vec::new();
    for item in items {
        let Some(mac) = normalize_mac(&item.mac) else { continue };
        let Some(ip) = parse_ip(&item.ip) else { continue };
        let ip = fmt_ip(ip);
        if out.iter().any(|item: &Reservation| item.mac == mac || item.ip == ip) {
            continue;
        }
        if out.len() >= 32 {
            break;
        }
        out.push(Reservation { mac, ip });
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
        assert_eq!(clean_channel("2.4", 0).unwrap(), 0);
        assert!(clean_channel("2.4", 14).is_err());
        assert_eq!(clean_channel("5", 36).unwrap(), 36);
        assert!(clean_channel("5", 7).is_err());
        assert_eq!(clean_egress("cellular").unwrap(), "cellular");
        assert!(clean_egress("lan").is_err());
        assert_eq!(with_band_suffix("UFI003", "2.4"), "UFI003_2.4G");
        assert_eq!(with_band_suffix("UFI003_5G", "5"), "UFI003_5G");
        assert_eq!(hotspot_name("118b6a07").as_deref(), Some("MF-118b6a07"));
        assert_eq!(hotspot_name("0x118B6A07").as_deref(), Some("MF-118b6a07"));
        assert!(hotspot_name("zz").is_none());
        let hw = vec![
            crate::hotspot::Hw { iface: "wlan0".into(), bands: vec!["2.4".into()] },
            crate::hotspot::Hw { iface: "wlan1".into(), bands: vec!["5".into()] },
        ];
        let radios = seed_radios_from(&hw, (hotspot_name("118b6a07").unwrap(), DEFAULT_PASSWORD.into(), "wpa2".into(), 0, false)).unwrap();
        assert_eq!(radios[0].ssid, "MF-118b6a07_2.4G");
        assert_eq!(radios[1].ssid, "MF-118b6a07_5G");
        assert_eq!(radios[0].password, DEFAULT_PASSWORD);
        assert_eq!(radios[1].password, DEFAULT_PASSWORD);
        assert_eq!(auto_pool("192.168.0.1", 24), Some(("192.168.0.2".into(), "192.168.0.254".into())));
        assert_eq!(default_lan(0).gateway, "192.168.8.1");
        assert_eq!(default_lan(1).dhcp_start, "192.168.8.2");
        assert_eq!(default_lan(1).dhcp_end, "192.168.8.254");
        assert!(clean_lan("192.168.0.1", 24, "192.168.0.2", "192.168.0.255").is_err());
        assert!(clean_lan("192.168.0.1", 24, "192.168.0.2", "192.168.0.254").is_ok());
        let stations = parse_stations("AA:BB:CC:DD:EE:FF\nsignal=-40\nrx_bytes=1000\ntx_bytes=2000\n");
        assert_eq!(stations[0].rx_bytes, 1000);
        assert_eq!(stations[0].tx_bytes, 2000);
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

    #[test]
    fn default_password_when_none_is_saved() {
        let (ssid, password, security, channel, hidden) = seed_identity(None);
        assert_eq!(ssid, "UFI003");
        assert_eq!(password, DEFAULT_PASSWORD);
        assert_eq!(security, "wpa2");
        assert_eq!(channel, 0);
        assert!(!hidden);
        let short = seed_identity(Some(("Home".into(), "short".into(), "wpa2".into(), 11, false)));
        assert_eq!(short.0, "Home");
        assert_eq!(short.1, DEFAULT_PASSWORD);
        assert_eq!(short.2, "wpa2");
        assert_eq!(short.3, 11);
        let kept = seed_identity(Some(("Home".into(), "legacy-pass".into(), "wpa2".into(), 6, true)));
        assert_eq!(kept.1, "legacy-pass");
        assert_eq!(kept.2, "wpa2");
        assert!(kept.4);
        let open = seed_identity(Some(("Cafe".into(), String::new(), "open".into(), 0, false)));
        assert_eq!(open.1, DEFAULT_PASSWORD);
        assert_eq!(open.2, "wpa2");
        let saved: Saved = serde_json::from_str(r#"{"egress":"auto"}"#).unwrap();
        assert_eq!(saved.max_sta, 16);
        assert!(saved.dns.is_empty());
        assert_eq!(saved.ttl, 0);
        assert!(!saved.schedule_enabled);
        assert_eq!(saved.acl, "deny");
        let form: ApForm = serde_json::from_str(r#"{"ssid":"A","enabled":true}"#).unwrap();
        assert!(form.max_sta.is_none());
        assert!(form.dns.is_none());
        assert!(form.ttl.is_none());
        assert!(form.schedule_enabled.is_none());
        let mut kept_saved = Saved { max_sta: 8, ttl: 64, dns: vec!["8.8.8.8".into()], schedule_enabled: true, schedule_off: "01:00".into(), schedule_on: "06:00".into(), ..Saved::default() };
        merge_optional(&mut kept_saved, &form).unwrap();
        assert_eq!(kept_saved.max_sta, 8);
        assert_eq!(kept_saved.ttl, 64);
        assert_eq!(kept_saved.dns, vec!["8.8.8.8".to_string()]);
        assert!(kept_saved.schedule_enabled);
    }

    #[test]
    fn quiet_hours_cross_midnight_and_unsynced_clock() {
        assert!(quiet_at(true, "23:00", "07:00", 2024, 23 * 60));
        assert!(quiet_at(true, "23:00", "07:00", 2026, 2 * 60));
        assert!(!quiet_at(true, "23:00", "07:00", 2026, 7 * 60));
        assert!(!quiet_at(true, "23:00", "07:00", 2026, 12 * 60));
        assert!(quiet_at(true, "01:00", "06:00", 2024, 60));
        assert!(!quiet_at(true, "01:00", "06:00", 2024, 6 * 60));
        assert!(!quiet_at(true, "23:00", "07:00", 2023, 23 * 60));
        assert!(!quiet_at(false, "01:00", "06:00", 2026, 120));
        assert!(clean_schedule(true, "01:00", "01:00").is_err());
        assert!(clean_schedule(true, "25:00", "06:00").is_err());
        assert_eq!(clean_schedule(false, "", "").unwrap(), (false, String::new(), String::new()));
        assert_eq!(clean_schedule(true, "1:00", "6:00").is_err(), true);
    }

    #[test]
    fn reservations_dns_ttl_and_station_limit() {
        assert_eq!(reservation_ok("192.168.8.1", 24, "aa:bb:cc:dd:ee:ff", "192.168.8.20", &[]).unwrap(), ("AA:BB:CC:DD:EE:FF".into(), "192.168.8.20".into()));
        assert!(reservation_ok("192.168.8.1", 24, "aa:bb:cc:dd:ee:ff", "192.168.8.1", &[]).is_err());
        assert!(reservation_ok("192.168.8.1", 24, "aa:bb:cc:dd:ee:ff", "192.168.8.0", &[]).is_err());
        assert!(reservation_ok("192.168.8.1", 24, "aa:bb:cc:dd:ee:ff", "192.168.8.255", &[]).is_err());
        assert!(reservation_ok("192.168.8.1", 24, "aa:bb:cc:dd:ee:ff", "10.0.0.2", &[]).is_err());
        let existing = vec![("AA:BB:CC:DD:EE:FF".into(), "192.168.8.20".into())];
        assert!(reservation_ok("192.168.8.1", 24, "aa:bb:cc:dd:ee:ff", "192.168.8.21", &existing).is_err());
        assert!(reservation_ok("192.168.8.1", 24, "11:22:33:44:55:66", "192.168.8.20", &existing).is_err());
        let full: Vec<(String, String)> = (1..=32).map(|n| (format!("02:00:00:00:00:{n:02X}"), format!("192.168.8.{n}"))).collect();
        assert_eq!(reservation_ok("192.168.8.1", 24, "aa:bb:cc:dd:ee:10", "192.168.8.40", &full).unwrap_err(), "error.wifi.reserveFull");
        assert_eq!(clean_dns(&["8.8.8.8".into(), "".into(), "1.1.1.1".into()]).unwrap(), vec!["8.8.8.8".to_string(), "1.1.1.1".to_string()]);
        assert!(clean_dns(&["8.8.8.8".into(), "1.1.1.1".into(), "9.9.9.9".into()]).is_err());
        assert!(clean_dns(&["bad".into()]).is_err());
        assert_eq!(clean_dns(&[String::new()]).unwrap(), Vec::<String>::new());
        assert_eq!(clean_ttl(0).unwrap(), 0);
        assert_eq!(clean_ttl(64).unwrap(), 64);
        assert!(clean_ttl(256).is_err());
        assert_eq!(clean_max_sta(16).unwrap(), 16);
        assert!(clean_max_sta(0).is_err());
        assert!(clean_max_sta(33).is_err());
        assert_eq!(clean_alias("  客厅\n手机  ").unwrap(), "客厅手机");
        assert!(clean_alias(&"名".repeat(33)).is_err());
        let saved = Saved {
            gateway: "192.168.8.1".into(),
            prefix: 24,
            reservations: vec![
                Reservation { mac: "AA:BB:CC:DD:EE:FF".into(), ip: "192.168.8.20".into() },
                Reservation { mac: "11:22:33:44:55:66".into(), ip: "10.0.0.8".into() },
            ],
            ..Saved::default()
        };
        let lan = saved_lan(&saved);
        assert_eq!(fitting_reservations(&saved, &lan), vec![("AA:BB:CC:DD:EE:FF".into(), "192.168.8.20".into())]);
    }

    #[test]
    fn rate_limits_become_firewall_rules() {
        assert_eq!(rate_table("wlan0"), "mifipanel_rate_wlan0");
        assert_eq!(rate_table("wlan-5g.1"), "mifipanel_rate_wlan_5g_1");
        let rules = vec![("192.168.8.50".to_string(), 512, 0), ("192.168.8.51".to_string(), 0, 20), ("bad; drop".to_string(), 9, 9)];
        let script = rate_script("mifipanel_rate_wlan0", &rules);
        assert!(script.starts_with("table ip mifipanel_rate_wlan0 {"));
        assert!(script.contains("type filter hook forward priority 10; policy accept;"));
        assert!(script.contains("ip daddr 192.168.8.50 limit rate over 512 kbytes/second burst 256 kbytes drop"));
        assert!(!script.contains("ip saddr 192.168.8.50"));
        // 速率很低时突发量不低于 32 KB。
        assert!(script.contains("ip saddr 192.168.8.51 limit rate over 20 kbytes/second burst 32 kbytes drop"));
        assert!(!script.contains("bad"));
    }

    #[test]
    fn qr_text_escapes_reserved_characters() {
        assert_eq!(wifi_qr(r#"a;b"#, r#"p:q"#, "wpa2", false), r#"WIFI:T:WPA;S:a\;b;P:p\:q;H:false;;"#);
        assert_eq!(wifi_qr(r#"net\work"#, r#"a,b"c"#, "wpa2", true), r#"WIFI:T:WPA;S:net\\work;P:a\,b\"c;H:true;;"#);
        assert_eq!(wifi_qr("Open", "secret", "open", false), "WIFI:T:nopass;S:Open;H:false;;");
    }

    #[test]
    fn rename_only_changes_name_and_password() {
        let radios = vec![sample_radio("2.4", "Old", "password1", 6, true), sample_radio("5", "Old_5G", "password1", 36, false)];
        let next = renamed(&radios, Some("Cafe"), Some("newpass99")).unwrap();
        assert_eq!(next[0].ssid, "Cafe_2.4G");
        assert_eq!(next[1].ssid, "Cafe_5G");
        assert_eq!(next[0].password, "newpass99");
        assert_eq!(next[1].password, "newpass99");
        assert_eq!(next[0].channel, 6);
        assert!(next[0].hidden);
        assert_eq!(next[1].channel, 36);
        assert!(!next[1].hidden);
        assert_eq!(next[0].security, "wpa2");
        let same = renamed(&radios, None, None).unwrap();
        assert_eq!(same[0].ssid, "Old");
        assert_eq!(same[0].password, "password1");
        assert!(renamed(&radios, Some("-bad"), None).is_err());
        assert!(renamed(&radios, None, Some("short")).is_err());
        let one = renamed(&[sample_radio("2.4", "Old", "password1", 0, false)], Some("Solo"), None).unwrap();
        assert_eq!(one[0].ssid, "Solo");
    }

    fn sample_radio(band: &str, ssid: &str, password: &str, channel: u32, hidden: bool) -> RadioSaved {
        RadioSaved {
            band: band.into(),
            enabled: true,
            ssid: ssid.into(),
            password: password.into(),
            security: "wpa2".into(),
            channel,
            hidden,
            gateway: "192.168.8.1".into(),
            prefix: 24,
            dhcp_start: "192.168.8.2".into(),
            dhcp_end: "192.168.8.254".into(),
        }
    }
}
