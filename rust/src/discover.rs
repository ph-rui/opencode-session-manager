//! 服务发现与鉴权：跑一次 `opencode service status` 拿地址，从 service.json 拿密码。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use base64::Engine;
use tokio::sync::Mutex;

const FRESH_MS: Duration = Duration::from_secs(30);

#[derive(Default, Clone, Debug)]
pub struct Snapshot {
    pub base: Option<String>,
    pub password: Option<String>,
    pub error: Option<String>,
}

#[derive(Default)]
struct Inner {
    base: Option<String>,
    password: Option<String>,
    discovered_at: Option<Instant>,
    error: Option<String>,
}

pub struct Discovery {
    inner: Mutex<Inner>,
    service_file: PathBuf,
}

impl Discovery {
    pub fn new(service_file: PathBuf) -> Self {
        Discovery {
            inner: Mutex::new(Inner::default()),
            service_file,
        }
    }

    /// Node 版同名语义：30 秒内且地址密码都有就直接用；force 时重读重查。
    pub async fn ensure(&self, force: bool) -> Snapshot {
        let mut st = self.inner.lock().await;
        let fresh = st
            .discovered_at
            .map(|t| t.elapsed() < FRESH_MS)
            .unwrap_or(false);
        if !force && st.base.is_some() && st.password.is_some() && fresh {
            return Snapshot {
                base: st.base.clone(),
                password: st.password.clone(),
                error: st.error.clone(),
            };
        }
        st.password = read_password(&self.service_file);
        let base = discover_base().await;
        if base.is_some() {
            st.base = base.clone();
        }
        st.discovered_at = Some(Instant::now());
        st.error = if base.is_some() {
            None
        } else {
            Some("`opencode service status` 未返回地址(服务可能未运行)".to_string())
        };
        Snapshot {
            base: st.base.clone(),
            password: st.password.clone(),
            error: st.error.clone(),
        }
    }
}

fn read_password(file: &PathBuf) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    json.get("password")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

async fn discover_base() -> Option<String> {
    let mut cmd = tokio::process::Command::new("opencode");
    cmd.args(["service", "status"]);
    cmd.kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(8), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let start = {
        let a = stdout.find("http://");
        let b = stdout.find("https://");
        match (a, b) {
            (Some(x), Some(y)) => Some(x.min(y)),
            (Some(x), None) => Some(x),
            (None, Some(y)) => Some(y),
            (None, None) => None,
        }
    }?;
    let rest = &stdout[start..];
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '\'' || c == '"')
        .unwrap_or(rest.len());
    let url = rest[..end].trim_end_matches('/');
    if url.len() <= "https://".len() {
        return None;
    }
    Some(url.to_string())
}

pub fn auth_header(password: &Option<String>) -> String {
    let raw = format!("opencode:{}", password.as_deref().unwrap_or(""));
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(raw)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_header_matches_node() {
        // base64("opencode:secret")
        assert_eq!(auth_header(&Some("secret".into())), "Basic b3BlbmNvZGU6c2VjcmV0");
        assert_eq!(auth_header(&None), "Basic b3BlbmNvZGU6");
    }
}
