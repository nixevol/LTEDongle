pub const SHELL: &str = include_str!("shell.html");
pub const LOGIN: &str = include_str!("login.html");
pub const WELCOME: &str = include_str!("welcome.html");
pub const SENT: &str = include_str!("sent.html");
pub const DRAFT: &str = include_str!("draft.html");
pub const COMPOSE: &str = include_str!("compose.html");
pub const INBOX: &str = include_str!("inbox.html");
pub const HISTORY: &str = include_str!("history.html");
pub const VIEW: &str = include_str!("view.html");
pub const EDIT: &str = include_str!("edit.html");
pub const EMAIL: &str = include_str!("email.html");
pub const WECHAT: &str = include_str!("wechat.html");
pub const PUSHPLUS: &str = include_str!("pushplus.html");
pub const TELEGRAM: &str = include_str!("telegram.html");
pub const DINGTALK: &str = include_str!("dingtalk.html");
pub const PASSWORD: &str = include_str!("password.html");
pub const IMEI: &str = include_str!("imei.html");
pub const WIFI: &str = include_str!("wifi.html");
pub const SETTINGS: &str = include_str!("settings.html");

pub fn render(template: &str, text: &[(&str, &str)], raw: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (key, value) in text {
        out = out.replace(&format!("{{{{{key}}}}}"), &escape(value));
    }
    for (key, value) in raw {
        out = out.replace(&format!("{{{{{key}}}}}"), value);
    }
    out.replace("{{js}}", "")
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
