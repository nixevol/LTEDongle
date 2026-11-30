//! 没插 SIM 时 ModemManager 不会留下可用的调制解调器，锁频改走 QMI。
//! 读写的是 NAS Set/Get System Selection Preference（0x0033 / 0x0034）。

#[cfg(target_os = "linux")]
use std::process::Command;

use crate::mmcli::BandStatus;

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn status() -> Result<BandStatus, String> {
    #[cfg(target_os = "linux")]
    {
        status_linux()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("error.band.device".into())
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn apply(requested: &[String]) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        apply_linux(requested)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = requested;
        Err("error.band.device".into())
    }
}

#[cfg(target_os = "linux")]
fn status_linux() -> Result<BandStatus, String> {
    let node = qmi_node()?;
    let caps = qmicli(&node, "--dms-get-band-capabilities")?;
    let supported = ids_from_text(&caps, "Bands", "LTE bands");
    if supported.is_empty() {
        return Err("error.band.empty".into());
    }
    let current = match Nas::open(&node).and_then(|mut nas| nas.get()) {
        Ok(pref) => current_from_masks(&supported, pref.band, pref.lte),
        Err(err) => {
            eprintln!("qmi band read failed, using qmicli text: {err}");
            let text = qmicli(&node, "--nas-get-system-selection-preference").unwrap_or_default();
            let allowed = ids_from_text(&text, "Band preference", "LTE band preference");
            supported.iter().filter(|id| allowed.iter().any(|item| item == *id)).cloned().collect()
        }
    };
    Ok(BandStatus { supported, current, ready: true })
}

#[cfg(target_os = "linux")]
fn apply_linux(requested: &[String]) -> Result<(), String> {
    if requested.is_empty() {
        return Err("error.band.none".into());
    }
    let node = qmi_node()?;
    let caps = qmicli(&node, "--dms-get-band-capabilities")?;
    let supported = ids_from_text(&caps, "Bands", "LTE bands");
    if supported.is_empty() {
        return Err("error.band.empty".into());
    }
    if requested.iter().any(|id| !supported.iter().any(|item| item == id)) {
        return Err("error.band.unknown".into());
    }
    let (req_band, req_lte) = masks_for(requested)?;
    let (sup_band, sup_lte) = masks_for(&supported)?;
    ensure_online(&node);
    let mut nas = Nas::open(&node)?;
    let current = nas.get()?;
    let band = choose_mask(current.band, req_band, sup_band != 0, family_all(&supported, requested, false));
    let lte = choose_mask(current.lte, req_lte, sup_lte != 0, family_all(&supported, requested, true));
    if band == current.band && lte == current.lte {
        return Ok(());
    }
    eprintln!("qmi band set band={band:#x} lte={lte:#x}");
    nas.set(current.mode, band, lte)?;
    if applied(&mut nas, sup_band, sup_lte, req_band, req_lte) {
        return Ok(());
    }
    eprintln!("qmi band readback mismatch after set band={band:#x} lte={lte:#x}");
    let _ = nas.set(current.mode, current.band, current.lte);
    let _ = applied(&mut nas, current.band, current.lte, current.band, current.lte);
    Err("error.band.write".into())
}

#[cfg(target_os = "linux")]
fn ensure_online(node: &str) {
    let Ok(text) = qmicli(node, "--dms-get-operating-mode") else { return };
    if text.to_ascii_lowercase().contains("shutting-down") {
        eprintln!("qmi band modem is shutting down, setting it online");
        let _ = qmicli(node, "--dms-set-operating-mode=online");
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
}

#[cfg(target_os = "linux")]
fn applied(nas: &mut Nas, supported_band: u64, supported_lte: u64, requested_band: u64, requested_lte: u64) -> bool {
    for attempt in 0..8 {
        if let Ok(got) = nas.get() {
            if readback_ok(supported_band, supported_lte, requested_band, requested_lte, got.band, got.lte) {
                return true;
            }
            if attempt == 7 {
                eprintln!("qmi band still band={:#x} lte={:#x}", got.band, got.lte);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    false
}

#[cfg(target_os = "linux")]
fn qmi_node() -> Result<String, String> {
    let preferred = "/dev/wwan0qmi0";
    if std::path::Path::new(preferred).exists() {
        return Ok(preferred.into());
    }
    let mut found = Vec::new();
    for entry in std::fs::read_dir("/dev").map_err(|_| "error.band.modem".to_string())?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.contains("qmi") {
            found.push(format!("/dev/{name}"));
        }
    }
    found.sort();
    found.into_iter().next().ok_or_else(|| "error.band.modem".into())
}

#[cfg(target_os = "linux")]
fn qmicli(node: &str, action: &str) -> Result<String, String> {
    let out = Command::new("qmicli")
        .args(["-d", node, "--device-open-proxy", action])
        .output()
        .map_err(|_| "error.band.modem".to_string())?;
    let text = strip_ansi(&format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)));
    if out.status.success() && !text.to_ascii_lowercase().contains("error:") {
        Ok(text)
    } else {
        eprintln!("qmicli {action} failed: {}", text.trim());
        Err("error.band.modem".into())
    }
}

#[cfg(target_os = "linux")]
struct Pref {
    mode: Option<u16>,
    band: u64,
    lte: u64,
}

#[cfg(target_os = "linux")]
struct Nas {
    stream: std::os::unix::net::UnixStream,
    cid: u8,
    txn: u16,
}

#[cfg(target_os = "linux")]
impl Nas {
    fn open(node: &str) -> Result<Self, String> {
        let mut nas = Nas { stream: connect_proxy()?, cid: 0, txn: 0 };
        let opened = nas.transact(0, 0, 0xFF00, &tlv(0x01, node.as_bytes()))?;
        if opened.iter().any(|(kind, _)| *kind == 0x02) {
            check_result(&opened)?;
        }
        let allocated = nas.transact(0, 0, 0x0022, &tlv(0x01, &[0x03]))?;
        if let Some((_, value)) = allocated.iter().find(|(kind, value)| *kind == 0x01 && value.len() >= 2 && value[0] == 0x03) {
            nas.cid = value[1];
        }
        check_result(&allocated)?;
        if nas.cid == 0 {
            return Err("error.band.write".into());
        }
        Ok(nas)
    }

    fn get(&mut self) -> Result<Pref, String> {
        let tlvs = self.transact(0x03, self.cid, 0x0034, &[])?;
        check_result(&tlvs)?;
        Ok(Pref {
            mode: tlv_u16(&tlvs, 0x11),
            band: tlv_u64(&tlvs, 0x12).ok_or("error.band.write")?,
            lte: tlv_u64(&tlvs, 0x15).ok_or("error.band.write")?,
        })
    }

    fn set(&mut self, mode: Option<u16>, band: u64, lte: u64) -> Result<(), String> {
        let mut body = Vec::new();
        if let Some(mode) = mode {
            body.extend(tlv(0x11, &mode.to_le_bytes()));
        }
        body.extend(tlv(0x12, &band.to_le_bytes()));
        body.extend(tlv(0x15, &lte.to_le_bytes()));
        body.extend(tlv(0x17, &[0x01]));
        let tlvs = self.transact(0x03, self.cid, 0x0033, &body)?;
        if check_result(&tlvs).is_ok() {
            return Ok(());
        }
        body.truncate(body.len() - 4);
        let tlvs = self.transact(0x03, self.cid, 0x0033, &body)?;
        check_result(&tlvs)
    }

    fn transact(&mut self, service: u8, client: u8, msg: u16, tlvs: &[u8]) -> Result<Vec<(u8, Vec<u8>)>, String> {
        use std::io::Write;
        self.txn = self.txn.wrapping_add(1).max(1);
        let txn = self.txn;
        let packet = qmux(service, client, msg, txn, tlvs);
        self.stream.write_all(&packet).map_err(|err| -> String {
            eprintln!("qmi band write: {err}");
            "error.band.write".into()
        })?;
        for _ in 0..8 {
            let raw = read_qmux(&mut self.stream)?;
            let Some(frame) = decode(&raw) else { continue };
            if frame.service == service && frame.client == client && frame.txn == txn && frame.id == msg {
                return Ok(frame.tlvs);
            }
        }
        Err("error.band.write".into())
    }
}

#[cfg(target_os = "linux")]
impl Drop for Nas {
    fn drop(&mut self) {
        if self.cid == 0 {
            return;
        }
        let cid = self.cid;
        self.cid = 0;
        let _ = self.transact(0, 0, 0x0023, &tlv(0x01, &[0x03, cid]));
    }
}

#[cfg(target_os = "linux")]
fn connect_proxy() -> Result<std::os::unix::net::UnixStream, String> {
    use std::os::unix::io::FromRawFd;
    unsafe {
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            eprintln!("qmi proxy socket failed");
            return Err("error.band.write".into());
        }
        let mut addr: libc::sockaddr_un = std::mem::zeroed();
        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        let name = b"\0qmi-proxy";
        for (index, byte) in name.iter().enumerate() {
            addr.sun_path[index] = *byte as libc::c_char;
        }
        let len = std::mem::size_of::<libc::sa_family_t>() + name.len();
        if libc::connect(fd, &addr as *const libc::sockaddr_un as *const libc::sockaddr, len as libc::socklen_t) < 0 {
            let err = std::io::Error::last_os_error();
            libc::close(fd);
            eprintln!("qmi proxy connect: {err}");
            return Err("error.band.write".into());
        }
        let stream = std::os::unix::net::UnixStream::from_raw_fd(fd);
        let timeout = std::time::Duration::from_secs(4);
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
        Ok(stream)
    }
}

#[cfg(target_os = "linux")]
fn read_qmux(stream: &mut std::os::unix::net::UnixStream) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut head = [0u8; 3];
    stream.read_exact(&mut head).map_err(|err| -> String {
        eprintln!("qmi band read: {err}");
        "error.band.write".into()
    })?;
    if head[0] != 0x01 {
        eprintln!("qmi band marker {:#x}", head[0]);
        return Err("error.band.write".into());
    }
    let len = u16::from_le_bytes([head[1], head[2]]) as usize;
    if !(2..=2048).contains(&len) {
        return Err("error.band.write".into());
    }
    let mut body = vec![0u8; len - 2];
    stream.read_exact(&mut body).map_err(|err| -> String {
        eprintln!("qmi band body: {err}");
        "error.band.write".into()
    })?;
    let mut raw = Vec::with_capacity(1 + len);
    raw.extend(head);
    raw.extend(body);
    Ok(raw)
}

#[cfg(target_os = "linux")]
fn check_result(tlvs: &[(u8, Vec<u8>)]) -> Result<(), String> {
    let Some((_, value)) = tlvs.iter().find(|(kind, _)| *kind == 0x02) else {
        eprintln!("qmi band response has no result");
        return Err("error.band.write".into());
    };
    if value.len() < 4 {
        return Err("error.band.write".into());
    }
    let status = u16::from_le_bytes([value[0], value[1]]);
    let code = u16::from_le_bytes([value[2], value[3]]);
    if status == 0 {
        Ok(())
    } else {
        eprintln!("qmi band result status={status:#x} code={code:#x}");
        Err("error.band.write".into())
    }
}

#[cfg(target_os = "linux")]
fn tlv_u16(tlvs: &[(u8, Vec<u8>)], id: u8) -> Option<u16> {
    let (_, value) = tlvs.iter().find(|(kind, value)| *kind == id && value.len() >= 2)?;
    Some(u16::from_le_bytes([value[0], value[1]]))
}

#[cfg(target_os = "linux")]
fn tlv_u64(tlvs: &[(u8, Vec<u8>)], id: u8) -> Option<u64> {
    let (_, value) = tlvs.iter().find(|(kind, value)| *kind == id && value.len() >= 8)?;
    Some(u64::from_le_bytes(value[..8].try_into().ok()?))
}

struct Frame {
    service: u8,
    client: u8,
    txn: u16,
    id: u16,
    tlvs: Vec<(u8, Vec<u8>)>,
}

fn qmux(service: u8, client: u8, msg: u16, txn: u16, tlvs: &[u8]) -> Vec<u8> {
    let mut sdu = Vec::with_capacity(7 + tlvs.len());
    sdu.push(0x00);
    if service == 0 {
        sdu.push(txn as u8);
    } else {
        sdu.extend_from_slice(&txn.to_le_bytes());
    }
    sdu.extend_from_slice(&msg.to_le_bytes());
    sdu.extend_from_slice(&(tlvs.len() as u16).to_le_bytes());
    sdu.extend_from_slice(tlvs);
    let len = (2 + 3 + sdu.len()) as u16;
    let mut packet = Vec::with_capacity(1 + len as usize);
    packet.push(0x01);
    packet.extend_from_slice(&len.to_le_bytes());
    packet.push(0x00);
    packet.push(service);
    packet.push(client);
    packet.extend(sdu);
    packet
}

fn tlv(id: u8, value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(3 + value.len());
    out.push(id);
    out.extend_from_slice(&(value.len() as u16).to_le_bytes());
    out.extend_from_slice(value);
    out
}

fn decode(raw: &[u8]) -> Option<Frame> {
    if raw.len() < 7 || raw[0] != 0x01 {
        return None;
    }
    let service = raw[4];
    let client = raw[5];
    let sdu = &raw[6..];
    let (txn, id, at, tlv_len) = if service == 0 {
        if sdu.len() < 6 {
            return None;
        }
        (sdu[1] as u16, u16::from_le_bytes([sdu[2], sdu[3]]), 6, u16::from_le_bytes([sdu[4], sdu[5]]) as usize)
    } else {
        if sdu.len() < 7 {
            return None;
        }
        (u16::from_le_bytes([sdu[1], sdu[2]]), u16::from_le_bytes([sdu[3], sdu[4]]), 7, u16::from_le_bytes([sdu[5], sdu[6]]) as usize)
    };
    if sdu.len() < at + tlv_len {
        return None;
    }
    Some(Frame { service, client, txn, id, tlvs: parse_tlvs(&sdu[at..at + tlv_len]) })
}

fn parse_tlvs(mut data: &[u8]) -> Vec<(u8, Vec<u8>)> {
    let mut tlvs = Vec::new();
    while data.len() >= 3 {
        let id = data[0];
        let len = u16::from_le_bytes([data[1], data[2]]) as usize;
        if data.len() < 3 + len {
            break;
        }
        tlvs.push((id, data[3..3 + len].to_vec()));
        data = &data[3 + len..];
    }
    tlvs
}

fn ids_from_text(text: &str, bands_label: &str, lte_label: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut numbers: Vec<u16> = quoted_list(text, lte_label).iter().filter_map(|item| item.parse().ok()).filter(|band| lte_bit(*band).is_some()).collect();
    numbers.sort_unstable();
    numbers.dedup();
    for band in numbers {
        ids.push(format!("eutran-{band}"));
    }
    for name in quoted_list(text, bands_label) {
        if let Some(id) = band_id(&name) {
            if !ids.iter().any(|item| item == id) {
                ids.push(id.to_string());
            }
        }
    }
    ids
}

fn quoted_list(text: &str, label: &str) -> Vec<String> {
    for line in text.lines() {
        let line = strip_ansi(line);
        let line = line.trim();
        let Some(rest) = line.strip_prefix(label) else { continue };
        let rest = rest.trim().trim_start_matches(':').trim().trim_matches('\'').trim();
        if rest.is_empty() {
            return Vec::new();
        }
        return rest.split(',').map(|item| item.trim().to_string()).filter(|item| !item.is_empty()).collect();
    }
    Vec::new()
}

fn band_id(name: &str) -> Option<&'static str> {
    match name {
        "gsm-dcs-1800" => Some("dcs"),
        "gsm-900-extended" => Some("egsm"),
        "gsm-850" => Some("g850"),
        "gsm-pcs-1900" => Some("pcs"),
        "wcdma-2100" => Some("utran-1"),
        "wcdma-850-us" => Some("utran-5"),
        "wcdma-900" => Some("utran-8"),
        _ => None,
    }
}

fn lte_bit(band: u16) -> Option<u32> {
    match band {
        1..=14 | 17..=21 | 24..=43 => Some(u32::from(band - 1)),
        _ => None,
    }
}

fn legacy_bit(id: &str) -> Option<u32> {
    Some(match id {
        "dcs" => 7,
        "egsm" => 8,
        "g850" => 19,
        "pcs" => 21,
        "utran-1" => 22,
        "utran-5" => 26,
        "utran-8" => 49,
        _ => return None,
    })
}

fn masks_for(ids: &[String]) -> Result<(u64, u64), String> {
    let mut band = 0u64;
    let mut lte = 0u64;
    if ids.is_empty() {
        return Err("error.band.none".into());
    }
    for id in ids {
        if let Some(bit) = legacy_bit(id) {
            band |= 1u64 << bit;
        } else if let Some(number) = id.strip_prefix("eutran-").and_then(|text| text.parse::<u16>().ok()) {
            let bit = lte_bit(number).ok_or("error.band.unknown")?;
            lte |= 1u64 << bit;
        } else {
            return Err("error.band.unknown".into());
        }
    }
    if band == 0 && lte == 0 {
        return Err("error.band.none".into());
    }
    Ok((band, lte))
}

fn current_from_masks(supported: &[String], band: u64, lte: u64) -> Vec<String> {
    supported.iter().filter(|id| bit_set(id, band, lte)).cloned().collect()
}

fn bit_set(id: &str, band: u64, lte: u64) -> bool {
    if let Some(bit) = legacy_bit(id) {
        band & (1u64 << bit) != 0
    } else if let Some(number) = id.strip_prefix("eutran-").and_then(|text| text.parse().ok()) {
        lte_bit(number).is_some_and(|bit| lte & (1u64 << bit) != 0)
    } else {
        false
    }
}

fn family_all(supported: &[String], requested: &[String], lte: bool) -> bool {
    let mut any = false;
    for id in supported {
        if id.starts_with("eutran-") != lte {
            continue;
        }
        any = true;
        if !requested.iter().any(|item| item == id) {
            return false;
        }
    }
    any
}

fn choose_mask(current: u64, requested: u64, family_present: bool, selected_all: bool) -> u64 {
    if !family_present {
        return current;
    }
    if selected_all && requested != 0 && current & requested == requested {
        current
    } else {
        requested
    }
}

fn readback_ok(supported_band: u64, supported_lte: u64, requested_band: u64, requested_lte: u64, got_band: u64, got_lte: u64) -> bool {
    if got_band & requested_band != requested_band || got_lte & requested_lte != requested_lte {
        return false;
    }
    if requested_band != supported_band && got_band & supported_band != requested_band {
        return false;
    }
    if requested_lte != supported_lte && got_lte & supported_lte != requested_lte {
        return false;
    }
    true
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            while let Some(next) = chars.next() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nas_get_packet_matches_proxy_layout() {
        let packet = qmux(0x03, 0x02, 0x0034, 1, &[]);
        assert_eq!(packet, vec![0x01, 0x0C, 0x00, 0x00, 0x03, 0x02, 0x00, 0x01, 0x00, 0x34, 0x00, 0x00, 0x00]);
    }

    #[test]
    fn proxy_open_packet_carries_device_path() {
        let path = b"/dev/wwan0qmi0";
        let packet = qmux(0, 0, 0xFF00, 1, &tlv(0x01, path));
        assert_eq!(&packet[..15], &[0x01, 0x1C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0xFF, 0x11, 0x00, 0x01, 0x0E, 0x00]);
        assert_eq!(&packet[15..], path);
    }

    #[test]
    fn hardware_lte_bits_fit_the_unlocked_mask() {
        let lte = u64::from_le_bytes([0xFF, 0x3F, 0xDF, 0x5B, 0xFF, 0x07, 0x00, 0x00]);
        let ids = ["eutran-1", "eutran-3", "eutran-5", "eutran-8"].map(|id| id.to_string());
        let (_, requested) = masks_for(&ids).unwrap();
        assert_eq!(requested, 0x95);
        assert_eq!(lte & requested, requested);
        assert_eq!(lte_bit(15), None);
        assert_eq!(lte_bit(22), None);
        assert_eq!(lte_bit(24), Some(23));
        assert_eq!(lte_bit(43), Some(42));
        assert_eq!(1u64 << 49, 562949953421312);
    }

    #[test]
    fn selecting_every_supported_band_keeps_a_wider_mask() {
        let wide = u64::from_le_bytes([0xFF, 0x3F, 0xDF, 0x5B, 0xFF, 0x07, 0x00, 0x00]);
        let supported = ["eutran-1", "eutran-3", "eutran-5", "eutran-8", "dcs"].map(|id| id.to_string());
        let all = supported.clone();
        assert!(family_all(&supported, &all, true));
        assert!(!family_all(&supported, &["eutran-1".to_string()], true));
        assert_eq!(choose_mask(wide, 0x95, true, true), wide);
        assert_eq!(choose_mask(0x01, 0x95, true, true), 0x95);
        assert_eq!(choose_mask(wide, 0x01, true, false), 0x01);
        assert_eq!(current_from_masks(&supported[..4], 0, 0x01), vec!["eutran-1".to_string()]);
    }

    #[test]
    fn capability_text_becomes_dialog_ids() {
        let text = "\tBands: 'gsm-dcs-1800, gsm-900-extended, gsm-850, gsm-pcs-1900, wcdma-2100, wcdma-850-us, wcdma-900'\n\tLTE bands: '1, 3, 5, 8'\n";
        assert_eq!(
            ids_from_text(text, "Bands", "LTE bands"),
            vec!["eutran-1", "eutran-3", "eutran-5", "eutran-8", "dcs", "egsm", "g850", "pcs", "utran-1", "utran-5", "utran-8"]
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn readback_accepts_a_wide_mask_only_when_everything_was_requested() {
        assert!(readback_ok(0x95, 0x95, 0x95, 0x95, 0xFF, 0xFF));
        assert!(readback_ok(0x95, 0x95, 0x01, 0x01, 0x01, 0x01));
        assert!(!readback_ok(0x95, 0x95, 0x01, 0x01, 0x95, 0x95));
    }

    #[test]
    fn response_frame_roundtrip() {
        let body = tlv(0x02, &[0x00, 0x00, 0x00, 0x00]);
        let packet = qmux(0x03, 0x02, 0x0033, 4, &body);
        let frame = decode(&packet).unwrap();
        assert_eq!(frame.service, 0x03);
        assert_eq!(frame.client, 0x02);
        assert_eq!(frame.txn, 4);
        assert_eq!(frame.id, 0x0033);
        assert_eq!(frame.tlvs, vec![(0x02, vec![0, 0, 0, 0])]);
    }
}
