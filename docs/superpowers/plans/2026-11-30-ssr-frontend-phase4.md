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

## 后续（阶段 4b）

- `POST /s/{id}/send`：正文、模型、智能体、技能、投递方式与附件（multipart）。
- `POST /s/{id}/command`：服务端命令。
- 列表页行内归档/删除入口。
