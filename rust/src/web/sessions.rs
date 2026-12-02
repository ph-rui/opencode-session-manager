//! 会话行的提取与显示规则：上游 JSON → 模板可直接使用的值。

use serde_json::Value;

pub struct SessionRow {
    pub id: String,
    pub title: String,
    pub directory: String,
    pub model: String,
    pub tokens: String,
    pub updated_ms: u64,
    pub running: bool,
    pub archived: bool,
    pub pinned: bool,
}

pub fn rows_from(value: &Value) -> Vec<SessionRow> {
    value
        .get("data")
        .and_then(|v| v.as_array())
        .map(|list| list.iter().filter_map(row_from).collect())
        .unwrap_or_default()
}

/// 与 JS 的真值判断一致：`archived` 存成时间戳、布尔或字符串都算已归档。
fn truthy(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(v)) => *v,
        Some(Value::Number(v)) => v.as_u64().map(|n| n > 0).unwrap_or(false),
        Some(Value::String(v)) => !v.is_empty() && v != "0" && v != "false",
        Some(Value::Null) | None => false,
        Some(_) => true,
    }
}

fn row_from(value: &Value) -> Option<SessionRow> {
    let id = value.get("id")?.as_str()?.to_string();
    let title = value
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("(无标题)")
        .to_string();
    let directory = value
        .get("location")
        .and_then(|v| v.get("directory"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let model = match (
        value
            .get("model")
            .and_then(|v| v.get("providerID"))
            .and_then(|v| v.as_str()),
        value
            .get("model")
            .and_then(|v| v.get("id"))
            .and_then(|v| v.as_str()),
    ) {
        (Some(provider), Some(id)) => format!("{provider}/{id}"),
        (None, Some(id)) => id.to_string(),
        (Some(provider), None) => provider.to_string(),
        (None, None) => String::new(),
    };
    // 与旧版 fmtTokens 一致：只算 input + output，按千分位显示；没有 tokens 字段就留空。
    let tokens = value.get("tokens").map(|t| {
        let sum = ["input", "output"]
            .iter()
            .filter_map(|key| t.get(*key).and_then(|v| v.as_u64()))
            .sum::<u64>();
        thousands(sum)
    });
    let time = value.get("time");
    let updated_ms = time
        .and_then(|t| t.get("updated"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let pinned = value
        .get("metadata")
        .and_then(|v| v.get("sessionManager"))
        .and_then(|v| v.get("pinned"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let busy = time
        .and_then(|t| t.get("busy"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let idle = time
        .and_then(|t| t.get("idle"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    // 两版归档存放位置不同：JS 版写 metadata.ocs.archived，Rust 版写顶层 archived
    // （上游会落到 time.archived）。读取时两处都认，才能看到对方归档过的会话。
    let archived = truthy(time.and_then(|t| t.get("archived")))
        || truthy(
            value
                .get("metadata")
                .and_then(|m| m.get("ocs"))
                .and_then(|o| o.get("archived")),
        );
    Some(SessionRow {
        id,
        title,
        directory,
        model,
        tokens: tokens.unwrap_or_default(),
        updated_ms,
        running: busy > idle,
        archived,
        pinned,
    })
}

/// 工程目录下拉的一项。选中状态在这里算好，模板只做输出。
pub struct DirOption {
    pub name: String,
    pub selected: bool,
}

/// 工程目录下拉的选项：结果里出现过的目录去重排序，当前筛选值即使不在结果里也保留。
pub fn dir_options<'a>(dirs: impl Iterator<Item = &'a str>, current: &str) -> Vec<DirOption> {
    let mut names: Vec<String> = Vec::new();
    for dir in dirs {
        if dir.is_empty() || names.iter().any(|seen| seen == dir) {
            continue;
        }
        names.push(dir.to_string());
    }
    names.sort();
    if !current.is_empty() && !names.iter().any(|seen| seen == current) {
        names.insert(0, current.to_string());
    }
    names
        .into_iter()
        .map(|name| DirOption {
            selected: name == current,
            name,
        })
        .collect()
}

/// 千分位：3962362 → "3,962,362"。
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// 相对时间：一分钟内按秒，之后按分钟 / 小时 / 天，30 天以上给日期（UTC）。
pub fn rel_time(now_ms: u64, ts_ms: u64) -> String {
    if ts_ms == 0 {
        return "—".to_string();
    }
    if ts_ms >= now_ms {
        return "刚刚".to_string();
    }
    let secs = (now_ms - ts_ms) / 1000;
    if secs < 60 {
        format!("{secs} 秒前")
    } else if secs < 3600 {
        format!("{} 分钟前", secs / 60)
    } else if secs < 86_400 {
        format!("{} 小时前", secs / 3600)
    } else if secs < 30 * 86_400 {
        format!("{} 天前", secs / 86_400)
    } else {
        utc_date(ts_ms)
    }
}

fn utc_date(ms: u64) -> String {
    let (year, month, day) = civil_from_days((ms / 86_400_000) as i64);
    format!("{year:04}/{month:02}/{day:02}")
}

/// Howard Hinnant 的 civil_from_days：把 1970-01-01 起的天数换成公历日期。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rows_from_reads_fields() {
        let value = json!({
            "data": [
                {
                    "id": "ses_a",
                    "title": "  会话 A  ",
                    "model": {"providerID": "p", "id": "m"},
                    "location": {"directory": "/tmp/a"},
                    "tokens": {"input": 1234, "output": 66},
                    "time": {"updated": 11, "busy": 20, "idle": 10, "archived": 99}
                },
                {"id": "ses_b"},
                {"title": "缺少 id"},
                {"id": "ses_c", "title": "", "time": {"updated": 5}},
                {"id": "ses_d", "title": "JS 归档", "metadata": {"ocs": {"archived": 123}}}
            ]
        });
        let rows = rows_from(&value);
        assert_eq!(rows.len(), 4);
        assert!(rows[3].archived);
        assert_eq!(rows[0].id, "ses_a");
        assert_eq!(rows[0].title, "会话 A");
        assert_eq!(rows[0].model, "p/m");
        assert_eq!(rows[0].directory, "/tmp/a");
        assert_eq!(rows[0].tokens, "1,300");
        assert!(rows[0].running);
        assert!(rows[0].archived);
        assert_eq!(rows[1].id, "ses_b");
        assert_eq!(rows[1].title, "(无标题)");
        assert_eq!(rows[2].id, "ses_c");
        assert_eq!(rows[2].title, "(无标题)");
        assert_eq!(rows[2].tokens, "");
        assert!(!rows[2].running);
        assert!(!rows[2].archived);
    }

    #[test]
    fn dir_options_dedupes_sorts_and_keeps_current() {
        let dirs: Vec<String> = dir_options(
            ["/b", "/a", "", "/b", "/a", "/c"].into_iter(),
            "/gone",
        )
        .into_iter()
        .map(|d| d.name)
        .collect();
        assert_eq!(dirs, vec!["/gone", "/a", "/b", "/c"]);

        let opts = dir_options(["/b", "/a"].into_iter(), "/b");
        assert_eq!(opts.len(), 2);
        assert!(opts[1].selected && opts[1].name == "/b");
        assert!(!opts[0].selected);
        assert!(dir_options(std::iter::empty(), "").is_empty());
    }

    #[test]
    fn thousands_separates_groups() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(3962362), "3,962,362");
    }

    #[test]
    fn rows_from_tolerates_missing_data() {
        assert!(rows_from(&json!({})).is_empty());
        assert!(rows_from(&json!({"data": "x"})).is_empty());
    }

    #[test]
    fn rel_time_buckets() {
        let ts = 1_700_000_000_000u64;
        assert_eq!(rel_time(ts + 30_000, ts), "30 秒前");
        assert_eq!(rel_time(ts, ts + 30_000), "刚刚");
        assert_eq!(rel_time(ts + 120_000, ts), "2 分钟前");
        assert_eq!(rel_time(ts + 2 * 3_600_000, ts), "2 小时前");
        assert_eq!(rel_time(ts + 3 * 86_400_000, ts), "3 天前");
        assert_eq!(rel_time(ts + 40 * 86_400_000, ts), "2023/11/14");
        assert_eq!(rel_time(ts, 0), "—");
    }

    #[test]
    fn session_id_validation() {
        assert!(valid_session_id("ses_abc-123"));
        assert!(!valid_session_id(""));
        assert!(!valid_session_id("ses/../x"));
        assert!(!valid_session_id("会话"));
        assert!(!valid_session_id(&"a".repeat(201)));
    }
}
