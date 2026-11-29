# Rust 零 JS 服务端渲染前端 — 阶段 4（会话动作）实现计划

**Goal:** 会话页提供中断、压缩、撤销/重做、改名、移动、归档、删除、分叉，全部走表单 POST。

**Spec:** `docs/superpowers/specs/2026-11-29-rust-ssr-frontend-design.md`

## 已落地

1. `rust/src/web/client.rs`：新增带方法与 JSON 请求体的上游调用；`204` 与空响应返回 `Value::Null`，401 仍重读密码重试一次。
2. `rust/src/web/pages/actions.rs`：
   - `POST /s/{id}/interrupt` → `/api/session/{id}/interrupt`
   - `POST /s/{id}/compact` → `/compact`，`{}` 请求体；409 提示会话正忙
   - `POST /s/{id}/undo` → 取最近一条用户消息，调 `/revert/stage`，`files: true`
   - `POST /s/{id}/redo` → `DELETE /revert`；409 提示没有可重做的撤销
   - `POST /s/{id}/rename` → `PATCH /api/session/{id}`，标题 1–200 字符
   - `POST /s/{id}/move` → `/move`，只接受绝对路径
   - `POST /s/{id}/archive`、`/unarchive` → `PATCH` 的 `archived` 字段
   - `POST /s/{id}/fork` → `/fork`，`303` 到新会话
   - `GET /s/{id}/delete` 确认页、`POST /s/{id}/delete` → `DELETE`，回列表
3. 安全与结果：所有 POST 校验同源与 CSRF；成功或失败都用 `303` 回页面，`ok` / `err` 查询参数在页面顶部显示，错误信息截断到 300 字符。
4. 测试：`cargo test` 覆盖提示截断与动作表；`test/ssr-list-run.js` 覆盖缺 CSRF、跨站拒绝、各动作的上游方法与请求体、参数校验、409 映射、删除确认页与提示展示。

## 阶段 4b 已落地

1. `rust/src/web/pages/composer.rs`：
   - `POST /s/{id}/send` → `/prompt`，`text` 与附件至少一项；运行中可带 `delivery`（`steer` / `queue`）。
   - 附件走 `multipart/form-data`，单文件上限 20 MB、最多 10 个、合计上限 64 MB；写入 `OCS_UPLOAD_DIR`，以 `file://` URI 提交。
   - 先校验同源与 CSRF，再落盘，缺令牌的请求不会留下文件。
   - `POST /s/{id}/command` → `/command`，命令名只允许字母、数字、连字符与下划线。
2. `rust/src/web/pages/actions.rs` 增加 `POST /s/{id}/model` 与 `/agent`，分别写 `model` 的 `providerID` / `id` 与 `agent` 字段。
3. 会话页新增发送表单、附件选择、模型下拉与智能体输入；模型列表来自 `/api/model`，只保留可用的对话模型，智能体列表排除隐藏与子代理。
4. 列表页每行增加归档/取消归档与删除入口；带 `back=list` 的归档动作回到列表并显示提示。
5. 测试：`cargo test` 80 项；`test/ssr-list-run.js` 145 项，覆盖发送正文与投递方式、multipart 附件落盘、缺 CSRF 不落盘、命令参数、模型/智能体请求体与非法值、列表行内入口。

## 未做与已知取舍

- 模型与智能体列表按上游全局快照展示，没有按会话目录过滤。
- 附件只支持选择文件，没有拖拽与粘贴上传。
- 没有为发送成功后的输入保留做前端处理，整页刷新后输入框为空。
