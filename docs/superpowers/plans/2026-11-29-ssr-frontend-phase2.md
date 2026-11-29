# Rust 零 JS 服务端渲染前端 — 阶段 2（列表页）实现计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 用 SSR 列表页替换阶段 1 的骨架首页：搜索、目录筛选、归档切换、排序、cursor 分页；并提供最小的会话页作为列表链接目标。

**Architecture:** 列表数据全部在服务端取：`client::get_json("/api/session", ...)` → 纯函数整理成行 → askama 模板渲染。上游过滤用 `parentID=null`（只取顶层）、`archived=false|true`、`search`、`directory`、`order`；第二页起只带 `cursor`，不带 `order`。会话页仅渲染会话元信息，消息区留给阶段 3。

**Tech Stack:** 沿用阶段 1：Rust 1.100、axum 0.8、askama 0.16；测试用 Node 起假上游。

**Spec:** `docs/superpowers/specs/2026-11-29-rust-ssr-frontend-design.md`

## Global Constraints

- 页面无 `<script>`；不引前端框架；不改 `server.js` 与 OpenCode API。
- 只改 `rust/` 与 `test/`；开发实例用 `OCS_PORT=49452`。
- 列表每页 50 条；不伪造页码，翻页只用上游 cursor。
- 上游不可达/超时 → 502 错误页（原因 + 重试链接）；上游 4xx → 原样展示状态与消息。
- 会话 ID 只接受 `[A-Za-z0-9_-]`，最长 200，否则 404，避免把任意路径拼进上游 URL。
- 提交信息中文，前缀 `新增：` / `改进：`。

---

### Task 1: 会话行模型与显示规则

**Files:**
- Create: `rust/src/web/sessions.rs`
- Modify: `rust/src/web/mod.rs`

**Interfaces:**
- Consumes: `serde_json::Value`。
- Produces:
  - `pub struct SessionRow { pub id: String, pub title: String, pub directory: String, pub model: String, pub updated_ms: u64, pub running: bool, pub archived: bool }`
  - `pub fn rows_from(value: &Value) -> Vec<SessionRow>`：只认 `data` 数组；跳过没有字符串 `id` 的项；标题空时用 `(无标题)`。
  - `pub fn rel_time(now_ms: u64, ts_ms: u64) -> String`：`刚刚` / `N 分钟前` / `N 小时前` / `N 天前` / `YYYY-MM-DD`（UTC，30 天以上）。
  - `pub fn valid_session_id(id: &str) -> bool`。
  - `pub fn session_field(value: &Value, key: &str) -> String` 等取值辅助可内联，不单独导出。

**Steps:**
1. 写单测：行提取（含缺 id、空标题、archived=0 与缺省）、`rel_time` 五档、`valid_session_id`（长度、字符集）。
2. `cargo test web::sessions` 确认失败。
3. 实现：`running = time.busy > time.idle`；`archived = time.archived` 存在且非 0；`model = "{providerID}/{id}"`。
4. `cargo test web::sessions` 通过。
5. 提交：`新增：SSR 列表页的会话行模型`。

---

### Task 2: 列表参数与上游查询

**Files:**
- Create: `rust/src/web/list_query.rs`
- Modify: `rust/src/web/mod.rs`

**Interfaces:**
- Consumes: `forms::parse_urlencoded`、`page::query_url`。
- Produces:
  - `pub struct ListParams { pub q: String, pub dir: String, pub project: String, pub archived: bool, pub order: String, pub cursor: Option<String> }`
  - `ListParams::from_query(qs: &str) -> ListParams`：`order` 只收 `asc|desc`，缺省 `desc`；`archived` 收 `1|true`；其余取第一个值并 trim。
  - `pub fn upstream_query(p: &ListParams) -> Vec<(String, String)>`：`limit=50`、`parentID=null`、`archived=true|false`、非空 `search/directory/project`；有 `cursor` 时追加 `cursor` 且**不加** `order`；无 cursor 时加 `order`。
  - `pub fn list_href(p: &ListParams, overrides: &[(&str, &str)]) -> String`：生成 `/` 的链接，跳过空值；`archived` 用 `1` 表示，`0` 不写。

**Steps:**
1. 写单测：缺省值、order 非法回 desc、archived 两种写法、cursor 时不带 order、链接保留 q/dir 且切归档时丢掉 cursor。
2. `cargo test web::list_query` 确认失败。
3. 实现。
4. 测试通过。
5. 提交：`新增：SSR 列表页参数与上游查询`。

---

### Task 3: 列表页、会话页与路由

**Files:**
- Create: `rust/templates/list.html`
- Create: `rust/templates/session.html`
- Create: `rust/src/web/pages/list.rs`
- Create: `rust/src/web/pages/session.rs`
- Modify: `rust/src/web/pages/mod.rs`、`rust/src/web/mod.rs`、`rust/templates/home.html`（删除，`home` 只保留偏好处理器）

**Interfaces:**
- Consumes: Task 1–2、`client::{get_json, UpstreamError}`、`render`。
- Produces:
  - `GET /`：取数 → `ListPage` → 200；上游失败 → `render::error(502, "读取会话失败", detail, Some(当前路径))`。
  - `GET /s/{id}`：ID 非法或上游 404 → 404 页；成功 → `SessionPage`。
  - `POST /prefs/thinking` 的 303 目标仍为 `/`。
  - 模板 `list.html` 字段：`q`、`dir`、`project`、`archived`、`order`、`rows: Vec<SessionRow>`、`updated_at: Vec<String>`（与 rows 等长，避免模板里算时间）、`next_cursor: Option<String>`、`latest_href: String`、`count: usize`。
  - 模板 `session.html` 字段：`id`、`title`、`directory`、`model`、`agent`、`status`、`created`、`updated`、`back_href`。

**Steps:**
1. 模板与处理器；`web::serve` 增加 `("GET", "/") => list` 与 `("GET", p) if p.starts_with("/s/") => session`。
2. `cargo test` 全绿（模板编译期校验）。
3. 49452 冒烟：列表 200、无 `<script>`、翻页链接带 cursor、打开会话页 200。
4. 提交：`新增：SSR 会话列表页与最小会话页`。

---

### Task 4: 列表与会话页测试

**Files:**
- Create: `test/ssr-list-run.js`
- Modify: `rust/README.md`

**Steps:**
1. 假上游：5 个顶层会话（3 未归档 + 1 已归档 + 1 子会话）、按 `search/directory/archived` 过滤、`limit` 截断、`cursor=p2` 返回第二页；`/api/session/{id}` 返回元信息或 404。
2. 断言：只列顶层与未归档、默认 desc、搜索、目录、归档切换、asc、下一页链接不带 order 且能翻到第二页、标题 `<script>` 被转义、空结果显示提示、会话页字段、未知会话 404、上游停机 502 含原因与重试。
3. `OCS_SERVER_BIN=$PWD/rust/target/debug/ocs node test/ssr-list-run.js` 通过。
4. 更新 `rust/README.md` 的模板块与测试命令。
5. 提交：`新增：SSR 列表页与会话页测试`。

---

## 阶段验收

- `cargo test` 全绿。
- `test/ssr-page-run.js` 与 `test/ssr-list-run.js` 全绿。
- 49452 列表页可搜索、切归档、翻页；49450 旧前端未受影响。
- 全量回归 23 套件 0 失败。
