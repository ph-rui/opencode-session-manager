# 会话管理器 URL 状态设计

## 目标

列表页与会话页的视图状态、浮层开关都写进查询参数。刷新、复制链接、收藏、在新标签页
打开，都还原到同一个视图。手机端与桌面端使用同一套 URL 语义，布局差异不改变参数含义。

不改变写操作与数据：归档、删除、压缩、发送等仍走原有表单与接口；标签关闭、标签排序、
左栏拖拽宽度、更新条忽略等偏好或数据变更不写 URL。

## 参数

### 列表页 `/`

| 参数 | 含义 | 来源 |
|---|---|---|
| `q` | 搜索词 | 现有 |
| `dir` | 工程目录 | 现有 |
| `project` | 工程过滤 | 现有 |
| `order` | `asc` / `desc` | 现有 |
| `archived=1` | 显示已归档 | 现有 |
| `cursor` | 分页游标 | 现有 |
| `filters=1` | 窄屏筛选面板展开 | 新增 |

列表行与标签的 `href` 带上 `q`/`dir`/`project`/`order`/`archived` 与 `filters`，进入会话后
返回列表仍是同一筛选条件。`filters` 作为筛选表单的隐藏字段，提交搜索/筛选后保持展开状态。

### 会话页 `/s/<id>`

| 参数 | 含义 | 历史 |
|---|---|---|
| `q` `dir` `project` `order` `archived` | 左栏列表筛选，同时用于返回列表 | 同列表页 |
| `side=0/1` | 左栏收起/展开 | replace |
| `composer=0/1` | 输入区收起/展开 | replace |
| `filters=1` | 顶栏筛选面板展开 | replace |
| `info=1` | 会话信息展开 | replace |
| `ops=1` | 窄屏「操作」展开 | replace |
| `more=1` | 「更多」展开 | replace |
| `tui=1` | 「在 TUI 打开」展开 | replace |
| `help=1` | 帮助对话框打开 | push |
| `cmd=1` | 命令面板由 Ctrl+P / 页脚入口打开 | push |
| `img=<消息ID>:<序号>` | 消息内图片预览 | push |

`side`、`q`、`dir`、`order`、`archived`、`project` 已有服务端解析；其余为新增。

## 优先级

- URL 参数优先于 cookie、sessionStorage 与窄屏默认值。
- 参数缺省时保持现有规则：左栏看 `ocs_side` cookie，输入区看
  `ocs.composerHidden` / `ocs.composerHiddenNarrow`，其余默认收起或关闭。
- 布尔参数只认 `1` 与 `true`；`side` / `composer` 的 `0` 表示收起。
- `img` 只接受 `[A-Za-z0-9_-]+` 的消息 ID 加 `:` 加数字序号；找不到对应图片时忽略。
- 未知参数原样保留，不做清理。

## 首帧与客户端

服务端按参数直接渲染：

- `layout.html` 的 `#topbar` 增加 `filters-open` 类。
- 会话页 `#chat-shell` 的 `side-open`、`#composer` 的 `collapsed`、四个 `<details>` 的
  `open`、`#opsToggle` 的 `checked`。
- 帮助、命令面板、图片预览依赖脚本，挂载后按 URL 打开；其余状态首帧即可见。

客户端（WASM）：

- 新增 URL 读写工具，统一 `replaceState` / `pushState` 增删单个参数，保留无关参数。
- 布局开关（左栏、输入区、筛选面板、四个展开项）点击后 `replaceState`。
- 帮助、图片、命令面板的显式打开用 `pushState`；关闭时删除参数但不新增历史。
- 输入 `/` 自动弹出的命令面板属于输入过程，不写 URL；Ctrl+P 与页脚入口才写。
- 待发送附件的本地图片预览不写 URL（附件与草稿同属输入状态）。
- `popstate` 时按 URL 同步开关与浮层；路径变了继续走同文档 `go()`，退回列表才整页加载。

## 会话切换与返回

- 会话页标签由 `<button>` 改为 `<a href="/s/<id>">`，保留同文档切换，同时支持长按复制
  与新标签打开。
- 标签、左栏行切换时保留 `side`、`composer`、`filters` 与列表筛选参数，丢弃
  `help`、`cmd`、`img`、`info`、`ops`、`more`、`tui`。
- `‹ 会话` 指向带 `q`/`dir`/`project`/`order`/`archived` 的列表 URL。
- 列表页的分页游标不进会话 URL；返回列表从当前筛选的第一页开始。

## 图片标识

消息图片在服务端渲染时增加 `data-img-id="<消息ID>:<序号>"`。点击图片把这个标识写进
`img` 参数，刷新后按标识找回同一张图。图片数据本身不进 URL。

## 不写 URL 的状态

- 输入框草稿、附件选择、滚动位置。
- 左栏拖拽宽度、标签顺序、标签关闭、更新条忽略。
- 消息内思考块、工具输出的逐条折叠。
- 命令面板的查询词与高亮项。
- 焦点、hover、toast、运行状态与 SSE 实时内容。

## 测试

- SSR：参数映射到 `filters-open`、`collapsed`、`open`、`checked` 与返回链接；非法值忽略。
- `wasm-ui`：点击后 URL 参数变化、`pushState` / `replaceState` 的历史长度、前进后退、
  同 URL 重新挂载、返回链接带筛选、标签是 `<a>`。
- 真实浏览器：1440×900 与 390×844 检查各开关与浮层，刷新与收藏后还原。
- 全量 26 套件回归，构建 release 后安装并重启 49450。
