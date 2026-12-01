# 顶栏、连接状态、更新条、会话标签栏与输入区收起 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [x]`) syntax for tracking.

**Goal:** 补齐旧版截图中红框标出的六处界面：共享顶栏、上游连接状态、OpenCode 更新条、会话标签栏（含拖拽排序）、会话页「在 TUI 打开」、输入区收起。

**Architecture:** 页面仍由 Rust + askama 服务端渲染。顶栏、链接、计数、连接状态、更新条首屏即输出；WASM 只在同源增强：输入即时筛选、标签栏增删/切换/拖拽、输入区收起、更新条即时隐藏。无脚本时仍可通过表单与链接完成筛选、刷新、更新、收起（点击链接回服务端）。

**Tech Stack:** Rust、axum、askama、wasm-bindgen/web-sys、无头 Chromium + CDP。

**Spec:** 本文件（设计已与用户确认：保留标签拖拽排序；更新为后台执行、完成后手动刷新）。

## Global Constraints

- 端口：生产 49450，Node 旧版 49451，OpenCode 49374，开发实例 49452。
- 不改 `server.js` 和 OpenCode 上游接口；只改 `rust/`、`test/`、`docs/`。
- 页面不写内联脚本；CSP 保持 `script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'`。
- 分页只用上游 cursor；没有 cursor 时写「共 N 个会话」，有 cursor 时写「本页 N 个会话」。
- 「显示已归档」勾选后包含已归档会话，不勾选只看未归档；不再使用「只看已归档」语义。
- 提交信息用中文，前缀 `新增：` 或 `改进：`；推送前跑全量回归并同步 `origin`、`github`。
- 公共提交不含内部标识和真实会话 ID。
- 中文文案严谨克制；数字、耗时不编造。

## Review Focus

- 搜索框输入后按 Enter/等待 250ms：不带 cursor、保留目录/排序/归档筛选，URL 可复制。
- 无脚本提交顶栏筛选：勾选「显示已归档」后归档会话出现且仍标「已归档」。
- 标签栏：关闭当前标签切右邻居、没有右邻居切左邻居；最多 8 个；拖拽只改本机顺序。
- 更新条：断网或 `/__update-check` 返回 `ok:false` 时静默；「稍后」只隐藏本条版本。
- 输入区收起：草稿仍在 textarea；刷新后保持收起；没有脚本时按钮不可见（不会把输入区锁死）。

---

### Task 1: 顶栏筛选语义与共享数据

**Files:**
- Modify: `rust/src/web/list_query.rs`
- Modify: `rust/src/web/pages/list.rs`
- Modify: `rust/src/web/pages/session.rs`
- Create: `rust/templates/topbar.html`
- Modify: `rust/templates/list.html`
- Modify: `rust/templates/session.html`
- Modify: `rust/templates/layout.html`

**Interfaces:**
- Produces: `ListParams::upstream_query()` 在 `archived == true` 时不再输出 `archived` 参数；`list_href` 仍用 `archived=1` 表示包含已归档。
- Produces: `TopBar` 模板变量：`filter_action: String`、`q: String`、`dir: String`、`dirs: Vec<String>`、`order: String`、`archived: bool`、`count_text: String`、`latest_href: String`、`status_text: String`、`status_class: &'static str`、`status_title: String`。
- Produces: `dir_options(rows: impl Iterator<Item = &str>, current: &str) -> Vec<String>`（列表页与侧栏共用，放在 `rust/src/web/sessions.rs`）。

- [x] 改 `ListParams::upstream_query()`：`archived` 为真时不 push `archived`；为假时 push `archived=false`。改单测。
- [x] 列表页从行里收集目录，调用 `dir_options`；`count_text` 按 cursor 生成；`status_*` 由新 `web::status::connection(state).await` 填充。
- [x] 会话页同样收集目录、生成 `count_text` 与连接状态；侧栏去掉重复筛选表单。
- [x] 新建 `topbar.html`：按旧版顺序输出搜索、+ 新建、导入、刷新、工程目录下拉、排序、显示已归档、筛选按钮、计数、状态。
- [x] `list.html`、`session.html` 的 topbar 改为 `{% include "topbar.html" %}`；`layout.html` 加 `{% block banner %}{% endblock %}`。
- [x] `cargo test`、`node test/ssr-list-run.js`。

### Task 2: 连接状态与更新条

**Files:**
- Create: `rust/src/web/status.rs`（或 `rust/src/web/mod.rs` 内联）
- Modify: `rust/src/update.rs`
- Modify: `rust/src/main.rs`
- Modify: `rust/src/web/mod.rs`
- Create: `rust/src/web/pages/update_bar.rs`
- Create: `rust/templates/update_bar.html`

**Interfaces:**
- Produces: `status::connection(state) -> (String, &'static str, String)`：`("http://…", "ok", "配置目录: …")` 或 `("未连接服务", "bad", detail)`。
- Produces: `update::bar(state, skip: &str) -> UpdateBarView { text, busy, skip }`；`skip` 为该版本时返回空文本。
- Produces: `update::cached(state) -> Option<(current, latest, available)>`；纯读缓存，不发网络请求。
- Produces: `update::spawn_update(state) -> bool`；已有任务返回 false。
- Produces: POST `/update`、POST `/update/later`，均校验同源 + CSRF，303 回 `next`。

- [x] `UpdateState` 增加 `outcome: Mutex<UpdateOutcome>`（`error: Option<String>`、`new_version: Option<String>`）；`do_update` 拆成 `perform_update` 返回结果，JSON 响应由它包装。
- [x] 新增 `start_update_handler`：校验后 `spawn_update`，303 回 `next?ok=正在更新…`；`later_handler` 写 `ocs_update_skip=<latest or 1>` 会话 cookie 后 303。
- [x] 页面渲染时读 `ocs_update_skip`，把 `update_bar.html`（更新/稍后两个表单 + 文案）放进 banner。
- [x] 连接状态读取 `discovery.ensure(false)`，不额外 ping；列表/会话数据已成功取回即视为已连接。
- [x] CSS：`.status.ok/.bad`、`#updateBar` 琥珀条、按钮。
- [x] `cargo test`、`node test/ssr-page-run.js`。

### Task 3: 会话标签栏 DOM 与 WASM 拖拽

**Files:**
- Modify: `rust/templates/session.html`
- Modify: `rust/wasm/src/logic.rs`
- Modify: `rust/wasm/src/lib.rs`
- Modify: `rust/static/ssr.css`

**Interfaces:**
- Produces: `logic::parse_tabs(&str) -> Vec<Tab>`、`format_tabs(&[Tab]) -> String`、`move_tab(&mut Vec<Tab>, id, insert_at) -> bool`；`Tab { id, title }`，上限 8。
- Produces: `#sessionTabs > #tabStrip`，`.tab/.tabmain/.tabtitle/.tabx`，当前项 `.active`。
- Produces: `#ocsSession[data-id][data-title]` 供 WASM 读取当前会话。

- [x] 模板在 `#chatpane` 顶部加标签栏骨架（`hidden`）与 `#ocsSession`。
- [x] `logic.rs` 实现解析/序列化/移动与上限，附单测。
- [x] `lib.rs` 的 `start` 先做通用增强（顶栏 `html.js`、输入即时提交），再按 `#chat-shell` 是否存在决定会话增强。
- [x] 标签栏渲染、点击切换、× 关闭（右邻优先）、8 个上限、指针拖拽 4px 起拖、触摸长按 300ms、落点前后指示。
- [x] CSS：36px 横条、横向滚动、当前项、`.drop-before/.drop-after/.dragging`。
- [x] `node test/wasm-ui-run.js` 扩展标签用例；重新生成 wasm。
- [x] 标签列表同步写 `ocs_tabs` cookie，SSR 读它渲染首帧标签栏（`src/web/tabs.rs`）。整页导航时服务端读不到 `localStorage`，只靠 WASM 补标签会让标签栏先少后多；首帧与 WASM 用同一份列表、同一段 HTML，导航前后一致。标题截到 30 个字符，会话 id 经校验，坏行丢弃。

### Task 4: 在 TUI 打开与输入区收起

**Files:**
- Modify: `rust/src/web/pages/session.rs`
- Modify: `rust/templates/session.html`
- Modify: `rust/wasm/src/lib.rs`
- Modify: `rust/static/ssr.css`

**Interfaces:**
- Produces: `tui_command(id, dir) -> String`，格式 `opencode --session <id> '<dir>'`，单引号转义为 `'\''`。
- Produces: `#btnComposer` 按钮，`#composer.collapsed` 状态；键 `ocs.composerHidden`。

- [x] 会话页 chat-ops 加 `<details>` 显示 TUI 命令；无目录时省略目录参数。
- [x] 模板加收起按钮；CSS 收起态只留细边、中断与进度；点击细边空白展开。
- [x] WASM 读/写 `localStorage`，刷新保持；无脚本时按钮 `hidden`，由 WASM 去掉。
- [x] `cargo test`（tui 命令转义）、`node test/wasm-ui-run.js`。

### Task 5: 回归、部署、提交

- [x] `cargo test`（rust 与 wasm 两个 crate）。
- [x] `node test/ssr-list-run.js`、`node test/ssr-page-run.js`、`node test/wasm-ui-run.js`。
- [x] `bash /tmp/opencode/regress.sh`（26 套件，允许按新增套件更新）。
- [x] `cargo build --release`，安装到 `~/.local/bin/ocs`，重启用户单元，49450 截图核对 1440/390。
- [x] 更新 `rust/README.md` 与本计划状态，中文前缀提交并双推。

## 后续修复：跨机提交、实时刷新与附件粘贴

用户实测发现按钮点击、粘贴截图、发送、进度条与消息刷新均无反应。排查与实现记录如下。

### Task 6: 修复跨机提交被 403

**Files:**
- Modify: `rust/src/web/render.rs`

- [x] 定位：响应头 `Referrer-Policy: no-referrer` 让跨机表单 POST 的 `Origin` 变成 `null`，同源校验拒绝。
- [x] 改为 `same-origin`；在 `test/ssr-page-run.js` 断言该响应头。
- [x] 从另一台内网机器复测：POST 带正确 `Origin`，空消息返回 400 提示页而不是 403。

### Task 7: 会话页轮询

**Files:**
- Add: `rust/src/web/pages/live.rs`、`rust/templates/messages.html`
- Modify: `rust/src/web/pages/mod.rs`、`rust/src/web/mod.rs`、`rust/src/web/pages/session.rs`、`rust/templates/session.html`

**Interfaces:**
- Produces: `GET /s/{id}/live?since=<fp>&thinking=hide&diff=unified`；指纹由 `info.time.updated`、active 类型和最新一条消息组成，未变返回 204。
- Produces: `live::fingerprint(updated, active, newest) -> String`，首屏与轮询共用。
- Produces: `#msgList`、`#stateBadge`、`#updatedText`、`#progress`、`#interruptForm`、`#ocsSession[data-fp]`。

- [x] 抽出消息片段模板 `messages.html`，首屏与轮询共用。
- [x] 状态徽标、更新时间和进度条/中断按钮始终渲染，用 `hidden` 切换。
- [x] 页面带 `cursor` 时前端不轮询，避免覆盖已加载的旧消息分页。
- [x] 替换 `#msgList` 时保留 `details[open]`、滚动位置；选中文字时跳过本轮。
- [x] 进度条动画在 CSS 中完成，不依赖逐帧脚本。
- [x] `cargo test` 覆盖指纹与状态判断；`ssr-page-run.js` 覆盖 204 路径。

### Task 8: 附件粘贴与拖放

**Files:**
- Modify: `rust/wasm/src/lib.rs`、`rust/wasm/Cargo.toml`、`rust/templates/session.html`、`rust/static/ssr.css`
- Modify: `test/wasm-ui-run.js`

- [x] 粘贴图片与拖放文件进入 `input[type=file]`，用 `DataTransfer` 重建 `FileList`。
- [x] `#attachList` 显示文件名、大小与移除按钮；超过 20 MB 或 10 个时提示忽略数量。
- [x] 粘贴不拦默认行为，剪贴板里的文字照旧落进输入框。
- [x] 输入区收起时拖放文件自动展开。
- [x] 无头 Chromium 覆盖粘贴、拖放、移除、超限与轮询换消息。

### Task 9: 回归与部署

- [x] `cargo test`(114)、wasm `cargo test`(9)、`wasm-ui-run`(54)、`ssr-page-run`(33)、`ssr-list-run`(370)。
- [x] `/tmp/opencode/regress.sh` 26 套件全部通过。
- [x] `cargo build --release`，安装到 `~/.local/bin/ocs` 并重启用户单元。
- [x] 从另一台内网机器实测 49450：点击发送、粘贴、拖放、进度动画与轮询 204；1440/390 截图核对。

### Task 10: 修复进度条与消息刷新的卡顿

用户实测进度条像 PPT、消息区刷新也卡。定位到两处实现问题。

**Files:**
- Modify: `rust/static/ssr.css`、`rust/wasm/src/lib.rs`、`rust/src/web/pages/live.rs`、`rust/src/web/messages.rs`、`rust/templates/session.html`
- Modify: `test/wasm-ui-run.js`

- [x] 进度条：`@keyframes pbar*` 的帧之间用了分号，浏览器只保留第一帧，导致 7 格常暗、第 1 格缓慢淡出。改为按 54 帧 × 40ms 的 TUI 形状生成合法关键帧，并用 `step-end` 逐帧跳变。
- [x] 消息刷新：原来每 2.5 秒把最新 100 条（约 370 KB）整段 `innerHTML` 重建。改为页面带上现有消息的 `id.hash`，服务端只回传有变化的条目；客户端按 id 替换单条、只移除被并进探索组的消息，未变节点保持不动。
- [x] 首屏与轮询用同一个消息窗口（`n`，默认 50），否则 legacy 判断与回合信息不同，整页 hash 对不上。
- [x] 测试：夹具断言未变节点不重建、消失消息被移除、关键帧完整（从真实 `ssr.css` 抽取）；Rust 单测覆盖 `drop` 与 hash 稳定性。
- [x] 实测：轮询响应由约 350 KB 降到约 2.4 KB；12 秒内无 long task，帧间隔稳定 17 ms；进度条 8 格按 TUI 形状逐帧点亮。
