'use strict';
/* SSR 前端的手机端窄屏行为（真浏览器，393x894 / 894x393 / 1440x900）。
 *
 * 与 JS 版 public/styles.css 的 html.narrow 档对齐：
 *   ① 无横向溢出（长 shell 命令、diff 不能把页面撑宽）；
 *   ② 列表页顶栏「筛选 / 品牌 / 已连接 + 搜索 / + 新建」两行网格，
 *      次要筛选字段默认收起，点「筛选」展开；
 *   ③ 会话页整条顶栏收起，标题行露出上下文用量，标签栏 34px；
 *   ④ 输入区手机上默认收起成细边，桌面默认展开；收起状态各记一份
 *      （ocs.composerHidden / ocs.composerHiddenNarrow）；
 *   ⑤ 操作行收进「操作」开关；「跳到最新」改回浮动按钮。
 *
 * 用法: OCS_SERVER_BIN=/path/to/ocs node test/ssr-mobile-run.js
 * 缺省二进制: rust/target/debug/ocs（先 cd rust && cargo build）
 * 退出码: 0 全部通过;1 有失败;2 环境不满足（缺二进制 / 缺 Chrome）。
 */
const fs = require('fs');
const os = require('os');
const path = require('path');
const http = require('http');
const { spawn } = require('child_process');

const ROOT = path.resolve(__dirname, '..');
const BIN = process.env.OCS_SERVER_BIN || path.join(ROOT, 'rust', 'target', 'debug', 'ocs');
const CHROME = process.env.CHROME_BIN || path.join(
  os.homedir(), '.cache/ms-playwright/chromium-1134/chrome-linux/chrome');
const SID = 'ses_mobile01';
const SID_ASK = 'ses_mobileask01';
const activeChromes = new Set();
let startingChrome = null;

function stopChrome(child) {
  if (!child) return;
  if (process.platform !== 'win32') {
    try { process.kill(-child.pid, 'SIGKILL'); } catch (_) { /* 已退出 */ }
  }
  try { child.kill('SIGKILL'); } catch (_) { /* 已退出 */ }
}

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
    const headers = Object.assign({}, opts.headers);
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
    r.end();
  });
}

const LONG_CMD = 'echo ' + 'x'.repeat(1500); // 无空格的超长行，检验 nowrap 省略与页面不被撑宽
const LONG_TEXT = Array.from({ length: 60 }, (_, i) =>
  '第 ' + (i + 1) + ' 段：这是用于撑高消息区的占位正文，保证可以滚动。').join('\n\n');

const SESSION = {
  id: SID,
  title: '窄屏测试会话',
  location: { directory: '/tmp' },
  model: { providerID: 'p', id: 'm1' },
  agent: 'Build',
  tokens: { input: 2000, output: 1500 },
  time: {
    created: 1700000000000,
    updated: 1700000000000,
    busy: 0,
    idle: 1700000000000,
  },
  cost: 0,
};

// 带一个待答问询和超长标题的会话：验证手机端标题行徽标与问询框控制条。
const SESSION_ASK = Object.assign({}, SESSION, {
  id: SID_ASK,
  title: '长标题用于验证手机端待答问询徽标不会被截断也不会随左栏一起隐藏'.repeat(3),
  time: Object.assign({}, SESSION.time, {
    created: 1699999000000,
    updated: 1699999000000,
    idle: 1699999000000,
  }),
});

function startUpstream() {
  return new Promise((resolve) => {
    const server = http.createServer((req, res) => {
      const j = (code, obj) => {
        res.writeHead(code, { 'content-type': 'application/json' });
        res.end(JSON.stringify(obj));
      };
      const u = req.url.split('?')[0];
      if (u === '/api/session/active') return j(200, { data: {} });
      if (u === '/api/session') return j(200, { location: { directory: '/tmp' }, data: [SESSION, SESSION_ASK] });
      if (u === '/api/model') return j(200, { data: [{ providerID: 'p', modelID: 'm1', name: 'M1', limit: { context: 100000 } }] });
      if (u === '/api/agent') return j(200, { data: [{ id: 'build', name: 'Build' }] });
      if (u === '/api/skill') return j(200, { data: [] });
      if (u === '/api/vcs') return j(200, { data: [] });
      if (u === '/api/event') {
        res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
        res.write(': ok\n\n');
        // 待答问询事件：让列表/左栏行按 SSE 增量画出 ⚑ 徽标（与真实上游同协议）。
        const askTimer = setTimeout(() => {
          try {
            res.write('data: ' + JSON.stringify({
              type: 'form.created',
              data: { sessionID: SID_ASK, form: { id: 'frm_m', sessionID: SID_ASK } },
            }) + '\n\n');
          } catch (_) { /* 连接已关闭 */ }
        }, 400);
        res.on('close', () => clearTimeout(askTimer));
        return; // 保持连接；事件轮询兜底即可
      }
      if (u.startsWith('/api/session/' + SID + '/message')) {
        const older = (req.url.split('?')[1] || '').includes('cursor=');
        if (older) {
          return j(200, {
            data: [
              { type: 'user', role: 'user', id: 'msg_o1', text: 'OLDER-PAGE 更早的提问', time: { created: 1699999990000 } },
              {
                type: 'assistant', role: 'assistant', id: 'msg_o2',
                model: { providerID: 'p', id: 'm1' },
                tokens: { input: 100, output: 100, reasoning: 0, cache: { read: 0, write: 0 } },
                time: { created: 1699999991000, completed: 1699999993000 },
                content: [{ type: 'text', text: 'OLDER-PAGE 更旧的回答' }],
              },
            ],
          });
        }
        return j(200, {
          data: [
            { type: 'user', role: 'user', id: 'msg_u1', text: '你好', time: { created: 1700000001000 } },
            {
              type: 'assistant', role: 'assistant', id: 'msg_a1',
              model: { providerID: 'p', id: 'm1' },
              tokens: { input: 2000, output: 3000, reasoning: 0, cache: { read: 0, write: 0 } },
              time: { created: 1700000002000, completed: 1700000006000 },
              content: [
                { type: 'reasoning', text: '先执行一条命令。' },
                {
                  type: 'tool', name: 'bash',
                  state: { status: 'completed', title: 'echo', input: { command: LONG_CMD }, output: 'ok' },
                },
                {
                  type: 'tool', name: 'edit',
                  state: {
                    status: 'completed',
                    input: { filePath: '/tmp/a.txt' },
                    metadata: {
                      files: [{
                        file: 'a.txt',
                        status: 'modified',
                        additions: 1,
                        deletions: 1,
                        patch: '@@ -1 +1 @@\n-old\n+new\n',
                      }],
                    },
                  },
                },
                { type: 'text', text: LONG_TEXT },
              ],
            },
          ],
          cursor: { next: 'older-page' },
        });
      }
      if (u === '/api/session/' + SID + '/diff') {
        return j(200, { data: [{ file: 'a.txt', status: 'modified', additions: 1, deletions: 1, patch: '@@ -1 +1 @@\n-old\n+new\n' }] });
      }
      if (u === '/api/session/' + SID_ASK) return j(200, { data: SESSION_ASK });
      if (u === '/api/session/' + SID_ASK + '/form') {
        return j(200, { data: [{ id: 'frm_m', sessionID: SID_ASK, title: '确认尺寸', fields: [
          { key: 'q0', type: 'string', title: '目标分辨率', default: '1920×384' },
        ] }] });
      }
      if (u === '/api/session/' + SID_ASK + '/message') {
        return j(200, { data: [
          { type: 'user', role: 'user', id: 'msg_ask_u1', text: '确认分辨率', time: { created: 1699999001000 } },
        ] });
      }
      if (u.startsWith('/api/session/' + SID_ASK)) return j(200, { data: [] }); // permission / inbox
      if (u === '/api/session/' + SID) return j(200, { data: SESSION });
      if (u.startsWith('/api/session/' + SID)) return j(200, { data: [] }); // form / permission / inbox
      j(404, { error: 'not found' });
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

async function startChrome(profileDir, windowSize) {
  const child = spawn(CHROME, [
    '--headless=new', '--no-sandbox', '--disable-gpu', '--hide-scrollbars',
    '--disable-dev-shm-usage', '--remote-debugging-port=0',
    '--user-data-dir=' + profileDir,
    '--window-size=' + windowSize,
    'about:blank',
  ], { stdio: ['ignore', 'ignore', 'pipe'], detached: process.platform !== 'win32' });
  startingChrome = child;
  try {
    const portFile = path.join(profileDir, 'DevToolsActivePort');
    let port = 0;
    for (let i = 0; i < 150; i++) {
      if (fs.existsSync(portFile)) {
        port = Number(fs.readFileSync(portFile, 'utf8').split('\n')[0]);
        if (port) break;
      }
      await sleep(100);
    }
    if (!port) throw new Error('Chrome 未启动: ' + CHROME);
    const t = await (await fetch('http://127.0.0.1:' + port + '/json/new?about:blank', { method: 'PUT' })).json();
    const ws = new WebSocket(t.webSocketDebuggerUrl);
    await new Promise((a, b) => { ws.onopen = a; ws.onerror = b; });
    let closed = false;
    const cdp = {
      ws, send: null,
      close: () => {
        if (closed) return;
        closed = true;
        activeChromes.delete(cdp);
        try { ws.close(); } catch (_) { /* 已关闭 */ }
        stopChrome(child);
      },
    };
    activeChromes.add(cdp);
    startingChrome = null;
    let id = 0;
    const pend = new Map();
    ws.onmessage = (e) => {
      const m = JSON.parse(e.data);
      if (m.id && pend.has(m.id)) {
        const p = pend.get(m.id);
        pend.delete(m.id);
        m.error ? p.reject(new Error(JSON.stringify(m.error))) : p.resolve(m.result);
      }
    };
    cdp.send = (method, params = {}) => new Promise((resolve, reject) => {
      const n = ++id;
      pend.set(n, { resolve, reject });
      ws.send(JSON.stringify({ id: n, method, params }));
    });
    await cdp.send('Page.enable');
    await cdp.send('Runtime.enable');
    return cdp;
  } catch (e) {
    startingChrome = null;
    stopChrome(child);
    throw e;
  }
}

function makeEval(cdp) {
  return async (expr) => {
    const r = await cdp.send('Runtime.evaluate', { expression: expr, returnByValue: true, awaitPromise: true });
    if (r.exceptionDetails) throw new Error(JSON.stringify(r.exceptionDetails));
    return r.result.value;
  };
}

const BASE = `({
  vw: innerWidth,
  sw: document.documentElement.scrollWidth,
  topbar: getComputedStyle(document.querySelector('.topbar')).display,
  btnFilters: document.querySelector('#btnFilters') ? getComputedStyle(document.querySelector('#btnFilters')).display : null,
  nf: document.querySelector('.topbar .f.nf') ? getComputedStyle(document.querySelector('.topbar .f.nf')).display : null,
  tr: document.querySelector('table.sessions tbody tr') ? getComputedStyle(document.querySelector('table.sessions tbody tr')).display : null,
  numBefore: document.querySelector('table.sessions td.num') ? getComputedStyle(document.querySelector('table.sessions td.num'), '::before').content : null,
  titleColor: document.querySelector('table.sessions td.title a') ? getComputedStyle(document.querySelector('table.sessions td.title a')).color : null,
  rowops: document.querySelector('table.sessions .rowops') ? (() => { const b = document.querySelector('table.sessions .rowops'); const r = b.getBoundingClientRect(); return { w: Math.round(r.width), h: Math.round(r.height), op: getComputedStyle(b).opacity }; })() : null,
  tabsH: document.querySelector('#sessionTabs') ? Math.round(document.querySelector('#sessionTabs').getBoundingClientRect().height) : null,
  compHidden: document.querySelector('#composer') ? document.querySelector('#composer').classList.contains('collapsed') : null,
  mentionPop: document.querySelector('#mentions') ? (() => { const el = document.querySelector('#mentions'); const cs = getComputedStyle(el); return { pos: cs.position, maxH: cs.maxHeight }; })() : null,
  ctx: document.querySelector('.chat-ctx') ? { disp: getComputedStyle(document.querySelector('.chat-ctx')).display, t: document.querySelector('.chat-ctx').textContent.trim() } : null,
  jump: document.querySelector('.jump') ? { disp: getComputedStyle(document.querySelector('.jump')).display, hidden: document.querySelector('.jump').hasAttribute('hidden') } : null,
  jumpMobile: document.querySelector('.jump-mobile') ? getComputedStyle(document.querySelector('.jump-mobile')).display : null,
  opsBody: document.querySelector('.ops-body') ? getComputedStyle(document.querySelector('.ops-body')).display : null,
  opsBtn: document.querySelector('.ops-btn') ? getComputedStyle(document.querySelector('.ops-btn')).display : null,
  tnameMax: Math.max.apply(null, [...document.querySelectorAll('.tname')].map((e) => e.getBoundingClientRect().width).concat([0])),
  ls: { h: localStorage.getItem('ocs.composerHidden'), hn: localStorage.getItem('ocs.composerHiddenNarrow') }
})`;

(async () => {
  if (!fs.existsSync(BIN)) {
    console.error('找不到代理二进制: ' + BIN + '\n先运行 cd rust && cargo build');
    process.exit(2);
  }
  if (!fs.existsSync(CHROME)) {
    console.error('找不到 Chrome: ' + CHROME + '\n可用 CHROME_BIN 指定');
    process.exit(2);
  }

  let tmp = null;
  let upstream = null;
  let proc = null;
  let chrome = null;
  let cleaned = false;
  let exiting = false;
  const cleanup = () => {
    if (cleaned) return;
    cleaned = true;
    for (const cdp of [...activeChromes]) {
      try { cdp.close(); } catch (_) { /* 已关闭 */ }
    }
    try { stopChrome(startingChrome); } catch (_) {}
    startingChrome = null;
    try { if (proc) proc.child.kill('SIGKILL'); } catch (_) {}
    try { if (upstream) upstream.close(); } catch (_) {}
    try { if (tmp) fs.rmSync(tmp, { recursive: true, force: true }); } catch (_) {}
    try { if (chrome) fs.rmSync(chrome, { recursive: true, force: true }); } catch (_) {}
  };
  const onSignal = (code) => {
    if (exiting) return;
    exiting = true;
    cleanup();
    setTimeout(() => process.exit(code), 150);
  };
  process.on('exit', cleanup);
  process.on('SIGINT', () => onSignal(130));
  process.on('SIGTERM', () => onSignal(143));
  process.on('SIGHUP', () => onSignal(129));

  tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'ocs-ssr-mobile-'));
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
  proc = startProxy({
    OCS_PORT: String(port),
    OCS_HOST: '127.0.0.1',
    OCS_ALLOW: '127.0.0.0/8',
    OPENCODE_CONFIG_DIR: tmp,
    OCS_UPLOAD_DIR: path.join(tmp, 'uploads'),
    PATH: binDir + path.delimiter + process.env.PATH,
  });
  const base = 'http://127.0.0.1:' + port;
  chrome = fs.mkdtempSync(path.join(os.tmpdir(), 'ocs-ssr-mobile-chrome-'));

  try {
    await waitReady(port, proc, 15000);

    /* ---------- 手机竖屏 393x894 ---------- */
    const cdp = await startChrome(path.join(chrome, 'm'), '393,894');
    const ev = makeEval(cdp);
    await cdp.send('Emulation.setDeviceMetricsOverride', { width: 393, height: 894, deviceScaleFactor: 2, mobile: true });
    await cdp.send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 5 });

    await cdp.send('Page.navigate', { url: base + '/' });
    await sleep(2500);
    let s = await ev(BASE);
    ckTrue('竖屏列表无横向溢出 (sw=' + s.sw + ' vw=' + s.vw + ')', s.sw <= s.vw + 2);
    ckTrue('竖屏列表顶栏是两行网格', s.topbar, 'grid');
    ck('竖屏露出「筛选」按钮', s.btnFilters, 'flex');
    ck('竖屏次要筛选默认收起', s.nf, 'none');
    ck('竖屏列表行是 flex 卡片', s.tr, 'flex');
    ckTrue('竖屏 Tokens 行用「·」分隔', s.numBefore && s.numBefore.includes('·') && !s.numBefore.includes('Tokens'));
    ckTrue('竖屏行操作常显', s.rowops && s.rowops.op === '1' && s.rowops.w >= 30 && s.rowops.h >= 30);
    await ev(`document.querySelector('#btnFilters').click()`);
    await sleep(200);
    s = await ev(BASE);
    ck('点「筛选」展开次要字段', s.nf, 'flex');
    ckTrue('展开后顶栏仍无横向溢出', (await ev('document.documentElement.scrollWidth')) <= (await ev('innerWidth')) + 2);

    await cdp.send('Page.navigate', { url: base + '/s/' + SID });
    await sleep(2500);
    s = await ev(BASE);
    ckTrue('竖屏会话页无横向溢出 (sw=' + s.sw + ')', s.sw <= s.vw + 2);
    ck('竖屏会话页顶栏收起', s.topbar, 'none');
    ck('竖屏输入区默认收起', s.compHidden, true);
    ck('竖屏标签栏 34px', s.tabsH, 34);
    ckTrue('竖屏标题行露出上下文用量', s.ctx && s.ctx.disp !== 'none');
    ckTrue('竖屏上下文用量是压缩格式', s.ctx && /% ctx$/.test(s.ctx.t));
    ck('竖屏收起静态跳转链接', s.jumpMobile, 'none');
    ck('竖屏操作行收进开关', s.opsBody, 'none');
    ck('竖屏「操作」开关可见', s.opsBtn, 'flex');
    ckTrue('超长命令被省略不撑页 (tnameMax=' + Math.round(s.tnameMax) + ')', s.tnameMax <= 420);
    const diffM = await ev(`(() => {
      const u = document.querySelector('.diff-auto .auto-unified');
      const sp = document.querySelector('.diff-auto .auto-split');
      return { u: u ? getComputedStyle(u).display : null, sp: sp ? getComputedStyle(sp).display : null };
    })()`);
    ck('竖屏 diff 自动用统一视图', diffM, { u: 'table', sp: 'none' });
    // 用中间位置测「离底」：滚到 120px 顶区会触发自动翻页，不属于这里。
    await ev(`document.querySelector('#messages').scrollTop = 400`);
    await sleep(500);
    s = await ev(BASE);
    ckTrue('离底时浮动「跳到最新」出现', s.jump && !s.jump.hidden && s.jump.disp === 'block');
    await ev(`document.querySelector('#messages').scrollTop = 1e6`);
    await sleep(500);
    s = await ev(BASE);
    ckTrue('贴底时浮动「跳到最新」收起', s.jump && s.jump.hidden);
    await ev(`document.querySelector('.ops-btn').click()`);
    await sleep(200);
    ck('点「操作」展开操作行', await ev(`getComputedStyle(document.querySelector('.ops-body')).display`), 'flex');
    await ev(`document.querySelector('.ops-btn').click()`);
    await sleep(200);
    ck('再点收起操作行', await ev(`getComputedStyle(document.querySelector('.ops-body')).display`), 'none');
    await ev(`document.querySelector('#btnComposer').click()`);
    await sleep(200);
    s = await ev(BASE);
    ck('竖屏展开输入区', s.compHidden, false);
    ck('竖屏补全浮层绝对定位不动文档流', s.mentionPop && s.mentionPop.pos, 'absolute');
    ck('竖屏收起状态写窄屏键', s.ls.hn, '0');
    ck('竖屏不动桌面键', s.ls.h, null);

    /* 窄屏滚到顶自动翻更旧一页（对齐 JS autoLoadOlder） */
    ck('当前页还有更旧消息', await ev(`!!document.querySelector('.older-link')`), true);
    await ev(`document.querySelector('#messages').scrollTop = 0`);
    let flipped = false;
    for (let i = 0; i < 20 && !flipped; i++) {
      await sleep(300);
      flipped = await ev(`location.search.includes('cursor=')`);
    }
    ckTrue('滚到顶自动导航到更旧页', flipped);
    ck('更旧页落在页尾（#latest 贴底衔接边界）', await ev(`location.hash === '#latest'`), true);
    await sleep(1500);
    ckTrue('更旧页已加载更旧内容', await ev(`document.body.textContent.includes('OLDER-PAGE')`));
    ckTrue('更旧页贴底加载', await ev(`(() => { const m = document.querySelector('#messages'); return m.scrollTop + m.clientHeight >= m.scrollHeight - 90; })()`));
    ck('最旧的页没有更旧链接', await ev(`!!document.querySelector('.older-link')`), false);
    await ev(`document.querySelector('#messages').scrollTop = 0`);
    await sleep(1000);
    ck('最旧的页不再反复翻页', await ev(`document.body.textContent.includes('OLDER-PAGE') && location.search.includes('cursor=')`), true);
    await cdp.send('Page.navigate', { url: base + '/s/' + SID + '/diff' });
    await sleep(1200);
    const dpageM = await ev(`(() => {
      const u = document.querySelector('.diff-auto .auto-unified');
      const sp = document.querySelector('.diff-auto .auto-split');
      return { u: u ? getComputedStyle(u).display : null, sp: sp ? getComputedStyle(sp).display : null };
    })()`);
    ck('竖屏变更页自动用统一视图', dpageM, { u: 'table', sp: 'none' });

    /* ---------- 手机竖屏：待答问询徽标与问询框控制条 ---------- */
    await cdp.send('Page.navigate', { url: base + '/s/' + SID_ASK });
    await sleep(2500);
    const askM = await ev(`(() => {
      const side = document.querySelector('.side');
      const head = document.getElementById('headAsk');
      const wrap = document.getElementById('asksWrap');
      const bar = document.getElementById('asksBar');
      const btn = document.getElementById('asksMin');
      const hr = head ? head.getBoundingClientRect() : null;
      const br = bar ? bar.getBoundingClientRect() : null;
      const qr = btn ? btn.getBoundingClientRect() : null;
      return {
        vw: innerWidth,
        sw: document.documentElement.scrollWidth,
        sideDisp: side ? getComputedStyle(side).display : null,
        headHidden: head ? head.hasAttribute('hidden') : null,
        headText: head ? head.textContent.trim() : null,
        headDisp: head ? getComputedStyle(head).display : null,
        headW: hr ? Math.round(hr.width) : 0,
        headRight: hr ? Math.round(hr.right) : 0,
        wrapHidden: wrap ? wrap.hidden : null,
        barText: document.getElementById('asksBarText') ? document.getElementById('asksBarText').textContent : null,
        barH: br ? Math.round(br.height) : 0,
        barTouch: bar ? getComputedStyle(bar).touchAction : null,
        btnText: btn ? btn.textContent.trim() : null,
        btnH: qr ? Math.round(qr.height) : 0,
        asksDisp: getComputedStyle(document.getElementById('asks')).display,
      };
    })()`);
    ck('竖屏隐藏左栏', askM.sideDisp, 'none');
    ckTrue('竖屏标题行显示待答问询徽标', askM.headHidden === false && askM.headDisp !== 'none' && askM.headText === '⚑ 1', JSON.stringify(askM));
    ckTrue('竖屏徽标落在视口内', askM.headW > 0 && askM.headRight <= askM.vw + 2, JSON.stringify(askM));
    ck('竖屏显示问询控制条', askM.barText, '待回答 1 项');
    ckTrue('竖屏控制条支持触屏拖动', askM.barTouch === 'none', askM.barTouch);
    ckTrue('竖屏控制条与按钮是触屏尺寸', askM.barH >= 34 && askM.btnH >= 30, askM.barH + ' / ' + askM.btnH);
    ck('竖屏问询卡片默认展开', askM.asksDisp, 'block');
    ckTrue('竖屏问询页无横向溢出', askM.sw <= askM.vw + 2);
    await ev(`document.getElementById('asksMin').click()`);
    await sleep(150);
    ck('竖屏点最小化收起卡片', await ev(`getComputedStyle(document.getElementById('asks')).display`), 'none');
    ck('竖屏最小化后控制条仍在', await ev(`document.getElementById('asksBarText').textContent`), '待回答 1 项');
    ck('竖屏最小化后标题徽标仍在', await ev(`(() => { const h = document.getElementById('headAsk'); return h && !h.hasAttribute('hidden') ? h.textContent.trim() : null; })()`), '⚑ 1');
    await ev(`document.getElementById('asksMin').click()`);
    await sleep(150);
    ckTrue('竖屏点展开恢复卡片', await ev(`getComputedStyle(document.getElementById('asks')).display !== 'none'`));
    const askH0 = await ev(`Math.round(document.getElementById('asks').getBoundingClientRect().height)`);
    const askNat = await ev(`(() => {
      const el = document.getElementById('asks');
      const prev = el.style.maxHeight;
      el.style.maxHeight = 'none';
      const h = Math.round(el.getBoundingClientRect().height);
      el.style.maxHeight = prev;
      return h;
    })()`);
    ckTrue('竖屏问询框默认由内容撑开', askH0 <= askNat + 1, askH0 + ' / ' + askNat);
    const dragAsksM = (dy, pid) => ev(`(() => {
      const bar = document.getElementById('asksBar');
      const r = bar.getBoundingClientRect();
      const x = r.left + 24;
      const y = r.top + r.height / 2;
      bar.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, cancelable: true, clientX: x, clientY: y, pointerId: ${pid} }));
      bar.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, cancelable: true, clientX: x, clientY: y + (${dy}), pointerId: ${pid} }));
      bar.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, cancelable: true, clientX: x, clientY: y + (${dy}), pointerId: ${pid} }));
      return true;
    })()`);
    await dragAsksM(60, 21);
    await sleep(150);
    const askH1 = await ev(`Math.round(document.getElementById('asks').getBoundingClientRect().height)`);
    ckTrue('竖屏向下拖动控制条问询框变矮', askH1 <= askH0 - 40, askH0 + ' -> ' + askH1);
    await dragAsksM(4000, 22);
    await sleep(100);
    ck('竖屏向下拖过头被最小高度兜住', await ev(`Math.round(document.getElementById('asks').getBoundingClientRect().height)`), 96);
    await dragAsksM(-4000, 23);
    await sleep(100);
    const askH2 = await ev(`Math.round(document.getElementById('asks').getBoundingClientRect().height)`);
    ckTrue('竖屏向上拖过头不超出卡片内容（不留空白）', askH2 === askNat, askH2 + ' / ' + askNat);
    ckTrue('竖屏拖高后消息区仍可见', (await ev(`Math.round(document.getElementById('messages').getBoundingClientRect().height)`)) >= 60);
    ckTrue('竖屏调整高度后仍无横向溢出', (await ev('document.documentElement.scrollWidth')) <= (await ev('innerWidth')) + 2);
    await ev(`localStorage.removeItem('ocs.asksH'); localStorage.removeItem('ocs.asksMin'); true`);
    cdp.close();

    /* ---------- 手机横屏 894x393（高度断点） ---------- */
    const cdpL = await startChrome(path.join(chrome, 'l'), '894,393');
    const evL = makeEval(cdpL);
    await cdpL.send('Emulation.setDeviceMetricsOverride', { width: 894, height: 393, deviceScaleFactor: 2, mobile: true });
    await cdpL.send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 5 });
    await cdpL.send('Page.navigate', { url: base + '/' });
    await sleep(2500);
    s = await evL(BASE);
    ckTrue('横屏列表无横向溢出 (sw=' + s.sw + ' vw=' + s.vw + ')', s.sw <= s.vw + 2);
    ck('横屏按触控高度档命中窄屏', s.btnFilters, 'flex');
    ck('横屏顶栏压成一行', s.topbar, 'grid');
    ckTrue('横屏顶栏一行高（≤64px）', (await evL(`Math.round(document.querySelector('.topbar').getBoundingClientRect().height)`)) <= 64);
    cdpL.close();

    /* ---------- 桌面 1440x900（不受影响） ---------- */
    const cdpD = await startChrome(path.join(chrome, 'd'), '1440,900');
    const evD = makeEval(cdpD);
    await cdpD.send('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
    await cdpD.send('Page.navigate', { url: base + '/' });
    await sleep(2500);
    s = await evD(BASE);
    ckTrue('桌面列表无横向溢出', s.sw <= s.vw + 2);
    ck('桌面不露出「筛选」按钮', s.btnFilters, 'none');
    ck('桌面次要筛选常显', s.nf, 'flex');
    ck('桌面列表行是表格行', s.tr, 'table-row');
    // headless Chrome 报告 hover:none，悬停隐藏规则无法在此触发，只校验按钮在行尾。
    ckTrue('桌面行尾有操作按钮', s.rowops && s.rowops.w >= 30 && s.rowops.h >= 30);
    await cdpD.send('Page.navigate', { url: base + '/s/' + SID });
    await sleep(2500);
    s = await evD(BASE);
    ckTrue('桌面会话页无横向溢出', s.sw <= s.vw + 2);
    ck('桌面顶栏常显', s.topbar, 'flex');
    ck('桌面输入区默认展开', s.compHidden, false);
    ck('桌面标签栏 36px', s.tabsH, 36);
    ck('桌面操作行平铺', s.opsBody, 'contents');
    ck('桌面不露出「操作」开关', s.opsBtn, 'none');
    ck('桌面上下文用量不进标题行', s.ctx && s.ctx.disp, 'none');
    ck('桌面静态跳转链接隐藏', s.jumpMobile, 'none');
    ckTrue('桌面贴底时浮动跳转不可见', s.jump && (s.jump.hidden || s.jump.disp === 'none'));
    const diffD = await evD(`(() => {
      const u = document.querySelector('.diff-auto .auto-unified');
      const sp = document.querySelector('.diff-auto .auto-split');
      return { u: u ? getComputedStyle(u).display : null, sp: sp ? getComputedStyle(sp).display : null };
    })()`);
    ck('桌面 diff 自动用并排视图', diffD, { u: 'none', sp: 'table' });
    await evD(`(() => {
      const el = document.getElementById('resizer-mid');
      const r = el.getBoundingClientRect();
      const y = r.top + 120;
      el.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, clientX: r.left + 4, clientY: y, pointerId: 5 }));
      el.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, clientX: r.left + 304, clientY: y, pointerId: 5 }));
      el.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, clientX: r.left + 304, clientY: y, pointerId: 5 }));
    })()`);
    await sleep(300);
    const diffNarrow = await evD(`(() => {
      const u = document.querySelector('.diff-auto .auto-unified');
      const sp = document.querySelector('.diff-auto .auto-split');
      return { u: u ? getComputedStyle(u).display : null, sp: sp ? getComputedStyle(sp).display : null };
    })()`);
    ck('加宽左栏后 diff 翻回统一', diffNarrow, { u: 'table', sp: 'none' });
    await evD(`(() => {
      const el = document.getElementById('resizer-mid');
      const r = el.getBoundingClientRect();
      el.dispatchEvent(new MouseEvent('dblclick', { bubbles: true, clientX: r.left + 4, clientY: r.top + 120 }));
    })()`);
    await sleep(300);
    const diffBack = await evD(`(() => {
      const u = document.querySelector('.diff-auto .auto-unified');
      const sp = document.querySelector('.diff-auto .auto-split');
      return { u: u ? getComputedStyle(u).display : null, sp: sp ? getComputedStyle(sp).display : null };
    })()`);
    ck('复位左栏后 diff 回到并排', diffBack, { u: 'none', sp: 'table' });
    await cdpD.send('Page.navigate', { url: base + '/s/' + SID + '/diff' });
    await sleep(1200);
    const dpageD = await evD(`(() => {
      const u = document.querySelector('.diff-auto .auto-unified');
      const sp = document.querySelector('.diff-auto .auto-split');
      return { u: u ? getComputedStyle(u).display : null, sp: sp ? getComputedStyle(sp).display : null };
    })()`);
    ck('桌面变更页自动用并排视图', dpageD, { u: 'none', sp: 'table' });

    /* 桌面超长标题行：徽标在标题省略号之后仍完整可见 */
    await cdpD.send('Page.navigate', { url: base + '/s/' + SID_ASK });
    await sleep(2500);
    const askD = await evD(`(() => {
      const row = document.querySelector('tr[data-id="${SID_ASK}"]');
      const tmain = row && row.querySelector('.tmain');
      const title = row && row.querySelector('.ttitle');
      const badge = row && row.querySelector('.ask-badge');
      const cell = row && row.querySelector('td.title');
      const head = document.getElementById('headAsk');
      const rect = (el) => { if (!el) return null; const r = el.getBoundingClientRect(); return { w: Math.round(r.width), h: Math.round(r.height), left: Math.round(r.left), right: Math.round(r.right) }; };
      return {
        sideDisp: getComputedStyle(document.querySelector('.side')).display,
        flex: tmain ? getComputedStyle(tmain).display : null,
        ellipsis: title ? getComputedStyle(title).textOverflow : null,
        titleRect: rect(title),
        badgeText: badge ? badge.textContent.trim() : null,
        badgeRect: rect(badge),
        cellRect: rect(cell),
        headHidden: head ? head.hasAttribute('hidden') : null,
        headText: head ? head.textContent.trim() : null,
      };
    })()`);
    ckTrue('桌面左栏可见', askD.sideDisp !== 'none');
    ck('桌面左栏行使用弹性标题布局', askD.flex, 'flex');
    ck('桌面长标题用省略号收尾', askD.ellipsis, 'ellipsis');
    ckTrue('长标题行的问询徽标仍完整可见',
      askD.badgeText === '⚑ 1' && askD.badgeRect && askD.badgeRect.w > 0 &&
      askD.badgeRect.right <= askD.cellRect.right + 1, JSON.stringify(askD));
    ckTrue('长标题在徽标左侧截断', askD.titleRect && askD.badgeRect && askD.titleRect.right <= askD.badgeRect.left + 1, JSON.stringify(askD));
    ckTrue('桌面标题行也显示问询徽标', askD.headHidden === false && askD.headText === '⚑ 1', JSON.stringify(askD));
    cdpD.close();
  } finally {
    await sleep(100);
    cleanup();
  }

  console.log('结果: ' + pass + ' 通过, ' + fail + ' 失败');
  process.exit(fail ? 1 : 0);
})().catch((e) => {
  console.error('环境/运行错误:', e && e.stack || e);
  process.exit(2);
});
