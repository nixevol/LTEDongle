use std::process::Command;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Sms {
    pub sid: String,
    pub state: String,
    pub tel: String,
    pub text: String,
    pub timestamp: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModemView {
    pub state: String,
    pub reason: String,
}

pub fn list_sms(modem: u32) -> Result<Vec<(String, String)>, String> {
    let text = run(&["-m".into(), modem.to_string(), "--messaging-list-sms".into()])?;
    Ok(parse_list(&text))
}

pub fn read_sms(modem: u32, sid: &str) -> Result<Sms, String> {
    require_id(sid)?;
    let text = run(&["-m".into(), modem.to_string(), "-s".into(), sid.into()])?;
    Ok(parse_detail(sid, &text))
}

pub fn create_sms(modem: u32, tel: &str, text: &str) -> Result<String, String> {
    let tel = clean_number(tel)?;
    let text = clean_text(text)?;
    let spec = format!("text='{text}',number='{tel}'");
    let out = run(&[
        "-m".into(),
        modem.to_string(),
        format!("--messaging-create-sms={spec}"),
    ])?;
    created_id(&out).ok_or_else(|| trim_msg(&out))
}

pub fn send_sms(sid: &str) -> Result<(), String> {
    require_id(sid)?;
    let out = run(&["-s".into(), sid.into(), "--send".into()])?;
    let low = out.to_ascii_lowercase();
    if low.contains("successfully sent") {
        Ok(())
    } else {
        Err(trim_msg(&out))
    }
}

pub fn delete_sms(modem: u32, sid: &str) -> Result<(), String> {
    require_id(sid)?;
    let out = run(&[
        "-m".into(),
        modem.to_string(),
        format!("--messaging-delete-sms={sid}"),
    ])?;
    let low = out.to_ascii_lowercase();
    if low.contains("successfully deleted") {
        Ok(())
    } else {
        Err(trim_msg(&out))
    }
}

#[allow(dead_code)]
pub fn modem_view(modem: u32) -> Result<ModemView, String> {
    let text = run(&["-m".into(), modem.to_string()])?;
    Ok(parse_modem(&text))
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct CellItem {
    pub key: String,
    pub value: String,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Access {
    pub rat: String,
    pub band: String,
    pub items: Vec<CellItem>,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Neighbor {
    pub rat: String,
    pub identity: String,
    pub channel: String,
    pub band: String,
    pub power: String,
    pub quality: String,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Radio {
    pub operator: String,
    pub number: String,
    pub access: Access,
    pub neighbors: Vec<Neighbor>,
}

pub fn radio(modem: u32) -> Radio {
    let mut found = Radio::default();
    if let Ok(info) = run(&["-m".into(), modem.to_string(), "-K".into()]) {
        let map = parse_kv(&info);
        let name = kv_first(&map, &["modem.3gpp.operator-name", "modem.3gpp.operator-code"]);
        let code = kv_first(&map, &["modem.3gpp.operator-code"]);
        found.operator = match (name.is_empty(), code.is_empty()) {
            (true, true) => "-".into(),
            (false, true) => name,
            (true, false) => code,
            (false, false) if name == code => name,
            (false, false) => format!("{name} ({code})"),
        };
        found.number = own_number(&map);
    }
    if found.operator.is_empty() {
        found.operator = "-".into();
    }
    if found.number.is_empty() {
        found.number = "-".into();
    }
    let mut fallback_access = Access::default();
    let mut fallback_neighbors = Vec::new();
    if let Ok(location) = run(&["-m".into(), modem.to_string(), "--location-get".into(), "-K".into()]) {
        let loc = parse_kv(&location);
        fallback_access = access_from_mmcli(&loc);
        fallback_neighbors = neighbors_from_mmcli(&loc);
    }
    if let Ok(signal) = run(&["-m".into(), modem.to_string(), "--signal-get".into(), "-K".into()]) {
        merge_signal(&mut fallback_access, &parse_kv(&signal));
    }
    if let Some((access, neighbors)) = qmi_radio() {
        found.access = access;
        found.neighbors = neighbors;
    } else {
        found.access = if fallback_access.items.is_empty() { lte_access("", "", "", "", "", "", "", "", "") } else { fallback_access };
        found.neighbors = fallback_neighbors;
    }
    if found.access.band.is_empty() {
        found.access.band = "-".into();
    }
    found
}

fn parse_kv(text: &str) -> std::collections::BTreeMap<String, String> {
    let mut map = std::collections::BTreeMap::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else { continue };
        let key = key.trim();
        if key.is_empty() || key.contains(' ') {
            continue;
        }
        map.insert(key.to_string(), value.trim().to_string());
    }
    map
}

fn kv_first(map: &std::collections::BTreeMap<String, String>, keys: &[&str]) -> String {
    for key in keys {
        if let Some(value) = map.get(*key) {
            if !value.is_empty() && value != "--" && value != "n/a" {
                return value.clone();
            }
        }
    }
    String::new()
}

fn own_number(map: &std::collections::BTreeMap<String, String>) -> String {
    let mut numbers = Vec::new();
    for (key, value) in map {
        if key.contains("own-numbers") && !value.is_empty() && value != "--" {
            numbers.push(value.clone());
        }
    }
    numbers.join("、")
}

fn field_item(key: &str, value: &str) -> CellItem {
    CellItem { key: key.into(), value: shown(value) }
}

fn shown(value: &str) -> String {
    if value.is_empty() { "-".into() } else { value.to_string() }
}

fn lte_access(band: &str, tac: &str, pci: &str, eci: &str, earfcn: &str, rsrp: &str, rsrq: &str, sinr: &str, rssi: &str) -> Access {
    Access {
        rat: "lte".into(),
        band: shown(band),
        items: vec![
            field_item("cell.band", band),
            field_item("cell.tac", tac),
            field_item("cell.pci", pci),
            field_item("cell.eci", eci),
            field_item("cell.earfcn", earfcn),
            field_item("cell.rsrp", rsrp),
            field_item("cell.rsrq", rsrq),
            field_item("cell.sinr", sinr),
            field_item("cell.rssi", rssi),
        ],
    }
}

fn access_from_mmcli(map: &std::collections::BTreeMap<String, String>) -> Access {
    let tac = kv_first(map, &["modem.location.3gpp.tac"]);
    let lac = kv_first(map, &["modem.location.3gpp.lac"]);
    let cid = kv_first(map, &["modem.location.3gpp.cid"]);
    if !tac.is_empty() {
        return lte_access("", &tac, "", &cid, "", "", "", "", "");
    }
    if !lac.is_empty() || !cid.is_empty() {
        return Access {
            rat: "umts".into(),
            band: "-".into(),
            items: vec![field_item("cell.band", ""), field_item("cell.lac", &lac), field_item("cell.cid", &cid), field_item("cell.uarfcn", ""), field_item("cell.psc", ""), field_item("cell.rscp", ""), field_item("cell.ecio", "")],
        };
    }
    Access::default()
}

fn merge_signal(access: &mut Access, map: &std::collections::BTreeMap<String, String>) {
    let pairs = [
        ("cell.rsrp", "modem.signal.lte.rsrp"),
        ("cell.rsrq", "modem.signal.lte.rsrq"),
        ("cell.sinr", "modem.signal.lte.snr"),
        ("cell.rssi", "modem.signal.lte.rssi"),
    ];
    if access.items.is_empty() && pairs.iter().any(|(_, key)| !kv_first(map, &[key]).is_empty()) {
        *access = lte_access("", "", "", "", "", "", "", "", "");
    }
    for (key, source) in pairs {
        let value = kv_first(map, &[source]);
        if value.is_empty() {
            continue;
        }
        if let Some(item) = access.items.iter_mut().find(|item| item.key == key) {
            item.value = value;
        }
    }
}

fn neighbors_from_mmcli(map: &std::collections::BTreeMap<String, String>) -> Vec<Neighbor> {
    let mut grouped: std::collections::BTreeMap<String, Vec<(String, String)>> = std::collections::BTreeMap::new();
    for (key, value) in map {
        if value.is_empty() || value == "--" {
            continue;
        }
        let lower = key.to_ascii_lowercase();
        if !(lower.contains("ncell") || lower.contains("neighbour") || lower.contains("neighbor")) {
            continue;
        }
        let index = key.chars().filter(|ch| ch.is_ascii_digit()).collect::<String>();
        let field = key.rsplit('.').next().unwrap_or(key).to_ascii_lowercase();
        grouped.entry(index).or_default().push((field, value.clone()));
    }
    grouped.into_iter().map(|(_, fields)| neighbor_from_fields("lte", &fields)).filter(|item| !item.identity.is_empty() || !item.power.is_empty()).collect()
}

fn neighbor_from_fields(rat: &str, fields: &[(String, String)]) -> Neighbor {
    let pick = |names: &[&str]| -> String {
        fields.iter().find(|(field, _)| names.iter().any(|name| field.contains(name))).map(|(_, value)| value.clone()).unwrap_or_default()
    };
    let channel = pick(&["earfcn", "uarfcn", "arfcn", "channel"]);
    let band = band_label("", &channel, rat);
    Neighbor {
        rat: rat.into(),
        identity: shown(&pick(&["pci", "psc", "bsic", "bid", "id"])),
        channel: shown(&channel),
        band: shown(&band),
        power: shown(&pick(&["rsrp", "rscp", "rxlev", "rssi"])),
        quality: shown(&pick(&["rsrq", "ecio", "snr"])),
    }
}

pub fn bucket(state: &str) -> &'static str {
    match state {
        "received" => "received",
        "sent" | "sending" => "sent",
        _ => "draft",
    }
}

pub fn category(state: &str) -> Option<&'static str> {
    match state {
        "received" => Some("received"),
        "sent" => Some("sent"),
        "unknown" => Some("draft"),
        _ => None,
    }
}

fn mmcli_bin() -> &'static str {
    if std::path::Path::new("/usr/bin/mmcli").exists() {
        "/usr/bin/mmcli"
    } else {
        "mmcli"
    }
}

fn run(args: &[String]) -> Result<String, String> {
    let output = Command::new(mmcli_bin())
        .args(args)
        .output()
        .map_err(|err| format!("error.mmcli.start|{err}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let text = if stdout.trim().is_empty() {
        stderr.trim().to_string()
    } else if stderr.trim().is_empty() {
        stdout.trim().to_string()
    } else {
        format!("{}\n{}", stdout.trim(), stderr.trim())
    };
    let empty_inbox = text.to_ascii_lowercase().contains("no sms messages were found");
    if output.status.success() || empty_inbox {
        Ok(text)
    } else if text.is_empty() {
        Err("error.mmcli.empty".into())
    } else {
        Err(trim_msg(&text))
    }
}

fn require_id(sid: &str) -> Result<(), String> {
    if sid.chars().all(|ch| ch.is_ascii_digit()) && !sid.is_empty() {
        Ok(())
    } else {
        Err("error.sms.id".into())
    }
}

fn clean_number(tel: &str) -> Result<String, String> {
    let tel: String = tel.chars().filter(|ch| *ch == '+' || ch.is_ascii_digit()).collect();
    if tel.chars().filter(|ch| ch.is_ascii_digit()).count() < 3 {
        return Err("error.sms.number".into());
    }
    Ok(tel)
}

fn clean_text(text: &str) -> Result<String, String> {
    let text = text.trim().replace(['\r', '\n', '\'', '"'], " ");
    if text.is_empty() {
        return Err("error.sms.empty".into());
    }
    if text.len() > 1000 {
        return Err("error.sms.long".into());
    }
    Ok(text)
}

fn created_id(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    if !lower.contains("successfully created") {
        return None;
    }
    text.split("SMS/").nth(1).and_then(|rest| {
        let id: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
        if id.is_empty() { None } else { Some(id) }
    })
}

pub fn parse_list(text: &str) -> Vec<(String, String)> {
    if text.to_ascii_lowercase().contains("no sms messages were found") {
        return Vec::new();
    }
    let mut found = Vec::new();
    for line in text.lines() {
        let Some(path) = line.split("SMS/").nth(1) else { continue };
        let sid: String = path.chars().take_while(|ch| ch.is_ascii_digit()).collect();
        let Some(rest) = line.split('(').nth(1) else { continue };
        let state = rest.split(')').next().unwrap_or("").trim().to_string();
        if !sid.is_empty() && !state.is_empty() {
            found.push((sid, state));
        }
    }
    found
}

pub fn parse_detail(sid: &str, text: &str) -> Sms {
    let mut sms = Sms {
        sid: sid.to_string(),
        state: String::new(),
        tel: String::new(),
        text: String::new(),
        timestamp: String::new(),
    };
    for line in text.lines() {
        let Some((_, right)) = line.split_once('|') else { continue };
        let Some((key, value)) = right.split_once(':') else { continue };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "number" => sms.tel = value.to_string(),
            "text" => sms.text = value.to_string(),
            "state" => sms.state = value.to_string(),
            "timestamp" => sms.timestamp = value.to_string(),
            _ => {}
        }
    }
    sms
}

pub fn parse_modem(text: &str) -> ModemView {
    let mut view = ModemView { state: String::new(), reason: String::new() };
    for line in text.lines() {
        let Some((_, right)) = line.split_once('|') else { continue };
        let Some((key, value)) = right.split_once(':') else { continue };
        let key = key.trim().to_ascii_lowercase();
        let value = strip_ansi(value.trim());
        match key.as_str() {
            "state" if view.state.is_empty() => view.state = value,
            "failed reason" => view.reason = value,
            _ => {}
        }
    }
    view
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

fn trim_msg(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() { "error.mmcli.fail".into() } else { text.chars().take(240).collect() }
}

fn qmi_radio() -> Option<(Access, Vec<Neighbor>)> {
    #[cfg(target_os = "linux")]
    {
        use std::sync::Mutex;
        use std::time::{Duration, Instant};
        struct Cache {
            at: Instant,
            value: Option<(Access, Vec<Neighbor>)>,
        }
        static CACHE: Mutex<Option<Cache>> = Mutex::new(None);
        let mut slot = CACHE.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(cache) = slot.as_ref() {
            if cache.at.elapsed() < Duration::from_secs(8) {
                return cache.value.clone();
            }
        }
        let value = read_qmi_radio();
        *slot = Some(Cache { at: Instant::now(), value: value.clone() });
        value
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

#[cfg(target_os = "linux")]
fn read_qmi_radio() -> Option<(Access, Vec<Neighbor>)> {
    let device = qmi_device()?;
    let output = Command::new("qmicli")
        .args(["-d", &device, "--device-open-proxy", "--nas-get-cell-location-info", "--nas-get-signal-info", "--nas-get-rf-band-info"])
        .output()
        .ok()?;
    let text = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let parsed = parse_qmi_radio(&text);
    if access_known(&parsed.0) || !parsed.1.is_empty() { Some(parsed) } else { None }
}

#[cfg(target_os = "linux")]
fn qmi_device() -> Option<String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir("/dev").ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.contains("qmi") || name.starts_with("cdc-wdm") {
            found.push(format!("/dev/{name}"));
        }
    }
    found.sort();
    found.into_iter().next()
}

pub(crate) fn parse_qmi_radio(text: &str) -> (Access, Vec<Neighbor>) {
    let mut rat = String::new();
    let mut in_cell = false;
    let mut serving: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>> = std::collections::BTreeMap::new();
    let mut cells: Vec<(String, std::collections::BTreeMap<String, String>)> = Vec::new();
    let mut pending_channel = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("[/") || line.to_ascii_lowercase().contains("successfully") {
            continue;
        }
        if let Some(next) = section_rat(line) {
            rat = next.to_string();
            in_cell = false;
            continue;
        }
        if line.to_ascii_lowercase().starts_with("cell [") {
            let mut fields = std::collections::BTreeMap::new();
            if !pending_channel.is_empty() {
                fields.insert("channel".into(), pending_channel.clone());
            }
            cells.push((rat.clone(), fields));
            in_cell = true;
            continue;
        }
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = clean_qmi(value);
        if value.is_empty() {
            continue;
        }
        if key.to_ascii_lowercase().contains("radio interface") {
            if let Some(next) = section_rat(&value) {
                rat = next.to_string();
                in_cell = false;
            }
            continue;
        }
        let canon = canon_key(key);
        if canon == "earfcn" && !in_cell {
            pending_channel = value.clone();
        }
        if in_cell {
            if let Some((_, fields)) = cells.last_mut() {
                if canon == "earfcn" {
                    fields.insert("channel".into(), value.clone());
                }
                fields.insert(canon, value);
            }
        } else if !rat.is_empty() {
            serving.entry(rat.clone()).or_default().insert(canon, value);
        }
    }
    let order = ["lte", "nr", "umts", "gsm", "cdma"];
    let chosen = order.iter().copied().find(|name| serving.get(*name).map(|fields| fields.keys().any(|key| matches!(key.as_str(), "tac" | "pci" | "eci" | "earfcn" | "lac" | "cid" | "rsrp" | "rssi" | "band"))).unwrap_or(false));
    let rat_name = chosen.unwrap_or("lte");
    let fields = serving.get(rat_name).cloned().unwrap_or_default();
    let earfcn = fields.get("earfcn").cloned().unwrap_or_default();
    let band = band_label(fields.get("band").map(String::as_str).unwrap_or(""), &earfcn, rat_name);
    let access = build_access(rat_name, &band, &fields);
    let neighbors = cells.into_iter().filter_map(|(cell_rat, cell)| {
        let use_rat = if cell_rat.is_empty() { rat_name } else { cell_rat.as_str() };
        let channel = cell.get("channel").cloned().or_else(|| cell.get("earfcn").cloned()).unwrap_or_default();
        let identity = cell.get("pci").or_else(|| cell.get("psc")).or_else(|| cell.get("bsic")).or_else(|| cell.get("bid")).cloned().unwrap_or_default();
        let power = cell.get("rsrp").or_else(|| cell.get("rxlev")).or_else(|| cell.get("rscp")).or_else(|| cell.get("rssi")).cloned().unwrap_or_default();
        let quality = cell.get("rsrq").or_else(|| cell.get("ecio")).cloned().unwrap_or_default();
        if identity.is_empty() && power.is_empty() && channel.is_empty() {
            return None;
        }
        let cell_band = band_label("", &channel, use_rat);
        Some(Neighbor {
            rat: use_rat.into(),
            identity: shown(&identity),
            channel: shown(&channel),
            band: shown(if cell_band == "-" { &band } else { &cell_band }),
            power: shown(&power),
            quality: shown(&quality),
        })
    }).collect();
    (access, neighbors)
}

fn access_known(access: &Access) -> bool {
    access.band != "-" || access.items.iter().any(|item| item.value != "-")
}

fn build_access(rat: &str, band: &str, fields: &std::collections::BTreeMap<String, String>) -> Access {
    let get = |key: &str| fields.get(key).map(String::as_str).unwrap_or("");
    match rat {
        "gsm" => Access {
            rat: "gsm".into(),
            band: shown(band),
            items: vec![field_item("cell.band", band), field_item("cell.lac", get("lac")), field_item("cell.cid", get("cid")), field_item("cell.arfcn", get("earfcn")), field_item("cell.bsic", get("bsic")), field_item("cell.rxlev", get("rxlev"))],
        },
        "umts" => Access {
            rat: "umts".into(),
            band: shown(band),
            items: vec![field_item("cell.band", band), field_item("cell.lac", get("lac")), field_item("cell.cid", get("cid")), field_item("cell.uarfcn", get("earfcn")), field_item("cell.psc", get("psc")), field_item("cell.rscp", get("rscp")), field_item("cell.ecio", get("ecio"))],
        },
        "cdma" => Access {
            rat: "cdma".into(),
            band: shown(band),
            items: vec![field_item("cell.band", band), field_item("cell.sid", get("sid")), field_item("cell.nid", get("nid")), field_item("cell.bid", get("bid")), field_item("cell.rssi", get("rssi")), field_item("cell.ecio", get("ecio"))],
        },
        "nr" => Access {
            rat: "nr".into(),
            band: shown(band),
            items: vec![field_item("cell.band", band), field_item("cell.pci", get("pci")), field_item("cell.earfcn", get("earfcn")), field_item("cell.rsrp", get("rsrp")), field_item("cell.rsrq", get("rsrq")), field_item("cell.sinr", get("sinr")), field_item("cell.rssi", get("rssi"))],
        },
        _ => lte_access(band, get("tac"), get("pci"), get("eci"), get("earfcn"), get("rsrp"), get("rsrq"), get("sinr"), get("rssi")),
    }
}

fn section_rat(line: &str) -> Option<&'static str> {
    let text = line.trim().trim_end_matches(':').to_ascii_lowercase();
    if text == "lte info" || text == "lte" || text.starts_with("intrafrequency lte") || text.starts_with("interfrequency lte") {
        return Some("lte");
    }
    if text.contains("umts") || text.contains("wcdma") {
        return Some("umts");
    }
    if text.contains("gsm") {
        return Some("gsm");
    }
    if text.contains("cdma") {
        return Some("cdma");
    }
    if text.contains("nr5g") || text.contains("5g") {
        return Some("nr");
    }
    None
}

fn canon_key(key: &str) -> String {
    let text = key.trim().trim_end_matches(':').to_ascii_lowercase();
    if text.contains("active band") { return "band".into(); }
    if text.contains("tracking area") { return "tac".into(); }
    if text.contains("global cell") { return "eci".into(); }
    if text.contains("serving cell") || text.contains("physical cell") { return "pci".into(); }
    if text.contains("eutra absolute") || text.contains("active channel") || text == "earfcn" { return "earfcn".into(); }
    if text.contains("utra absolute") || text == "uarfcn" { return "earfcn".into(); }
    if text == "arfcn" || text.contains("absolute rf channel") && text.contains("arfcn") { return "earfcn".into(); }
    if text.contains("location area") { return "lac".into(); }
    if text == "cell id" { return "cid".into(); }
    if text.contains("scrambling") || text == "psc" { return "psc".into(); }
    if text == "bsic" { return "bsic".into(); }
    if text.contains("rx level") || text == "rxlev" { return "rxlev".into(); }
    if text == "rsrp" { return "rsrp".into(); }
    if text == "rsrq" { return "rsrq".into(); }
    if text == "rssi" { return "rssi".into(); }
    if text == "snr" || text == "sinr" { return "sinr".into(); }
    if text == "rscp" { return "rscp".into(); }
    if text.contains("ecio") || text.contains("ec/io") { return "ecio".into(); }
    if text == "sid" { return "sid".into(); }
    if text == "nid" { return "nid".into(); }
    if text.contains("base station") || text == "bid" { return "bid".into(); }
    text
}

fn clean_qmi(value: &str) -> String {
    let raw = value.trim();
    let text = if let Some(start) = raw.find('\'') {
        if let Some(end) = raw[start + 1..].find('\'') {
            let inside = raw[start + 1..start + 1 + end].trim();
            let after = raw[start + 1 + end + 1..].trim().trim_matches('\'').trim();
            if after.is_empty() { inside.to_string() } else { format!("{inside} {after}") }
        } else {
            raw.trim_matches('\'').trim().to_string()
        }
    } else {
        raw.trim_matches('\'').trim().to_string()
    };
    if text.is_empty() || text == "--" || text.eq_ignore_ascii_case("n/a") { String::new() } else { text }
}

fn band_label(class: &str, channel: &str, rat: &str) -> String {
    let lower = class.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("eutran-") {
        if !rest.is_empty() {
            return format!("B{rest}");
        }
    }
    if rat == "lte" || rat == "nr" {
        if let Ok(earfcn) = channel.trim().parse::<u32>() {
            if let Some(band) = lte_band(earfcn) {
                return format!("B{band}");
            }
        }
    }
    if class.is_empty() { "-".into() } else { class.to_string() }
}

fn lte_band(earfcn: u32) -> Option<u16> {
    const BANDS: &[(u32, u32, u16)] = &[
        (0, 599, 1), (600, 1199, 2), (1200, 1949, 3), (1950, 2399, 4), (2400, 2649, 5),
        (2650, 2749, 6), (2750, 3449, 7), (3450, 3799, 8), (3800, 4149, 9), (4150, 4749, 10),
        (4750, 4949, 11), (5010, 5179, 12), (5180, 5279, 13), (5280, 5379, 14), (5730, 5849, 17),
        (5850, 5999, 18), (6000, 6149, 19), (6150, 6449, 20), (6450, 6599, 21), (6600, 7399, 22),
        (7500, 7699, 23), (7700, 8039, 24), (8040, 8689, 25), (8690, 9039, 26), (9040, 9209, 27),
        (9210, 9659, 28), (9660, 9769, 29), (9770, 9869, 30), (9870, 9919, 31), (9920, 10359, 32),
        (36000, 36199, 33), (36200, 36349, 34), (36350, 36949, 35), (36950, 37549, 36), (37550, 37749, 37),
        (37750, 38249, 38), (38250, 38649, 39), (38650, 39649, 40), (39650, 41589, 41), (41590, 43589, 42),
        (43590, 45589, 43), (45590, 46589, 44), (46590, 46789, 45), (46790, 54539, 46), (54540, 55239, 47),
        (55240, 56739, 48), (65536, 66435, 65), (66436, 67335, 66), (67336, 67535, 67), (67536, 67835, 68),
        (68336, 68585, 70), (68586, 68935, 71),
    ];
    BANDS.iter().find(|(start, end, _)| earfcn >= *start && earfcn <= *end).map(|(_, _, band)| *band)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_list_and_empty() {
        let text = "\n\t/org/freedesktop/ModemManager1/SMS/12 (received)\n\t/org/freedesktop/ModemManager1/SMS/3 (sent)\n\t/org/freedesktop/ModemManager1/SMS/4 (unknown)\n";
        assert_eq!(
            parse_list(text),
            vec![
                ("12".into(), "received".into()),
                ("3".into(), "sent".into()),
                ("4".into(), "unknown".into()),
            ]
        );
        assert!(parse_list("No sms messages were found").is_empty());
    }

    #[test]
    fn parses_detail_and_modem() {
        let text = "  Content    |          number: +8613800138000\n             |            text: 你好\n  Properties |           state: received\n             |       timestamp: 2026-11-28T10:00:00+08\n";
        let sms = parse_detail("12", text);
        assert_eq!(sms.tel, "+8613800138000");
        assert_eq!(sms.text, "你好");
        assert_eq!(sms.state, "received");
        assert_eq!(bucket("unknown"), "draft");
        assert_eq!(bucket("sending"), "sent");
        let modem = parse_modem("  Status   |             state: \u{1b}[31mfailed\u{1b}[0m\n           |     failed reason: \u{1b}[31msim-missing\u{1b}[0m\n");
        assert_eq!(modem.state, "failed");
        assert_eq!(modem.reason, "sim-missing");
    }

    #[test]
    fn rejects_bad_message() {
        assert!(clean_number("abc").is_err());
        assert_eq!(clean_number(" 138 0013 8000 ").unwrap(), "13800138000");
        assert!(clean_text("  ").is_err());
        assert_eq!(clean_text("a'b").unwrap(), "a b");
        assert_eq!(created_id("Successfully created new SMS: /org/freedesktop/ModemManager1/SMS/9").unwrap(), "9");
        assert!(created_id("error").is_none());
    }

    #[test]
    fn reads_lte_band_and_neighbors() {
        let text = "\
[/dev/wwan0qmi0] Successfully got cell location info
LTE Info
\tTracking Area Code: '12345'
\tGlobal Cell ID: '987654321'
\tEUTRA Absolute RF Channel Number: '1650'
\tServing Cell ID: '201'
\tCell [0]:
\t\tPhysical Cell ID: '88'
\t\tRSRQ: '-11.0' dB
\t\tRSRP: '-96.0' dBm
GSM Info
\tCell ID: '--'
[/dev/wwan0qmi0] Successfully got signal info
LTE:
\tRSSI: '-65 dBm'
\tRSRQ: '-10 dB'
\tRSRP: '-91 dBm'
\tSNR: '12.0 dB'
[/dev/wwan0qmi0] Successfully got RF band info
[0]:
\tRadio Interface: 'lte'
\tActive Band Class: 'eutran-3'
\tActive Channel: '1650'
";
        let (access, neighbors) = parse_qmi_radio(text);
        assert_eq!(access.rat, "lte");
        assert_eq!(access.band, "B3");
        let value = |key: &str| access.items.iter().find(|item| item.key == key).map(|item| item.value.as_str()).unwrap_or("");
        assert_eq!(value("cell.tac"), "12345");
        assert_eq!(value("cell.pci"), "201");
        assert_eq!(value("cell.eci"), "987654321");
        assert_eq!(value("cell.earfcn"), "1650");
        assert_eq!(value("cell.rsrp"), "-91 dBm");
        assert_eq!(value("cell.sinr"), "12.0 dB");
        assert_eq!(neighbors.len(), 1);
        assert_eq!(neighbors[0].identity, "88");
        assert_eq!(neighbors[0].channel, "1650");
        assert_eq!(neighbors[0].band, "B3");
        assert_eq!(neighbors[0].power, "-96.0 dBm");
        assert_eq!(lte_band(40936), Some(41));
        assert_eq!(lte_band(100), Some(1));
    }
}
