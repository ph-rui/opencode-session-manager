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
    const body = opts.body == null ? null : Buffer.from(String(opts.body));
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

function startUpstream() {
  return new Promise((resolve) => {
    const state = { lastQuery: '' };
    const server = http.createServer((req, res) => {
      const u = new URL(req.url, 'http://x');
      state.lastQuery = u.search;
      if (u.pathname === '/api/session') {
        const p = u.searchParams;
        const archived = p.get('archived') === 'true';
        let list = SESSIONS.filter((s) => !s.parentID && !!s.time.archived === archived);
        const search = (p.get('search') || '').toLowerCase();
        if (search) list = list.filter((s) => String(s.title || '').toLowerCase().includes(search));
        const dir = p.get('directory');
        if (dir) list = list.filter((s) => s.location && s.location.directory === dir);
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
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(JSON.stringify(body));
        return;
      }
      const m = u.pathname.match(/^\/api\/session\/([^/]+)$/);
      if (m) {
        const s = SESSIONS.find((x) => x.id === m[1]);
        if (!s) {
          res.writeHead(404, { 'content-type': 'application/json' });
          res.end('{"error":"not found"}');
          return;
        }
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ data: s }));
        return;
      }
      res.writeHead(404, { 'content-type': 'application/json' });
      res.end('{}');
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

    /* 10. 未知会话与非法 ID */
    const missing = await request(port, 'GET', '/s/ses_zzz');
    ck('未知会话 404', missing.status, 404);
    ckTrue('未知会话提示', missing.raw.includes('会话不存在'));
    const badId = await request(port, 'GET', '/s/..%2Fetc');
    ck('非法 ID 404', badId.status, 404);

    /* 11. 上游不可用 */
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
