//! TUI diff 偏好的只读部分（cli.json 的 diffs.view，§8.60）。
//!
//! 阶段 1 只在 /__health 里带回这个值；写入端点（PATCH /__config/diffs）留到阶段 2。

use std::path::Path;
use std::time::UNIX_EPOCH;

use serde_json::Value;

const DIFF_VIEWS: [&str; 3] = ["auto", "split", "unified"];

#[derive(Debug, Default, Clone)]
pub struct DiffView {
    pub view: Option<String>,
    pub mtime: u64,
    pub error: Option<String>,
}

pub fn read_diff_view(file: &Path) -> DiffView {
    let meta = std::fs::metadata(file);
    let mtime = match &meta {
        Ok(m) => m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
        Err(_) => 0,
    };
    if let Err(e) = &meta {
        if e.kind() == std::io::ErrorKind::NotFound {
            return DiffView::default();
        }
        return DiffView {
            view: None,
            mtime: 0,
            error: Some(format!("读不了 cli.json:{}", e)),
        };
    }
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) => {
            return DiffView {
                view: None,
                mtime,
                error: Some(format!("读不了 cli.json:{}", e)),
            }
        }
    };
    let json: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            return DiffView {
                view: None,
                mtime,
                error: Some(format!("读不了 cli.json:{}", e)),
            }
        }
    };
    let Some(obj) = json.as_object() else {
        return DiffView {
            view: None,
            mtime,
            error: Some("cli.json 顶层不是对象".to_string()),
        };
    };
    let mut view = None;
    if let Some(diffs) = obj.get("diffs") {
        if !diffs.is_null() && !diffs.is_object() {
            return DiffView {
                view: None,
                mtime,
                error: Some("cli.json 的 diffs 不是对象".to_string()),
            };
        }
        if let Some(v) = diffs.get("view") {
            if !v.is_null() {
                let Some(s) = v.as_str() else {
                    return DiffView {
                        view: None,
                        mtime,
                        error: Some("cli.json 的 diffs.view 不是 auto / split / unified".to_string()),
                    };
                };
                if !DIFF_VIEWS.contains(&s) {
                    return DiffView {
                        view: None,
                        mtime,
                        error: Some("cli.json 的 diffs.view 不是 auto / split / unified".to_string()),
                    };
                }
                view = Some(s.to_string());
            }
        }
    }
    DiffView {
        view,
        mtime,
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tmp(name: &str, body: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("ocs-cli-{}-{name}.json", std::process::id()));
        let mut f = std::fs::File::create(&p).unwrap();
        f.write_all(body.as_bytes()).unwrap();
        p
    }

    #[test]
    fn missing_file_is_not_an_error() {
        let d = read_diff_view(Path::new("/nonexistent/cli.json"));
        assert!(d.view.is_none());
        assert!(d.error.is_none());
    }

    #[test]
    fn reads_valid_view() {
        let p = tmp("ok", r#"{"diffs":{"view":"split"}}"#);
        assert_eq!(read_diff_view(&p).view.as_deref(), Some("split"));
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn rejects_unknown_view() {
        let p = tmp("bad", r#"{"diffs":{"view":"sideways"}}"#);
        let d = read_diff_view(&p);
        assert!(d.view.is_none());
        assert!(d.error.unwrap().contains("auto / split / unified"));
        let _ = std::fs::remove_file(p);
    }
}
