# Rust 零 JS 服务端渲染前端 — 阶段 1（骨架）实现计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在 `ocs` 内建立服务端渲染骨架：模板、鉴权后的页面、CSRF、上游客户端、分页工具、错误页，并用页面测试跑通首页与偏好表单。

**Architecture:** 新增 `rust/src/web/` 模块，`askama` 编译期模板，页面由 `ocs` 直接渲染 HTML；页面零 JS。现有 `/api/*` 代理、`/__` 端点、静态托管保持不动。首页是临时骨架页，展示上游状态并提供一个「思考块默认折叠」的偏好表单，用来验证模板、CSRF 与表单链路。

**Tech Stack:** Rust 1.100、axum 0.8、reqwest 0.12、askama 0.16、getrandom 0.3；页面测试用 Node（无依赖）起假上游与假 `opencode` shim。

**Spec:** `docs/superpowers/specs/2026-11-29-rust-ssr-frontend-design.md`

## Global Constraints

- 页面不得包含任何 `<script>`；不引入 WASM、前端框架或运行时构建链。
- 只改 `rust/` 与新增测试；不改 `server.js`、不改 OpenCode 服务端 API。
- 不引入服务端会话状态；除 CSRF 与偏好 cookie 外无状态。
- 所有 SSR 页面响应带 `cache-control: no-store`；POST 成功后 303 重定向。
- 中文文案正式、克制；不写推销句与套话。
- 提交信息中文，前缀 `新增：` 或 `改进：`；推送前跑本计划内的测试。
- 开发实例固定用 `OCS_PORT=49452`，不改动 49450 上运行中的二进制。

## Review Focus

- 未启用面板密码时，CSRF 仍必须生效：伪造或缺失令牌的 POST 一律 403。
- 上游服务未启动、超时或返回非 JSON：页面必须给出可读状态，不得 panic 或空白。
- 非法百分号编码、非 UTF-8 表单值：解析不得 panic，按字面保留。
- `Host` 缺失或多值时的同源判断：不得误判为合法，也不得崩溃。
- `Cookie` 头中同名项重复或带空格：取第一个合法值，不拼接。

---

### Task 1: CSRF 令牌与表单/cookie 解析

**Files:**
- Create: `rust/src/web/mod.rs`
- Create: `rust/src/web/csrf.rs`
- Create: `rust/src/web/forms.rs`
- Modify: `rust/src/main.rs`（仅加 `mod web;`）

**Interfaces:**
- Consumes: 无。
- Produces:
  - `csrf::new_token() -> String`（32 字节随机数的 64 位小写十六进制）
  - `csrf::valid(cookie: Option<&str>, field: &str) -> bool`（长度相等且逐字节常量时间比较）
  - `forms::parse_urlencoded(body: &[u8]) -> Vec<(String, String)>`（`+` 转空格、百分号解码、非法编码按字面保留、无值字段记空串）
  - `forms::cookie(headers: &HeaderMap, name: &str) -> Option<String>`（取第一个同名项，去掉首尾空格）

- [ ] **Step 1: 写失败测试**

在 `csrf.rs` 与 `forms.rs` 末尾各写 `#[cfg(test)] mod tests`，覆盖：

```rust
#[test]
fn token_is_64_hex_and_unique() {
    let a = new_token();
    let b = new_token();
    assert_eq!(a.len(), 64);
    assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(a, b);
}

#[test]
fn valid_requires_exact_match() {
    let t = new_token();
    assert!(valid(Some(&t), &t));
    assert!(!valid(None, &t));
    assert!(!valid(Some(&t), ""));
    assert!(!valid(Some(&t), &t[..63]));
}

#[test]
fn parses_urlencoded_values() {
    let got = parse_urlencoded(b"q=%E4%B8%AD+x&empty=&flag");
    assert_eq!(
        got,
        vec![
            ("q".to_string(), "中 x".to_string()),
            ("empty".to_string(), String::new()),
            ("flag".to_string(), String::new()),
        ]
    );
}

#[test]
fn malformed_percent_stays_literal() {
    let got = parse_urlencoded(b"a=%zz%2");
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1, "%zz%2");
}

#[test]
fn cookie_takes_first_named_value() {
    let mut h = HeaderMap::new();
    h.insert(
        header::COOKIE,
        HeaderValue::from_static("x=1; ocs_csrf=abc; ocs_csrf=def"),
    );
    assert_eq!(cookie(&h, "ocs_csrf").as_deref(), Some("abc"));
    assert_eq!(cookie(&h, "missing"), None);
}
```

- [ ] **Step 2: 运行测试确认失败**

Run: `cd rust && cargo test web:: 2>&1 | tail -5`
Expected: 编译失败，提示 `new_token` / `parse_urlencoded` 等未定义。

- [ ] **Step 3: 实现两个模块**

`csrf.rs`：`getrandom::fill(&mut [u8; 32])`，逐字节 `format!("{b:02x}")`；`valid` 在长度不等时直接返回 false，长度相等时用 `diff |= a ^ b` 比较。

`forms.rs`：按 `&` 切分、按第一个 `=` 切键值；值里 `+` 替换为空格；百分号解码只接受两位十六进制，否则原样保留该 `%`；键值都做 UTF-8 转换，失败时用 `String::from_utf8_lossy`。

`web/mod.rs` 声明 `pub mod csrf; pub mod forms;`；`main.rs` 增加 `mod web;`。

- [ ] **Step 4: 运行测试确认通过**

Run: `cd rust && cargo test web:: 2>&1 | tail -12`
Expected: 5 个测试通过。

- [ ] **Step 5: 提交**

```bash
git add rust/src/web rust/src/main.rs
git commit -m "新增：SSR 骨架的 CSRF 与表单解析"
```

---

### Task 2: 分页参数与查询串

**Files:**
- Create: `rust/src/web/page.rs`
- Modify: `rust/src/web/mod.rs`

**Interfaces:**
- Consumes: `forms::parse_urlencoded`（Task 1）。
- Produces:
  - `pub const DEFAULT_PAGE_SIZE: usize = 50;`
  - `pub const MAX_PAGE_SIZE: usize = 200;`
  - `pub struct PageSpec { pub n: usize, pub cursor: Option<String> }`
  - `PageSpec::from_query(qs: &str) -> PageSpec`（`n` 非数字或缺失取 50，小于 1 取 1，大于 200 取 200）
  - `pub fn query_url(path: &str, params: &[(&str, &str)]) -> String`（跳过空值；用 `percent_encoding` 的 `NON_ALPHANUMERIC` 之外的安全集合编码；空格编码为 `%20`）

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn defaults_and_clamps() {
    assert_eq!(PageSpec::from_query("").n, 50);
    assert_eq!(PageSpec::from_query("n=abc").n, 50);
    assert_eq!(PageSpec::from_query("n=0").n, 1);
    assert_eq!(PageSpec::from_query("n=999").n, 200);
    assert_eq!(PageSpec::from_query("n=20").n, 20);
}

#[test]
fn keeps_cursor_and_rejects_blank() {
    assert_eq!(
        PageSpec::from_query("cursor=abc%2Fdef").cursor.as_deref(),
        Some("abc/def")
    );
    assert_eq!(PageSpec::from_query("cursor=").cursor, None);
    assert_eq!(PageSpec::from_query("").cursor, None);
}

#[test]
fn query_url_encodes_and_skips_empty() {
    assert_eq!(
        query_url("/", &[("q", "中 x"), ("cursor", ""), ("n", "20")]),
        "/?q=%E4%B8%AD%20x&n=20"
    );
    assert_eq!(query_url("/s/abc", &[]), "/s/abc");
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cd rust && cargo test web::page 2>&1 | tail -5`
Expected: `PageSpec` 未定义。

- [ ] **Step 3: 实现**

`from_query` 复用 `parse_urlencoded`，同名键取第一个；`query_url` 用 `percent_encoding::utf8_percent_encode(value, NON_ALPHANUMERIC)` 会连 `-._~/` 都编码，需改用自定义 `AsciiSet`：保留 `A-Za-z0-9-._~`，其余编码。测试里的中文与空格必须得到 `%E4%B8%AD%20x`。

- [ ] **Step 4: 运行确认通过**

Run: `cd rust && cargo test web:: 2>&1 | tail -12`
Expected: 全部通过（含 Task 1 的 5 项）。

- [ ] **Step 5: 提交**

```bash
git add rust/src/web
git commit -m "新增：SSR 骨架的分页与查询串工具"
```

---

### Task 3: 上游 JSON 客户端

**Files:**
- Create: `rust/src/web/client.rs`
- Modify: `rust/src/web/mod.rs`

**Interfaces:**
- Consumes: `discover::Snapshot`、`discover::auth_header`、`AppState`。
- Produces:
  - `pub enum UpstreamError { Unavailable(String), Status(u16, String) }`，实现 `Display`。
  - `pub async fn fetch_json(client: &reqwest::Client, base: &str, password: &str, path: &str, query: &[(&str, &str)], timeout: Duration) -> Result<serde_json::Value, UpstreamError>`
  - `pub async fn get_json(state: &AppState, path: &str, query: &[(&str, &str)]) -> Result<serde_json::Value, UpstreamError>`：`discovery.ensure(false)` 取 base/password；401 时 `ensure(true)` 重试一次；超时固定 10 秒。

- [ ] **Step 1: 写失败测试**

用 `tokio::test` 起本地 axum 服务（`TcpListener::bind("127.0.0.1:0")` + `axum::serve`）：

```rust
#[tokio::test]
async fn returns_json_on_200() {
    // 路由 /api/x 返回 {"ok":true}
    // fetch_json(..., "/api/x", &[], Duration::from_secs(2)) → Value{"ok":true}
}

#[tokio::test]
async fn maps_status_and_body() {
    // 路由返回 404 "nope"
    // 结果必须是 Err(Status(404, "nope"))
}

#[tokio::test]
async fn maps_timeout_to_unavailable() {
    // 路由 sleep 300ms；timeout 50ms
    // 结果必须是 Err(Unavailable(_))
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cd rust && cargo test web::client 2>&1 | tail -5`
Expected: 编译失败，`fetch_json` 未定义。

- [ ] **Step 3: 实现**

URL：`format!("{base}{path}")`，query 非空时拼 `?` 与 `query_url`；请求头 `authorization: discover::auth_header(password)`；`.timeout(timeout)`。
响应：非 2xx 读文本（截断 500 字节）→ `Status(code, text)`；2xx 解析 JSON，失败 → `Unavailable(format!("解析响应失败: {e}"))`；请求错误 → `Unavailable(e.to_string())`。
`get_json`：无 base 或密码 → `Unavailable("未发现 OpenCode 服务或缺失密码")`。

- [ ] **Step 4: 运行确认通过**

Run: `cd rust && cargo test web:: 2>&1 | tail -12`
Expected: 全部通过。

- [ ] **Step 5: 提交**

```bash
git add rust/src/web
git commit -m "新增：SSR 骨架的上游 JSON 客户端"
```

---

### Task 4: 模板、页面骨架与路由接线

**Files:**
- Create: `rust/templates/layout.html`
- Create: `rust/templates/home.html`
- Create: `rust/templates/error.html`
- Create: `rust/static/ssr.css`
- Create: `rust/src/web/render.rs`
- Create: `rust/src/web/pages/mod.rs`
- Create: `rust/src/web/pages/home.rs`
- Modify: `rust/src/web/mod.rs`、`rust/src/main.rs`、`rust/Cargo.toml`
- Test: `rust/src/web/mod.rs` 内的 `#[cfg(test)]`

**Interfaces:**
- Consumes: Task 1–3 的 `csrf`、`forms`、`page`、`client`。
- Produces:
  - `render::page(status: StatusCode, html: String) -> Response<Body>`：加安全头与 `no-store`。
  - `render::error(status: StatusCode, title: &str, detail: &str, retry: Option<&str>) -> Response<Body>`。
  - `web::serve(state: &AppState, req: Request<Body>) -> Response<Body>`：处理 `GET /`、`GET /ssr.css`、`POST /prefs/thinking`，其余返回 404。
  - `web::same_origin(headers: &HeaderMap) -> bool`：`Origin` 的 host 与 `Host` 相等，或 `Sec-Fetch-Site: same-origin`；两者都没有时返回 false。
  - 首页模板字段：`csrf: &str`、`upstream_ok: bool`、`upstream_detail: String`、`thinking_hide: bool`、`version: &'static str`。

- [ ] **Step 1: 写失败测试**

在 `web/mod.rs` 写：

```rust
#[test]
fn same_origin_accepts_matching_origin() {
    let mut h = HeaderMap::new();
    h.insert(header::HOST, HeaderValue::from_static("127.0.0.1:49452"));
    h.insert(header::ORIGIN, HeaderValue::from_static("http://127.0.0.1:49452"));
    assert!(same_origin(&h));
}

#[test]
fn same_origin_rejects_missing_or_mismatched() {
    let mut h = HeaderMap::new();
    h.insert(header::HOST, HeaderValue::from_static("127.0.0.1:49452"));
    assert!(!same_origin(&h));
    h.insert(header::ORIGIN, HeaderValue::from_static("http://evil.example"));
    assert!(!same_origin(&h));
    h.insert(header::SEC_FETCH_SITE, HeaderValue::from_static("cross-site"));
    assert!(!same_origin(&h));
}

#[test]
fn same_origin_accepts_sec_fetch_same_origin() {
    let mut h = HeaderMap::new();
    h.insert(
        header::SEC_FETCH_SITE,
        HeaderValue::from_static("same-origin"),
    );
    assert!(same_origin(&h));
}
```

另写一个渲染测试：`render::page` 的输出包含 `content-security-policy`、`cache-control: no-store`、`x-content-type-options`。

- [ ] **Step 2: 运行确认失败**

Run: `cd rust && cargo test web:: 2>&1 | tail -8`
Expected: 编译失败，`render` 与 `same_origin` 未定义。

- [ ] **Step 3: 实现模板与处理器**

`Cargo.toml` 增加 `askama = "0.16"`、`getrandom = "0.3"`。

`layout.html`：`<html lang="zh-CN">`、`<link rel="stylesheet" href="/ssr.css">`、`<header>` 标题、`<main>` 插槽、无脚本。
`home.html`：状态卡（上游可用/不可用 + detail + 版本）、偏好表单：

```html
<form method="post" action="/prefs/thinking">
  <input type="hidden" name="csrf" value="{{ csrf }}">
  <input type="hidden" name="value" value="hide">
  <button type="submit">默认收起思考块</button>
</form>
```

并给出 `value=show` 的恢复按钮；`thinking_hide` 为真时页面显示当前状态。
`error.html`：标题、detail、可选「重试」链接。

`render::page` 加：
`content-security-policy: default-src 'none'; style-src 'self'; img-src 'self' data:; form-action 'self'`、
`x-content-type-options: nosniff`、`referrer-policy: no-referrer`、`cache-control: no-store`。

`home`：调用 `client::get_json(state, "/api/session", &[("limit","1")])` 得到状态；读 `ocs_thinking` cookie 决定 `thinking_hide`。

`serve`：
1. 读 `ocs_csrf` cookie，缺失则 `new_token()` 并标记需要下发；
2. `GET /` 渲染首页；
3. `GET /ssr.css` 返回 `include_str!("../../static/ssr.css")`，`text/css; charset=utf-8`；
4. `POST /prefs/thinking`：`to_bytes(body, 64*1024)` → `parse_urlencoded` → 取 `value` 与 `csrf`；
   `same_origin` 且 `csrf::valid(cookie, field)` 才通过，否则 403 文本页；通过后 303 `/`，
   `Set-Cookie: ocs_thinking=<hide|show>; Path=/; SameSite=Lax; Max-Age=31536000`；
5. 缺失 CSRF cookie 时，给响应追加 `Set-Cookie: ocs_csrf=<token>; Path=/; SameSite=Lax`。

`main.rs` 路由：在 `_ if path.starts_with("/api/")` 之前插入

```rust
"/" | "/ssr.css" | "/prefs/thinking" => web::serve(&state, req).await,
```

未知路径仍走原有静态托管。

- [ ] **Step 4: 运行测试与构建**

Run: `cd rust && cargo test 2>&1 | tail -8`
Expected: 全部通过（含原有 27 项）。

- [ ] **Step 5: 手动冒烟**

```bash
cd rust && cargo build
OCS_PORT=49452 OCS_ALLOW=127.0.0.0/8 ./target/debug/ocs &
curl -s -D- http://127.0.0.1:49452/ | head -20
kill %1
```

Expected: 200、`content-type: text/html`、`set-cookie: ocs_csrf=…`、页面含「思考块」表单与 `ssr.css`。

- [ ] **Step 6: 提交**

```bash
git add rust/Cargo.toml rust/Cargo.lock rust/templates rust/static rust/src/web rust/src/main.rs
git commit -m "新增：SSR 首页骨架与页面路由"
```

---

### Task 5: 页面测试脚手架与首页验收

**Files:**
- Create: `test/ssr-page-run.js`
- Modify: `rust/README.md`

**Interfaces:**
- Consumes: 可执行文件路径由 `OCS_SERVER_BIN` 指定（缺省 `rust/target/debug/ocs`）。
- Produces: 一个可重复运行的端到端脚本，输出 `结果: N 通过, 0 失败`。

- [ ] **Step 1: 写页面测试脚本**

脚本内容要求：

1. 选两个空闲端口（`net.createServer().listen(0)` 取端口后关闭）；
2. 临时目录写 `service.json`（`{"password":"test-pw"}`）；
3. 临时目录写可执行的假 `opencode`：

```sh
#!/bin/sh
if [ "$1" = "service" ] && [ "$2" = "status" ]; then
  echo "http://127.0.0.1:${UPSTREAM_PORT}"
  exit 0
fi
exit 1
```

4. 起假上游 HTTP 服务：`GET /api/session` 返回 `{"location":{"directory":"/tmp"},"data":[]}`；
5. 起 `ocs`，环境：`OCS_PORT`、`OCS_ALLOW=127.0.0.0/8`、`OPENCODE_CONFIG_DIR=<tmp>`、`PATH=<shim>:$PATH`；
6. 轮询 `/` 直到可连接（最多 10 秒）。

断言（全部用 `http` 与字符串匹配）：

| # | 请求 | 期望 |
|---|---|---|
| 1 | `GET /` | 200、`text/html`、含 `OpenCode 会话管理器` 与 `/ssr.css`、无 `<script` |
| 2 | 同上响应头 | 有 `set-cookie: ocs_csrf=`，值为 64 位十六进制 |
| 3 | `GET /` 带 cookie | 没有再下发 `ocs_csrf` |
| 4 | `GET /ssr.css` | 200、`text/css` |
| 5 | `POST /prefs/thinking`（cookie + 正确 token + `Origin`） | 303 到 `/`，`set-cookie: ocs_thinking=hide` |
| 6 | 无 CSRF 字段 | 403 |
| 7 | 错误 token | 403 |
| 8 | 无 `Origin` 与 `Sec-Fetch-Site` | 403 |
| 9 | 停掉假上游后 `GET /` | 200，含「不可用」与「重试」 |
| 10 | 带 `OCS_AUTH=u:p` 另起实例，无认证 `GET /` | 401；带 Basic → 200 |

失败计数非零时 `process.exit(1)`；结束打印 `结果: N 通过, 0 失败`。

- [ ] **Step 2: 运行确认通过**

```bash
cd rust && cargo build
OCS_SERVER_BIN=$PWD/target/debug/ocs node ../test/ssr-page-run.js
```

Expected: `结果: 10 通过, 0 失败`。

- [ ] **Step 3: 更新 `rust/README.md`**

新增「SSR 前端（开发中）」小节：开发实例用 `OCS_PORT=49452 ./target/debug/ocs`；页面测试命令如上；
说明 49450 仍运行旧前端，切换属于后续阶段。

- [ ] **Step 4: 提交**

```bash
git add test/ssr-page-run.js rust/README.md
git commit -m "新增：SSR 页面测试脚手架"
```

---

## 阶段验收

- `cd rust && cargo test` 全绿（原有 27 项 + 新增）。
- `node ../test/ssr-page-run.js` 10 项通过。
- 49452 上首页可打开、含状态卡与偏好表单，页面无 `<script>`。
- 49450 未受影响。
