# Rust 并行实现(阶段 1,实验)

与 Node 版 `server.js` **并行**运行的同一个面板:共用 `public/` 静态文件、同一份
`service.json` / `cli.json`、同一个 OpenCode 服务。Node 版仍是默认入口,本目录不替换它。

## 覆盖范围

阶段 1 已实现:

- 静态托管:ETag / 304、`cache-control: no-cache`、brotli q5 与 gzip 兜底(压缩结果按文件+ETag+编码缓存)
- `/api/*` 透明代理:请求头过滤、注入 Basic 鉴权、401 重读 `service.json` 后重试一次、`cache-control: no-store`
- GET JSON 缓冲后压缩;会话消息列表摘掉 `data:` 图(`state.content[].uri`,§8.37)
- SSE 按行改写:`session.tool.success` 里的 `data:` 图摘掉,其余字节不动(§8.47)
- 面板 Basic 鉴权(`OCS_AUTH`)、来源地址白名单(`OCS_ALLOW`,语义与 Node 版相同)
- `GET /__health`(含 `uploadDir` 与 TUI 的 `diffView`)、附件暂存目录与定期清理

阶段 2 待做(当前返回 `501`,面板对应功能在此端口不可用):

`PATCH /__config/diffs`、`/__update-check`、`/__update`、`/__release-notes`、`/__fs/mkdir`。

## 运行

```bash
cd rust
cargo build --release
OCS_PORT=49451 ./target/release/ocs
```

环境变量与 Node 版一致:`OCS_PORT`、`OCS_HOST`、`OCS_AUTH`、`OCS_ALLOW`、
`OPENCODE_CONFIG_DIR`、`OCS_UPLOAD_DIR`。新增 `OCS_PUBLIC_DIR`(一般不用设:静态目录会
从可执行文件所在位置逐级向上找 `public/`)。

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

## 测试

```bash
cargo test                                          # 22 项纯逻辑单测
OCS_PORT=49451 bash ../test/smoke.sh                # 412 通过 / 0 失败
OCS_PORT=49451 bash ../test/e2e-asks.sh             # 15 / 0
OCS_PORT=49451 bash ../test/e2e-capabilities.sh     # 26 / 0
OCS_PORT=49451 bash ../test/e2e-commands.sh         # 40 / 0
OCS_PORT=49451 bash ../test/e2e-controls.sh         # 22 / 0,1 跳过
OCS_PORT=49451 bash ../test/e2e-stream.sh           # 4 / 0,1 跳过
OCS_PORT=49451 bash ../test/e2e-attach.sh           # 32 / 6,失败 6 项全是 /__fs/mkdir 未实现
```

`smoke.sh` 中按 `server.js` 文本做静态锁的断言读的仍是 Node 源码,与代理指向哪个端口无关,
因此这部分不能用来区分两版实现;能区分的是 HTTP 契约断言。

## 对照实测

本机同一时刻、同一 OpenCode 服务,Node 版已运行 11 天:

| 指标 | Node(`49450`) | Rust(`49451`) |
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

- brotli 实现不同:同输入压出的字节数相差 3–13 B,解码后内容一致。
- SSE 全链路(上游真返回 600 KB 图)只做了单元级验证(跨 chunk 行缓冲、摘图、帧边界);
  HTTP 级只覆盖真实事件流的透传(`e2e-stream`)。
- 阶段 2 端点未实现;这些端点的 Node 侧断言(node `config-e2e-run.js`)无法在 Rust 上运行。
- 没有提供 systemd 单元;并行运行需显式 `OCS_PORT=49451`。
