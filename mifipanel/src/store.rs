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

/// 历史收信和“已转发”记录各留最近这么多条，免得文件无限变大。
const HISTORY_MAX: usize = 2000;
const FORWARDED_MAX: usize = 500;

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
        let path = settings_path(&root);
        let settings = match read_json::<Settings>(&path) {
            Ok(settings) => settings,
            Err(err) => {
                // 文件坏了也要能启动，否则面板打不开，用户连修的地方都没有。坏文件留一份备查。
                if path.is_file() {
                    eprintln!("配置文件读不出来（{err}），已恢复为初始配置，原文件另存为 settings.json.bad");
                    let _ = fs::rename(&path, root.join("settings.json.bad"));
                }
                let settings = Settings::fresh();
                write_json(&path, &settings)?;
                settings
            }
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
        if self.history.len() > HISTORY_MAX {
            let extra = self.history.len() - HISTORY_MAX;
            self.history.drain(..extra);
        }
        write_json(&history_path(&self.root), &self.history)?;
        Ok(true)
    }

    pub fn delete_history(&mut self, sid: &str) -> Result<(), String> {
        self.history.retain(|item| item.sid != sid);
        write_json(&history_path(&self.root), &self.history)
    }

    /// 一次删掉多条历史收信，只写一次盘。没找到的编号算失败。
    pub fn delete_history_ids(&mut self, ids: &[String]) -> Result<(usize, usize), String> {
        let mut success = 0usize;
        let mut failed = 0usize;
        let mut remove = Vec::new();
        for id in ids {
            if self.history.iter().any(|item| item.sid == *id) && !remove.iter().any(|seen| seen == id) {
                remove.push(id.clone());
                success += 1;
            } else {
                failed += 1;
            }
        }
        if remove.is_empty() {
            return Ok((success, failed));
        }
        let backup = self.history.clone();
        self.history.retain(|item| !remove.iter().any(|id| id == &item.sid));
        if let Err(err) = write_json(&history_path(&self.root), &self.history) {
            self.history = backup;
            return Err(err);
        }
        Ok((success, failed))
    }

    /// 清空历史收信，只写一次盘。本来就是空的则不写。
    pub fn clear_history(&mut self) -> Result<usize, String> {
        let removed = self.history.len();
        if removed == 0 {
            return Ok(0);
        }
        let backup = self.history.clone();
        self.history.clear();
        if let Err(err) = write_json(&history_path(&self.root), &self.history) {
            self.history = backup;
            return Err(err);
        }
        Ok(removed)
    }

    pub fn mark_forwarded(&mut self, sid: &str) -> Result<(), String> {
        if !self.forwarded.iter().any(|item| item == sid) {
            self.forwarded.push(sid.to_string());
        }
        if self.forwarded.len() > FORWARDED_MAX {
            let extra = self.forwarded.len() - FORWARDED_MAX;
            self.forwarded.drain(..extra);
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
    write_atomic(path, text.as_bytes()).map_err(|err| err.to_string())
}

/// 先写到旁边的临时文件、落盘，再改名顶替。随身 WiFi 随时会被拔电，直接覆盖写到一半就是个坏文件。
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("data");
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    {
        let mut file = fs::File::create(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
        }
        file.write_all(data)?;
        file.sync_all()?;
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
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
        store.set_password("abcd").unwrap();
        assert!(store.check_password("admin", "abcd"));
        assert!(store.remember(SavedSms { sid: "1".into(), tel: "1".into(), text: "a".into() }).unwrap());
        assert!(!store.remember(SavedSms { sid: "1".into(), tel: "1".into(), text: "b".into() }).unwrap());
        store.delete_history("1").unwrap();
        assert!(store.history.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn history_batch_delete_and_clear_write_the_file_once() {
        let root = std::env::temp_dir().join(format!("mifipanel-hist-batch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut store = Store::open(root.clone()).unwrap();
        for sid in ["a", "b", "c"] {
            store.remember(SavedSms { sid: sid.into(), tel: sid.into(), text: "body".into() }).unwrap();
        }
        let (ok, failed) = store.delete_history_ids(&["a".into(), "b".into(), "missing".into()]).unwrap();
        assert_eq!((ok, failed), (2, 1));
        assert_eq!(store.history.len(), 1);
        let again = Store::open(root.clone()).unwrap();
        assert_eq!(again.history.len(), 1);
        assert_eq!(again.history[0].sid, "c");
        drop(again);
        let removed = store.clear_history().unwrap();
        assert_eq!(removed, 1);
        assert!(store.history.is_empty());
        assert!(Store::open(root.clone()).unwrap().history.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_broken_settings_file_does_not_stop_startup() {
        let root = std::env::temp_dir().join(format!("mifipanel-broken-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(settings_path(&root), "{\"username\": \"adm").unwrap();
        let store = Store::open(root.clone()).unwrap();
        assert!(store.check_password("admin", "admin"));
        assert!(root.join("settings.json.bad").is_file());
        assert!(read_json::<Settings>(&settings_path(&root)).is_ok());
        let _ = fs::remove_dir_all(root);
    }
}
