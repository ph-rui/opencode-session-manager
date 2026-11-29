//! 运行参数与路径。与 server.js 顶部同名约定保持一致。

use std::path::{Path, PathBuf};

/// 版本号与 package.json 的同名版本；前端只把它显示在标题栏。
pub const PKG_VERSION: &str = env!("CARGO_PKG_VERSION");

pub const DEFAULT_ALLOW: &str = "127.0.0.0/8,::1";

pub const UPLOAD_TTL_MS: u64 = 6 * 60 * 60 * 1000;
pub const UPLOAD_PRUNE_EVERY_MS: u64 = 60 * 60 * 1000;

pub fn env_or(name: &str, default: &str) -> String {
    match std::env::var(name) {
        Ok(v) => v,
        Err(_) => default.to_string(),
    }
}

pub fn home_dir() -> PathBuf {
    if let Ok(h) = std::env::var("HOME") {
        if !h.is_empty() {
            return PathBuf::from(h);
        }
    }
    PathBuf::from("/")
}

pub fn config_dir() -> PathBuf {
    match std::env::var("OPENCODE_CONFIG_DIR") {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => home_dir().join(".config").join("opencode"),
    }
}

pub fn service_file() -> PathBuf {
    config_dir().join("service.json")
}

pub fn cli_config_file() -> PathBuf {
    config_dir().join("cli.json")
}

/// 附件暂存目录：与 Node 版同一个默认值，方便两版互相对照。
pub fn upload_dir() -> PathBuf {
    match std::env::var("OCS_UPLOAD_DIR") {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => std::env::temp_dir().join("opencode-session-manager-uploads"),
    }
}

/// public/ 的定位顺序：显式环境变量 → 可执行文件旁边 → 从可执行文件向上找
/// （cargo 的 target/debug/ocs 要退到仓库根）→ 当前工作目录及其父目录。
pub fn public_dir() -> PathBuf {
    if let Ok(v) = std::env::var("OCS_PUBLIC_DIR") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
        candidates.push(dir.join("public"));
        let mut up = dir.clone();
        for _ in 0..4 {
            if let Some(p) = up.parent() {
                up = p.to_path_buf();
                candidates.push(up.join("public"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("public"));
        if let Some(p) = cwd.parent() {
            candidates.push(p.join("public"));
        }
    }
    for c in &candidates {
        if c.join("index.html").is_file() {
            return c.clone();
        }
    }
    candidates
        .into_iter()
        .next()
        .unwrap_or_else(|| PathBuf::from("public"))
}
