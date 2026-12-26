# Rust 实现(默认入口)

与 Node 版 `server.js` 行为对齐的同一个面板:共用 `public/` 静态文件、同一份
`service.json` / `cli.json`、同一个 OpenCode 服务。默认入口是本目录构建出的二进制(监听 `49450`),
Node 版保留在 `49451` 作对照。

## 覆盖范围

- 静态托管:ETag / 304、`cache-control: no-cache`、brotli q5 与 gzip 兜底(压缩结果按文件+ETag+编码缓存)
- `/api/*` 透明代理:请求头过滤、注入 Basic 鉴权、401 重读 `service.json` 后重试一次、`cache-control: no-store`
- GET JSON 缓冲后压缩;会话消息列表摘掉 `data:` 图(`state.content[].uri`,§8.37)
- SSE 按行改写:`session.tool.success` 里的 `data:` 图摘掉,其余字节不动(§8.47)
- 面板 Basic 鉴权(`OCS_AUTH`)、来源地址白名单(`OCS_ALLOW`,语义与 Node 版相同)
- `GET /__health`(含 `uploadDir` 与 TUI 的 `diffView`)、附件暂存目录与定期清理
- `GET / PATCH /__config/diffs`:只改 `diffs.view`,其它键/顺序/权限保留,临时文件 + rename(§8.60)
- `POST /__fs/mkdir`:只建一层,已存在 409、父目录缺失 404、相对路径 400(§8.106)
- `GET /__update-check`、`POST /__update`:GitHub tags 取最新版(缓存 1h)、`opencode update` 后重启服务并等恢复(§8.103)
- `GET /__release-notes`:按版本取 GitHub release 正文,1h 缓存,拉不到静默返回 `ok:false`(§8.104);响应另带 `html` 字段(服务端渲染的正文,供「What's new」弹窗直接使用)

至此 `server.js` 的本地端点已全部对齐,面板功能不再因端口不同而退化。

## 运行

```bash
cd rust
cargo build --release
install -m 755 target/release/ocs ~/.local/bin/ocs   # 默认单元的执行路径
~/.local/bin/ocs                                     # 监听 49450
```

对照用:另开一个终端跑 `OCS_PORT=49451 node ../server.js`。

## SSR 前端

服务端渲染、页面零 JS 的前端在 `src/web/` 与 `templates/` 下实现,设计见
`docs/superpowers/specs/2026-11-29-rust-ssr-frontend-design.md`,阶段记录与旧 SPA 对照见
`docs/superpowers/plans/2026-11-30-ssr-frontend-phase5.md`、
`docs/superpowers/plans/2026-11-30-ssr-coverage.md`。路由:

- 列表:`GET /`(左栏会话列表 + 右栏空会话区,共享顶栏的搜索、目录/归档筛选、排序、
  cursor 翻页;行尾「⋯」与右键菜单提供改名/移动/分叉/置顶/归档/删除)
- 会话:`GET /s/{id}`(消息分页、Markdown、思考块、探索并组、diff 着色、单条全文;
  上游按目录懒加载 location 服务,目录首次访问时模型/智能体表还没齐,
  页面会重取到完整表再渲染,免得下拉只剩「默认」)
- 轮询:`GET /s/{id}/live?since=<指纹>&hashes=<id.hash>&n=<窗口>`(指纹未变返回 204;
  变了只回传内容有变化的条目,`drop` 列出被并进探索组的消息 id,`cursor` 回传最新一页的
  更旧消息游标)
- 待应答:`GET /s/{id}/asks?h=<指纹>`(指纹未变返回 204;变了回传 `h`、`hidden` 与内联卡片 HTML)
- 输入:`POST /s/{id}/send`(正文、附件、技能、投递方式)、`POST /s/{id}/command`
- 动作:中断、压缩、撤销/重做、改名、移动、归档、分叉、切换模型/智能体、删除确认
- 只读:`/s/{id}/diff`、`/changes`、`/transcript`、`/timeline`、`/family`
- 导出:`/s/{id}/export.md`、`.json`
- 应答:`GET/POST /s/{id}/form`、`/permission`
- 管理:`/new`、`/worktrees`、`/status`、`/mcps`、`/skills`、`/commands`、`/settings`
- 列表页与会话页顶栏的「+ 新建」「导入」打开同页 `<dialog>`,不再离开当前页面;
  `/new` 保留为无脚本与直链访问的回退页面。新建弹窗按目录加载智能体与模型
  (`/api/agent`、`/api/model`,都带 `location[directory]`),可勾选 worktree
  (先 `/api/location` 取工程,再 `POST /api/worktree`,会话建在返回的目录);
  目录浏览走同源代理 `/api/fs/list`,新建文件夹走 `/__fs/mkdir`;导入直接调
  `/api/experimental/session/import`,ID 冲突返回 409 时换新 ID 最多重试三次。
- 更新:`POST /update`(后台执行,完成后刷新本页)、`POST /update/later`(记住跳过的版本)
- 偏好:`POST /prefs/thinking`

HTML 与静态资源按 `Accept-Encoding` 压缩(Brotli 优先,回退 gzip);CSS/JS/WASM 另带弱
`ETag`、`Last-Modified` 与 `cache-control: public, max-age=300`,命中 `If-None-Match` /
`If-Modified-Since` 返回 304。实测会话页首屏 CSS 82 KB、脚本 85 KB、WASM 1296 KB,
Brotli 后约 18.3 KB、11.1 KB、306 KB。标签切换是同文档换 body:点标签后先取目标页
HTML,解析完整份替换 body,顶栏、滚动、输入区按新 DOM 重新绑定;旧会话内容一直显示
到新内容就绪。前进/后退走同一条路径,退回列表页才整页加载。左栏的会话行同样按这套
流程切换,并保留左栏自身的滚动位置。标签只在指针进入、按下或键盘聚焦时取一份目标页正文
(5 分钟内有效,最多留 12 份),不再在首屏稳定后自动预热其余标签;同一时间只预取一页,
请求进行中扫过其它标签只记住最后停到的目标,切换会话时丢弃排队中的预取。鼠标扫过一排
标签再回头点也能命中;点击时若预取还在路上,等同一份落地,不再对同一地址重复发整页请求。滚动标签栏只改 `#tabStrip` 自己的
`scrollLeft`,不再用 `scrollIntoView`。流式增量的贴底合并到下一帧,一帧最多读一次
`scrollHeight`。会话页贴着底部对账时只保留最新一页消息节点(窗口与 `n` 一致),更早的
节点随新消息到达回收;用户上翻历史时不裁剪。轮询回传的 `cursor` 用来更新「加载更旧消息」
链接,被回收的历史仍可逐页翻回。会话页与列表页的 `<title>` 固定为「OpenCode 会话管理器」,不随当前
会话名变化;辅助页仍保留各自的描述性标题。

消息正文、思考块与工具输出按完整内容渲染,不截断,也不出现「查看全文」提示;长内容的
代价是首屏 HTML 变大,折叠的思考块与工具卡在展开前不参与排版。单条 part 页
(`/s/{id}/part/{msg}/{n}`)保留,可直接打开某一段。

输入框正文按会话存进 sessionStorage(`ocs.drafts`,最多 20 条),切标签、
点左栏、刷新都会填回来。待发送附件按会话留在内存里,同时以「标签页 + 会话」为键把 File
写进 IndexedDB(`ocs-attach`),所以切标签与刷新后 chip、缩略图和 `input.files` 都会回填;
移除单个附件、`/clear`、发送成功后立即删除该记录,标签页异常退出留下的记录在下次加载时
按 7 天清理。IndexedDB 不可用(隐私模式、配额不足)时退回仅内存缓存,切标签仍保留。
发送走脚本接管的 fetch 通道:按下 Enter 或「发送」后立刻清空
输入框、贴底插入一条带「发送中」标记的用户气泡,发送按钮置灰;请求成功提示「已发送 /
已排队」并触发一次 `/live` 刷新,真实消息到达后按正文替换气泡,失败则移除气泡、把正文
与草稿放回输入框并提示服务端原因。同一时间只允许一笔发送,连按不会重复提交。成功提示
参数(`?ok=已发送/已排队`)只在整页渲染时消费一次并从地址栏移除,避免之后回到同一地址
把新写的草稿又清掉;发送失败(`?err=`)保留正文。输入框不设字符上限,服务端接受 200 万
字符以内的正文(请求体 32 MB);超出时回「正文过长」或「请求体过大」,不静默截断粘贴
内容。Esc 连按两下中断当前回合:第一下上膛
(5 秒内有效),第二下调用中断接口,再把队列里 `delivery=queue` 的正文改成插话接着发。

输入框里行首或空白后敲 `@` 打开文件补全,`/` 命令面板优先;列表来自 `/api/fs/find`,
↑/↓ 移动,Enter/Tab 或鼠标点击插入 `@相对路径 `。只有补全确认过的路径才会在发送时转成
`files[]` 条目(`uri`、`name`、`mention{start,end,text}`),与上传附件合并;正文里删掉对应
的 `@` 即取消,附件栏同步显示「@ 引用」。`mention` 偏移按 `trim()` 后的正文、以 UTF-16
计算,与 JS 版一致。

`/skills` 打开页内技能选择层,选中后把 `@技能ID ` 插到光标处,附件栏显示「技能」chip;
正文里删掉对应的 `@` 即取消。发送时只把正文中仍存在的技能转成
`skills:[{id,mention{start,end,text}}]`,`mention` 偏移按 UTF-16 计算;同一 ID 只发一次,
同名文件引用不再重复计入 `files[]`。技能选择与草稿一样按会话留在内存里,发送或清空正文后
作废,刷新后只保留草稿文字。

命令面板:输入框行首敲 `/` 打开,`Ctrl+P` 随时强开;行首 `/` 之后再出现 `/`(如粘贴
绝对路径)按路径处理,面板直接收起;列表合并工程命令
(`/api/command`,按目录缓存)与内置面板命令,同名以服务端为准,最多 12 条,↑↓ 移动、
Enter/Tab 选中、Esc 只关面板不中断。服务端命令走本站 `/s/{id}/command`(multipart),
附件与参数里的 `@` 引用合并进 `files[]` 后转给上游,成功后清空输入、附件与引用并原位刷新;
面板命令复用页面已有表单与页面(`/new`、`/worktrees`、`/status`、
`/mcps` 等)。导航类命令在当前页完成:`/new` 复用新建弹窗;`/sessions` 从当前左栏行生成
选择层;`/timeline` 列出当前页的用户消息并按 `data-created` 显示时刻,选中后滚到该条;
`/subagents` 按 `parentID` 拉取子会话;`/parent` 按 `data-parent` 切回父会话;`/skills`
打开技能选择层;`/export` 打开导出弹窗,可选 Markdown 或 JSON,JSON 默认脱敏,取消脱敏后
以 `?raw=1` 取原始数据,下载文件名为安全标题加会话 ID。输入历史按会话保留最近 50 条,
存 `localStorage`(键 `ocs.history`),刷新与重开浏览器后仍可取用;↑↓ 在首行/末行取用;
`Ctrl+C` 清空输入与草稿,`Tab`/`Shift+Tab`
切智能体,`End` 在页面焦点下跳回最新,`/help` 打开键位说明。

`/fork` 先列出「完整会话」与当前页的用户消息(新→旧),选中后把 `before` 随分叉请求发给
上游,完成后打开新会话;分叉请求由浏览器直接 POST `/api/session/{id}/fork`,经代理转发,
不受服务端动作默认的 10 秒上游超时限制,等待期间提示「正在分叉…」。`/models` 先选模型,
模型带推理档位时再选一档,最后一次性提交;`/agents` 从工具栏下拉里选智能体;
`/exploration` 在折叠与逐条显示之间切换,偏好记在 cookie `ocs_explore`(缺省折叠),
增量轮询按 `ex` 沿用同一偏好。

视图与浮层状态写进查询参数，刷新、复制链接、收藏都还原到同一视图。列表页用
`q`、`dir`、`project`、`order`、`archived`、`cursor` 与 `filters`；会话页沿用这组筛选
参数，另有 `side`、`composer`、`filters`、`info`、`ops`、`more`、`tui`、`help`、`cmd`、
`img`。布局开关用 `replaceState`，不往历史里堆每一步；会话切换与帮助、图片、命令面板
用 `pushState`，返回键可逐步撤销。切换会话只带布局与列表筛选，浮层与展开项不跟过去；
`‹ 会话`、列表行与标签链接都带同一组筛选，返回列表仍是原来的条件。布局与展开项由服务端
首帧画出，`help`、`cmd`、`img` 在脚本就位后按参数补开。草稿、附件、滚动位置、左栏宽度、
逐条思考/工具折叠、命令面板查询词、焦点与提示条、SSE 实时内容不写地址栏。
首页照旧版两栏：左栏是标题（含工程目录）/ 更新 / Tokens 三列会话表加一行尾操作，
右栏是最近打开的标签栏与「未选择会话」的空输入区占位；窄屏只留列表，右侧空会话区收起。
在 860px 断点上照旧 SPA 的 `html.narrow` 档做了窄屏布局，断点与旧版一致：
宽度 ≤860px，或高度 ≤560px 且是触控设备（手机横屏 894×393 靠后半句命中，
高度再矮一档时顶栏压成一行、标签栏 30px）。具体：列表页顶栏压成
「筛选 / 品牌 / 已连接」与「搜索 / + 新建」两行，目录、排序、已归档收进「筛选」按钮；
会话列表改成扁平分隔行，只留标题、目录与「更新 · Tokens」；会话页收起整条顶栏，
用标题左边的「‹ 会话」回列表，标题行补上压缩格式的上下文用量；标签栏 34px、
只给当前标签露关闭键；操作行收进「操作」开关；「跳到最新」改回消息区右下角的
浮动按钮（贴底时自动收起）；工具行里的长命令用省略号截断，不再把页面横向撑开。
可点控件不低于 44px，输入框 16px（避免聚焦时浏览器放大整页）。输入区收起状态
桌面 / 手机各记一份（`ocs.composerHidden` / `ocs.composerHiddenNarrow`），
没设过时手机默认收起成细边、桌面默认展开。

所有写操作走表单 POST + CSRF + 同源校验;样式集中在 `/ssr.css`,配色、字体与字号基准
沿用 JS 版 `public/styles.css`(白底、`#007acc` 强调色、`#f3f3f3` 面板、会话区
14px/1.6 等宽字体),两版并排查看时观感一致;当前只提供浅色主题。列表与会话页只加载
一个同源脚本 `/ocs_wasm.js`,负责顶栏即时筛选、分栏拖拽、Enter 发送、粘贴/拖放附件、
滚动位置记忆、会话标签栏、输入区收起、图片放大预览、运行状态刷新与右上角提示条。
运行状态刷新以 `EventSource('/api/event')` 的文本/推理增量直接追加到消息区,结构变化再拉
`/live` 增量对账。多个浏览器标签页通过 `BroadcastChannel` 推选一个主标签,由它维持唯一的
`/api/event` 连接并把事件转发给其余标签;主标签关闭或卸载后其余标签重新推选并接管连接,
`BroadcastChannel` 不可用时退回各标签独占连接。事件流正常时 `/live` 与 `/asks` 的兜底
轮询间隔放宽到 10 秒,连接断开后恢复 2.5 秒与 3 秒。隐藏的标签页保留共享连接,但不写流式
消息与问询卡片的 DOM,列表页也不刷新;回到前台时立即对账并补拉一次,不等被浏览器降频的
定时器。单次请求在飞超过 30 秒视为挂起,允许重新发起,避免一次不返回的响应让轮询永久
停住。脚本由 Rust 编译成 WASM(`wasm/`),无脚本时页面仍可
浏览、提交、筛选、收起左栏,只是少了即时反馈。

状态条(顶栏「已连接…/未连接…」)有两条更新路径,列表页与会话页都接线:
① SSE `EventSource` 连接成功时立即拉一次 `/__health`,事件流断开时立即置红、文案改为
「事件流断开,重连中…」(EventSource 自带自动重连,重连成功再触发①);② 每 15 秒轮询
`/__health`(与 JS 版 `health()` 同周期),上游可达显示「已连接 {上游地址}」,不可达显示
「未连接服务:{原因}」,请求失败显示「本地代理异常」。两条路径写同一元素,事件流断开窗口内
health 轮询可能短暂覆盖断开文案,与 JS 版行为一致。

服务端渲染为围栏代码块加头栏:结构 `.codeblock > .cbhead(.cblang 语言名 + .cbcopy 复制按钮)
+ pre`,语言名取 Markdown 源码开栏 info 串 trim 后整体并做 HTML 转义,无语言名时不显示。
复制按钮由脚本在 document 级做点击委托(消息节点被对账替换后依然有效),点击把代码文本写入
剪贴板,按钮文案临时变「已复制」、1.5 秒后复原,并在右上角提示「已复制到剪贴板」。

更新流程在脚本就位时改为原地进行:拦截「更新」按钮(`form[action="/update"]`)的提交,先弹
`confirm`(文案与 JS 版一致:「要更新 OpenCode 到最新版吗?后台服务会重启(会话短暂断线后
自动恢复)。」),确认后才 `fetch POST /__update` 并在更新条原位显示进度文案;成功后条上改
「已更新到 vX.Y.Z,服务已重启,本页会自动重连…」、拉 `/__release-notes?version=` 弹
「What's new」弹窗(正文用 `html` 字段服务端渲染结果,标题带版本号,有 release 地址时显示
「在 GitHub 查看」,拉不到或版本为空则静默跳过)、列表页原位刷新,更新条 3 秒后收起;
失败时条上显示「更新失败:{error 或 step}」。无脚本时仍走原表单 `POST /update`(跳转刷新),
「稍后」按钮行为不变。

列表页的搜索与目录/排序/归档筛选在脚本就位后原位刷新:只替换左栏、计数、目录选项与
「刷新」链接,地址用 `replaceState` 同步,焦点留在搜索框,不新增历史条目;请求失败才
退回整页提交。列表页同时接 `/api/event`,会话新建、更新、删除或运行状态变化后 500 ms
防抖刷新左栏,翻到更旧一页(`cursor=`)时不刷新。窄屏与触控指针下每行保留「⋯」,
展开与右键相同的菜单;桌面端悬停时显示。

列表页左栏与分栏条同会话页一套:拖动改宽(最小 280px,右栏至少留 320px)、双击复位、
点手柄收起/展开。宽度记在 `ocs.listW`(与会话页及 JS 版共用同一键),收起态只记当前
标签页(刷新后保持,新标签页展开),无脚本时手柄按 `side=0/1` 参数整页回退;窄屏断点
以下分栏条隐藏,只留列表栏。

列表原位刷新失败时,左栏顶部出现状态行:原因(如「读取会话失败:…」)与「重试」按钮。
重试按当前筛选重取片段,成功后左栏原位替换、状态行收起;失败期间保留现有列表,
不整页跳转、地址栏参数不变。响应不是 JSON 片段时退回整页提交,由服务端渲染错误页;
无脚本时列表加载失败仍走整页错误页,行为不变。

worktree 删除若上游报有未提交改动(错误正文 `data.forceRequired`),先转确认页:
列出未提交文件改动(相对路径、A/M/D 状态、±行数,取自 `/api/vcs/status`,语义与 JS
版一致)。「仍然删除」带 `force` 重试删除,「取消」返回 worktree 管理页;文件清单拉
不到时降级为纯文案确认。

diff 视图默认 `auto`:按消息区容器宽度在统一与并排之间切换,阈值 760px(与 JS 版
`DIFF_SPLIT_MIN_PX` 同值),窗口缩放与拖动分栏都跟随。auto 档下服务端同时输出两套
表格,由 CSS 容器查询显示其一;新增/删除文件只出统一表。`cli.json` 的 `diffs.view`
为 `split` 时同样按宽度切换(与 JS 版一致),为 `unified` 时固定统一;`?diff=split`
或变更页 `?view=split` 为显式强制并排。无脚本时行为一致,三种状态都有切换链接。

列表行在有待处理问询时显示 `⚑ n`:只由 `/api/event` 的 form / permission 事件增量
维护,回复或取消后移除;左栏被片段替换后按内存状态重放。首帧不查上游历史,与 JS 版
列表页一致——页面打开前已存在的问询不显示。行标题放在独立的省略容器里,徽标与运行
标记不参与收缩,长标题只会截断标题文字。会话页标题行另按首帧与 `/s/{id}/asks` 的卡片
数量显示 `⚑ n`,窄屏左栏隐藏后仍能看到待答问询;卡片清空时它与问询容器一起收起。

会话页把待回答的表单与权限请求直接画在输入区上方;两套卡片与 `/form`、`/permission`
页面共用 `form_card.html`、`perm_card.html`。卡片外层是 `#asksWrap`,顶部控制条
`#asksBar` 位于 3 秒轮询替换范围之外:上下拖动调整 `#asks` 的最大高度(96px 到聊天区
高度的 72%,同时给消息区至少留 96px),点 `#asksMin` 收起或展开卡片并保留一条计数栏。
高度用 `max-height` 约束,卡片内容较短时盒子只占内容高度,拖高不会在下方留下空白;
拖动中的指针移动按动画帧合并,移动阶段不读取布局。高度按实际渲染值记入 `localStorage`
的 `ocs.asksH`,最小化状态记入 `ocs.asksMin`,轮询替换与整页刷新后都保持。

问询卡片的「单选 + 自填」(question 工具的单选即 string 或单值 multiselect + options +
custom)以最后动的一侧为准:点选项后自填框里的字保留、置灰,并从表单里摘掉 `name`,不参与
提交;往自填框打字会取消同组选项。卡片被 3 秒轮询整段替换后按新内容重新对齐;`radio` 自身
触发的 `input` 事件不会误清选项。服务端只按上游字段的 `default` 预选,不额外加选中状态:
没有 `default` 的字段首帧没有选中项。无脚本时按浏览器默认行为提交,同名控件由服务端取第一个值。

会话标签栏的列表既写 `localStorage`(原有存储),也同步一份 `ocs_tabs` cookie。整页导航时
服务端读不到 `localStorage`,只看 cookie 会把标签栏画成只剩当前一个标签,等 WASM 就位后
再补出其余标签,看起来就是闪一下。服务端按 cookie 渲染首帧,标签项与 WASM 用同一份列表、
同一段 HTML,导航前后标签栏一致。cookie 只存 id 与标题,标题截到 30 个字符;会话 id 与
标题都经过校验和转义,不做链接拼接之外的使用。

整页导航到上游已删除的会话时,服务端回 303:回到列表页并保留
`q/dir/project/archived/order`,带上「会话不存在,已关闭该标签」与 `dead=<id>`,同时从
`ocs_tabs` cookie 里摘掉该会话;列表页加载后按 `dead` 再清一遍 `localStorage`,地址栏随之
去掉这两个参数。判定按「不是脚本请求」:`fetch`、XHR、图片由浏览器标成 `same-origin`、
`cors`、`no-cors` 之一,其余请求都按整页处理——只认 `Sec-Fetch-Mode: navigate` 时,不发
这个头的旧内核、内嵌 WebView 与剥掉 `Sec-Fetch-*` 的反向代理会把手动打开的地址当成脚本
请求,用户点开已删除的会话就停在错误页上。脚本请求仍返回 404,由会话页自己处理:同文档
切标签拿到 404 时不跳转,提示并把这个标签从内存列表、存储与标签栏里一起移除。错误页
只留给脚本请求(页面自身的核对与测试抓取)。303 落地后由脚本把 `err` 显示成右上角提示
条:左栏会被事件流整块重绘,服务端画在左栏里的同一条 banner 往往一闪就没,无脚本时仍靠它。

删除会话成功后同样回列表页,服务端把这一个 id 从 `ocs_tabs` cookie 里摘掉,303 地址里带
`drop=<id>`;提示仍由 `ok=已删除会话` 承担,不走 `dead`——`dead` 要解释标签为什么消失。
列表页加载后按 `drop` 清一遍 `localStorage`:只改 cookie 的话,脚本下一次写标签会把残留的
那条又带回 cookie,标签栏就一直是删除前的样子。

标签支持按住拖动排序,指针事件由脚本接管;标签主体是链接,故同时关闭原生链接拖拽
(`draggable="false"`、`dragstart` 阻止默认、CSS `-webkit-user-drag: none`),否则浏览器
会先启动拖链接。标签右键菜单为「关闭此标签 / 关闭其他标签」,仅剩一个标签时后者置灰。
会话行右键菜单为「打开 / 改名 / 移动 / 分叉 / 置顶 / 复制会话 ID / 复制转录 / 归档 /
删除」,置顶与归档按当前状态切换文案;行菜单「分叉」与 JS 版一致,直接请求上游接口,
等待期间提示「正在分叉…」,完成后留在当前页刷新列表或左栏并提示「已从末尾分叉会话」;
服务端 `/s/{id}/fork` 留给无脚本表单,上游超时单独放宽到 300 秒(分叉需复制整段历史,
大会话可能耗时数十秒以上);其余动作复用页面已有的 POST 端点,改名与移动用
`prompt()` 取值,删除弹出页内确认框(文案带会话标题),确认后提交同一个 POST 并
回到列表;脚本缺失时链接仍指向 `/s/{id}/delete` 确认页。两个菜单在光标处展开并夹回视口,
点菜单外或按 Esc 收起。
动作成功后按当前地址替换历史条目并保留筛选与布局参数,不因一次置顶多出一条回退记录。
手机没有右键操作,会话行仍走会话页的「更多」菜单(收在标题行的「会话信息」浮层里),命令面板里也有改名、删除、分叉等同一组动作。

跨机访问时浏览器按 `Referrer-Policy` 生成 `Origin`;响应头因此固定为 `same-origin`,
若退回 `no-referrer`,`Origin` 会变成 `null`,写操作会被同源校验挡成 403。

顶栏、计数、连接状态与 OpenCode 更新条都由服务端首屏渲染。更新条只读版本缓存,
过期时后台请求 GitHub,不阻塞首屏;结果在下次刷新可见。`ocs_csrf` cookie 有效期一年,
避免浏览器恢复旧标签后提交被误判为 CSRF。
开发实例固定用另一个端口,不要覆盖 49450:

```bash
cargo build
OCS_PORT=49452 OCS_ALLOW=127.0.0.0/8 ./target/debug/ocs
```

49450 的单元执行 Rust 版,面板入口已是 SSR 页面;`public/` 保留给 Node 对照版,
SSR 页面不引用其中的脚本。

切换与回退:

```bash
cd rust && cargo build --release
install -m 755 target/release/ocs ~/.local/bin/ocs
systemctl --user restart opencode-session-manager.service
```

回退有两种:把旧提交构建出的二进制装回同一路径再重启;或先
`systemctl --user stop opencode-session-manager.service`,改用
`opencode-session-manager-node.service`(Node 版,监听 `49451`)。

环境变量与 Node 版一致:`OCS_PORT`、`OCS_HOST`、`OCS_AUTH`、`OCS_ALLOW`、
`OPENCODE_CONFIG_DIR`、`OCS_UPLOAD_DIR`。新增 `OCS_PUBLIC_DIR`:不设时依次查「可执行文件
旁边 → 从可执行文件向上 4 层 → 当前目录及其父目录」,取第一个含 `index.html` 的 `public/`;
装到 `~/.local/bin` 后要在仓库目录启动,或显式设置该变量(默认 systemd 单元就是显式设的)。

## 模块

| 文件 | 对应 `server.js` 的部分 |
|---|---|
| `src/main.rs` | 启动、路由、鉴权、白名单、`/__health`、上传目录 |
| `src/proxy.rs` | `proxy()`:头过滤、重试、压缩、SSE 分流 |
| `src/static_files.rs` | `serveStatic()` / `encodeStatic()` |
| `src/strip.rs` | `isMessageListUrl()` / `stripToolUris()` |
| `src/sse.rs` | `stripSseLine()` / `createSseStripper()` |
| `src/allow.rs` | `parseAllowRule()` / `matchAllowRule()` / `sourceAllowed()` |
| `src/discover.rs` | `discoverBase()` / `readPassword()` / `authHeader()` |
| `src/health.rs` | `readDiffView()`(只读部分) |
| `src/compress.rs` | `acceptedEncoding()` / `encodeBody()` |
| `src/config_diffs.rs` | `configDiffs()` / `readDiffView()` / `writeDiffView()` |
| `src/update.rs` | `updateCheckHandler()` / `doUpdateHandler()` / `runOpencodeCli()` |
| `src/release_notes.rs` | `releaseNotesHandler()` / `fetchReleaseNotes()` |
| `src/fs_mkdir.rs` | `fsMkdir()` |
| `src/web/mod.rs` | SSR 路由、CSRF 令牌下发、同源校验 |
| `src/web/csrf.rs` / `src/web/forms.rs` | 令牌生成与比较、表单与 cookie 解析 |
| `src/web/page.rs` | 分页参数与查询串 |
| `src/web/client.rs` | 服务端调用上游 JSON API |
| `src/web/render.rs` | 页面安全头、错误页、样式表、WASM 资源 |
| `wasm/src/lib.rs` | 顶栏即时筛选、分栏拖拽（列表页与会话页）、列表原位刷新失败的内联重试、Enter 发送、附件粘贴拖放、滚动记忆、标签栏、输入区收起、SSE 流式追加与 `/live` 增量对账、图片预览、提示条 |
| `wasm/src/logic.rs` | 上述交互的纯计算与宿主单测(含标签栏存取与移动) |
| `src/web/list_query.rs` | 列表页参数与上游查询 |
| `src/web/sessions.rs` | 会话行提取、相对时间、会话 ID 校验 |
| `src/web/tabs.rs` | 会话标签栏列表：cookie 编解码、上限与首帧渲染数据 |
| `src/web/markdown.rs` | Markdown 渲染与链接协议过滤 |
| `src/web/messages.rs` | 消息与工具块提取、探索并组、完整渲染 |
| `src/web/diff.rs` | unified patch 解析、行号、并排行配对 |
| `src/web/pages/list.rs` | 列表页(阶段 2) |
| `src/web/pages/session.rs` | 会话页与消息分页(阶段 3) |
| `src/web/pages/live.rs` | 会话页轮询(指纹、状态、按 hash 增量回传) |
| `src/web/pages/asks.rs` | 待应答内容的增量端点(指纹未变 204) |
| `src/web/pages/part.rs` | 单条工具/文本全文页(阶段 3) |
| `src/web/pages/actions.rs` | 会话动作与删除确认页(无脚本兜底) |
| `src/web/pages/composer.rs` | 发送消息、附件与执行命令(阶段 4b) |
| `src/web/pages/home.rs` | `POST /prefs/thinking` 偏好写入 |
| `src/web/highlight.rs` | diff 语法着色与行内高亮 |
| `src/web/transcript.rs` | 导出 Markdown / 转录文本生成 |
| `src/web/pages/diff.rs` | 本轮变更与变更总览 |
| `src/web/pages/export.rs` / `transcript.rs` | Markdown/JSON 下载与转录页 |
| `src/web/pages/family.rs` / `timeline.rs` | 家族树与时间线 |
| `src/web/pages/interactions.rs` | 表单与权限应答、内联卡片数据与回跳校验 |
| `src/web/pages/worktrees.rs` | worktree 列表、新建、删除 |
| `src/web/pages/status.rs` / `mcps.rs` | 状态、配置摘要与 MCP 管理 |
| `src/web/pages/skills.rs` / `commands.rs` / `settings.rs` / `new.rs` | 管理页 |

## 测试

```bash
cargo test                                          # 159 项纯逻辑单测
(cd wasm && cargo test)                             # 16 项交互逻辑单测
OCS_SERVER_BIN=$PWD/target/debug/ocs node ../test/ssr-page-run.js        # 44 / 0
OCS_SERVER_BIN=$PWD/target/debug/ocs node ../test/ssr-list-run.js        # 570 / 0
OCS_SERVER_BIN=$PWD/target/debug/ocs node ../test/ssr-mobile-run.js      # 82 / 0(窄屏/触控)
node ../test/wasm-ui-run.js                         # 695 / 0(无头 Chromium)
OCS_SERVER_BIN=$PWD/target/release/ocs node ../test/config-e2e-run.js   # 49 / 0
OCS_PORT=49451 bash ../test/smoke.sh                # 412 / 0
OCS_PORT=49451 bash ../test/e2e-asks.sh             # 15 / 0
OCS_PORT=49451 bash ../test/e2e-attach.sh           # 40 / 0
OCS_PORT=49451 bash ../test/e2e-capabilities.sh     # 26 / 0
OCS_PORT=49451 bash ../test/e2e-commands.sh         # 40 / 0
OCS_PORT=49451 bash ../test/e2e-controls.sh         # 22 / 0,1 跳过
OCS_PORT=49451 bash ../test/e2e-stream.sh           # 4 / 0,1 跳过
```

`smoke.sh` 与 `e2e-*.sh` 断言的是 SPA 的 DOM 与交互;面板在 49450 切成 SSR 后,这些套件
改打 Node 版 `49451`,继续覆盖 `server.js`。SSR 页面由 `ssr-page-run.js`、`ssr-list-run.js`
配合 Rust 单测覆盖,两者各自起一份 `target/debug/ocs`。`wasm-ui-run.js` 用无头 Chromium
打开一份与 `templates/session.html` 同构的夹具,验证拖拽、Enter、滚动记忆、提示条、
顶栏即时筛选、标签栏与切换加载态、输入区收起、附件粘贴/拖放与跨会话切换/刷新恢复、删除会话确认弹窗、消息与附件图片预览、
SSE 文本/思考增量写入、对账替换后保留已流出的正文、轮询换消息、对账补进来的旧消息按时间插回原位、
隐藏后回到前台立即对账、标签按需单并发预取、多浏览器标签共享一条事件流并在主标签关闭后接管、
隐藏页不写 DOM 且回前台补拉、事件流正常与断线时的轮询频率、状态条实时刷新
(health 文案与事件流断开文案)、代码块复制按钮(剪贴板、按钮反馈、toast)、更新前确认
与原地进度及 What's new 弹窗、模型/智能体/分叉选择弹层(分叉等待提示、留在原页刷新或
打开新会话)、探索组开关(写 cookie 后同文档换页)、带附件的服务端命令(multipart)、
页内导航(新建、切换会话、时间线定位、子会话、
父会话)、技能插入与技能 chip、导出弹窗(Markdown / JSON)。标签排序用 CDP
发送真实鼠标事件,覆盖 `<a>` 原生拖链接;右键菜单断言展开项、置顶/归档文案、菜单外关闭
与「关闭其他标签」,以及改名/移动的提示与提交字段、复制会话 ID/复制转录写入剪贴板、
归档与取消归档、分叉等待提示与留在原页刷新、删除确认框取消不提交;删除会话后回列表页时,
标签栏与 `localStorage` 都不再留这个会话。地址栏状态另有一组断言:点击后参数变化、`pushState`/`replaceState`
的历史长度、前进后退、带参数刷新、标签是链接、切会话保留布局与筛选。发送另有一组断言:
按下后输入框立即清空、待发送气泡与按钮状态、成功提示与按钮恢复、失败后正文与草稿回填、
连按只提交一次;草稿用例还覆盖「成功参数消费一次后切走再回来仍保留新草稿」。
输入历史另有一组断言:按会话写入 `localStorage`、刷新后 ↑ 仍可取回、换会话不串。
切标签另有一组断言:连续 20 次同文档切换后,DOM 节点数与事件监听数不随次数增长。
`start()` 收尾时在 `<html>` 上写 `data-ocs-ready="1"`,无头测试每次整页载入后等这个
标记再断言面板、提示条与滚动位置,避免慢机器上在交互接管前取状态。

会话页挂载期注册的监听、轮询与一次性回调统一登记在 `MOUNTED`(`bind_listener`、
`bind_listeners`、`bind_listener_capture`、`mount_keep`、`timeout_once`),`unmount` 在替换
body 之前逐项执行并释放闭包。`Closure::forget` 会永久占住闭包捕获的元素句柄,一个后代
节点就能把整份旧 body 钉住,因此除 `start()` 里只挂一次的全局监听外,不要再对挂载期闭包
调用 `forget`。

`/ocs_wasm.js` 与 `/ocs_wasm_bg.wasm` 已生成并提交在 `static/` 下,`cargo build` 不依赖
`wasm-pack`。改动 `wasm/src/` 后重新生成:

```bash
cd rust/wasm && ./build.sh    # 需要 wasm32-unknown-unknown 与 wasm-bindgen-cli 0.2.130
```

`config-e2e-run.js` 默认起仓库根的 `server.js`;给它 `OCS_SERVER_BIN` 就起另一份实现,
同一批断言(鉴权顺序、键保留、权限、坏文件不改写)因此可逐项比对。

`smoke.sh` 中按 `server.js` 文本做静态锁的断言读的仍是 Node 源码,与代理指向哪个端口无关,
因此这部分不能用来区分两版实现;能区分的是 HTTP 契约断言。

## 对照实测

本机同一时刻、同一 OpenCode 服务(测于切换默认入口之前,Node 版当时已运行 11 天):

| 指标 | Node 版 | Rust 版 |
|---|---|---|
| 空闲 RSS | 108.7 MB | 5.2 MB |
| 取过一次 2.2 MB 消息列表后的 RSS | 134.0 MB | 67.3 MB |
| `app.js`(br) | 145,745 B | 145,748 B |
| 消息列表 100 条(br) | 344,269 B | 344,256 B |
| 消息列表 100 条耗时(br,三次) | 0.22 / 0.11 / 0.11 s | 0.11 / 0.11 / 0.12 s |
| 消息列表 100 条耗时(identity) | 1.19 s(单次,含上游波动) | 0.07 s |
| 发布产物 | 无(Node 运行时) | 6.9 MB 单文件 |

摘图结果逐字节一致:同一条 2121 条消息、2.2 MB 的真实会话,identity 响应
两版 sha256 相同,均为 902,542 字节。

## 已知差异与缺口

- 输入历史:Rust 版写入 `localStorage`,刷新与重开浏览器后仍保留;JS 版只存内存,刷新即清。
- brotli 实现不同:同输入压出的字节数相差 3–13 B,解码后内容一致。
- SSE 全链路(上游真返回 600 KB 图)只做了单元级验证(跨 chunk 行缓冲、摘图、帧边界);
  HTTP 级只覆盖真实事件流的透传(`e2e-stream`)。
- `POST /__update` 未实跑:它会真的升级 `opencode` 并重启服务,验证留到需要真更新时人工执行。
- 单元文件在上级目录 `systemd/`:默认单元跑 Rust/`49450`,另有 `opencode-session-manager-node.service` 跑 Node/`49451`。

真面板经 Rust 版打开(同源 iframe 探针):首屏 30 条消息、1052 个节点,增量渲染
120 / 240 / 360 条时中位 6 / 8 / 11 ms,与 Node 版同量级。
