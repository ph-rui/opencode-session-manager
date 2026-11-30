# Rust SSR 前端 — 交互对齐与流式显示

**Goal:** 把 Rust SSR 会话页的显示与操作对齐旧 SPA：待应答内容、图片预览、标签切换、
流式输出与顶栏细节。

**Spec:** `docs/superpowers/specs/2026-11-29-rust-ssr-frontend-design.md`

## 已落地

### 1. 待应答内容内联

1. 会话页并行拉取 `/api/session/{id}/form` 与 `/permission`，在输入区上方渲染 `#asks`。
2. 卡片片段抽到 `templates/form_card.html`、`templates/perm_card.html`，`/form`、`/permission` 页面与内联卡片共用。
3. 提交表单带隐藏 `next` 回会话页；服务端只接受同会话路径，其余回退到原页面。
4. 新增 `GET /s/{id}/asks?h=<指纹>`：指纹未变返回 204，变了回传 `h`、`hidden` 与卡片 HTML。WASM 每 3 秒轮询一次，SSE 事件到达时也立即对账。

### 2. 图片预览

1. 消息内图片（`.att-img`）带 `role=button`、`tabindex=0` 与可读标签，点击或回车打开 `<dialog id="dlgImage">`。
2. 待发送附件里的图片 chip 带 object URL 缩略图，点缩略图预览，点右下角 × 移除；移除时统一回收 object URL。
3. 关闭对话框清空图源，避免下一次打开闪出上一张。

### 3. 标签切换

点标签时先把目标标签设为 active 并清空消息区显示「正在打开会话…」，再导航；避免导航完成前看到上一个会话的内容。

### 4. 流式显示

1. 复用上游 `GET /api/event`：`session.reasoning.*` 与 `session.text.*` 的增量直接追加到对应消息节点。
2. 结构化事件（工具、step、消息状态）触发 `/live` 增量对账；请求按 120ms 合并，另有 2.5 秒轮询兜底。
3. 对账替换整条消息时，把本地已流出的正文带回新节点；上游把空的思考段落省掉时补一个收起的 Thought 块。
4. 流式阶段用 `white-space: pre-wrap` 显示纯文本，落盘后整条换成正式 Markdown。

### 5. 顶栏与输入区

1. 列表页与会话页隐藏管理导航 `.nav`，连接状态显示完整上游地址并靠右。
2. 列表页与会话页的「+ 新建」使用主按钮样式（蓝底白字）。
3. 输入区附件、输入框、发送按钮垂直居中，输入框自带边框。

## 测试

- `cargo test`：117 项。
- `test/ssr-list-run.js`：382 项，新增内联表单/权限、`next` 回跳、`/asks` 指纹、图片预览框断言。
- `test/wasm-ui-run.js`：71 项，新增标签切换加载态、消息与附件图片预览、SSE 增量追加与对账后保留正文。
- 全量回归 26 套件通过。

## 已知取舍

- 流式阶段按纯文本追加，Markdown 在整段落盘后才渲染；不做逐 token 的 Markdown 重排。
- 思考正文在本地上游模型落盘为空时只保留当前页面，刷新后不补；与旧 SPA 的行为一致。
- `/asks` 轮询固定 3 秒，没有按事件推送逐条刷新。
