//! 极简语法着色：按扩展名认语言，逐行给注释、字符串、数字、关键字上色。
//!
//! 只求观感，不追求完备；认不出的扩展名按纯文本转义。输出为已转义的 HTML 片段，
//! 模板用 `|safe` 插入。着色与行内高亮可以叠加：先按语法分段，再按高亮区间切开。

const JS_KW: &[&str] = &[
    "as", "async", "await", "break", "case", "catch", "class", "const", "continue", "debugger",
    "default", "delete", "do", "else", "enum", "export", "extends", "false", "finally", "for",
    "from", "function", "get", "if", "implements", "import", "in", "instanceof", "interface", "let",
    "new", "null", "of", "package", "private", "protected", "public", "readonly", "return",
    "satisfies", "set", "static", "super", "switch", "this", "throw", "true", "try", "typeof",
    "undefined", "var", "void", "while", "with", "yield", "type", "declare", "namespace",
    "abstract", "infer", "keyof", "never", "unknown", "any", "string", "number", "boolean",
    "object", "symbol",
];
const JSON_KW: &[&str] = &["true", "false", "null"];
const GO_KW: &[&str] = &[
    "break", "case", "chan", "const", "continue", "default", "defer", "else", "fallthrough",
    "for", "func", "go", "goto", "if", "import", "interface", "map", "package", "range", "return",
    "select", "struct", "switch", "type", "var", "true", "false", "nil", "iota",
];
const RS_KW: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
    "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move",
    "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true",
    "type", "unsafe", "use", "where", "while",
];
const C_KW: &[&str] = &[
    "auto", "break", "case", "char", "const", "continue", "default", "do", "double", "else",
    "enum", "extern", "float", "for", "goto", "if", "inline", "int", "long", "register",
    "restrict", "return", "short", "signed", "sizeof", "static", "struct", "switch", "typedef",
    "union", "unsigned", "void", "volatile", "while",
];
const SH_KW: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac",
    "in", "function", "export", "local", "readonly", "declare", "return", "break", "continue",
];
const PY_KW: &[&str] = &[
    "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif",
    "else", "except", "False", "finally", "for", "from", "global", "if", "import", "in", "is",
    "lambda", "None", "nonlocal", "not", "or", "pass", "raise", "return", "True", "try", "while",
    "with", "yield",
];

struct Config {
    line: Option<&'static str>,
    block: bool,
    quotes: &'static [char],
    keywords: Option<&'static [&'static str]>,
    css_props: bool,
}

fn config(lang: &str) -> Option<Config> {
    let cfg = match lang {
        "js" => Config {
            line: Some("//"),
            block: true,
            quotes: &['"', '\'', '`'],
            keywords: Some(JS_KW),
            css_props: false,
        },
        "json" => Config {
            line: None,
            block: false,
            quotes: &['"'],
            keywords: Some(JSON_KW),
            css_props: false,
        },
        "go" => Config {
            line: Some("//"),
            block: true,
            quotes: &['"', '\'', '`'],
            keywords: Some(GO_KW),
            css_props: false,
        },
        "rs" => Config {
            line: Some("//"),
            block: true,
            quotes: &['"'],
            keywords: Some(RS_KW),
            css_props: false,
        },
        "c" => Config {
            line: Some("//"),
            block: true,
            quotes: &['"', '\''],
            keywords: Some(C_KW),
            css_props: false,
        },
        "sh" => Config {
            line: Some("#"),
            block: false,
            quotes: &['"', '\''],
            keywords: Some(SH_KW),
            css_props: false,
        },
        "py" => Config {
            line: Some("#"),
            block: false,
            quotes: &['"', '\''],
            keywords: Some(PY_KW),
            css_props: false,
        },
        "css" => Config {
            line: None,
            block: true,
            quotes: &['"', '\''],
            keywords: None,
            css_props: true,
        },
        _ => return None,
    };
    Some(cfg)
}

/// 文件路径 → 语言标识；认不出来返回空串。
pub fn language(path: &str) -> &'static str {
    let Some((_, ext)) = path.rsplit_once('.') else {
        return "";
    };
    match ext.to_ascii_lowercase().as_str() {
        "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "mts" | "cts" => "js",
        "json" | "jsonc" | "json5" => "json",
        "go" => "go",
        "rs" => "rs",
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "ino" => "c",
        "sh" | "bash" | "zsh" | "ksh" => "sh",
        "py" | "pyi" => "py",
        "css" | "scss" | "less" => "css",
        "md" | "markdown" | "mdx" => "md",
        "html" | "htm" | "xml" | "svg" | "vue" => "html",
        _ => "",
    }
}

/// 渲染一行：`highlight` 是要额外点亮的字符区间（左闭右开）。
pub fn paint(text: &str, lang: &str, highlight: &[(usize, usize)]) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut spans: Vec<(usize, usize, &'static str)> = Vec::new();
    if lang == "md" {
        scan_md(&chars, &mut spans);
    } else if lang == "html" {
        scan_html(&chars, &mut spans);
    } else if let Some(cfg) = config(lang) {
        scan_code(&chars, &cfg, &mut spans);
    }
    render(&chars, &spans, highlight)
}

fn scan_code(chars: &[char], cfg: &Config, out: &mut Vec<(usize, usize, &'static str)>) {
    let len = chars.len();
    let mut i = 0;
    while i < len {
        if cfg.block && chars[i] == '/' && i + 1 < len && chars[i + 1] == '*' {
            let mut j = i + 2;
            while j + 1 < len && !(chars[j] == '*' && chars[j + 1] == '/') {
                j += 1;
            }
            let end = (j + 2).min(len);
            out.push((i, end, "com"));
            i = end;
            continue;
        }
        if let Some(marker) = cfg.line {
            let marker_chars: Vec<char> = marker.chars().collect();
            if starts_with(chars, i, &marker_chars)
                && (marker != "#" || i == 0 || matches!(chars[i - 1], ' ' | '\t' | ';' | '|' | '&' | '('))
            {
                out.push((i, len, "com"));
                break;
            }
        }
        if cfg.quotes.contains(&chars[i]) {
            let quote = chars[i];
            let mut j = i + 1;
            while j < len {
                if chars[j] == '\\' {
                    j += 2;
                    continue;
                }
                if chars[j] == quote {
                    j += 1;
                    break;
                }
                j += 1;
            }
            out.push((i, j.min(len), "str"));
            i = j.min(len);
            continue;
        }
        if cfg.css_props && chars[i] == '#' {
            let mut j = i + 1;
            while j < len && chars[j].is_ascii_hexdigit() {
                j += 1;
            }
            if j - i >= 3 {
                out.push((i, j, "num"));
                i = j;
                continue;
            }
        }
        if chars[i].is_ascii_digit()
            && (i == 0 || (!chars[i - 1].is_alphanumeric() && !matches!(chars[i - 1], '_' | '$' | '.')))
        {
            let mut j = i;
            if chars[j] == '0' && j + 1 < len && matches!(chars[j + 1], 'x' | 'X') {
                j += 2;
                while j < len && chars[j].is_ascii_hexdigit() {
                    j += 1;
                }
            } else {
                while j < len && (chars[j].is_ascii_digit() || chars[j] == '.') {
                    j += 1;
                }
                if j < len && matches!(chars[j], 'e' | 'E') {
                    j += 1;
                    if j < len && matches!(chars[j], '+' | '-') {
                        j += 1;
                    }
                    while j < len && chars[j].is_ascii_digit() {
                        j += 1;
                    }
                }
            }
            out.push((i, j, "num"));
            i = j;
            continue;
        }
        if chars[i].is_ascii_alphabetic() || matches!(chars[i], '_' | '$') {
            let mut j = i + 1;
            while j < len
                && (chars[j].is_ascii_alphanumeric() || matches!(chars[j], '_' | '$'))
            {
                j += 1;
            }
            if cfg.css_props {
                let mut k = j;
                while k < len && chars[k].is_whitespace() {
                    k += 1;
                }
                if (k < len && chars[k] == ':') || (i > 0 && chars[i - 1] == '@') {
                    out.push((i, j, "kw"));
                }
            } else if let Some(keywords) = cfg.keywords {
                let word: String = chars[i..j].iter().collect();
                if keywords.contains(&word.as_str()) {
                    out.push((i, j, "kw"));
                }
            }
            i = j;
            continue;
        }
        i += 1;
    }
}

fn scan_md(chars: &[char], out: &mut Vec<(usize, usize, &'static str)>) {
    let trimmed = chars.iter().position(|c| !c.is_whitespace()).unwrap_or(0);
    if trimmed <= 3 && chars.get(trimmed) == Some(&'#') {
        let mut hashes = 0;
        while trimmed + hashes < chars.len() && chars[trimmed + hashes] == '#' {
            hashes += 1;
        }
        if (1..=6).contains(&hashes)
            && chars.get(trimmed + hashes).map(|c| c.is_whitespace()).unwrap_or(false)
        {
            out.push((0, chars.len(), "kw"));
            return;
        }
    }
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '`' {
            let mut j = i + 1;
            while j < chars.len() && chars[j] != '`' {
                j += 1;
            }
            out.push((i, (j + 1).min(chars.len()), "str"));
            i = j + 1;
            continue;
        }
        i += 1;
    }
}

fn scan_html(chars: &[char], out: &mut Vec<(usize, usize, &'static str)>) {
    let len = chars.len();
    let mut i = 0;
    while i < len {
        if starts_with(chars, i, &['<', '!', '-', '-']) {
            let mut j = i + 4;
            while j + 2 < len && !(chars[j] == '-' && chars[j + 1] == '-' && chars[j + 2] == '>') {
                j += 1;
            }
            out.push((i, (j + 3).min(len), "com"));
            i = (j + 3).min(len);
            continue;
        }
        if chars[i] == '<' {
            let mut j = i + 1;
            if j < len && chars[j] == '/' {
                j += 1;
            }
            let start = j;
            while j < len && (chars[j].is_ascii_alphanumeric() || matches!(chars[j], ':' | '_' | '-'))
            {
                j += 1;
            }
            if j > start {
                out.push((i, j, "kw"));
                i = j;
                continue;
            }
            i += 1;
            continue;
        }
        if matches!(chars[i], '"' | '\'') {
            let quote = chars[i];
            let mut j = i + 1;
            while j < len && chars[j] != quote {
                j += 1;
            }
            out.push((i, (j + 1).min(len), "str"));
            i = (j + 1).min(len);
            continue;
        }
        i += 1;
    }
}

fn starts_with(chars: &[char], at: usize, needle: &[char]) -> bool {
    at + needle.len() <= chars.len() && &chars[at..at + needle.len()] == needle
}

fn render(
    chars: &[char],
    spans: &[(usize, usize, &'static str)],
    highlight: &[(usize, usize)],
) -> String {
    let mut cuts: Vec<usize> = vec![0, chars.len()];
    for (start, end, _) in spans {
        cuts.push(*start);
        cuts.push(*end);
    }
    for (start, end) in highlight {
        cuts.push(*start);
        cuts.push(*end);
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut html = String::new();
    for pair in cuts.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if start >= end {
            continue;
        }
        let text = escape(&chars[start..end]);
        let class = spans
            .iter()
            .find(|(s, e, _)| *s <= start && start < *e)
            .map(|(_, _, class)| *class);
        let lit = highlight
            .iter()
            .any(|(s, e)| *s <= start && start < *e);
        let mut piece = text;
        if let Some(class) = class {
            piece = format!("<span class=\"tk {class}\">{piece}</span>");
        }
        if lit {
            piece = format!("<span class=\"hl\">{piece}</span>");
        }
        html.push_str(&piece);
    }
    html
}

fn escape(chars: &[char]) -> String {
    let mut out = String::with_capacity(chars.len());
    for c in chars {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(*c),
        }
    }
    out
}

/// 两个字符串的公共前后缀之外整段点亮；过长的中段不做细算。
pub fn inline_ranges(old: &str, new: &str) -> (Vec<(usize, usize)>, Vec<(usize, usize)>) {
    let a: Vec<char> = old.chars().collect();
    let b: Vec<char> = new.chars().collect();
    if a == b {
        return (Vec::new(), Vec::new());
    }
    let lim = a.len().min(b.len());
    let mut prefix = 0;
    while prefix < lim && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < lim - prefix && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix] {
        suffix += 1;
    }
    let am = &a[prefix..a.len() - suffix];
    let bm = &b[prefix..b.len() - suffix];
    if am.is_empty() || bm.is_empty() || am.len() > 120 || bm.len() > 120 || am.len() * bm.len() > 4000
    {
        let del = if am.is_empty() {
            Vec::new()
        } else {
            vec![(prefix, prefix + am.len())]
        };
        let add = if bm.is_empty() {
            Vec::new()
        } else {
            vec![(prefix, prefix + bm.len())]
        };
        return (del, add);
    }
    (vec![(prefix, prefix + am.len())], vec![(prefix, prefix + bm.len())])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_languages() {
        assert_eq!(language("src/a.rs"), "rs");
        assert_eq!(language("a.MD"), "md");
        assert_eq!(language("Makefile"), "");
    }

    #[test]
    fn escapes_and_colors() {
        let html = paint("let x = \"<b>\"; // hi", "rs", &[]);
        assert!(html.contains("<span class=\"tk kw\">let</span>"));
        assert!(html.contains("&quot;&lt;b&gt;&quot;"));
        assert!(html.contains("<span class=\"tk com\">// hi</span>"));
        assert!(!html.contains("<b>"));
    }

    #[test]
    fn highlight_splits_syntax_spans() {
        let html = paint("const value = 1;", "js", &[(6, 11)]);
        assert!(html.contains("<span class=\"hl\">"));
        assert!(html.contains("value"));
    }

    #[test]
    fn inline_ranges_use_common_affixes() {
        let (del, add) = inline_ranges("let x = 1;", "let y = 1;");
        assert_eq!(del, vec![(4, 5)]);
        assert_eq!(add, vec![(4, 5)]);
        let (del, add) = inline_ranges("abc", "abc");
        assert!(del.is_empty() && add.is_empty());
    }
}
