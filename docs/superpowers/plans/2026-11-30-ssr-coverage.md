# 旧 SPA 行为 → SSR 归属对照

对象：`public/app.js`（单文件，无 `ui-*` 模块）与 `docs/superpowers/specs/2026-11-29-rust-ssr-frontend-design.md` 的功能矩阵。
「页面测试」指 `test/ssr-page-run.js` 或 `test/ssr-list-run.js`；「单测」指 `rust/src/` 内的 `cargo test`。

| 旧行为（函数组） | SSR 归属 | 验证 |
|---|---|---|
| 会话列表、搜索、目录/归档筛选、排序、cursor 翻页 | `pages/list.rs`，`GET /` | `ssr-list-run.js` 列表断言；`list_query` 单测 |
| 新建、归档、删除、置顶行内入口 | `pages/actions.rs`、列表行内表单 | `ssr-list-run.js` 动作断言 |
| 会话消息、工具卡片、思考块、探索并组 | `pages/session.rs`、`web/messages.rs` | `messages` 单测；会话页断言 |
| 消息分页与「更早/最新」 | 会话页 `cursor`、`n` | `ssr-list-run.js` 分页断言 |
| 单条工具/文本全文 | `pages/part.rs`，`GET /s/{id}/part/{msg}/{i}` | 全文页断言 |
| Markdown 渲染、图片占位、链接协议过滤 | `web/markdown.rs` | `markdown` 单测 |
| 发送正文、模型/智能体/技能、排队/插话 | `pages/composer.rs` | 发送、模型、智能体断言；技能发送断言 |
| 附件选择与暂存 | `composer.rs` 的 multipart 分支 | `e2e-attach.sh`、multipart 断言 |
| 中断、压缩、撤销、重做、改名、移动、归档、分叉 | `pages/actions.rs` | 动作断言；409 映射 |
| 删除确认 | `pages/actions.rs` + `confirm_delete.html` | 删除确认断言 |
| 问询表单与权限应答 | `pages/interactions.rs` | 表单/权限断言；字段解析单测 |
| 本轮 diff（`/diff`） | `pages/diff.rs` + `web/diff.rs` | 变更页断言；diff 解析与高亮单测 |
| 变更总览（`/changes`） | `diff::handle_changes`，合并 `metadata.files` | 变更总览断言 |
| 时间线、家族树 | `pages/timeline.rs`、`pages/family.rs` | 时间线与家族断言 |
| 导出 Markdown/JSON、thinking/tools 开关 | `pages/export.rs`、`web/transcript.rs` | 导出断言；转录单测 |
| 转录文本 | `pages/transcript.rs` | 转录断言 |
| 新建会话 | `pages/new.rs` | 新建页与提交断言 |
| worktree 列表、新建、删除 | `pages/worktrees.rs` | worktree 断言；项目 ID 单测 |
| 状态页（代理、配置、Provider、MCP、统计） | `pages/status.rs` | 状态页断言；数字/费用/摘要单测 |
| MCP 连接、断开、删除、写入 | `pages/mcps.rs` | MCP 断言；名称校验单测 |
| 技能列表、命令列表 | `pages/skills.rs`、`pages/commands.rs` | 技能/命令断言 |
| 设置、思考块偏好、Diff 视图 | `pages/settings.rs`、`pages/home.rs` | 设置保存与 cli.json 断言 |
| CSRF、同源校验、错误页、安全头 | `web/mod.rs`、`web/render.rs`、`web/csrf.rs` | 缺 CSRF 403、跨站拒绝、错误页断言 |
| 静态 SPA 资源 | 保留给 Node 版；Rust 页面不再引用 `app.js` | 页面测试断言无 `<script>` |
| SSE 文本/推理流式 | `wasm/src/lib.rs` 按增量直接写 DOM；结构变化拉 `/live` 对账，2.5 秒轮询兜底 | `wasm-ui-run.js` 流式与替换断言 |
| 快捷键、命令面板、`@` 补全、输入历史、草稿 | 未做 | 设计 3.2 |
| 会话标签栏 | `wasm/src/lib.rs`，顺序与当前会话存 `localStorage` | `wasm-ui-run.js` 标签断言 |
| 拖放/粘贴附件 | `wasm` 重建 `FileList` 并在 `#attachList` 显示可移除 chip | `wasm-ui-run.js` 附件断言 |
| 图片放大预览 | `<dialog id="dlgImage">`，消息图片与附件图片共用 | `ssr-list-run.js` 标记断言；`wasm-ui-run.js` 打开/关闭断言 |
| 滚动位置、贴底、锚点联动 | `wasm` 按会话记忆，首次与贴底时回到底部，「跳到最新」按位置显隐 | `wasm-ui-run.js` 滚动断言 |
| 手机端细边收起、进度动画 | 分栏槽展开、CSS 关键帧进度条 | `wasm-ui-run.js` 分栏与进度断言 |
| 待应答问询内联 | `pages/session.rs` 并行拉取，`GET /s/{id}/asks` 增量更新 | `ssr-list-run.js` 表单/权限/`asks` 断言 |
| 标签切换的加载反馈 | 点击后先高亮目标、清空消息区再导航 | `wasm-ui-run.js` 切换断言 |

## 说明

- 旧 SPA 的逐字符 LCS 行内高亮没有照搬；SSR 版按公共前后缀切分，中段过长时整段点亮，见 `web/highlight.rs`。
- 状态页自动刷新是可选 `?auto=1`，默认手动刷新。
- 公共提交不包含真实会话 ID 与内部路径；测试使用 `ses_a1` 一类假 ID。
