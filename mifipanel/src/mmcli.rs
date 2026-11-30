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
    // 优先要 JSON：换行、冒号都原样带回来。普通输出里多行短信只能靠猜，正文还能冒充“号码”那一行。
    if let Ok(text) = run(&["-m".into(), modem.to_string(), "-s".into(), sid.into(), "-J".into()]) {
        if let Some(sms) = parse_detail_json(sid, &text) {
            return Ok(sms);
        }
    }
    let text = run(&["-m".into(), modem.to_string(), "-s".into(), sid.into()])?;
    Ok(parse_detail(sid, &text))
}

pub(crate) fn parse_detail_json(sid: &str, text: &str) -> Option<Sms> {
    let value: serde_json::Value = serde_json::from_str(text.trim()).ok()?;
    let sms = value.get("sms")?;
    let pick = |group: &str, key: &str| -> String {
        let found = sms.get(group).and_then(|item| item.get(key)).and_then(|item| item.as_str()).unwrap_or("");
        if found == "--" { String::new() } else { found.to_string() }
    };
    let out = Sms {
        sid: sid.to_string(),
        state: pick("properties", "state"),
        tel: pick("content", "number"),
        text: pick("content", "text"),
        timestamp: pick("properties", "timestamp"),
    };
    if out.state.is_empty() && out.tel.is_empty() && out.text.is_empty() { None } else { Some(out) }
}

pub fn create_sms(modem: u32, tel: &str, text: &str) -> Result<String, String> {
    let tel = clean_number(tel)?;
    let text = clean_text(text)?;
    let spec = format!("text={},number='{tel}'", quote_text(&text));
    let out = run(&[
        "-m".into(),
        modem.to_string(),
        format!("--messaging-create-sms={spec}"),
    ])?;
    created_id(&out).ok_or_else(|| trim_msg(&out))
}

pub fn send_sms(sid: &str) -> Result<(), String> {
    require_id(sid)?;
    // 发短信要等网络回执，信号差时要几十秒，时限给长一些。
    let out = run_within(&["-s".into(), sid.into(), "--send".into()], std::time::Duration::from_secs(90))?;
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

/// 首页网络卡片用的注册和数据连接。跟小区参数一起放进 `radio()` 的 10 秒缓存，采样循环不再额外跑命令。
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Link {
    /// offline / nosim / pin / airplane / home / roaming / denied / searching
    pub reg: String,
    pub data: bool,
    pub ip: String,
    pub seconds: u64,
    pub sim: bool,
    pub modes: bool,
    pub airplane: bool,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Radio {
    pub operator: String,
    pub number: String,
    pub access: Access,
    pub neighbors: Vec<Neighbor>,
    pub link: Link,
}

struct RadioSlot {
    at: std::time::Instant,
    modem: u32,
    value: Radio,
}

static RADIO_CACHE: std::sync::Mutex<Option<RadioSlot>> = std::sync::Mutex::new(None);
/// 刷新时只允许一个线程去跑外部命令。缓存锁本身不包住这些命令。
static RADIO_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn invalidate_radio() {
    *RADIO_CACHE.lock().unwrap_or_else(|err| err.into_inner()) = None;
}

pub fn radio(modem: u32) -> Radio {
    if let Some(value) = cached_radio(modem) {
        return value;
    }
    let _refresh = RADIO_GATE.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(value) = cached_radio(modem) {
        return value;
    }
    let value = radio_now(modem);
    *RADIO_CACHE.lock().unwrap_or_else(|err| err.into_inner()) = Some(RadioSlot {
        at: std::time::Instant::now(),
        modem,
        value: value.clone(),
    });
    value
}

fn cached_radio(modem: u32) -> Option<Radio> {
    let slot = RADIO_CACHE.lock().unwrap_or_else(|err| err.into_inner());
    let cache = slot.as_ref()?;
    if cache.modem == modem && cache.at.elapsed() < std::time::Duration::from_secs(10) {
        Some(cache.value.clone())
    } else {
        None
    }
}

fn radio_now(_modem: u32) -> Radio {
    let Ok(modem) = active_modem() else {
        return offline_radio();
    };
    let mut found = Radio::default();
    let mut facts = ModemFacts::default();
    if let Ok(info) = run(&["-m".into(), modem.to_string(), "-K".into()]) {
        let map = parse_kv(&info);
        facts = facts_from_map(&map);
        let name = kv_first(&map, &["modem.3gpp.operator-name", "modem.3gpp.operator-code"]);
        let code = kv_first(&map, &["modem.3gpp.operator-code"]);
        found.operator = format_operator(&name, &code);
        found.number = own_number(&map);
        let state = kv_first(&map, &["modem.generic.state"]);
        if !serving(&state) {
            let home = sim_operator(&map);
            if !home.is_empty() {
                found.operator = home;
            }
        }
        crate::radio_adapt::mark_apn();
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
    let (access, neighbors) = crate::radio_adapt::combine((fallback_access, fallback_neighbors), qmi_radio());
    found.access = access;
    found.neighbors = neighbors;
    if found.access.items.is_empty() {
        found.access = lte_access("", "", "", "", "", "", "", "");
    }
    if found.access.band.is_empty() {
        found.access.band = "-".into();
    }
    found.link = finish_link(&facts);
    found
}

fn offline_radio() -> Radio {
    let mut found = Radio::default();
    found.operator = "-".into();
    found.number = "-".into();
    found.access = lte_access("", "", "", "", "", "", "", "");
    found.access.band = "-".into();
    found.link.reg = "offline".into();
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

fn format_operator(name: &str, code: &str) -> String {
    match (name.is_empty(), code.is_empty()) {
        (true, true) => String::new(),
        (false, true) => name.to_string(),
        (true, false) => code.to_string(),
        (false, false) if name == code => name.to_string(),
        (false, false) => format!("{name} ({code})"),
    }
}

fn serving(state: &str) -> bool {
    matches!(state, "registered" | "connecting" | "connected" | "disconnecting")
}

fn sim_operator(map: &std::collections::BTreeMap<String, String>) -> String {
    let path = kv_first(map, &["modem.generic.sim"]);
    let Some(index) = path.rsplit('/').next() else { return String::new() };
    if index.is_empty() || !index.chars().all(|ch| ch.is_ascii_digit()) {
        return String::new();
    }
    let Ok(text) = run(&["-i".into(), index.into(), "-K".into()]) else { return String::new() };
    let sim = parse_kv(&text);
    let name = kv_first(&sim, &["sim.properties.operator-name"]);
    let code = kv_first(&sim, &["sim.properties.operator-code"]);
    format_operator(&name, &code)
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

fn slots(pairs: &[(&str, &str)]) -> Vec<CellItem> {
    pairs.iter().map(|(key, value)| CellItem { key: (*key).into(), value: shown(value) }).collect()
}

fn rat_if_known(rat: &str, items: &[CellItem]) -> String {
    if items.iter().any(|item| item.value != "-") { rat.into() } else { String::new() }
}

fn shown(value: &str) -> String {
    if value.is_empty() { "-".into() } else { value.to_string() }
}

fn lte_access(band: &str, tac: &str, pci: &str, eci: &str, earfcn: &str, rsrp: &str, rsrq: &str, sinr: &str) -> Access {
    let items = slots(&[
        ("cell.band", band),
        ("cell.tac", tac),
        ("cell.pci", pci),
        ("cell.eci", eci),
        ("cell.earfcn", earfcn),
        ("cell.rsrp", rsrp),
        ("cell.rsrq", rsrq),
        ("cell.sinr", sinr),
    ]);
    Access { rat: rat_if_known("lte", &items), band: shown(band), items }
}

fn access_from_mmcli(map: &std::collections::BTreeMap<String, String>) -> Access {
    let tac = kv_first(map, &["modem.location.3gpp.tac"]);
    let lac = kv_first(map, &["modem.location.3gpp.lac"]);
    let cid = kv_first(map, &["modem.location.3gpp.cid"]);
    if !tac.is_empty() {
        return lte_access("", &tac, "", &cid, "", "", "", "");
    }
    if !lac.is_empty() || !cid.is_empty() {
        return Access {
            rat: "umts".into(),
            band: "-".into(),
            items: slots(&[("cell.lac", &lac), ("cell.cid", &cid), ("cell.uarfcn", ""), ("cell.psc", ""), ("cell.rscp", ""), ("cell.ecio", "")]),
        };
    }
    Access::default()
}

fn merge_signal(access: &mut Access, map: &std::collections::BTreeMap<String, String>) {
    let pairs = [
        ("cell.rsrp", "modem.signal.lte.rsrp"),
        ("cell.rsrq", "modem.signal.lte.rsrq"),
        ("cell.sinr", "modem.signal.lte.snr"),
    ];
    if access.items.is_empty() && pairs.iter().any(|(_, key)| !kv_first(map, &[key]).is_empty()) {
        *access = lte_access("", "", "", "", "", "", "", "");
    }
    for (key, source) in pairs {
        let value = kv_first(map, &[source]);
        if value.is_empty() {
            continue;
        }
        if let Some(item) = access.items.iter_mut().find(|item| item.key == key) {
            item.value = value;
            if access.rat.is_empty() {
                access.rat = "lte".into();
            }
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

pub fn category(state: &str) -> Option<&'static str> {
    // stored 是存在卡或模块里、还没发出去的；sending 是正在发的。都要能在页面上看到和删掉，
    // 否则它们一直占着存储，页面上却找不到。receiving 是长短信还没收齐，收齐后会变成 received。
    match state {
        "received" => Some("received"),
        "sent" | "sending" => Some("sent"),
        "unknown" | "stored" => Some("draft"),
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

/// 跑一条外部命令，超过时限就结束它。基带或 ModemManager 卡死时，不能让面板跟着一直等。
pub(crate) fn output_within(mut cmd: Command, limit: std::time::Duration) -> std::io::Result<std::process::Output> {
    use std::process::Stdio;
    let child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let pid = child.id();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(limit) {
        Ok(result) => result,
        Err(_) => {
            #[cfg(target_os = "linux")]
            unsafe {
                libc::kill(pid as i32, libc::SIGKILL);
            }
            let _ = pid;
            Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timed out"))
        }
    }
}

pub(crate) fn run(args: &[String]) -> Result<String, String> {
    run_within(args, std::time::Duration::from_secs(20))
}

pub(crate) fn run_within(args: &[String], limit: std::time::Duration) -> Result<String, String> {
    let mut cmd = Command::new(mmcli_bin());
    cmd.args(args);
    let output = output_within(cmd, limit).map_err(|err| format!("error.mmcli.start|{err}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let text = if stdout.trim().is_empty() {
        stderr.trim().to_string()
    } else if stderr.trim().is_empty() {
        stdout.trim().to_string()
    } else {
        format!("{}\n{}", stdout.trim(), stderr.trim())
    };
    let lower = text.to_ascii_lowercase();
    let empty_inbox = lower.contains("no sms messages were found");
    if output.status.success() || empty_inbox {
        Ok(text)
    } else if lower.contains("couldn't find modem") {
        Err("error.band.modem".into())
    } else if lower.contains("not enabled yet") || lower.contains("wrongstate") || lower.contains("failed state") {
        Err("error.mmcli.notReady".into())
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
    let text = text.trim().replace("\r\n", "\n").replace('\r', "\n");
    if text.is_empty() {
        return Err("error.sms.empty".into());
    }
    if text.len() > 1000 {
        return Err("error.sms.long".into());
    }
    Ok(text)
}

/// mmcli 的参数用引号包住内容。正文里没有单引号就用单引号包，否则用双引号包；
/// 两种引号都有时，把双引号换成单引号，保住其余内容。
fn quote_text(text: &str) -> String {
    if !text.contains('\'') {
        format!("'{text}'")
    } else if !text.contains('"') {
        format!("\"{text}\"")
    } else {
        format!("\"{}\"", text.replace('"', "'"))
    }
}

fn created_id(text: &str) -> Option<String> {
    // 老版本 mmcli 打印 “Successfully created new SMS: …/SMS/3”，新版本（1.24）打印 “created sms: …/SMS/3”。
    let lower = text.to_ascii_lowercase();
    if !lower.contains("created") || lower.contains("couldn't") || lower.contains("error:") {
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
    // 字段名的冒号都对齐在同一列。冒号不在这一列的行是上一个字段的续行（多行短信），
    // 不能按“名称: 内容”去拆，否则正文里写一行“number: 10086”就能冒充发件人。
    let mut colon_at: Option<usize> = None;
    let mut in_text = false;
    for line in text.lines() {
        let Some((left, right)) = line.split_once('|') else { continue };
        let field = right.split_once(':').filter(|(key, _)| {
            let column = left.chars().count() + 1 + key.chars().count();
            match colon_at {
                Some(expected) => column == expected,
                None => {
                    colon_at = Some(column);
                    true
                }
            }
        });
        let Some((key, value)) = field else {
            if in_text {
                sms.text.push('\n');
                sms.text.push_str(right.trim());
            }
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        in_text = key == "text";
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

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct BandStatus {
    pub supported: Vec<String>,
    pub current: Vec<String>,
    pub ready: bool,
}

pub fn band_status() -> Result<BandStatus, String> {
    #[cfg(target_os = "linux")]
    {
        if crate::radio_adapt::prefer_qmi_bands() {
            if let Ok(status) = crate::qmi_band::status() {
                if !status.supported.is_empty() {
                    return Ok(status);
                }
            }
        }
        let mm = band_status_mm();
        if let Ok(status) = &mm {
            if status.ready && !status.supported.is_empty() {
                return Ok(status.clone());
            }
        }
        if let Ok(status) = crate::qmi_band::status() {
            if !status.supported.is_empty() {
                return Ok(status);
            }
        }
        return mm;
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("error.band.device".into())
    }
}

pub fn apply_bands(requested: &[String]) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        if crate::radio_adapt::prefer_qmi_bands() {
            if crate::qmi_band::apply(requested).is_ok() {
                return Ok(());
            }
        }
        match apply_bands_mm(requested) {
            Ok(()) => Ok(()),
            Err(err) if err == "error.band.modem" || err == "error.band.state" => crate::qmi_band::apply(requested),
            Err(err) => Err(err),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = requested;
        Err("error.band.device".into())
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn band_status_mm() -> Result<BandStatus, String> {
    let modem = active_modem()?;
    let text = run(&["-m".into(), modem.to_string(), "-K".into()])?;
    let status = parse_band_status(&text);
    if status.supported.is_empty() {
        Err("error.band.empty".into())
    } else {
        Ok(status)
    }
}

#[cfg(target_os = "linux")]
fn apply_bands_mm(requested: &[String]) -> Result<(), String> {
    let modem = active_modem()?;
    let text = run(&["-m".into(), modem.to_string(), "-K".into()])?;
    let status = parse_band_status(&text);
    if status.supported.is_empty() {
        return Err("error.band.empty".into());
    }
    if !status.ready {
        return Err("error.band.state".into());
    }
    let chosen = normalize_bands(&status.supported, requested)?;
    let arg = format!("--set-current-bands={}", chosen.join("|"));
    let out = run(&["-m".into(), modem.to_string(), arg])?;
    if out.to_ascii_lowercase().contains("error:") {
        return Err(band_failure(&out));
    }
    Ok(())
}

pub(crate) fn active_modem() -> Result<u32, String> {
    let text = match run(&["-L".into()]) {
        Ok(text) => text,
        Err(err) if err.to_ascii_lowercase().contains("no modem") => return Err("error.band.modem".into()),
        Err(err) => return Err(err),
    };
    let listed = parse_modem_indexes(&text);
    if listed.is_empty() {
        return Err("error.band.modem".into());
    }
    if let Some(chosen) = std::env::var("MIFIPANEL_MODEM").ok().and_then(|text| text.parse::<u32>().ok()) {
        if listed.contains(&chosen) {
            return Ok(chosen);
        }
    }
    Ok(listed[0])
}

pub(crate) fn parse_modem_indexes(text: &str) -> Vec<u32> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(pos) = rest.find("Modem/") {
        let tail = &rest[pos + "Modem/".len()..];
        let digits: String = tail.chars().take_while(|ch| ch.is_ascii_digit()).collect();
        if let Ok(index) = digits.parse::<u32>() {
            if !found.contains(&index) {
                found.push(index);
            }
        }
        rest = if tail.is_empty() { "" } else { &tail[digits.len().min(tail.len())..] };
    }
    found
}

#[cfg(test)]
pub(crate) fn parse_band_lists(text: &str) -> (Vec<String>, Vec<String>) {
    let status = parse_band_status(text);
    (status.supported, status.current)
}

pub(crate) fn parse_band_status(text: &str) -> BandStatus {
    let map = parse_kv(text);
    let state = map.get("modem.generic.state").map(String::as_str).unwrap_or("");
    BandStatus {
        supported: kv_bands(&map, "modem.generic.supported-bands"),
        current: kv_bands(&map, "modem.generic.current-bands"),
        ready: band_ready(state),
    }
}

fn band_ready(state: &str) -> bool {
    matches!(
        state.trim(),
        "disabled" | "enabling" | "enabled" | "searching" | "registered" | "connecting" | "connected" | "disconnecting"
    )
}

fn band_failure(text: &str) -> String {
    let low = text.to_ascii_lowercase();
    if low.contains("no modem") {
        "error.band.modem".into()
    } else if low.contains("wrong state") || low.contains("failed state") {
        "error.band.state".into()
    } else {
        trim_msg(text)
    }
}

fn kv_bands(map: &std::collections::BTreeMap<String, String>, prefix: &str) -> Vec<String> {
    let needle = format!("{prefix}.value[");
    let mut indexed = Vec::new();
    for (key, value) in map {
        let Some(rest) = key.strip_prefix(&needle) else { continue };
        let Some(index_text) = rest.strip_suffix(']') else { continue };
        let Ok(index) = index_text.parse::<u32>() else { continue };
        if let Some(id) = clean_band(value) {
            indexed.push((index, id));
        }
    }
    if !indexed.is_empty() {
        indexed.sort_by_key(|(index, _)| *index);
        return indexed.into_iter().map(|(_, id)| id).collect();
    }
    map.get(prefix).map(|value| split_bands(value)).unwrap_or_default()
}

fn split_bands(value: &str) -> Vec<String> {
    let mut found = Vec::new();
    for part in value.split(|ch| ch == ',' || ch == '|') {
        if let Some(id) = clean_band(part) {
            if !found.contains(&id) {
                found.push(id);
            }
        }
    }
    found
}

fn clean_band(value: &str) -> Option<String> {
    let id = value.trim();
    if valid_band_id(id) { Some(id.to_string()) } else { None }
}

fn valid_band_id(id: &str) -> bool {
    let mut chars = id.chars();
    let Some(first) = chars.next() else { return false };
    if !first.is_ascii_alphanumeric() || id.len() > 32 {
        return false;
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '.' || ch == '+')
}

pub(crate) fn normalize_bands(supported: &[String], requested: &[String]) -> Result<Vec<String>, String> {
    if requested.is_empty() {
        return Err("error.band.none".into());
    }
    if requested.len() > 128 {
        return Err("error.band.unknown".into());
    }
    let mut chosen = Vec::new();
    for id in requested {
        if !valid_band_id(id) || !supported.iter().any(|item| item == id) {
            return Err("error.band.unknown".into());
        }
        if !chosen.iter().any(|item| item == id) {
            chosen.push(id.clone());
        }
    }
    Ok(chosen)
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
        static GATE: Mutex<()> = Mutex::new(());
        {
            let slot = CACHE.lock().unwrap_or_else(|err| err.into_inner());
            if let Some(cache) = slot.as_ref() {
                if cache.at.elapsed() < Duration::from_secs(8) {
                    return cache.value.clone();
                }
            }
        }
        let _refresh = GATE.lock().unwrap_or_else(|err| err.into_inner());
        {
            let slot = CACHE.lock().unwrap_or_else(|err| err.into_inner());
            if let Some(cache) = slot.as_ref() {
                if cache.at.elapsed() < Duration::from_secs(8) {
                    return cache.value.clone();
                }
            }
        }
        let value = read_qmi_radio();
        *CACHE.lock().unwrap_or_else(|err| err.into_inner()) = Some(Cache { at: Instant::now(), value: value.clone() });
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
    // qmicli 一次只肯做一件事，三个查询写在同一条命令里会直接报“too many NAS actions requested”。
    let mut text = String::new();
    for action in ["--nas-get-cell-location-info", "--nas-get-signal-info", "--nas-get-rf-band-info"] {
        let mut cmd = Command::new("qmicli");
        cmd.args(["-d", &device, "--device-open-proxy", action]);
        let Ok(output) = output_within(cmd, std::time::Duration::from_secs(12)) else { continue };
        text.push_str(&String::from_utf8_lossy(&output.stdout));
        text.push('\n');
    }
    let parsed = parse_qmi_radio(&text);
    if access_known(&parsed.0) || !parsed.1.is_empty() { Some(parsed) } else { None }
}

#[cfg(target_os = "linux")]
fn qmi_device() -> Option<String> {
    let preferred = "/dev/wwan0qmi0";
    if std::path::Path::new(preferred).exists() {
        return Some(preferred.into());
    }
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

pub(crate) fn access_score(access: &Access) -> usize {
    let fields = access.items.iter().filter(|item| !item.value.is_empty() && item.value != "-").count();
    fields + usize::from(!access.band.is_empty() && access.band != "-")
}

#[cfg(target_os = "linux")]
pub(crate) fn sample_mm_cells(modem: u32) -> (Access, Vec<Neighbor>) {
    let mut access = Access::default();
    let mut neighbors = Vec::new();
    if let Ok(location) = run(&["-m".into(), modem.to_string(), "--location-get".into(), "-K".into()]) {
        let loc = parse_kv(&location);
        access = access_from_mmcli(&loc);
        neighbors = neighbors_from_mmcli(&loc);
    }
    if let Ok(signal) = run(&["-m".into(), modem.to_string(), "--signal-get".into(), "-K".into()]) {
        merge_signal(&mut access, &parse_kv(&signal));
    }
    (access, neighbors)
}

#[cfg(target_os = "linux")]
pub(crate) fn sample_qmi_cells() -> Option<(Access, Vec<Neighbor>)> {
    qmi_radio()
}

#[cfg(target_os = "linux")]
pub(crate) fn modem_plugin(modem: u32) -> Option<String> {
    let text = run(&["-m".into(), modem.to_string(), "-K".into()]).ok()?;
    let map = parse_kv(&text);
    let plugin = kv_first(&map, &["modem.generic.plugin"]);
    if plugin.is_empty() { None } else { Some(plugin) }
}

fn access_known(access: &Access) -> bool {
    access.band != "-" || access.items.iter().any(|item| item.value != "-")
}

fn build_access(rat: &str, band: &str, fields: &std::collections::BTreeMap<String, String>) -> Access {
    let get = |key: &str| fields.get(key).map(String::as_str).unwrap_or("");
    match rat {
        "gsm" => {
            let items = slots(&[("cell.band", band), ("cell.lac", get("lac")), ("cell.cid", get("cid")), ("cell.arfcn", get("earfcn")), ("cell.bsic", get("bsic")), ("cell.rxlev", get("rxlev"))]);
            Access { rat: rat_if_known("gsm", &items), band: shown(band), items }
        }
        "umts" => {
            let items = slots(&[("cell.band", band), ("cell.lac", get("lac")), ("cell.cid", get("cid")), ("cell.uarfcn", get("earfcn")), ("cell.psc", get("psc")), ("cell.rscp", get("rscp")), ("cell.ecio", get("ecio"))]);
            Access { rat: rat_if_known("umts", &items), band: shown(band), items }
        }
        "cdma" => {
            let items = slots(&[("cell.band", band), ("cell.sid", get("sid")), ("cell.nid", get("nid")), ("cell.bid", get("bid")), ("cell.ecio", get("ecio"))]);
            Access { rat: rat_if_known("cdma", &items), band: shown(band), items }
        }
        "nr" => {
            let items = slots(&[("cell.band", band), ("cell.pci", get("pci")), ("cell.earfcn", get("earfcn")), ("cell.rsrp", get("rsrp")), ("cell.rsrq", get("rsrq")), ("cell.sinr", get("sinr"))]);
            Access { rat: rat_if_known("nr", &items), band: shown(band), items }
        }
        _ => lte_access(band, get("tac"), get("pci"), get("eci"), get("earfcn"), get("rsrp"), get("rsrq"), get("sinr")),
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

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct ModeChoice {
    pub allowed: Vec<String>,
    pub preferred: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ModemFacts {
    pub present: bool,
    pub state: String,
    pub reason: String,
    pub power: String,
    pub registration: String,
    pub unlock: String,
    pub sim: String,
    pub bearers: Vec<u32>,
    pub modes: Vec<ModeChoice>,
    pub current: Option<ModeChoice>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PinRetries {
    pub pin: Option<u32>,
    pub puk: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BearerInfo {
    pub connected: bool,
    pub ip: String,
    pub seconds: u64,
}

pub(crate) fn facts_from_kv(text: &str) -> ModemFacts {
    facts_from_map(&parse_kv(text))
}

fn facts_from_map(map: &std::collections::BTreeMap<String, String>) -> ModemFacts {
    ModemFacts {
        present: true,
        state: lower_token(&kv_first(map, &["modem.generic.state"])),
        reason: lower_token(&kv_first(map, &["modem.generic.state-failed-reason"])),
        power: lower_token(&kv_first(map, &["modem.generic.power-state"])),
        registration: lower_token(&kv_first(map, &["modem.3gpp.registration-state"])),
        unlock: lower_token(&kv_first(map, &["modem.generic.unlock-required"])),
        sim: kv_first(map, &["modem.generic.sim"]),
        bearers: bearer_ids(map),
        modes: modes_from_map(map),
        current: map.get("modem.generic.current-modes").and_then(|value| parse_mode_spec(value)),
    }
}

fn lower_token(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

/// 判断顺序：没有基带、未插卡、需要 PIN、射频关闭，然后才是 home / roaming，最后用 QMI 区分拒绝和搜索。
pub(crate) fn classify_link(facts: &ModemFacts, qmi_reg: Option<&str>) -> Link {
    let mut link = Link::default();
    if !facts.present {
        link.reg = "offline".into();
        return link;
    }
    link.sim = sim_present(facts);
    link.modes = !facts.modes.is_empty();
    link.airplane = radio_off(facts);
    if facts.state == "failed" && facts.reason == "sim-missing" {
        link.reg = "nosim".into();
        link.sim = false;
        return link;
    }
    if facts.state == "locked" {
        link.reg = "pin".into();
        link.sim = true;
        return link;
    }
    if link.airplane {
        link.reg = "airplane".into();
        return link;
    }
    if facts.registration == "home" {
        link.reg = "home".into();
        return link;
    }
    if facts.registration == "roaming" {
        link.reg = "roaming".into();
        return link;
    }
    if qmi_reg.is_some_and(|item| item.eq_ignore_ascii_case("registration-denied")) {
        link.reg = "denied".into();
        return link;
    }
    link.reg = "searching".into();
    link
}

fn radio_off(facts: &ModemFacts) -> bool {
    matches!(facts.power.as_str(), "off" | "low") || facts.state == "disabled"
}

pub(crate) fn sim_present(facts: &ModemFacts) -> bool {
    if !facts.present || (facts.state == "failed" && facts.reason == "sim-missing") {
        return false;
    }
    if facts.state == "locked" || matches!(facts.unlock.as_str(), "sim-pin" | "sim-puk") {
        return true;
    }
    sim_index(&facts.sim).is_some()
}

pub(crate) fn sim_index(path: &str) -> Option<u32> {
    let name = path.trim().rsplit('/').next().unwrap_or("");
    if name.is_empty() || name == "--" || !name.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    name.parse().ok()
}

fn needs_serving(facts: &ModemFacts) -> bool {
    facts.present
        && !(facts.state == "failed" && facts.reason == "sim-missing")
        && facts.state != "locked"
        && !radio_off(facts)
        && !matches!(facts.registration.as_str(), "home" | "roaming")
}

fn finish_link(facts: &ModemFacts) -> Link {
    if !facts.present {
        let mut link = Link::default();
        link.reg = "offline".into();
        return link;
    }
    // 飞行模式是直接对基带下的命令，ModemManager 并不知道，它那边看起来仍像在搜网。
    // 所以以面板记下的开关为准，也不用再去问基带注册到哪一步了。
    let flight = crate::cellular::airplane_desired();
    let qmi = if needs_serving(facts) && !flight { serving_registration() } else { None };
    let mut link = classify_link(facts, qmi.as_deref());
    if flight && !matches!(link.reg.as_str(), "offline" | "nosim" | "pin") {
        link.reg = "airplane".into();
        link.airplane = true;
    }
    if link.reg != "airplane" && link.reg != "nosim" {
        if let Some(bearer) = read_connected_bearer(&facts.bearers) {
            link.data = true;
            link.ip = bearer.ip;
            link.seconds = bearer.seconds;
        }
    }
    link
}

fn serving_registration() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let device = qmi_device()?;
        let mut cmd = Command::new("qmicli");
        cmd.args(["-d", &device, "--device-open-proxy", "--nas-get-serving-system"]);
        let output = output_within(cmd, std::time::Duration::from_secs(12)).ok()?;
        let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        parse_serving_registration(&strip_ansi(&text))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

pub(crate) fn parse_serving_registration(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if !line.to_ascii_lowercase().contains("registration state") {
            continue;
        }
        let value = quoted_value(line).or_else(|| {
            line.split_once(':').map(|(_, value)| value.trim().trim_matches('\'').trim().to_string())
        })?;
        let value = value.to_ascii_lowercase();
        if value.is_empty() || value == "--" {
            return None;
        }
        return Some(value);
    }
    None
}

fn quoted_value(line: &str) -> Option<String> {
    let start = line.find('\'')?;
    let rest = &line[start + 1..];
    let end = rest.find('\'')?;
    let value = rest[..end].trim();
    if value.is_empty() { None } else { Some(value.to_string()) }
}

fn read_connected_bearer(ids: &[u32]) -> Option<BearerInfo> {
    for id in ids.iter().take(4) {
        let Ok(text) = run(&["-b".into(), id.to_string(), "-K".into()]) else { continue };
        let info = parse_bearer(&text);
        if info.connected {
            return Some(info);
        }
    }
    None
}

pub(crate) fn parse_bearer(text: &str) -> BearerInfo {
    let map = parse_kv(text);
    let connected = kv_first(&map, &["bearer.status.connected"]).eq_ignore_ascii_case("yes");
    let ipv4 = clean_addr(&kv_first(&map, &["bearer.ipv4-config.address"]));
    let ipv6 = clean_addr(&kv_first(&map, &["bearer.ipv6-config.address"]));
    let ip = if ipv4.is_empty() { ipv6 } else { ipv4 };
    let seconds = kv_first(&map, &["bearer.stats.duration"])
        .split(|ch: char| !ch.is_ascii_digit())
        .find(|item| !item.is_empty())
        .and_then(|item| item.parse().ok())
        .unwrap_or(0);
    BearerInfo { connected, ip, seconds }
}

fn clean_addr(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() || value == "--" || value.eq_ignore_ascii_case("n/a") { String::new() } else { value.to_string() }
}

fn bearer_ids(map: &std::collections::BTreeMap<String, String>) -> Vec<u32> {
    let mut indexed = Vec::new();
    for (key, value) in map {
        let Some(rest) = key.strip_prefix("modem.generic.bearers.value[") else { continue };
        let Some(index_text) = rest.strip_suffix(']') else { continue };
        let Ok(index) = index_text.parse::<u32>() else { continue };
        if !value.contains("/Bearer/") {
            continue;
        }
        let Some(id) = value.rsplit('/').next().and_then(|item| item.parse::<u32>().ok()) else { continue };
        indexed.push((index, id));
    }
    indexed.sort_by_key(|(index, _)| *index);
    indexed.into_iter().map(|(_, id)| id).collect()
}

fn modes_from_map(map: &std::collections::BTreeMap<String, String>) -> Vec<ModeChoice> {
    let needle = "modem.generic.supported-modes.value[";
    let mut indexed = Vec::new();
    for (key, value) in map {
        let Some(rest) = key.strip_prefix(needle) else { continue };
        let Some(index_text) = rest.strip_suffix(']') else { continue };
        let Ok(index) = index_text.parse::<u32>() else { continue };
        if let Some(mode) = parse_mode_spec(value) {
            indexed.push((index, mode));
        }
    }
    indexed.sort_by_key(|(index, _)| *index);
    let mut found = Vec::new();
    for (_, mode) in indexed {
        if !found.iter().any(|item| item == &mode) {
            found.push(mode);
        }
    }
    found
}

pub(crate) fn parse_mode_spec(text: &str) -> Option<ModeChoice> {
    let lower = text.trim().to_ascii_lowercase();
    let (allowed_part, preferred_part) = lower.split_once(';')?;
    let allowed_text = allowed_part.trim().strip_prefix("allowed:")?.trim();
    let preferred_text = preferred_part.trim().strip_prefix("preferred:")?.trim();
    let allowed: Vec<String> = allowed_text.split(',').map(|item| item.trim().to_string()).filter(|item| !item.is_empty()).collect();
    let preferred = if preferred_text == "none" { "" } else { preferred_text };
    normalize_mode(allowed, preferred)
}

pub(crate) fn normalize_mode(allowed: Vec<String>, preferred: &str) -> Option<ModeChoice> {
    let mut allowed: Vec<String> = allowed
        .into_iter()
        .map(|item| item.trim().to_ascii_lowercase())
        .filter(|item| matches!(item.as_str(), "2g" | "3g" | "4g"))
        .collect();
    allowed.sort_by_key(|item| mode_rank(item));
    allowed.dedup();
    if allowed.is_empty() {
        return None;
    }
    if allowed.len() == 1 {
        return Some(ModeChoice { allowed, preferred: String::new() });
    }
    if !allowed.iter().any(|item| item == preferred) {
        return None;
    }
    Some(ModeChoice { allowed, preferred: preferred.to_string() })
}

fn mode_rank(mode: &str) -> u8 {
    match mode {
        "2g" => 0,
        "3g" => 1,
        "4g" => 2,
        _ => 9,
    }
}

pub(crate) fn mode_args(choice: &ModeChoice) -> Vec<String> {
    if choice.allowed.len() <= 1 {
        let mode = choice.allowed.first().map(String::as_str).unwrap_or("4g");
        vec![format!("--set-allowed-modes={mode}")]
    } else {
        vec![format!("--set-allowed-modes={}", choice.allowed.join("|")), format!("--set-preferred-mode={}", choice.preferred)]
    }
}

pub(crate) fn select_mode(supported: &[ModeChoice], allowed: &[String], preferred: &str) -> Result<ModeChoice, String> {
    let preferred = if preferred.eq_ignore_ascii_case("none") { "" } else { preferred };
    let choice = normalize_mode(allowed.to_vec(), preferred).ok_or_else(|| "error.cell.mode".to_string())?;
    if supported.iter().any(|item| item == &choice) { Ok(choice) } else { Err("error.cell.mode".into()) }
}

pub(crate) fn parse_unlock_retries(text: &str) -> PinRetries {
    let map = parse_kv(text);
    let mut pin = None;
    let mut puk = None;
    for (key, value) in &map {
        if !key.contains("unlock-retries") {
            continue;
        }
        let Some((name, count)) = split_retry(value) else { continue };
        match name.as_str() {
            "sim-pin" => pin = Some(count),
            "sim-puk" => puk = Some(count),
            _ => {}
        }
    }
    PinRetries { pin, puk }
}

fn split_retry(value: &str) -> Option<(String, u32)> {
    let (name, rest) = value.trim().rsplit_once('(')?;
    let count = rest.trim().trim_end_matches(')').trim().parse().ok()?;
    let name = name.trim().to_ascii_lowercase();
    if name.is_empty() { None } else { Some((name, count)) }
}

pub(crate) fn pin_digits(text: &str) -> bool {
    let len = text.chars().count();
    (4..=8).contains(&len) && text.chars().all(|ch| ch.is_ascii_digit())
}

pub(crate) fn puk_digits(text: &str) -> bool {
    text.len() == 8 && text.chars().all(|ch| ch.is_ascii_digit())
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
        assert_eq!(category("unknown"), Some("draft"));
        assert_eq!(category("sent"), Some("sent"));
        assert_eq!(category("receiving"), None);
        let modem = parse_modem("  Status   |             state: \u{1b}[31mfailed\u{1b}[0m\n           |     failed reason: \u{1b}[31msim-missing\u{1b}[0m\n");
        assert_eq!(modem.state, "failed");
        assert_eq!(modem.reason, "sim-missing");
    }

    #[test]
    fn rejects_bad_message() {
        assert!(clean_number("abc").is_err());
        assert_eq!(clean_number(" 138 0013 8000 ").unwrap(), "13800138000");
        assert!(clean_text("  ").is_err());
        assert_eq!(clean_text("a'b\r\nc").unwrap(), "a'b\nc");
        assert_eq!(quote_text("plain, text"), "'plain, text'");
        assert_eq!(quote_text("don't"), "\"don't\"");
        assert_eq!(quote_text("say \"hi\", don't"), "\"say 'hi', don't\"");
        assert_eq!(created_id("Successfully created new SMS: /org/freedesktop/ModemManager1/SMS/9").unwrap(), "9");
        assert_eq!(created_id("  Messaging | created sms: /org/freedesktop/ModemManager1/SMS/12").unwrap(), "12");
        assert!(created_id("error: couldn't create new SMS: 'x'").is_none());
        assert!(created_id("error").is_none());
        assert_eq!(category("stored"), Some("draft"));
        assert_eq!(category("sending"), Some("sent"));
        assert_eq!(category("receiving"), None);
        // 多行短信：续行并回正文；正文里的“number: …”不能冒充发件人。
        let detail = "  General    |   dbus path: /org/freedesktop/ModemManager1/SMS/3\n  Content    |      number: 10086\n             |        text: line one\n             | number: 99999\n             | line three\n  Properties |       state: received\n";
        let sms = parse_detail("3", detail);
        assert_eq!(sms.tel, "10086");
        assert_eq!(sms.text, "line one\nnumber: 99999\nline three");
        assert_eq!(sms.state, "received");
        let json = r#"{"sms":{"content":{"data":"--","number":"10086","text":"a\nb: c"},"dbus-path":"/x/SMS/3","properties":{"state":"received","timestamp":"2026-11-30T03:00:00+08:00"}}}"#;
        let sms = parse_detail_json("3", json).unwrap();
        assert_eq!(sms.text, "a\nb: c");
        assert_eq!(sms.tel, "10086");
        assert!(parse_detail_json("3", "not json").is_none());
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

    #[test]
    fn no_network_does_not_invent_lte() {
        let (access, neighbors) = parse_qmi_radio("error: couldn't get cell location info: QMI protocol error (13): 'NoNetworkFound'\n");
        assert!(access.rat.is_empty());
        let keys: Vec<_> = access.items.iter().map(|item| item.key.as_str()).collect();
        assert_eq!(keys, ["cell.band", "cell.tac", "cell.pci", "cell.eci", "cell.earfcn", "cell.rsrp", "cell.rsrq", "cell.sinr"]);
        assert!(access.items.iter().all(|item| item.value == "-"));
        assert!(neighbors.is_empty());
    }

    #[test]
    fn reads_modem_index_and_band_lists() {
        let listed = parse_modem_indexes("    /org/freedesktop/ModemManager1/Modem/7 [Generic] QUALCOMM\n");
        assert_eq!(listed, vec![7]);
        assert!(parse_modem_indexes("No modems were found").is_empty());
        let text = "\
modem.generic.supported-bands.length : 4
modem.generic.supported-bands.value[1] : eutran-1
modem.generic.supported-bands.value[2] : eutran-3
modem.generic.supported-bands.value[4] : egsm
modem.generic.supported-bands.value[3] : eutran-8
modem.generic.current-bands : eutran-3, eutran-8, bad band
";
        let (supported, current) = parse_band_lists(text);
        assert_eq!(supported, vec!["eutran-1", "eutran-3", "eutran-8", "egsm"]);
        assert_eq!(current, vec!["eutran-3", "eutran-8"]);
        assert_eq!(normalize_bands(&supported, &["eutran-8".into(), "eutran-8".into(), "eutran-1".into()]).unwrap(), vec!["eutran-8", "eutran-1"]);
        assert_eq!(normalize_bands(&supported, &[]).unwrap_err(), "error.band.none");
        assert_eq!(normalize_bands(&supported, &["eutran-2".into()]).unwrap_err(), "error.band.unknown");
        assert_eq!(normalize_bands(&supported, &["eutran-1|eutran-3".into()]).unwrap_err(), "error.band.unknown");
        let failed = parse_band_status("modem.generic.state : failed\nmodem.generic.supported-bands.value[1] : eutran-1\n");
        assert!(!failed.ready);
        assert_eq!(failed.supported, vec!["eutran-1"]);
        let registered = parse_band_status("modem.generic.state : registered\nmodem.generic.supported-bands.value[1] : eutran-3\n");
        assert!(registered.ready);
    }

    #[test]
    fn unregistered_card_uses_the_sim_operator() {
        assert!(serving("registered"));
        assert!(serving("connected"));
        assert!(!serving("searching"));
        assert!(!serving("failed"));
        assert_eq!(format_operator("CMCC", "46007"), "CMCC (46007)");
        assert_eq!(format_operator("", ""), "");
    }

    fn link_of(text: &str, qmi: Option<&str>) -> Link {
        classify_link(&facts_from_kv(text), qmi)
    }

    #[test]
    fn registration_follows_the_measured_order() {
        let nosim = "\
modem.generic.state : failed
modem.generic.state-failed-reason : sim-missing
modem.generic.power-state : on
modem.3gpp.registration-state : idle
modem.generic.unlock-required : --
modem.generic.sim : --
";
        let link = link_of(nosim, Some("registration-denied"));
        assert_eq!(link.reg, "nosim");
        assert!(!link.sim);

        let pin = "\
modem.generic.state : locked
modem.generic.state-failed-reason : --
modem.generic.power-state : low
modem.3gpp.registration-state : unknown
modem.generic.unlock-required : sim-pin
modem.generic.unlock-retries.value[1] : sim-pin (3)
modem.generic.sim : /org/freedesktop/ModemManager1/SIM/1
";
        let link = link_of(pin, None);
        assert_eq!(link.reg, "pin");
        assert!(link.sim);
        assert!(link.airplane);

        let air = "\
modem.generic.state : disabled
modem.generic.power-state : low
modem.3gpp.registration-state : home
modem.generic.unlock-required : none
modem.generic.sim : /org/freedesktop/ModemManager1/SIM/0
";
        assert_eq!(link_of(air, None).reg, "airplane");

        let home = "\
modem.generic.state : registered
modem.generic.power-state : on
modem.3gpp.registration-state : home
modem.generic.unlock-required : none
modem.generic.sim : /org/freedesktop/ModemManager1/SIM/0
modem.generic.bearers.value[1] : /org/freedesktop/ModemManager1/Bearer/2
";
        let link = link_of(home, Some("registration-denied"));
        assert_eq!(link.reg, "home");
        assert!(link.sim);
        assert_eq!(facts_from_kv(home).bearers, vec![2]);

        let roam = "\
modem.generic.state : connected
modem.generic.power-state : on
modem.3gpp.registration-state : roaming
modem.generic.unlock-required : none
modem.generic.sim : /org/freedesktop/ModemManager1/SIM/0
";
        assert_eq!(link_of(roam, None).reg, "roaming");

        let searching = "\
modem.generic.state : searching
modem.generic.power-state : on
modem.3gpp.registration-state : searching
modem.generic.unlock-required : none
modem.generic.sim : /org/freedesktop/ModemManager1/SIM/0
";
        assert_eq!(link_of(searching, Some("registration-denied")).reg, "denied");
        assert_eq!(link_of(searching, Some("not-registered-searching")).reg, "searching");
        assert_eq!(link_of(searching, Some("registered")).reg, "searching");
        assert_eq!(link_of(searching, None).reg, "searching");

        let mut missing = ModemFacts::default();
        assert_eq!(classify_link(&missing, None).reg, "offline");
        missing.present = false;
        assert!(!sim_present(&missing));
    }

    #[test]
    fn serving_system_and_bearer_use_the_measured_lines() {
        let text = "\
[/dev/wwan0qmi0] Successfully got serving system:
\tRegistration state: 'registration-denied'
\tCS: 'detached'
\tPS: 'detached'
\tRoaming status: 'off'
";
        assert_eq!(parse_serving_registration(text).as_deref(), Some("registration-denied"));
        assert_eq!(parse_serving_registration("\tRegistration state: 'registered'\n\tRoaming status: 'on'\n").as_deref(), Some("registered"));
        assert!(parse_serving_registration("error: couldn't get serving system").is_none());
        let bearer = "\
bearer.status.connected : yes
bearer.status.interface : wwan0
bearer.ipv4-config.address : 10.8.0.2
bearer.ipv6-config.address : --
bearer.stats.duration : 125
";
        assert_eq!(parse_bearer(bearer), BearerInfo { connected: true, ip: "10.8.0.2".into(), seconds: 125 });
        assert!(!parse_bearer("bearer.status.connected : no\nbearer.ipv4-config.address : --\n").connected);
    }

    #[test]
    fn supported_modes_become_mmcli_arguments() {
        let text = "\
modem.generic.supported-modes.value[1] : allowed: 2g; preferred: none
modem.generic.supported-modes.value[2] : allowed: 3g; preferred: none
modem.generic.supported-modes.value[3] : allowed: 4g; preferred: none
modem.generic.supported-modes.value[4] : allowed: 2g, 3g; preferred: 3g
modem.generic.supported-modes.value[5] : allowed: 2g, 4g; preferred: 4g
modem.generic.supported-modes.value[6] : allowed: 3g, 4g; preferred: 4g
modem.generic.supported-modes.value[7] : allowed: 2g, 3g, 4g; preferred: 4g
modem.generic.supported-modes.value[8] : allowed: 2g, 3g, 4g; preferred: 3g
modem.generic.supported-modes.value[9] : allowed: 2g, 3g, 4g; preferred: 2g
modem.generic.current-modes : allowed: 4g; preferred: none
";
        let facts = facts_from_kv(text);
        assert_eq!(facts.modes.len(), 9);
        assert_eq!(facts.current, Some(ModeChoice { allowed: vec!["4g".into()], preferred: String::new() }));
        let only = facts.modes.iter().find(|item| item.allowed == ["4g"]).unwrap();
        assert_eq!(mode_args(only), vec!["--set-allowed-modes=4g"]);
        let prefer = select_mode(&facts.modes, &["4g".into(), "2g".into(), "3g".into()], "4g").unwrap();
        assert_eq!(prefer.allowed, vec!["2g", "3g", "4g"]);
        assert_eq!(mode_args(&prefer), vec!["--set-allowed-modes=2g|3g|4g".to_string(), "--set-preferred-mode=4g".to_string()]);
        assert_eq!(select_mode(&facts.modes, &["3g".into(), "2g".into()], "3g").unwrap().preferred, "3g");
        assert!(select_mode(&facts.modes, &["5g".into()], "").is_err());
        assert!(select_mode(&facts.modes, &["2g".into(), "4g".into()], "2g").is_err());
        assert!(parse_mode_spec("allowed: 2g, 3g, 4g; preferred: none").is_none());
        assert!(facts.modes.iter().any(|item| item.allowed == ["2g", "3g", "4g"] && item.preferred == "2g"));
    }

    #[test]
    fn pin_and_puk_are_digits_and_retries_parse() {
        assert!(pin_digits("1234"));
        assert!(pin_digits("12345678"));
        assert!(!pin_digits("123"));
        assert!(!pin_digits("123456789"));
        assert!(!pin_digits("12a4"));
        assert!(!pin_digits(""));
        assert!(puk_digits("12345678"));
        assert!(!puk_digits("1234567"));
        assert!(!puk_digits("123456789"));
        assert!(!puk_digits("1234567a"));
        let text = "\
modem.generic.unlock-required : sim-pin
modem.generic.unlock-retries.value[1] : sim-pin (3)
modem.generic.unlock-retries.value[2] : sim-puk (10)
modem.generic.unlock-retries.value[3] : sim-pin2 (4)
";
        assert_eq!(parse_unlock_retries(text), PinRetries { pin: Some(3), puk: Some(10) });
        assert_eq!(parse_unlock_retries("modem.generic.unlock-retries.value[1] : sim-pin (1)\n").pin, Some(1));
        assert_eq!(parse_unlock_retries("modem.generic.unlock-retries.value[1] : --\n"), PinRetries { pin: None, puk: None });
        assert_eq!(sim_index("/org/freedesktop/ModemManager1/SIM/12"), Some(12));
        assert_eq!(sim_index("--"), None);
        assert_eq!(sim_index("/org/freedesktop/ModemManager1/SIM/--"), None);
    }
}
