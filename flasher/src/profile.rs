use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Profile {
    pub id: String,
    pub chip: String,
    pub vid: String,
    pub pid: String,
    pub driver_dir: PathBuf,
    pub conf_path: PathBuf,
    pub hint: String,
    pub boot_host: String,
    pub boot_model: String,
}

pub fn chip_matches(found: &str, expect: &str) -> bool {
    let found = found.trim();
    let expect = expect.trim();
    !found.is_empty() && found.eq_ignore_ascii_case(expect)
}

pub fn display(profile: &Profile) -> String {
    profile.id.clone()
}

pub fn load_all(app_dir: &Path) -> Result<Vec<Profile>, String> {
    let root = app_dir.join("devices");
    let entries = fs::read_dir(&root).map_err(|err| format!("没有型号目录：{err}"))?;
    let mut profiles = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let conf = entry.path().join("device.conf");
        if conf.is_file() {
            profiles.push(load_file(&conf, app_dir)?);
        }
    }
    profiles.sort_by(|left, right| left.id.to_lowercase().cmp(&right.id.to_lowercase()));
    if profiles.is_empty() {
        return Err("没有找到型号配置".into());
    }
    Ok(profiles)
}

pub fn remember(app_dir: &Path, id: &str) {
    let path = app_dir.join("devices").join("selected.txt");
    let _ = fs::write(path, id);
}

pub fn remembered(app_dir: &Path, profiles: &[Profile]) -> usize {
    let path = app_dir.join("devices").join("selected.txt");
    let saved = fs::read_to_string(path).unwrap_or_default();
    let saved = saved.trim();
    profiles
        .iter()
        .position(|profile| profile.id == saved)
        .unwrap_or(0)
}

fn load_file(conf: &Path, app_dir: &Path) -> Result<Profile, String> {
    let text = fs::read_to_string(conf).map_err(|err| format!("无法读取 {}：{err}", conf.display()))?;
    let mut id = String::new();
    let mut chip = String::new();
    let mut vid = String::new();
    let mut pid = String::new();
    let mut driver = String::new();
    let mut hint = String::new();
    let mut boot_host = String::new();
    let mut boot_model = String::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "id" => id = value.to_string(),
            "chip" => chip = value.to_string(),
            "vid" => vid = value.to_string(),
            "pid" => pid = value.to_string(),
            "driver" => driver = value.to_string(),
            "hint" => hint = value.to_string(),
            "boot_host" => boot_host = value.to_string(),
            "boot_model" => boot_model = value.to_string(),
            _ => {}
        }
    }
    if id.is_empty() || chip.is_empty() || !is_hex4(&vid) || !is_hex4(&pid) || driver.is_empty() || hint.is_empty() {
        return Err(format!("{} 缺少型号、芯片、USB 号、驱动目录或底部说明", conf.display()));
    }
    Ok(Profile {
        id,
        chip,
        vid: vid.to_uppercase(),
        pid: pid.to_uppercase(),
        driver_dir: app_dir.join(driver),
        conf_path: conf.to_path_buf(),
        hint,
        boot_host,
        boot_model,
    })
}

fn is_hex4(text: &str) -> bool {
    text.len() == 4 && text.chars().all(|ch| ch.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_ufi003_profile() {
        let app_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let profiles = load_all(&app_dir).expect("profile");
        let profile = profiles.iter().find(|item| item.id == "UFI003_MB_V02").expect("ufi");
        assert_eq!(profile.chip, "MSM8916");
        assert_eq!(profile.vid, "05C6");
        assert_eq!(profile.pid, "9008");
        assert_eq!(profile.hint, "设备请按住复位键然后插入电脑，列表只显示9008设备。");
        assert_eq!(profile.boot_host, "ufi003");
        assert_eq!(profile.boot_model, "UFI003 4G Modem Stick");
        assert!(chip_matches("msm8916", &profile.chip));
        assert!(!chip_matches("MSM8994", &profile.chip));
        assert!(!chip_matches("", &profile.chip));
    }
}
