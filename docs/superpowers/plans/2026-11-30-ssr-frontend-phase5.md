# Rust 零 JS 服务端渲染前端 — 阶段 5（其余页面）

**Goal:** 补齐只读页面、管理页面与应答页面，使旧 SPA 的功能在整页刷新形态下都有入口。

**Spec:** `docs/superpowers/specs/2026-11-29-rust-ssr-frontend-design.md`

## 已落地

### 1. 只读页面

1. `/s/{id}/diff`：调用 `/api/session/{id}/diff`，支持 `from`、`to` 与 `view=split|unified`。`from`/`to` 只接受 `msg_` 前缀的上游消息 ID，存在性交给上游；上游 400 时显示原因。
2. `/s/{id}/changes`：默认「整个会话」，读取完整导出把各轮工具 `state.metadata.files` 按路径合并；`mode=working|branch|committed` 改走 `/api/vcs/diff`，`branch`/`committed` 需要对比基线：先读 `/api/vcs/base`，503 时列出 `/api/vcs/branch` 供选择，基线放在 `base` 查询参数里。
3. `/s/{id}/transcript`：复用 `export.md` 的转录生成逻辑，输出等宽文本页；`thinking=show` 与 `tools=hide` 控制思考块和工具行。
4. `/s/{id}/family`、`/s/{id}/timeline`：阶段 5 前段已完成，分别展示父链与子会话树、按时间排列的用户消息。
5. `/s/{id}/export.md`、`.json`：调用上游完整导出，`thinking`、`tools` 控制 Markdown 内容。

### 2. 应答页面

1. `/s/{id}/form`：列出待回答表单，按字段类型渲染文本、数字、布尔、单选、多选；提交前重新读取表单定义，按定义校验必填、数字与长度，再调 `/form/{formID}/reply`。
2. `POST /s/{id}/form` 的 `action=cancel` 调 `DELETE /form/{formID}`。
3. `/s/{id}/permission`：列出权限请求，提供「允许一次」「始终允许」「拒绝」三个按钮；提交调 `permission/{requestID}/reply`。
4. 两个页面都走同源校验与 CSRF；成功或失败用 `303` 回原页面并带 `ok`/`err`。

### 3. 管理页面

1. `/worktrees`：读取 `/api/project` 与 `/api/worktree`，支持新建与删除；目录必须是绝对路径，删除可选强删。会话移入 worktree 在会话页的「移动」表单里完成。
2. `/status`：面板版本、上游地址、鉴权、配置目录、附件目录、Diff 视图、Provider/模型数、MCP 运行摘要与会话统计；`?auto=1` 用 `<meta http-equiv="refresh" content="3">`，默认关闭。
3. `/mcps`：列出服务与状态，支持连接、断开、删除，以及用 JSON 配置新增或替换。
4. `/skills`、`/commands`：只读列表，分别来自 `/api/skill` 与 `/api/command`。
5. `/settings`：面板版本、鉴权、目录与思考块默认状态；偏好写 cookie，`next=/settings` 时回设置页。`POST /settings/diff` 只写 `cli.json` 的 `diffs.view`，与 TUI 共用，其它键保留。
6. `/new`：标题、目录、模型、智能体；目录必须绝对路径，成功后跳到新会话页。
7. `POST /new/import`：multipart 上传本面板导出的 JSON，兼容 `{data:{info,messages}}` 与 `{info,messages}`；换新会话 ID 后调 `/api/experimental/session/import`，409 时重试，最多 3 次；目录可留空沿用文件位置。
8. 会话页发送表单增加技能多选，技能 ID 随 `skills[]` 提交给 `/prompt`。

### 4. diff 着色

1. 新增 `src/web/highlight.rs`：按扩展名认语言，给注释、字符串、数字、关键字上色；Markdown 标题与行内代码、HTML 标签单独处理。
2. 输出在 Rust 侧转义后再拼 `<span>`，模板用 `|safe` 插入，不引入前端脚本。
3. 删/增行按公共前后缀计算行内高亮区间；中段过长时整段点亮，不做逐字符 LCS。

### 5. 安全

- 所有写操作校验 `Origin`/`Referer` 同源与 `ocs_csrf` cookie/表单令牌。
- 技能、项目、MCP、表单、权限、消息 ID 都做字符集与长度校验；非法值不请求上游。
- 新增页面不输出 `<script>`，样式集中在 `ssr.css`。

## 切换

2026-11-30 构建 release 并覆盖 `~/.local/bin/ocs` 后重启用户单元,49450 改为 SSR 入口:
列表、状态、worktree、新建、MCP、技能、命令、设置与会话各页返回 200,页面不含 `<script>`;
`/api/*` 代理不受影响。Node 版仍在 49451 运行,可回退。

### 6. 界面按旧版重排

1. 版式：列表页全宽，表格铺满可用宽度；其余页面 1200px 容器居中。基础字号 13px/1.5，卡片内边距 16px、圆角 8px。
2. 顶栏：品牌与导航压到约 40px；列表页筛选（搜索、目录、排序、只看已归档、筛选、清除、本页数量、归档切换）放在顶栏下一行，不再占卡片。
3. 列表：表头 sticky，列宽固定；状态列 `nowrap`，徽章不再竖排；模型列单行省略；操作按钮 26px。
4. 窄屏：700px 以下表格改卡片式堆叠，目录单行省略，其余沿用原断点。
5. 状态页统计接口从 `tools=summary` 改为 `tools=none`：前者在真实数据上要 10 秒以上，超过 10 秒超时，页面只剩错误提示。

### 7. 按 49451 截图再对齐

1. 顶栏合并为一行：品牌、搜索、目录、排序、只看已归档、筛选、清除、刷新、本页数量、+ 新建与导航；宽屏一行放下，1280px 以下导航折到第二行右对齐。
2. 列表列改为标题、Tokens、更新、模型、操作。Tokens 取 `tokens.input + tokens.output` 后加千分位，与旧版 `fmtTokens` 一致；没有 tokens 字段显示空白。去掉独立的状态列，运行中标记跟在标题后。
3. 列表区最宽 1500px 居中，其余页面仍是 1200px。
4. 640px 以下的卡片式列表给 Tokens 与更新加行内标签。

### 8. 会话页按旧版改成两栏

1. 宽屏 1100px 以上为左列表加右侧聊天，左栏 560px、分栏槽 16px，照旧版列表画「标题 / 更新 / Tokens」三列，标题下带工程目录，当前会话行高亮。左栏收起时只留 16px 分栏槽，鼠标靠上去临时展开；点手柄写 `ocs_side` cookie 记住展开。左栏沿用 `q`/`dir`/`archived`/`order`，不在首页的当前会话补到首行；底部「查看全部」回列表页。1100px 以下收成单列，聊天头部给「‹ 会话」。
2. 聊天头部压成两行：标题与状态、`更新 … · 短会话号`；操作只留导出、归档、加载更旧消息与「更多」，其余动作和改名移动、差异视图收进「更多」。
3. 消息改成连续流：`❯ 你` / `⏺ 助手` 行头，用户消息浅底蓝边、助手绿边，等宽字体 13px/1.65；思考、工具、探索改成无边框行，展开看详情。
4. 输入区固定在聊天栏底部：智能体、模型下拉各带「应用」，运行中显示中断；附件、投递方式与发送在同一行，去掉「发送消息」标题。
5. 消息区右下角有「跳到最新 ↓」sticky 按钮，指向消息流末尾的 `#latest`；零 JS 版常驻，WASM 接管后按滚动位置显隐。
6. 移动端工具条横向滚动一行，输入区吸底。

## 测试

- `cargo test`：106 项，覆盖 diff 解析与行内高亮、转录、状态数字/费用、MCP 名称、表单字段、ID 校验、会话 ID 生成等。
- `test/ssr-page-run.js`：24 项。
- `test/ssr-list-run.js`：340 项，新增变更页、变更总览（含 VCS 三种来源与基线回退）、转录、表单、权限、worktree、状态、MCP、技能、命令、设置、新建、导入（含 409 重试）与技能发送断言，以及 Tokens 列、顶栏、会话页两栏、活动状态重试徽标、分栏收起/展开与跳到最新断言。

## 未做与已知取舍

- 转录页输出完整正文，没有分页；超大会话的 HTML 体积可能到数 MB。
- 行内高亮只按公共前后缀切分，不做 LCS 级最小差异。
- 状态页自动刷新依赖浏览器 meta refresh，不能局部更新。
- worktree 页面不直接提供「把会话移入」的输入框：会话 ID 在 URL 里，零 JS 下只能从会话页发起移动。
- 旧 SPA 的快捷键、命令面板、补全与输入历史仍未做；拖放/粘贴附件、标签栏与 SSE 流式已在
  `2026-12-01-ssr-interaction-parity.md` 补齐。
- 目录选择器与更新提示条在零 JS 形态下仍只有手工输入路径；脚本接管后由 WASM 轮询
  `/__update-check` 显示更新条。
