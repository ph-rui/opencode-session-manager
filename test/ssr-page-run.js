'use strict';
/* SSR 骨架的页面级断言（阶段 1）。
 *
 * 真起一份 Rust 代理（rust/target/debug/ocs）+ 一个假上游 + 一个假 opencode 脚本，
 * 核对首页、CSRF 下发与校验、同源校验、样式表、上游不可用提示与 Basic 鉴权。
 *
 * 不碰线上 OpenCode 服务：`opencode service status` 由 PATH 里的假脚本顶掉。
 *
 * 用法: OCS_SERVER_BIN=/path/to/ocs node test/ssr-page-run.js
 * 缺省二进制: rust/target/debug/ocs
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
          const raw = Buffer.concat(chunks).toString('utf8');
          resolve({ status: res.statusCode, headers: res.headers, raw });
        });
      }
    );
    r.on('error', reject);
    if (body) r.write(body);
    r.end();
  });
}

function setCookies(res) {
  const v = res.headers['set-cookie'];
  if (!v) return [];
  return Array.isArray(v) ? v : [v];
}

function cookieValue(res, name) {
  for (const line of setCookies(res)) {
    const m = line.match(new RegExp('(?:^|;\\s*)' + name + '=([^;]*)'));
    if (m) return m[1];
  }
  return null;
}

function startUpstream() {
  return new Promise((resolve) => {
    const server = http.createServer((req, res) => {
      if (req.url.startsWith('/api/session')) {
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ location: { directory: '/tmp' }, data: [] }));
        return;
      }
      res.writeHead(404, { 'content-type': 'application/json' });
      res.end('{"error":"not found"}');
    });
    server.listen(0, '127.0.0.1', () => resolve(server));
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
      if (res.status === 200 || res.status === 401) return;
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

  let tmp = null;
  let upstream = null;
  let proc = null;
  let authProc = null;
  let cleaned = false;
  const cleanup = () => {
    if (cleaned) return;
    cleaned = true;
    if (authProc) { try { authProc.child.kill('SIGKILL'); } catch (_) {} }
    try { if (proc) proc.child.kill('SIGKILL'); } catch (_) {}
    try { if (upstream) upstream.close(); } catch (_) {}
    try { if (tmp) fs.rmSync(tmp, { recursive: true, force: true }); } catch (_) {}
  };
  process.on('exit', cleanup);
  process.on('SIGINT', () => { cleanup(); process.exit(130); });
  process.on('SIGTERM', () => { cleanup(); process.exit(143); });
  process.on('SIGHUP', () => { cleanup(); process.exit(129); });

  tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'ocs-ssr-'));
  const binDir = path.join(tmp, 'bin');
  fs.mkdirSync(binDir, { recursive: true });
  fs.writeFileSync(path.join(tmp, 'service.json'), JSON.stringify({ password: 'test-pw' }));

  upstream = await startUpstream();
  const upstreamPort = upstream.address().port;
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
  const baseEnv = {
    OCS_PORT: String(port),
    OCS_HOST: '127.0.0.1',
    OCS_ALLOW: '127.0.0.0/8',
    OPENCODE_CONFIG_DIR: tmp,
    OCS_UPLOAD_DIR: path.join(tmp, 'uploads'),
    PATH: binDir + path.delimiter + process.env.PATH,
  };
  proc = startProxy(baseEnv);

  try {
    await waitReady(port, proc, 10000);

    /* 1. 首页 */
    const home = await request(port, 'GET', '/');
    ck('GET / 状态', home.status, 200);
    ckTrue('GET / 是 HTML', String(home.headers['content-type']).startsWith('text/html'));
    ckTrue('含标题', home.raw.includes('OpenCode 会话管理器'));
    ckTrue('含样式表链接', home.raw.includes('/ssr.css'));
    ckTrue('页面只有一个同源脚本', (home.raw.match(/<script/g) || []).length === 1 && home.raw.includes('<script src="/ocs_wasm.js"></script>') && !home.raw.includes('<script>'));
    ckTrue('空列表有提示', home.raw.includes('没有匹配的会话'));

    /* 1b. 传输压缩与缓存：首屏 600 KB 压到约 150 KB，之后切标签不再重下资源 */
    const cssBr = await request(port, 'GET', '/ssr.css', {
      headers: { 'accept-encoding': 'br' },
    });
    ck('样式表按 br 压缩', cssBr.headers['content-encoding'], 'br');
    ckTrue('样式表声明 Vary', /accept-encoding/i.test(String(cssBr.headers.vary)));
    ckTrue('样式表有弱 ETag', /^W\//.test(String(cssBr.headers.etag)));
    ckTrue('样式表允许短缓存', /max-age=\d+/.test(String(cssBr.headers['cache-control'])));
    const css304 = await request(port, 'GET', '/ssr.css', {
      headers: { 'accept-encoding': 'br', 'if-none-match': String(cssBr.headers.etag) },
    });
    ck('样式表未变更时 304', css304.status, 304);
    const htmlGzip = await request(port, 'GET', '/', {
      headers: { 'accept-encoding': 'gzip' },
    });
    ck('HTML 按 gzip 压缩', htmlGzip.headers['content-encoding'], 'gzip');
    ckTrue('HTML 压缩后声明 Vary', /accept-encoding/i.test(String(htmlGzip.headers.vary)));
    const wasmBr = await request(port, 'GET', '/ocs_wasm_bg.wasm', {
      headers: { 'accept-encoding': 'br' },
    });
    ck('WASM 按 br 压缩', wasmBr.headers['content-encoding'], 'br');
    ck('WASM 仍是 application/wasm', wasmBr.headers['content-type'], 'application/wasm');
    const plainCss = await request(port, 'GET', '/ssr.css');
    ckTrue('不支持压缩时不带 content-encoding', !plainCss.headers['content-encoding']);
    ckTrue('不支持压缩时内容完整', plainCss.raw.includes('.topbar'));

    /* 2. 首次访问下发 CSRF cookie */
    const csrf = cookieValue(home, 'ocs_csrf');
    ckTrue('下发 64 位 CSRF cookie', csrf && /^[0-9a-f]{64}$/.test(csrf));
    ckTrue('CSRF cookie 有 Path=/', setCookies(home).some((c) => c.includes('ocs_csrf=') && c.includes('Path=/')));
    ckTrue('CSRF cookie 带 HttpOnly', setCookies(home).some((c) => c.includes('ocs_csrf=') && /HttpOnly/i.test(c)));
    ckTrue('CSRF cookie 一年有效', setCookies(home).some((c) => c.includes('ocs_csrf=') && c.includes('Max-Age=31536000')));

    /* 2b. 更新条：无缓存版本时不显示；「稍后」写 cookie */
    ckTrue('无更新时更新条隐藏', home.raw.includes('id="updateBar" hidden'));
    const later = await request(port, 'POST', '/update/later', {
      headers: {
        cookie: 'ocs_csrf=' + csrf,
        origin: 'http://127.0.0.1:' + port,
        'content-type': 'application/x-www-form-urlencoded',
      },
      body: 'csrf=' + csrf,
    });
    ck('稍后 303', later.status, 303);
    ckTrue('稍后记住版本', setCookies(later).some((c) => c.startsWith('ocs_update_skip=')));
    const getUpdate = await request(port, 'GET', '/update');
    ck('GET /update 405', getUpdate.status, 405);
    const updateNoCsrf = await request(port, 'POST', '/update', {
      headers: {
        cookie: 'ocs_csrf=' + csrf,
        origin: 'http://127.0.0.1:' + port,
        'content-type': 'application/x-www-form-urlencoded',
      },
      body: '',
    });
    ck('更新缺 CSRF 403', updateNoCsrf.status, 403);

    /* 3. 已带 cookie 时不再下发 */
    const home2 = await request(port, 'GET', '/', { headers: { cookie: 'ocs_csrf=' + csrf } });
    ck('带 cookie 时不下发 CSRF', setCookies(home2).filter((c) => c.startsWith('ocs_csrf=')), []);

    /* 4. 样式表 */
    const css = await request(port, 'GET', '/ssr.css');
    ck('GET /ssr.css 状态', css.status, 200);
    ckTrue('样式表类型', String(css.headers['content-type']).startsWith('text/css'));

    /* 4b. 跨机提交时浏览器按 Referrer-Policy 生成 Origin；no-referrer 会让它变成 null */
    ck('Referrer-Policy 为 same-origin', home.headers['referrer-policy'], 'same-origin');

    /* 4c. 轮询端点：会话不存在或上游没有数据时返回 204，页面照常显示 */
    const liveBad = await request(port, 'GET', '/s/ses_missing/live?since=x');
    ck('无效会话轮询 204', liveBad.status, 204);
    const liveEmpty = await request(port, 'GET', '/s/ses_00000000000000000000000000/live?since=x');
    ck('上游无数据轮询 204', liveEmpty.status, 204);

    /* 5. 偏好表单（令牌取自 cookie） */
    const setPref = await request(port, 'POST', '/prefs/thinking', {
      headers: {
        cookie: 'ocs_csrf=' + csrf,
        origin: 'http://127.0.0.1:' + port,
        'content-type': 'application/x-www-form-urlencoded',
      },
      body: 'csrf=' + csrf + '&value=hide',
    });
    ck('偏好表单 303', setPref.status, 303);
    ck('偏好表单重定向', setPref.headers.location, '/');
    ckTrue('偏好写入 cookie', setCookies(setPref).some((c) => c.startsWith('ocs_thinking=hide')));

    /* 6-8. 拒绝路径 */
    const noCsrf = await request(port, 'POST', '/prefs/thinking', {
      headers: {
        cookie: 'ocs_csrf=' + csrf,
        origin: 'http://127.0.0.1:' + port,
        'content-type': 'application/x-www-form-urlencoded',
      },
      body: 'value=hide',
    });
    ck('缺 CSRF 字段 403', noCsrf.status, 403);

    const badCsrf = await request(port, 'POST', '/prefs/thinking', {
      headers: {
        cookie: 'ocs_csrf=' + csrf,
        origin: 'http://127.0.0.1:' + port,
        'content-type': 'application/x-www-form-urlencoded',
      },
      body: 'csrf=deadbeef&value=hide',
    });
    ck('错误 CSRF 令牌 403', badCsrf.status, 403);

    const noOrigin = await request(port, 'POST', '/prefs/thinking', {
      headers: {
        cookie: 'ocs_csrf=' + csrf,
        'content-type': 'application/x-www-form-urlencoded',
      },
      body: 'csrf=' + csrf + '&value=hide',
    });
    ck('缺 Origin 403', noOrigin.status, 403);

    /* 10. Basic 鉴权 */
    const authPort = await freePort();
    authProc = startProxy(Object.assign({}, baseEnv, {
      OCS_PORT: String(authPort),
      OCS_AUTH: 'u:p',
    }));
    await waitReady(authPort, authProc, 10000);
    const anon = await request(authPort, 'GET', '/');
    ck('未认证 401', anon.status, 401);
    ckTrue('带 WWW-Authenticate', !!anon.headers['www-authenticate']);
    const basic = await request(authPort, 'GET', '/', {
      headers: { authorization: 'Basic ' + Buffer.from('u:p').toString('base64') },
    });
    ck('认证后 200', basic.status, 200);
    /* 9. 上游不可用 */
    await new Promise((r) => upstream.close(r));
    const down = await request(port, 'GET', '/');
    ck('上游停止后返回 502', down.status, 502);
    ckTrue('提示读取失败', down.raw.includes('读取会话失败'));
    ckTrue('提供重试链接', down.raw.includes('重试'));

  } catch (e) {
    fail++;
    console.log('FAIL: 未捕获错误 — ' + (e && e.message ? e.message : e));
    console.log('代理日志:\n' + proc.log());
  } finally {
    cleanup();
  }

  console.log('结果: ' + pass + ' 通过, ' + fail + ' 失败');
  process.exit(fail ? 1 : 0);
})();
