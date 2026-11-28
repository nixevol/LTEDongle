use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EmailForward {
    pub enabled: bool,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub account: String,
    pub secret: String,
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WechatForward {
    pub enabled: bool,
    pub corp_id: String,
    pub agent_id: String,
    pub secret: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PushPlusForward {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub token: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TelegramForward {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub chat_id: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DingTalkForward {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub secret: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    pub username: String,
    pub password_hash: String,
    pub email: EmailForward,
    pub wechat: WechatForward,
    #[serde(default)]
    pub pushplus: PushPlusForward,
    #[serde(default)]
    pub telegram: TelegramForward,
    #[serde(default)]
    pub dingtalk: DingTalkForward,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedSms {
    pub sid: String,
    pub tel: String,
    pub text: String,
}

pub struct Store {
    root: PathBuf,
    pub settings: Settings,
    pub history: Vec<SavedSms>,
    pub forwarded: Vec<String>,
}

impl Store {
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn open(root: PathBuf) -> Result<Self, String> {
        fs::create_dir_all(&root).map_err(|err| err.to_string())?;
        let settings = if settings_path(&root).is_file() {
            read_json(&settings_path(&root))?
        } else {
            let settings = Settings::fresh();
            write_json(&settings_path(&root), &settings)?;
            settings
        };
        let history = if history_path(&root).is_file() {
            read_json(&history_path(&root)).unwrap_or_default()
        } else {
            Vec::new()
        };
        let forwarded = if forwarded_path(&root).is_file() {
            read_json(&forwarded_path(&root)).unwrap_or_default()
        } else {
            Vec::new()
        };
        Ok(Self { root, settings, history, forwarded })
    }

    pub fn check_password(&self, username: &str, password: &str) -> bool {
        self.settings.username == username && self.settings.password_hash == hash_password(password)
    }

    pub fn change_password(&mut self, old: &str, new_password: &str) -> Result<(), String> {
        if !self.check_password(&self.settings.username, old) {
            return Err("error.password.old".into());
        }
        if new_password.is_empty() {
            return Err("error.password.empty".into());
        }
        self.settings.password_hash = hash_password(new_password);
        self.save_settings()
    }

    pub fn set_password(&mut self, password: &str) -> Result<(), String> {
        if password.is_empty() {
            return Err("error.password.empty".into());
        }
        self.settings.password_hash = hash_password(password);
        self.save_settings()
    }

    pub fn save_settings(&self) -> Result<(), String> {
        write_json(&settings_path(&self.root), &self.settings)
    }

    pub fn remember(&mut self, item: SavedSms) -> Result<bool, String> {
        if self.history.iter().any(|saved| saved.sid == item.sid) {
            return Ok(false);
        }
        self.history.push(item);
        write_json(&history_path(&self.root), &self.history)?;
        Ok(true)
    }

    pub fn delete_history(&mut self, sid: &str) -> Result<(), String> {
        self.history.retain(|item| item.sid != sid);
        write_json(&history_path(&self.root), &self.history)
    }

    pub fn mark_forwarded(&mut self, sid: &str) -> Result<(), String> {
        if !self.forwarded.iter().any(|item| item == sid) {
            self.forwarded.push(sid.to_string());
        }
        write_json(&forwarded_path(&self.root), &self.forwarded)
    }

    pub fn already_forwarded(&self, sid: &str) -> bool {
        self.forwarded.iter().any(|item| item == sid)
    }
}

impl Settings {
    fn fresh() -> Self {
        Self {
            username: "admin".into(),
            password_hash: hash_password("admin"),
            email: EmailForward {
                enabled: false,
                smtp_host: String::new(),
                smtp_port: 587,
                account: String::new(),
                secret: String::new(),
                from: String::new(),
                to: String::new(),
            },
            wechat: WechatForward {
                enabled: false,
                corp_id: String::new(),
                agent_id: String::new(),
                secret: String::new(),
            },
            pushplus: PushPlusForward::default(),
            telegram: TelegramForward::default(),
            dingtalk: DingTalkForward::default(),
        }
    }
}

pub fn hash_password(password: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"mifipanel:");
    hasher.update(password.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn settings_path(root: &Path) -> PathBuf {
    root.join("settings.json")
}

fn history_path(root: &Path) -> PathBuf {
    root.join("smssaved.json")
}

fn forwarded_path(root: &Path) -> PathBuf {
    root.join("forwarded.json")
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, String> {
    let text = fs::read_to_string(path).map_err(|err| err.to_string())?;
    serde_json::from_str(&text).map_err(|err| err.to_string())
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|err| err.to_string())?;
    fs::write(path, text).map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_roundtrip_and_history() {
        let root = std::env::temp_dir().join(format!("mifipanel-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut store = Store::open(root.clone()).unwrap();
        assert!(store.check_password("admin", "admin"));
        assert!(!store.check_password("admin", "nope"));
        store.change_password("admin", "abcd").unwrap();
        assert!(store.check_password("admin", "abcd"));
        assert!(store.remember(SavedSms { sid: "1".into(), tel: "1".into(), text: "a".into() }).unwrap());
        assert!(!store.remember(SavedSms { sid: "1".into(), tel: "1".into(), text: "b".into() }).unwrap());
        store.delete_history("1").unwrap();
        assert!(store.history.is_empty());
        let _ = fs::remove_dir_all(root);
    }
}
