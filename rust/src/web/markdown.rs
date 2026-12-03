//! Markdown → HTML：只放行 http(s) 链接，丢弃原始 HTML，图片显示占位。

use pulldown_cmark::{html, CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd};

pub fn render(text: &str) -> String {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_FOOTNOTES);

    let mut events: Vec<Event<'_>> = Vec::new();
    let mut links: Vec<bool> = Vec::new();
    let mut image_depth = 0usize;
    for event in Parser::new_ext(text, options) {
        match event {
            Event::Start(Tag::Image {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                let _ = (link_type, dest_url, title, id);
                image_depth += 1;
                if image_depth == 1 {
                    events.push(Event::Text(CowStr::from("[图片已省略]")));
                }
            }
            Event::End(TagEnd::Image) => {
                image_depth = image_depth.saturating_sub(1);
            }
            _ if image_depth > 0 => {}
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                let ok = allowed_url(&dest_url);
                links.push(ok);
                if ok {
                    events.push(Event::Start(Tag::Link {
                        link_type,
                        dest_url,
                        title,
                        id,
                    }));
                }
            }
            Event::End(TagEnd::Link) => {
                if links.pop().unwrap_or(false) {
                    events.push(Event::End(TagEnd::Link));
                }
            }
            Event::Html(_) | Event::InlineHtml(_) => {}
            Event::Start(Tag::HtmlBlock) => {}
            Event::End(TagEnd::HtmlBlock) => {}
            Event::Start(Tag::CodeBlock(kind)) => {
                // 代码块加一条 header：语言名在左、「复制」按钮在右（与 JS 版 §8.112 一致）。
                let lang = match &kind {
                    // 与 JS 版一致：整段 info 串（trim），不只是第一个词。
                    CodeBlockKind::Fenced(info) => info.trim().to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                let head = if lang.is_empty() {
                    "<div class=\"codeblock\"><div class=\"cbhead\">".to_string()
                } else {
                    format!(
                        "<div class=\"codeblock\"><div class=\"cbhead\"><span class=\"cblang\">{}</span>",
                        html_escape(&lang)
                    )
                };
                events.push(Event::Html(CowStr::from(format!(
                    "{head}<button type=\"button\" class=\"cbcopy\" title=\"复制代码\" aria-label=\"复制代码\">复制</button></div>"
                ))));
                events.push(Event::Start(Tag::CodeBlock(kind)));
            }
            Event::End(TagEnd::CodeBlock) => {
                events.push(Event::End(TagEnd::CodeBlock));
                events.push(Event::Html(CowStr::from("</div>")));
            }
            other => events.push(other),
        }
    }
    let mut out = String::new();
    html::push_html(&mut out, events.into_iter());
    out
}

fn allowed_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// 语言名会插进自造的 HTML 片段，按 HTML 实体转义。
fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// 纯文本摘录：跳过 HTML，供 tool 摘要等使用。
#[allow(dead_code)]
pub fn plain_excerpt(text: &str, max_chars: usize) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let line = line.replace('\n', " ");
    let mut out: String = line.chars().take(max_chars).collect();
    if line.chars().count() > max_chars {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_basic_markdown() {
        let html = render("**粗体** 与 `code`");
        assert!(html.contains("<strong>粗体</strong>"));
        assert!(html.contains("<code>code</code>"));
    }

    #[test]
    fn drops_raw_html() {
        let html = render("before <script>alert(1)</script> after");
        assert!(!html.contains("<script"));
        assert!(html.contains("before"));
        assert!(html.contains("after"));
    }

    #[test]
    fn filters_link_schemes() {
        let ok = render("[站点](https://example.com/a?b=1)");
        assert!(ok.contains("<a href=\"https://example.com/a?b=1\""));
        let bad = render("[坏链](javascript:alert(1))");
        assert!(!bad.contains("<a "));
        assert!(bad.contains("坏链"));
        let rel = render("[相对](/api/session)");
        assert!(!rel.contains("<a "));
    }

    #[test]
    fn replaces_images() {
        let html = render("![截图](https://example.com/x.png)");
        assert!(html.contains("[图片已省略]"));
        assert!(!html.contains("<img"));
    }

    #[test]
    fn code_block_and_table() {
        let html = render("```sh\nls -l\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |");
        assert!(html.contains("<pre><code class=\"language-sh\">"));
        assert!(html.contains("<table>"));
    }

    #[test]
    fn code_block_wrapped_with_copy_button() {
        let html = render("```sh\nls -l\n```\n");
        assert!(html.contains(
            "<div class=\"codeblock\"><div class=\"cbhead\"><span class=\"cblang\">sh</span><button type=\"button\" class=\"cbcopy\" title=\"复制代码\" aria-label=\"复制代码\">复制</button></div>"
        ));
        assert!(html.ends_with("</code></pre>\n</div>"));
    }

    #[test]
    fn code_block_without_language_omits_label() {
        let html = render("```\nplain text\n```\n");
        assert!(html.contains("<div class=\"codeblock\"><div class=\"cbhead\"><button"));
        assert!(!html.contains("cblang"));
    }

    #[test]
    fn code_block_language_label_keeps_full_info_and_is_escaped() {
        let html = render("```a<b & \"c\"\ncode\n```\n");
        assert!(html.contains("<span class=\"cblang\">a&lt;b &amp; &quot;c&quot;</span>"));
    }

    #[test]
    fn excerpt_takes_first_line() {
        assert_eq!(plain_excerpt("\n  first line \nsecond", 40), "first line");
        assert_eq!(plain_excerpt("abcdef", 3), "abc…");
    }
}

