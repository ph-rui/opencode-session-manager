# 会话页交互补全（Rust 编译的 WASM）

**Goal:** 在不改写渲染方式的前提下，把旧 SPA 会话页的四个交互补回来：分栏拖拽、Enter 发送、滚动位置记忆、右上角提示条。

**前置:** `docs/superpowers/specs/2026-11-29-rust-ssr-frontend-design.md`；旧版实现 `public/app.js` 的 `setupResizers`、`setupComposerKeys`、`setupScrollMemory`、`send`。

## 取舍

- 页面仍是服务端渲染，无脚本时可正常浏览、提交、收起左栏（走 `?side=` 查询参数）。
- 交互逻辑写在 Rust 里，用 `wasm-bindgen` + `web-sys` 编译到 `wasm32-unknown-unknown`；不引入 Leptos/Yew 等框架，也不恢复旧 SPA。
- 生成物 `ocs_wasm.js`、`ocs_wasm_bg.wasm` 提交到 `rust/static/`，由 `include_str!`/`include_bytes!` 打进 `ocs` 二进制，部署仍是单个可执行文件。`cargo build` 不依赖 `wasm-pack`。
- 会话页只加载一个同源脚本 `/ocs_wasm.js`，不写内联脚本。CSP 相应放行 `script-src 'self' 'wasm-unsafe-eval'` 与 `connect-src 'self'`；`.wasm` 以 `application/wasm` 返回，满足 `instantiateStreaming` 的条件。

## 实现

### 1. WASM 客户端（`rust/wasm/`）

1. `src/logic.rs`：与 DOM 无关的纯函数与宿主单测——分栏宽度钳制（最小 280，右侧至少留 320）、贴底判定（80px 容差）、滚动存档格式 `顶部像素|是否贴底`、进入页面时的目标位置。
2. `src/lib.rs`：
   - 分栏：宽度存 `localStorage['ocs.listW']`，pointerdown/move/up 拖动，双击复位到 560px；收起状态存 `sessionStorage['ocs.listHiddenTab']` 并写非 HttpOnly 的 `ocs_side` cookie。
   - 输入框：Enter 提交、Shift+Enter 换行、输入法组合期间不提交；脚本就位后才把 placeholder 换成 Enter 文案。
   - 滚动：按会话存 `sessionStorage['ocs.scroll.<id>']`，首次进入与原先贴底时回到底部，其余恢复原位置；滚动时切换「跳到最新」按钮。
   - 提示条：`#toast` 出现 2.6 秒后自隐，并把 `ok`/`err` 从地址栏移除，刷新不重复弹出。
3. `build.sh`：`cargo build --release --target wasm32-unknown-unknown` 后调 `wasm-bindgen --target no-modules`，把结果复制到 `rust/static/`。`target/` 与 `pkg/` 不入库。

### 2. 服务端接入

1. `render.rs` 新增 `js()`/`wasm()` 两个内嵌资源响应，并调整 CSP；`/ocs_wasm.js`、`/ocs_wasm_bg.wasm` 加入 `web/mod.rs` 路由与 `main.rs` 白名单。
2. `session.html` 补回旧版 DOM id：`chat-shell`、`listpane`、`resizer-mid`、`btnList`、`messages`、`input`、`toast`；`data-session-id` 供脚本取键；表单增加隐藏 `next`。
3. `composer.rs` 校验 `next` 只指向当前会话页，`303` 跳回时保留 `side` 与筛选参数。
4. `ssr.css`：两栏宽度改用 `--side-w` 变量；拖拽光标与 `body.resizing`；输入框改为自动高度；`#toast` 固定右上角、2.6 秒淡出；`[hidden]` 生效。

## 验证

- `cargo test`：109 项通过（新增 3 项：wasm 资源响应、CSP、`next` 白名单；`rust/wasm` 另有 4 项逻辑单测）。
- `node test/ssr-list-run.js`：352 项通过。会话页断言改为「只加载一个同源脚本、无内联脚本」；新增 wasm 资源 200/MIME、`next` 保留与非法回跳断言。
- `node test/wasm-ui-run.js`：21 项通过。夹具页与 `session.html` 同构，用无头 Chromium 经 CDP 验证拖动、双击复位、收起持久化、Enter/Shift+Enter、滚动位置刷新保持、提示条自隐与地址栏清理。
- 全量回归：26 套件。
- 真机 49450：按 `test.mp4` 的路径复测「滚到底后刷新」，并检查 1440 与 390 宽度下的布局。

## 未做

- 快捷键面板、命令补全、输入历史、拖放/粘贴附件、标签栏、SSE 流式更新，仍按页面刷新形态工作。
- 子会话入口与 TUI 深链不在本次范围。
