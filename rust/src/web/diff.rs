//! 工具改动：把 upstream 给的 unified patch 拆成带行号的行，并预生成并排视图的行对。
//!
//! upstream 在 `state.metadata` 里已经算好改动内容：
//!   edit / patch : `{files:[{file,status,additions,deletions,patch}],truncated}`
//! 这里只做解析与截断，不重新计算差异。

use serde_json::Value;

use crate::web::highlight;

const MAX_LINES_PER_FILE: usize = 300;
const MAX_LINES_TOTAL: usize = 800;
const MAX_FILES: usize = 20;

/// diff 视图三态：`auto` 按容器宽度切换，`split` / `unified` 强制一种。
///
/// `auto` 时服务端同时输出两套表格，由 CSS 容器查询决定显示哪一套，
/// 无脚本也能跟随窗口与分栏宽度；阈值与 JS 版 `DIFF_SPLIT_MIN_PX` 一致。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DiffMode {
    Auto,
    Split,
    Unified,
}

impl DiffMode {
    pub fn parse(value: Option<&str>) -> Option<Self> {
        match value? {
            "auto" => Some(Self::Auto),
            "split" => Some(Self::Split),
            "unified" => Some(Self::Unified),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Split => "split",
            Self::Unified => "unified",
        }
    }
}

/// 查询参数优先，其次 cli.json 的偏好，最后退回 `auto`。
///
/// 偏好里的 `split` 与 JS 版一致，只表示「允许并排」，仍按容器宽度决定；
/// 只有 `unified` 固定为统一视图。查询参数 `split` 则是显式强制并排。
pub fn mode_of(param: Option<&str>, pref: Option<&str>) -> DiffMode {
    if let Some(mode) = DiffMode::parse(param) {
        return mode;
    }
    match DiffMode::parse(pref) {
        Some(DiffMode::Unified) => DiffMode::Unified,
        _ => DiffMode::Auto,
    }
}

pub struct DiffView {
    pub files: Vec<DiffFile>,
}

pub struct DiffFile {
    pub path: String,
    pub status: &'static str,
    pub additions: u64,
    pub deletions: u64,
    pub unified: Vec<DiffLine>,
    pub split: Vec<DiffPair>,
    pub omitted: bool,
}

pub struct DiffLine {
    pub kind: &'static str,
    pub old_no: String,
    pub new_no: String,
    pub text: String,
    pub html: String,
}

pub struct DiffPair {
    pub kind: &'static str,
    pub old_no: String,
    pub new_no: String,
    #[allow(dead_code)]
    pub old_text: String,
    #[allow(dead_code)]
    pub new_text: String,
    pub old_html: String,
    pub new_html: String,
}

/// 从工具 `state.metadata` 取改动。没有 `files` 时返回 `None`。
pub fn from_metadata(metadata: &Value, truncate: bool) -> Option<DiffView> {
    let files = metadata.get("files")?.as_array()?;
    if files.is_empty() {
        return None;
    }
    Some(from_files(files, truncate))
}

/// 上游 `/api/session/{id}/diff` 的 `data` 数组：每项是 `{file,patch,additions,deletions,status}`。
pub fn from_files(files: &[Value], truncate: bool) -> DiffView {
    let mut out = Vec::new();
    let mut total = 0usize;
    for item in files.iter().take(MAX_FILES) {
        let path = item
            .get("file")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let status = match item.get("status").and_then(|v| v.as_str()) {
            Some("added") => "新增",
            Some("deleted") => "删除",
            _ => "修改",
        };
        let additions = item.get("additions").and_then(|v| v.as_u64()).unwrap_or(0);
        let deletions = item.get("deletions").and_then(|v| v.as_u64()).unwrap_or(0);
        let patch = item.get("patch").and_then(|v| v.as_str()).unwrap_or("");
        let lang = highlight::language(&path);
        let limit = if truncate {
            MAX_LINES_PER_FILE.min(MAX_LINES_TOTAL.saturating_sub(total))
        } else {
            usize::MAX
        };
        let (unified, split, cut) = parse_patch(patch, limit, lang);
        total += unified.len();
        out.push(DiffFile {
            path,
            status,
            additions,
            deletions,
            unified,
            split,
            omitted: cut,
        });
    }
    if files.len() > MAX_FILES {
        if let Some(last) = out.last_mut() {
            last.omitted = true;
        }
    }
    DiffView { files: out }
}

fn parse_patch(patch: &str, limit: usize, lang: &str) -> (Vec<DiffLine>, Vec<DiffPair>, bool) {
    let mut lines: Vec<DiffLine> = Vec::new();
    let mut old_no = 0u64;
    let mut new_no = 0u64;
    let mut in_hunk = false;
    let mut cut = false;
    let mut rows = patch.split('\n').peekable();
    while let Some(raw) = rows.next() {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        // 补丁以换行结尾时 split 会多出一个空串；真正的空上下文行是 " "。
        if raw.is_empty() && rows.peek().is_none() {
            break;
        }
        if is_meta(raw) {
            in_hunk = false;
            continue;
        }
        if !in_hunk && (raw.starts_with("--- ") || raw.starts_with("+++ ")) {
            continue;
        }
        if let Some((a, b)) = hunk_start(raw) {
            in_hunk = true;
            old_no = a;
            new_no = b;
            if lines.len() >= limit {
                cut = true;
                break;
            }
            lines.push(DiffLine {
                kind: "hunk",
                old_no: String::new(),
                new_no: String::new(),
                text: raw.to_string(),
                html: String::new(),
            });
            continue;
        }
        if raw.starts_with('\\') {
            if lines.len() >= limit {
                cut = true;
                break;
            }
            lines.push(DiffLine {
                kind: "meta",
                old_no: String::new(),
                new_no: String::new(),
                text: raw.to_string(),
                html: String::new(),
            });
            continue;
        }
        if !in_hunk {
            continue;
        }
        if lines.len() >= limit {
            cut = true;
            break;
        }
        let (kind, text, old, new) = match raw.chars().next() {
            Some('+') => ("add", &raw[1..], String::new(), new_no.to_string()),
            Some('-') => ("del", &raw[1..], old_no.to_string(), String::new()),
            Some(' ') => (
                "ctx",
                &raw[1..],
                old_no.to_string(),
                new_no.to_string(),
            ),
            _ => (
                "ctx",
                raw,
                old_no.to_string(),
                new_no.to_string(),
            ),
        };
        if kind != "add" {
            old_no += 1;
        }
        if kind != "del" {
            new_no += 1;
        }
        lines.push(DiffLine {
            kind,
            old_no: old,
            new_no: new,
            text: text.to_string(),
            html: String::new(),
        });
    }
    paint_lines(&mut lines, lang);
    let split = pair_lines(&lines);
    (lines, split, cut)
}

/// 计算删/增行的行内高亮并预生成转义好的 HTML；hunk 与上下文行只着色不点亮。
fn paint_lines(lines: &mut [DiffLine], lang: &str) {
    let mut ranges: Vec<Vec<(usize, usize)>> = vec![Vec::new(); lines.len()];
    let mut i = 0;
    while i < lines.len() {
        if lines[i].kind != "del" {
            i += 1;
            continue;
        }
        let del_start = i;
        while i < lines.len() && lines[i].kind == "del" {
            i += 1;
        }
        let add_start = i;
        while i < lines.len() && lines[i].kind == "add" {
            i += 1;
        }
        let n = (add_start - del_start).min(i - add_start);
        for k in 0..n {
            let (del, add) =
                highlight::inline_ranges(&lines[del_start + k].text, &lines[add_start + k].text);
            ranges[del_start + k] = del;
            ranges[add_start + k] = add;
        }
    }
    for (line, highlight) in lines.iter_mut().zip(ranges.iter()) {
        line.html = if matches!(line.kind, "hunk" | "meta") {
            highlight::paint(&line.text, "", &[])
        } else {
            highlight::paint(&line.text, lang, highlight)
        };
    }
}

/// 把删/增行按位置配成左右两栏；中间夹着上下文时另起一段。
fn pair_lines(lines: &[DiffLine]) -> Vec<DiffPair> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = &lines[i];
        match line.kind {
            "hunk" | "meta" => {
                out.push(DiffPair {
                    kind: line.kind,
                    old_no: String::new(),
                    new_no: String::new(),
                    old_text: line.text.clone(),
                    new_text: String::new(),
                    old_html: line.html.clone(),
                    new_html: String::new(),
                });
                i += 1;
            }
            "ctx" => {
                out.push(DiffPair {
                    kind: "ctx",
                    old_no: line.old_no.clone(),
                    new_no: line.new_no.clone(),
                    old_text: line.text.clone(),
                    new_text: line.text.clone(),
                    old_html: line.html.clone(),
                    new_html: line.html.clone(),
                });
                i += 1;
            }
            _ => {
                let start = i;
                while i < lines.len() && (lines[i].kind == "del" || lines[i].kind == "add") {
                    i += 1;
                }
                let run = &lines[start..i];
                let dels: Vec<&DiffLine> = run.iter().filter(|l| l.kind == "del").collect();
                let adds: Vec<&DiffLine> = run.iter().filter(|l| l.kind == "add").collect();
                let n = dels.len().max(adds.len());
                for k in 0..n {
                    let d = dels.get(k);
                    let a = adds.get(k);
                    let kind = match (d, a) {
                        (Some(_), Some(_)) => "change",
                        (Some(_), None) => "del",
                        _ => "add",
                    };
                    out.push(DiffPair {
                        kind,
                        old_no: d.map(|l| l.old_no.clone()).unwrap_or_default(),
                        new_no: a.map(|l| l.new_no.clone()).unwrap_or_default(),
                        old_text: d.map(|l| l.text.clone()).unwrap_or_default(),
                        new_text: a.map(|l| l.text.clone()).unwrap_or_default(),
                        old_html: d.map(|l| l.html.clone()).unwrap_or_default(),
                        new_html: a.map(|l| l.html.clone()).unwrap_or_default(),
                    });
                }
            }
        }
    }
    out
}

fn is_meta(raw: &str) -> bool {
    raw.starts_with("Index: ")
        || raw.starts_with("diff --git ")
        || raw.starts_with("index ")
        || raw.chars().all(|c| c == '=')
            && raw.len() >= 3
}

fn hunk_start(raw: &str) -> Option<(u64, u64)> {
    let rest = raw.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(' ')?;
    let rest = rest.strip_prefix('+')?;
    let new = rest.split(' ').next()?;
    let old_start = old.split(',').next()?.parse().ok()?;
    let new_start = new.split(',').next()?.parse().ok()?;
    Some((old_start, new_start))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PATCH: &str = "Index: /tmp/a.txt\n===================================================================\n--- /tmp/a.txt\n+++ /tmp/a.txt\n@@ -1,3 +1,4 @@\n one\n-two\n+TWO\n+extra\n three\n";

    #[test]
    fn parses_numbered_lines() {
        let md = json!({"files":[{"file":"/tmp/a.txt","status":"modified","additions":2,"deletions":1,"patch":PATCH}],"truncated":false});
        let view = from_metadata(&md, true).unwrap();
        assert_eq!(view.files.len(), 1);
        let f = &view.files[0];
        assert_eq!(f.status, "修改");
        assert_eq!(f.additions, 2);
        assert_eq!(f.deletions, 1);
        let kinds: Vec<&str> = f.unified.iter().map(|l| l.kind).collect();
        assert_eq!(kinds, ["hunk", "ctx", "del", "add", "add", "ctx"]);
        assert_eq!(f.unified[1].old_no, "1");
        assert_eq!(f.unified[1].new_no, "1");
        assert_eq!(f.unified[2].old_no, "2");
        assert_eq!(f.unified[2].new_no, "");
        assert_eq!(f.unified[3].old_no, "");
        assert_eq!(f.unified[3].new_no, "2");
        assert_eq!(f.unified[4].new_no, "3");
        assert_eq!(f.unified[5].old_no, "3");
        assert_eq!(f.unified[5].new_no, "4");
        assert!(!f.omitted);
    }

    #[test]
    fn pairs_del_and_add_for_split_view() {
        let md = json!({"files":[{"file":"a","status":"added","patch":PATCH}]});
        let view = from_metadata(&md, true).unwrap();
        let rows = &view.files[0].split;
        let change = rows.iter().find(|r| r.kind == "change").unwrap();
        assert_eq!(change.old_text, "two");
        assert_eq!(change.new_text, "TWO");
        assert!(change.old_html.contains("<span class=\"hl\">two</span>"));
        assert!(change.new_html.contains("<span class=\"hl\">TWO</span>"));
        let add_only = rows.iter().filter(|r| r.kind == "add").count();
        assert_eq!(add_only, 1);
        assert_eq!(view.files[0].status, "新增");
    }

    #[test]
    fn truncates_long_patch() {
        let mut patch = String::from("@@ -1,1 +1,1 @@\n");
        for i in 0..1000 {
            patch.push_str(&format!("+line {i}\n"));
        }
        let md = json!({"files":[{"file":"a","patch":patch}]});
        let view = from_metadata(&md, true).unwrap();
        assert!(view.files[0].omitted);
        assert_eq!(view.files[0].unified.len(), MAX_LINES_PER_FILE);
        let full = from_metadata(&md, false).unwrap();
        assert!(!full.files[0].omitted);
        assert_eq!(full.files[0].unified.len(), 1001);
    }

    #[test]
    fn missing_files_returns_none() {
        assert!(from_metadata(&json!({}), true).is_none());
        assert!(from_metadata(&json!({"files":[]}), true).is_none());
    }
}
