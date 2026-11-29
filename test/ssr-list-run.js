'use strict';
/* SSR 列表页与会话页的页面级断言（阶段 2）。
 *
 * 真起一份 Rust 代理 + 假上游；假上游按 search/directory/archived/order/cursor
 * 过滤一份固定数据，用来核对服务端查询与模板渲染。
 *
 * 用法: OCS_SERVER_BIN=/path/to/ocs node test/ssr-list-run.js
 * 退出码: 0 全部通过;1 有失败。
 */
const fs = require('fs');
const os = require('os');
const path = require('path');
const http = require('http');
const { spawn } = require('child_process');

const ROOT = path.resolve(__dirname, '..');
const BIN = process.env.OCS_SERVER_BIN || path.join(ROOT, 'rust', 'target', 'debug', 'ocs');

let pass = 0;
let fail = 0;
function ck(label, got, want) {
  if (JSON.stringify(got) === JSON.stringify(want)) {
    pass++;
    console.log('PASS: ' + label);
  } else {
    fail++;
    console.log('FAIL: ' + label + ' — got ' + JSON.stringify(got) + ' want ' + JSON.stringify(want));
  }
}
function ckTrue(label, v) { ck(label, !!v, true); }
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function freePort() {
  return new Promise((resolve, reject) => {
    const s = http.createServer();
    s.on('error', reject);
    s.listen(0, '127.0.0.1', () => {
      const p = s.address().port;
      s.close(() => resolve(p));
    });
  });
}

function request(port, method, urlPath, opts) {
  opts = opts || {};
  return new Promise((resolve, reject) => {
    const body = opts.body == null ? null : (Buffer.isBuffer(opts.body) ? opts.body : Buffer.from(String(opts.body)));
    const headers = Object.assign({}, opts.headers);
    if (body) headers['content-length'] = String(body.length);
    const r = http.request(
      { host: '127.0.0.1', port, path: urlPath, method, headers },
      (res) => {
        const chunks = [];
        res.on('data', (c) => chunks.push(c));
        res.on('end', () => {
          resolve({ status: res.statusCode, headers: res.headers, raw: Buffer.concat(chunks).toString('utf8') });
        });
      }
    );
    r.on('error', reject);
    if (body) r.write(body);
    r.end();
  });
}

const now = Date.now();
const SESSIONS = [
  {
    id: 'ses_a1',
    title: 'Alpha 会话',
    model: { providerID: 'p', id: 'm1' },
    location: { directory: '/proj/a' },
    time: { created: now - 3 * 86400000, updated: now - 120000, idle: now - 130000, busy: now - 125000 },
  },
  {
    id: 'ses_b1',
    title: 'Beta 会话',
    location: { directory: '/proj/b' },
    time: { created: now - 86400000, updated: now - 3600000, idle: now - 3600000 },
  },
  {
    id: 'ses_sc',
    title: '<script>alert(1)</script>',
    location: { directory: '/proj/a' },
    time: { created: now - 5 * 86400000, updated: now - 2 * 86400000 },
  },
  {
    id: 'ses_ar',
    title: '已归档会话',
    location: { directory: '/proj/c' },
    time: { created: now - 9 * 86400000, updated: now - 10000, archived: now - 10000 },
  },
  {
    id: 'ses_child',
    parentID: 'ses_a1',
    title: '子会话',
    location: { directory: '/proj/a' },
    time: { created: now - 60000, updated: now - 30000 },
  },
];

const MSG_USER = {
  id: 'msg_u',
  type: 'user',
  time: { created: now - 600000 },
  text: '帮我看看 **这个** 目录',
};
const MSG_ASSISTANT = {
  id: 'msg_a',
  type: 'assistant',
  time: { created: now - 300000 },
  content: [
    { type: 'reasoning', text: '先确认目录。' },
    { type: 'text', text: '目录里有一个 `<script>` 标签示例。' },
    {
      type: 'tool',
      id: 't1',
      name: 'bash',
      state: {
        status: 'completed',
        input: { command: 'ls -l' },
        content: [{ type: 'text', text: 'x'.repeat(2500) }],
        metadata: { truncated: true },
      },
    },
    {
      type: 'tool',
      id: 't2',
      name: 'read',
      state: { status: 'completed', input: { filePath: '/proj/a/x' }, content: [{ type: 'text', text: 'ok' }] },
    },
    {
      type: 'tool',
      id: 't3',
      name: 'grep',
      state: { status: 'completed', input: { pattern: 'needle' }, content: [{ type: 'text', text: 'match' }] },
    },
    {
      type: 'tool',
      id: 't4',
      name: 'edit',
      state: {
        status: 'completed',
        input: { filePath: '/proj/a/x.txt' },
        content: [],
        metadata: {
          files: [{
            file: '/proj/a/x.txt',
            status: 'modified',
            additions: 1,
            deletions: 1,
            patch: '@@ -1,2 +1,2 @@\n one\n-two\n+TWO\n',
          }],
          truncated: false,
        },
      },
    },
    {
      type: 'tool',
      id: 't5',
      name: 'write',
      state: {
        status: 'completed',
        input: { path: '/proj/a/new.txt', content: 'hello write\n' },
        content: [],
      },
    },
    { type: 'text', text: 'Z'.repeat(13000) },
  ],
};
const MSG_OLD = {
  id: 'msg_o',
  type: 'user',
  time: { created: now - 900000 },
  text: '更早的消息内容',
};

function startUpstream() {
  return new Promise((resolve) => {
    const state = { lastQuery: '', lastRequest: null, force409: false };
    const server = http.createServer((req, res) => {
      const chunks = [];
      req.on('data', (c) => chunks.push(c));
      req.on('end', () => {
        const u = new URL(req.url, 'http://x');
        const p = u.searchParams;
        const bodyText = Buffer.concat(chunks).toString('utf8');
        state.lastQuery = u.search;
        state.lastRequest = { method: req.method, path: u.pathname, query: u.search, body: bodyText };
        const send = (code, obj) => {
          res.writeHead(code, { 'content-type': 'application/json' });
          res.end(obj === undefined ? '' : JSON.stringify(obj));
        };
        const sessionMatch = u.pathname.match(/^\/api\/session\/([^/]+)$/);
        if (req.method === 'DELETE' && sessionMatch) { send(204); return; }
        if (req.method === 'PATCH' && sessionMatch) { send(204); return; }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/interrupt') { send(200, {}); return; }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/compact') {
          if (state.force409) send(409, { error: 'busy' });
          else send(200, {});
          return;
        }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/revert/stage') { send(200, {}); return; }
        if (req.method === 'DELETE' && u.pathname === '/api/session/ses_a1/revert') { send(204); return; }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/move') { send(204); return; }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/fork') { send(200, { data: { id: 'ses_fork1' } }); return; }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/prompt') {
          if (state.prompt409) send(409, { error: 'busy' });
          else send(200, { data: {} });
          return;
        }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/command') { send(204); return; }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/model') { send(204); return; }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/agent') { send(204); return; }
        if (req.method === 'GET' && u.pathname === '/api/model') {
          send(200, { data: [
            { providerID: 'anthropic', modelID: 'claude-x', name: 'Claude X', type: 'chat', enabled: true },
            { providerID: 'openai', modelID: 'gpt-x', name: 'GPT X', type: 'chat', enabled: true },
            { providerID: 'openai', modelID: 'embed', name: 'Embed', type: 'embedding', enabled: true },
          ] });
          return;
        }
        if (req.method === 'GET' && u.pathname === '/api/agent') {
          send(200, { data: [
            { id: 'build', name: 'Build', mode: 'primary' },
            { id: 'plan', name: 'Plan', mode: 'primary' },
            { id: 'hidden', name: 'Hidden', mode: 'primary', hidden: true },
            { id: 'sub', name: 'Sub', mode: 'subagent' },
          ] });
          return;
        }
        if (u.pathname === '/api/session/ses_a1/message') {
          const body = p.get('cursor') === 'older'
            ? { data: [MSG_OLD] }
            : { data: [MSG_ASSISTANT, MSG_USER], cursor: { next: 'older' } };
          send(200, body);
          return;
        }
        if (u.pathname === '/api/session/ses_a1/message/msg_a') {
          send(200, { data: MSG_ASSISTANT });
          return;
        }
        if (req.method === 'GET' && u.pathname === '/api/session') {
          const archived = p.get('archived') === 'true';
          let list = SESSIONS.filter((x) => !x.parentID && !!x.time.archived === archived);
          const search = (p.get('search') || '').toLowerCase();
          if (search) list = list.filter((x) => String(x.title || '').toLowerCase().includes(search));
          const dir = p.get('directory');
          if (dir) list = list.filter((x) => x.location && x.location.directory === dir);
          const order = p.get('order') || 'desc';
          list.sort((a, b) => (order === 'asc' ? a.time.updated - b.time.updated : b.time.updated - a.time.updated));
          let next = null;
          if (p.get('cursor') === 'p2') {
            list = list.slice(2);
          } else if (!p.get('cursor') && list.length > 2) {
            next = 'p2';
            list = list.slice(0, 2);
          }
          const body = { data: list };
          if (next) body.cursor = { next };
          send(200, body);
          return;
        }
        const m = u.pathname.match(/^\/api\/session\/([^/]+)$/);
        if (m && req.method === 'GET') {
          const item = SESSIONS.find((x) => x.id === m[1]);
          if (!item) {
            send(404, { error: 'not found' });
            return;
          }
          send(200, { data: item });
          return;
        }
        send(404, {});
      });
    });
    server.listen(0, '127.0.0.1', () => resolve({ server, state }));
  });
}

function startProxy(env) {
  const child = spawn(BIN, [], {
    cwd: ROOT,
    env: Object.assign({}, process.env, env),
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let log = '';
  child.stdout.on('data', (d) => { log += d.toString(); });
  child.stderr.on('data', (d) => { log += d.toString(); });
  return { child, log: () => log };
}

async function waitReady(port, proc, timeoutMs) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (proc.child.exitCode !== null) throw new Error('代理提前退出:\n' + proc.log());
    try {
      const res = await request(port, 'GET', '/');
      if (res.status === 200 || res.status === 502) return;
    } catch (_) { /* 还没监听 */ }
    await sleep(100);
  }
  throw new Error('等待代理就绪超时:\n' + proc.log());
}

(async () => {
  if (!fs.existsSync(BIN)) {
    console.error('找不到代理二进制: ' + BIN + '\n先运行 cd rust && cargo build');
    process.exit(1);
  }

  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'ocs-list-'));
  const binDir = path.join(tmp, 'bin');
  fs.mkdirSync(binDir, { recursive: true });
  fs.writeFileSync(path.join(tmp, 'service.json'), JSON.stringify({ password: 'test-pw' }));

  const upstream = await startUpstream();
  const upstreamPort = upstream.server.address().port;
  const shim = path.join(binDir, 'opencode');
  fs.writeFileSync(
    shim,
    '#!/bin/sh\n' +
      'if [ "$1" = "service" ] && [ "$2" = "status" ]; then\n' +
      '  echo "http://127.0.0.1:' + upstreamPort + '"\n' +
      '  exit 0\n' +
      'fi\n' +
      'exit 1\n'
  );
  fs.chmodSync(shim, 0o755);

  const port = await freePort();
  const proc = startProxy({
    OCS_PORT: String(port),
    OCS_HOST: '127.0.0.1',
    OCS_ALLOW: '127.0.0.0/8',
    OPENCODE_CONFIG_DIR: tmp,
    OCS_UPLOAD_DIR: path.join(tmp, 'uploads'),
    PATH: binDir + path.delimiter + process.env.PATH,
  });

  try {
    await waitReady(port, proc, 10000);

    /* 1. 默认列表 */
    const home = await request(port, 'GET', '/');
    ck('列表 200', home.status, 200);
    ckTrue('列表是 HTML', String(home.headers['content-type']).startsWith('text/html'));
    ckTrue('页面无 script', !home.raw.includes('<script'));
    ckTrue('含 Alpha', home.raw.includes('Alpha 会话'));
    ckTrue('含 Beta', home.raw.includes('Beta 会话'));
    ckTrue('不含子会话', !home.raw.includes('子会话'));
    ckTrue('不含已归档', !home.raw.includes('已归档会话'));
    ckTrue('运行中徽标', home.raw.includes('运行中'));
    ckTrue('下发 CSRF cookie', /ocs_csrf=[0-9a-f]{64}/.test(String(home.headers['set-cookie'])));
    ckTrue('上游查询带 parentID=null', upstream.state.lastQuery.includes('parentID=null'));
    ckTrue('上游查询带 archived=false', upstream.state.lastQuery.includes('archived=false'));
    ckTrue('列表带 CSRF 字段', /name="csrf" value="[0-9a-f]{64}"/.test(home.raw));
    ckTrue('列表有行内归档', home.raw.includes('action="/s/ses_a1/archive"'));
    ckTrue('列表有删除入口', home.raw.includes('href="/s/ses_a1/delete"'));
    const nextHref = (home.raw.match(/href="([^"]*cursor=p2[^"]*)"/) || [])[1];
    ckTrue('有下一页链接', !!nextHref);
    ckTrue('下一页链接不带 order', nextHref && !nextHref.includes('order='));

    /* 2. 搜索 */
    const search = await request(port, 'GET', '/?q=beta');
    ckTrue('搜索只留 Beta', search.raw.includes('Beta 会话') && !search.raw.includes('Alpha 会话'));

    /* 3. 目录筛选 */
    const byDir = await request(port, 'GET', '/?dir=%2Fproj%2Fa');
    ckTrue('目录筛选含 Alpha', byDir.raw.includes('Alpha 会话'));
    ckTrue('目录筛选排除 Beta', !byDir.raw.includes('Beta 会话'));

    /* 4. 归档切换 */
    const archived = await request(port, 'GET', '/?archived=1');
    ckTrue('归档视图只含归档会话', archived.raw.includes('已归档会话') && !archived.raw.includes('Alpha 会话'));
    ckTrue('归档视图有返回链接', archived.raw.includes('返回未归档'));

    /* 5. 排序 */
    const asc = await request(port, 'GET', '/?order=asc');
    ckTrue('升序查询下发 order=asc', upstream.state.lastQuery.includes('order=asc'));
    ckTrue('升序页含 Beta', asc.raw.includes('Beta 会话'));
    ckTrue('升序首屏不含 Alpha', !asc.raw.includes('Alpha 会话'));

    /* 6. 翻页 */
    const page2 = await request(port, 'GET', '/?cursor=p2');
    ckTrue('第二页含剩余会话', page2.raw.includes('alert(1)'));
    ckTrue('第二页有回到最新', page2.raw.includes('回到最新'));

    /* 7. 转义 */
    const escaped = await request(port, 'GET', '/?dir=%2Fproj%2Fa');
    ckTrue('标题被转义', escaped.raw.includes('&#60;script&#62;alert(1)&#60;/script&#62;'));
    ckTrue('原始 script 未出现', !escaped.raw.includes('<script>alert(1)'));

    /* 8. 空结果 */
    const empty = await request(port, 'GET', '/?q=zzz');
    ckTrue('空结果提示', empty.raw.includes('没有匹配的会话'));

    /* 9. 会话页 */
    const session = await request(port, 'GET', '/s/ses_a1');
    ck('会话页 200', session.status, 200);
    ckTrue('会话页含标题', session.raw.includes('Alpha 会话'));
    ckTrue('会话页含模型', session.raw.includes('p/m1'));
    ckTrue('会话页含目录', session.raw.includes('/proj/a'));
    ckTrue('会话页含状态', session.raw.includes('运行中'));
    ckTrue('会话页无 script', !session.raw.includes('<script'));

    /* 10. 消息渲染 */
    const convo = await request(port, 'GET', '/s/ses_a1');
    ck('带消息的会话页 200', convo.status, 200);
    ckTrue('按时间顺序:用户在前', convo.raw.indexOf('class="msg user"') < convo.raw.indexOf('class="msg assistant"'));
    ckTrue('用户 Markdown 加粗', convo.raw.includes('<strong>这个</strong>'));
    ckTrue('正文里的 script 被转义', convo.raw.includes('&lt;script&gt;') && !convo.raw.includes('<script>'));
    ckTrue('工具卡片含名称与参数', convo.raw.includes('class="tool"') && convo.raw.includes('ls -l'));
    ckTrue('工具状态徽标', convo.raw.includes('完成'));
    ckTrue('长输出提示截断', convo.raw.includes('内容已截断'));
    ckTrue('连续探索工具并组', convo.raw.includes('class="explore"') && convo.raw.includes('2 项'));
    ckTrue('改动卡片含 diff 表', convo.raw.includes('class="diff"') && convo.raw.includes('+1') && convo.raw.includes('-1'));
    ckTrue('diff 增删行着色', convo.raw.includes('<tr class="del">') && convo.raw.includes('<tr class="add">'));
    ckTrue('diff 行文本', convo.raw.includes('two') && convo.raw.includes('TWO'));
    ckTrue('write 显示正文与路径', convo.raw.includes('hello write') && convo.raw.includes('/proj/a/new.txt'));
    ckTrue('超长文本截断并给全文链接', convo.raw.includes('/s/ses_a1/part/msg_a/7'));
    ckTrue('有更早的消息链接', convo.raw.includes('更早的消息'));
    ckTrue('思考块默认展开', convo.raw.includes('class="thinking" open'));

    const thinkHide = await request(port, 'GET', '/s/ses_a1', { headers: { cookie: 'ocs_thinking=hide' } });
    ckTrue('cookie 收起思考块', !thinkHide.raw.includes('class="thinking" open'));
    const thinkShow = await request(port, 'GET', '/s/ses_a1?thinking=show', { headers: { cookie: 'ocs_thinking=hide' } });
    ckTrue('查询参数覆盖 cookie', thinkShow.raw.includes('class="thinking" open'));

    const split = await request(port, 'GET', '/s/ses_a1?diff=split');
    ckTrue('并排视图表格', split.raw.includes('class="diff split"'));
    ckTrue('并排把删增配成一行', split.raw.includes('<tr class="change">'));
    ckTrue('并排保留统一入口', split.raw.includes('统一'));

    const older = await request(port, 'GET', '/s/ses_a1?cursor=older');
    ckTrue('翻到更早一页', older.raw.includes('更早的消息内容'));
    ckTrue('更早一页有回到最新', older.raw.includes('回到最新'));

    const partHref = (convo.raw.match(/\/s\/ses_a1\/part\/msg_a\/2/) || [])[0];
    ckTrue('工具卡片有全文链接', !!partHref);
    const part = await request(port, 'GET', partHref);
    ck('全文页 200', part.status, 200);
    ckTrue('全文页含完整输出', part.raw.includes('x'.repeat(2500)) && !part.raw.includes('内容已截断'));
    const badPart = await request(port, 'GET', '/s/ses_a1/part/msg_nope/0');
    ck('不存在的 part 404', badPart.status, 404);

    /* 11. 未知会话与非法 ID */
    const missing = await request(port, 'GET', '/s/ses_zzz');
    ck('未知会话 404', missing.status, 404);
    ckTrue('未知会话提示', missing.raw.includes('会话不存在'));
    const badId = await request(port, 'GET', '/s/..%2Fetc');
    ck('非法 ID 404', badId.status, 404);

    /* 12. 会话动作 */
    const token = (convo.raw.match(/name="csrf" value="([0-9a-f]{64})"/) || [])[1];
    ckTrue('会话页带 CSRF 字段', !!token);
    ckTrue('运行中会话显示中断按钮', convo.raw.includes('/s/ses_a1/interrupt'));
    const cookie = 'ocs_csrf=' + token;
    const form = (extra) => {
      const parts = ['csrf=' + encodeURIComponent(token)];
      for (const k of Object.keys(extra || {})) parts.push(encodeURIComponent(k) + '=' + encodeURIComponent(extra[k]));
      return parts.join('&');
    };
    const act = (path, extra) => request(port, 'POST', path, {
      headers: {
        'content-type': 'application/x-www-form-urlencoded',
        origin: 'http://127.0.0.1:' + port,
        cookie,
      },
      body: form(extra),
    });

    const noCsrf = await request(port, 'POST', '/s/ses_a1/interrupt', {
      headers: { 'content-type': 'application/x-www-form-urlencoded', origin: 'http://127.0.0.1:' + port },
      body: '',
    });
    ck('缺 CSRF 的动作 403', noCsrf.status, 403);
    const crossSite = await request(port, 'POST', '/s/ses_a1/interrupt', {
      headers: { 'content-type': 'application/x-www-form-urlencoded', origin: 'http://evil.example', cookie },
      body: form(),
    });
    ck('跨站动作 403', crossSite.status, 403);

    const interrupt = await act('/s/ses_a1/interrupt');
    ck('中断 303', interrupt.status, 303);
    ckTrue('中断回到会话页', interrupt.headers.location.startsWith('/s/ses_a1?ok='));
    ck('中断调用上游', upstream.state.lastRequest.method + ' ' + upstream.state.lastRequest.path, 'POST /api/session/ses_a1/interrupt');

    const compact = await act('/s/ses_a1/compact');
    ck('压缩 303', compact.status, 303);
    ck('压缩请求体', upstream.state.lastRequest.body, '{}');

    const undo = await act('/s/ses_a1/undo');
    ck('撤销 303', undo.status, 303);
    ck('撤销打到 stage', upstream.state.lastRequest.path, '/api/session/ses_a1/revert/stage');
    const undoBody = JSON.parse(upstream.state.lastRequest.body);
    ck('撤销用最后一条用户消息', undoBody.messageID, 'msg_u');
    ck('撤销同时还原文件', undoBody.files, true);

    const redo = await act('/s/ses_a1/redo');
    ck('重做 303', redo.status, 303);
    ck('重做发 DELETE', upstream.state.lastRequest.method + ' ' + upstream.state.lastRequest.path, 'DELETE /api/session/ses_a1/revert');

    const rename = await act('/s/ses_a1/rename', { title: '新标题' });
    ck('改名 303', rename.status, 303);
    ck('改名发 PATCH', upstream.state.lastRequest.method, 'PATCH');
    ck('改名请求体', JSON.parse(upstream.state.lastRequest.body).title, '新标题');

    upstream.state.lastRequest = null;
    const badRename = await act('/s/ses_a1/rename', { title: '   ' });
    ck('空标题被拒', badRename.status, 303);
    ckTrue('空标题有错误提示', badRename.headers.location.includes('err='));
    ck('空标题不打上游', upstream.state.lastRequest, null);

    const badMove = await act('/s/ses_a1/move', { directory: 'relative/path' });
    ckTrue('相对目录被拒', badMove.headers.location.includes('err='));
    const move = await act('/s/ses_a1/move', { directory: '/tmp/new-dir' });
    ck('移动 303', move.status, 303);
    ck('移动请求体', JSON.parse(upstream.state.lastRequest.body).directory, '/tmp/new-dir');

    const archivedFromList = await act('/s/ses_a1/archive', { back: 'list' });
    ckTrue('列表归档回列表', archivedFromList.headers.location.startsWith('/?ok='));
    ck('列表归档请求体', JSON.parse(upstream.state.lastRequest.body).archived, true);
    await act('/s/ses_a1/archive');
    ck('归档请求体', JSON.parse(upstream.state.lastRequest.body).archived, true);
    await act('/s/ses_a1/unarchive');
    ck('取消归档请求体', JSON.parse(upstream.state.lastRequest.body).archived, false);

    const fork = await act('/s/ses_a1/fork');
    ck('分叉 303', fork.status, 303);
    ckTrue('分叉跳到新会话', fork.headers.location.startsWith('/s/ses_fork1?ok='));

    upstream.state.force409 = true;
    const busy = await act('/s/ses_a1/compact');
    ckTrue('409 转成错误提示', busy.headers.location.includes('err='));
    ckTrue('409 提示会话正忙', decodeURIComponent(busy.headers.location).includes('会话正忙'));
    upstream.state.force409 = false;

    const confirmPage = await request(port, 'GET', '/s/ses_a1/delete');
    ck('删除确认页 200', confirmPage.status, 200);
    ckTrue('确认页含会话标题', confirmPage.raw.includes('Alpha 会话'));
    ckTrue('确认页表单指向删除', confirmPage.raw.includes('/s/ses_a1/delete'));
    const deleted = await act('/s/ses_a1/delete');
    ck('删除 303 回列表', deleted.headers.location, '/?ok=%E5%B7%B2%E5%88%A0%E9%99%A4%E4%BC%9A%E8%AF%9D');
    ck('删除发 DELETE', upstream.state.lastRequest.method + ' ' + upstream.state.lastRequest.path, 'DELETE /api/session/ses_a1');

    const listFlash = await request(port, 'GET', '/?ok=%E5%B7%B2%E5%88%A0%E9%99%A4%E4%BC%9A%E8%AF%9D');
    ckTrue('列表显示成功提示', listFlash.raw.includes('已删除会话'));
    const sessionFlash = await request(port, 'GET', '/s/ses_a1?err=%E4%BC%9A%E8%AF%9D%E6%AD%A3%E5%BF%99');
    ckTrue('会话页显示错误提示', sessionFlash.raw.includes('会话正忙') && sessionFlash.raw.includes('flash bad'));

    /* 13. 发送与命令 */
    ckTrue('会话页有发送表单', convo.raw.includes('/s/ses_a1/send') && convo.raw.includes('<textarea name="text"'));
    ckTrue('运行中显示投递方式', convo.raw.includes('name="delivery"'));
    ckTrue('会话页有命令表单', convo.raw.includes('/s/ses_a1/command'));

    const sent = await act('/s/ses_a1/send', { text: '你好，**世界**', delivery: 'queue' });
    ck('发送 303', sent.status, 303);
    ck('发送打到 prompt', upstream.state.lastRequest.path, '/api/session/ses_a1/prompt');
    const sentBody = JSON.parse(upstream.state.lastRequest.body);
    ck('发送保留 Markdown 原文', sentBody.text, '你好，**世界**');
    ck('发送带投递方式', sentBody.delivery, 'queue');

    ckTrue('发送表单支持附件', convo.raw.includes('enctype="multipart/form-data"') && convo.raw.includes('type="file" name="files"'));
    const boundary = '----ocs' + Date.now();
    const mpParts = [];
    for (const [k, v] of Object.entries({ csrf: token, text: '带附件' })) {
      mpParts.push(Buffer.from('--' + boundary + '\r\nContent-Disposition: form-data; name="' + k + '"\r\n\r\n' + v + '\r\n'));
    }
    mpParts.push(Buffer.from('--' + boundary + '\r\nContent-Disposition: form-data; name="files"; filename="note.txt"\r\nContent-Type: text/plain\r\n\r\n'));
    mpParts.push(Buffer.from('附件正文'));
    mpParts.push(Buffer.from('\r\n--' + boundary + '--\r\n'));
    const uploadDir = path.join(tmp, 'uploads');
    const beforeFiles = fs.readdirSync(uploadDir).length;
    const withFile = await request(port, 'POST', '/s/ses_a1/send', {
      headers: {
        'content-type': 'multipart/form-data; boundary=' + boundary,
        origin: 'http://127.0.0.1:' + port,
        cookie,
      },
      body: Buffer.concat(mpParts),
    });
    ck('带附件发送 303', withFile.status, 303);
    const fileBody = JSON.parse(upstream.state.lastRequest.body);
    ck('附件名保留', fileBody.files && fileBody.files[0] && fileBody.files[0].name, 'note.txt');
    ckTrue('附件用 file:// URI', fileBody.files[0].uri.startsWith('file://'));
    const savedPath = fileBody.files[0].uri.replace(/^file:\/\//, '');
    ck('附件写入暂存目录', fs.readFileSync(savedPath, 'utf8'), '附件正文');
    ck('暂存目录多一个文件', fs.readdirSync(uploadDir).length, beforeFiles + 1);
    ckTrue('暂存文件名带随机前缀', path.basename(savedPath).endsWith('-note.txt'));

    const beforeRejected = fs.readdirSync(uploadDir).length;
    const noCsrfUpload = await request(port, 'POST', '/s/ses_a1/send', {
      headers: {
        'content-type': 'multipart/form-data; boundary=' + boundary,
        origin: 'http://127.0.0.1:' + port,
        cookie,
      },
      body: Buffer.concat([
        Buffer.from('--' + boundary + '\r\nContent-Disposition: form-data; name="text"\r\n\r\nno csrf\r\n'),
        Buffer.from('--' + boundary + '\r\nContent-Disposition: form-data; name="files"; filename="x.txt"\r\n\r\n'),
        Buffer.from('x'),
        Buffer.from('\r\n--' + boundary + '--\r\n'),
      ]),
    });
    ck('附件缺 CSRF 403', noCsrfUpload.status, 403);
    ck('缺 CSRF 不落盘', fs.readdirSync(uploadDir).length, beforeRejected);

    upstream.state.lastRequest = null;
    const emptySend = await act('/s/ses_a1/send', { text: '   ' });
    ckTrue('空正文被拒', emptySend.headers.location.includes('err='));
    ck('空正文不打上游', upstream.state.lastRequest, null);

    upstream.state.prompt409 = true;
    const busySend = await act('/s/ses_a1/send', { text: '忙时发送' });
    ckTrue('发送 409 有提示', decodeURIComponent(busySend.headers.location).includes('会话正忙'));
    upstream.state.prompt409 = false;

    ckTrue('模型下拉列出对话模型', convo.raw.includes('value="anthropic/claude-x"') && convo.raw.includes('Claude X'));
    ckTrue('模型下拉排除非对话模型', !convo.raw.includes('value="openai/embed"'));
    ckTrue('智能体列表排除隐藏与子代理', convo.raw.includes('value="build"') && !convo.raw.includes('value="hidden"') && !convo.raw.includes('value="sub"'));
    ckTrue('模型表单指向 model 动作', convo.raw.includes('/s/ses_a1/model') && convo.raw.includes('name="model"'));
    ckTrue('智能体表单指向 agent 动作', convo.raw.includes('/s/ses_a1/agent') && convo.raw.includes('value="build"'));

    const switchModel = await act('/s/ses_a1/model', { model: 'openai/gpt-x' });
    ck('切换模型 303', switchModel.status, 303);
    ck('切换模型打到 model', upstream.state.lastRequest.path, '/api/session/ses_a1/model');
    const modelBody = JSON.parse(upstream.state.lastRequest.body);
    ck('切换模型带 providerID', modelBody.model.providerID, 'openai');
    ck('切换模型带 id', modelBody.model.id, 'gpt-x');

    upstream.state.lastRequest = null;
    const badModel = await act('/s/ses_a1/model', { model: 'no-slash' });
    ckTrue('非法模型被拒', badModel.headers.location.includes('err='));
    ck('非法模型不打上游', upstream.state.lastRequest, null);

    const switchAgent = await act('/s/ses_a1/agent', { agent: 'plan' });
    ck('切换智能体 303', switchAgent.status, 303);
    ck('切换智能体打到 agent', upstream.state.lastRequest.path, '/api/session/ses_a1/agent');
    ck('切换智能体带 agent', JSON.parse(upstream.state.lastRequest.body).agent, 'plan');

    const command = await act('/s/ses_a1/command', { name: 'compact', args: 'keep 3' });
    ck('命令 303', command.status, 303);
    ck('命令打到 command', upstream.state.lastRequest.path, '/api/session/ses_a1/command');
    const commandBody = JSON.parse(upstream.state.lastRequest.body);
    ck('命令名', commandBody.name, 'compact');
    ck('命令参数', commandBody.text, 'keep 3');

    upstream.state.lastRequest = null;
    const badCommand = await act('/s/ses_a1/command', { name: 'rm -rf', args: '' });
    ckTrue('非法命令名被拒', badCommand.headers.location.includes('err='));
    ck('非法命令不打上游', upstream.state.lastRequest, null);

    /* 14. 上游不可用 */
    await new Promise((r) => upstream.server.close(r));
    const down = await request(port, 'GET', '/');
    ck('上游停止后 502', down.status, 502);
    ckTrue('提示读取失败', down.raw.includes('读取会话失败'));
    ckTrue('提供重试链接', down.raw.includes('重试'));
  } catch (e) {
    fail++;
    console.log('FAIL: 未捕获错误 — ' + (e && e.message ? e.message : e));
    console.log('代理日志:\n' + proc.log());
  } finally {
    proc.child.kill('SIGKILL');
    upstream.server.close();
    try { fs.rmSync(tmp, { recursive: true, force: true }); } catch (_) {}
  }

  console.log('结果: ' + pass + ' 通过, ' + fail + ' 失败');
  process.exit(fail ? 1 : 0);
})();
