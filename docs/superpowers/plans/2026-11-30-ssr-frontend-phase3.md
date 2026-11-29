# Rust 零 JS 服务端渲染前端 — 阶段 3（消息视图）实现计划

**Goal:** 会话页渲染消息：Markdown 正文、思考块、工具卡片、分页与单条 part 全文页。

**Spec:** `docs/superpowers/specs/2026-11-29-rust-ssr-frontend-design.md`

## 已落地

1. `rust/src/web/markdown.rs`：pulldown-cmark 渲染；链接只放行 http(s)；丢弃原始 HTML；图片换成「图片已省略」；代码块与表格保留。
2. `rust/src/web/messages.rs`：消息 → 渲染块。用户 `text`、助手 `content[]` 的 `text` / `reasoning` / `tool`；工具摘要按工具名取命令/路径/模式；输出超 2000 字符截断并给全文链接；错误优先取 `error.message`。
3. 会话页：`GET /s/{id}?n=&cursor=&thinking=`。上游消息按最新在前返回，页面反转成时间顺序；`cursor.next` 是更早一页；`thinking=hide|show` 覆盖 `ocs_thinking` cookie。
4. 全文页：`GET /s/{id}/part/{messageID}/{index}`，不经截断，ID 与会话 ID 同样校验。
5. 测试：`cargo test` 覆盖 Markdown 转义/协议过滤/图片占位、消息与工具块提取、截断；`test/ssr-list-run.js` 增加消息渲染、思考块开关、翻页、全文页与 404 断言。

## 阶段 3b（已完成）

1. 探索并组：相邻的 `read`/`glob`/`grep`/`webfetch`/`websearch` 折成一组；非终步且整条只有探索工具的消息并进上一组。判定用 `finish` 为空、`tool-calls` 或 `unknown`。
2. diff 卡片：解析 `state.metadata.files[].patch`，输出带双向行号的统一视图；`?diff=split` 切换并排视图，删增行按位置配对。每文件最多 300 行、整页最多 800 行，超出提示并给全文链接。`write` 正文按 12000 字符截断。
3. 文本与思考 part 超过 12000 字符截断，附全文链接；全文页不截断。

## 后续（阶段 4）

会话页动作区：中断、压缩、撤销/重做、改名、移动、归档、删除、分叉。
