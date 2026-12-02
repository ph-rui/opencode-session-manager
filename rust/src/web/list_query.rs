//! 列表页的查询参数与上游查询串。

use super::forms;
use super::page::query_url;

pub const LIST_LIMIT: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListParams {
    pub q: String,
    pub dir: String,
    pub project: String,
    pub archived: bool,
    pub order: String,
    pub cursor: Option<String>,
}

impl Default for ListParams {
    fn default() -> Self {
        ListParams {
            q: String::new(),
            dir: String::new(),
            project: String::new(),
            archived: false,
            order: "desc".to_string(),
            cursor: None,
        }
    }
}

impl ListParams {
    pub fn from_query(qs: &str) -> ListParams {
        let pairs = forms::parse_urlencoded(qs.as_bytes());
        let text = |name: &str| {
            forms::field(&pairs, name)
                .map(str::trim)
                .unwrap_or("")
                .to_string()
        };
        let archived = matches!(
            forms::field(&pairs, "archived"),
            Some("1") | Some("true") | Some("on")
        );
        let order = match forms::field(&pairs, "order") {
            Some("asc") => "asc",
            _ => "desc",
        };
        let cursor = forms::field(&pairs, "cursor")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(|v| v.to_string());
        ListParams {
            q: text("q"),
            dir: text("dir"),
            project: text("project"),
            archived,
            order: order.to_string(),
            cursor,
        }
    }

    pub fn upstream_query(&self) -> Vec<(String, String)> {
        let mut query = vec![
            ("limit".to_string(), LIST_LIMIT.to_string()),
            ("parentID".to_string(), "null".to_string()),
        ];
        // 「显示已归档」= 不限制 archived；默认只看未归档。上游把 archived
        // 当过滤器，不传才是全部。
        if !self.archived {
            query.push(("archived".to_string(), "false".to_string()));
        }
        for (key, value) in [
            ("search", &self.q),
            ("directory", &self.dir),
            ("project", &self.project),
        ] {
            if !value.is_empty() {
                query.push((key.to_string(), value.clone()));
            }
        }
        match &self.cursor {
            // 带 cursor 时不能再带 order（服务端会 400）。
            Some(cursor) => query.push(("cursor".to_string(), cursor.clone())),
            None => query.push(("order".to_string(), self.order.clone())),
        }
        query
    }

    /// 会话链接要沿用的列表筛选（不含分页游标）。
    pub fn suffix(&self) -> String {
        let mut params = self.clone();
        params.cursor = None;
        let href = list_href(&params, &[]);
        href.strip_prefix('/').unwrap_or("").to_string()
    }
}

/// 生成列表链接。`overrides` 里的空值表示删除该参数。
pub fn list_href(params: &ListParams, overrides: &[(&str, &str)]) -> String {
    let mut q = params.q.clone();
    let mut dir = params.dir.clone();
    let mut project = params.project.clone();
    let mut archived = params.archived;
    let mut order = params.order.clone();
    let mut cursor = params.cursor.clone();
    for (key, value) in overrides {
        let value = value.trim();
        match *key {
            "q" => q = value.to_string(),
            "dir" => dir = value.to_string(),
            "project" => project = value.to_string(),
            "archived" => archived = matches!(value, "1" | "true"),
            "order" => order = if value == "asc" { "asc" } else { "desc" }.to_string(),
            "cursor" => cursor = (!value.is_empty()).then(|| value.to_string()),
            _ => {}
        }
    }
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    if !q.is_empty() {
        pairs.push(("q", &q));
    }
    if !dir.is_empty() {
        pairs.push(("dir", &dir));
    }
    if !project.is_empty() {
        pairs.push(("project", &project));
    }
    if archived {
        pairs.push(("archived", "1"));
    }
    if order != "desc" {
        pairs.push(("order", &order));
    }
    if let Some(cursor) = &cursor {
        pairs.push(("cursor", cursor));
    }
    query_url("/", &pairs)
}

/// 把筛选面板开合补进已有链接；面板收起时原样返回。
pub fn with_filters(href: String, open: bool) -> String {
    if !open {
        return href;
    }
    let sep = if href.contains('?') { '&' } else { '?' };
    format!("{href}{sep}filters=1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_parsing() {
        let p = ListParams::from_query("");
        assert_eq!(p.q, "");
        assert!(!p.archived);
        assert_eq!(p.order, "desc");
        assert_eq!(p.cursor, None);

        let p = ListParams::from_query("q=%E4%BC%9A%E8%AF%9D&dir=%2Ftmp&archived=1&order=asc");
        assert_eq!(p.q, "会话");
        assert_eq!(p.dir, "/tmp");
        assert!(p.archived);
        assert_eq!(p.order, "asc");

        assert_eq!(ListParams::from_query("archived=true").archived, true);
        assert_eq!(ListParams::from_query("order=bogus").order, "desc");
        assert_eq!(ListParams::from_query("cursor=  ").cursor, None);
    }

    #[test]
    fn upstream_query_shape() {
        let p = ListParams::from_query("q=a&dir=/b&project=p1");
        let q = p.upstream_query();
        assert!(q.contains(&("limit".into(), "50".into())));
        assert!(q.contains(&("parentID".into(), "null".into())));
        assert!(q.contains(&("archived".into(), "false".into())));
        assert!(q.contains(&("search".into(), "a".into())));
        assert!(q.contains(&("directory".into(), "/b".into())));
        assert!(q.contains(&("project".into(), "p1".into())));
        assert!(q.contains(&("order".into(), "desc".into())));

        let p = ListParams::from_query("cursor=abc&order=asc&archived=1");
        let q = p.upstream_query();
        assert!(q.contains(&("cursor".into(), "abc".into())));
        assert!(!q.iter().any(|(k, _)| k == "order"));
        assert!(!q.iter().any(|(k, _)| k == "archived"));
    }

    #[test]
    fn list_href_keeps_filters_and_drops_cursor() {
        let p = ListParams::from_query("q=x&dir=/d&cursor=c1&order=asc&archived=1");
        assert_eq!(
            list_href(&p, &[]),
            "/?q=x&dir=%2Fd&archived=1&order=asc&cursor=c1"
        );
        assert_eq!(
            list_href(&p, &[("archived", ""), ("cursor", "")]),
            "/?q=x&dir=%2Fd&order=asc"
        );
        assert_eq!(list_href(&ListParams::default(), &[]), "/");
        assert_eq!(
            list_href(&ListParams::default(), &[("cursor", "c2")]),
            "/?cursor=c2"
        );
    }

    #[test]
    fn suffix_and_filters_keep_list_state() {
        let p = ListParams::from_query("q=x&dir=/d&cursor=c1&order=asc&archived=1");
        assert_eq!(p.suffix(), "?q=x&dir=%2Fd&archived=1&order=asc");
        assert_eq!(with_filters(p.suffix(), true), "?q=x&dir=%2Fd&archived=1&order=asc&filters=1");
        assert_eq!(with_filters(String::new(), true), "?filters=1");
        assert_eq!(with_filters("/?q=x".to_string(), true), "/?q=x&filters=1");
        assert_eq!(with_filters("/?q=x".to_string(), false), "/?q=x");
    }
}
