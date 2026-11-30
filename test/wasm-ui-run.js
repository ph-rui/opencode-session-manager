'use strict';
/* 会话页交互的浏览器级断言：拖拽分栏、Enter 发送、滚动记忆、提示条。
 *
 * 用无头 Chromium 经 CDP 打开一份与 SSR 会话页同构的夹具（id 与
 * templates/session.html 一致），加载 rust/static 下已生成的 wasm 资源，
 * 逐条验证 WASM 客户端的实际行为。不依赖线上 OpenCode 服务。
 *
 * 用法: node test/wasm-ui-run.js
 * 退出码: 0 全部通过;1 有失败。
 */
const fs = require('fs');
const os = require('os');
const path = require('path');
const http = require('http');
const { spawn } = require('child_process');

const ROOT = path.resolve(__dirname, '..');
const STATIC = path.join(ROOT, 'rust', 'static');
const CHROME = process.env.CHROME_BIN || path.join(
  os.homedir(), '.cache/ms-playwright/chromium-1134/chrome-linux/chrome');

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

const CSP = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; style-src 'self'";
const FIXTURE_CSS = `
body { margin: 0; font: 14px/1.5 sans-serif; }
.chat-shell { display: grid; grid-template-columns: 560px 16px minmax(0, 1fr); height: 600px; }
.chat-shell.side-open,
.chat-shell:has(.side:hover) { grid-template-columns: var(--side-w, 560px) 16px minmax(0, 1fr); }
.side { position: relative; background: #eee; overflow: hidden; }
.rz { position: relative; cursor: col-resize; touch-action: none; background: #ddd; }
.handle { position: absolute; top: 0; right: 0; width: 16px; height: 40px; }
.chat { display: flex; flex-direction: column; min-height: 0; }
#messages { flex: 1; overflow-y: auto; min-height: 0; }
.filler { height: 3000px; }
.jump[hidden] { display: none; }
#sendform { display: flex; gap: 8px; padding: 6px; }
#input { flex: 1; height: 40px; }
#toast { position: fixed; top: 52px; right: 16px; padding: 6px 12px; background: #2e6b31; color: #fff; }
#toast[hidden] { display: none; }
`;

const FIXTURE_HTML = (withToast) => `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<title>会话页交互夹具</title>
<link rel="stylesheet" href="/fixture.css">
</head>
<body class="chat-page">
<div class="chat-shell side-open" id="chat-shell" data-session-id="ses_test">
<aside class="side" id="listpane">
<a class="handle" id="btnList" href="?side=0">‹</a>
</aside>
<div class="rz" id="resizer-mid"></div>
<section class="chat" id="chatpane">
<div class="chat-body" id="messages"><div class="filler">消息正文</div></div>
<a class="jump" href="#latest" hidden>跳到最新</a>
<form method="post" action="/send" id="sendform">
<textarea name="text" id="input" rows="2" placeholder="输入消息后点发送"></textarea>
<button type="submit">发送</button>
</form>
</section>
</div>
${withToast ? '<div id="toast" class="ok" role="status">已发送</div>' : ''}
<script src="/ocs_wasm.js"></script>
</body>
</html>
`;

function serveFixture() {
  const wasmJs = fs.readFileSync(path.join(STATIC, 'ocs_wasm.js'));
  const wasmBin = fs.readFileSync(path.join(STATIC, 'ocs_wasm_bg.wasm'));
  return new Promise((resolve) => {
    const server = http.createServer((req, res) => {
      const url = new URL(req.url, 'http://127.0.0.1');
      const ok = (type, body) => {
        res.writeHead(200, {
          'content-type': type,
          'content-security-policy': CSP,
          'cache-control': 'no-store',
        });
        res.end(body);
      };
      if (url.pathname === '/ocs_wasm.js') return ok('text/javascript; charset=utf-8', wasmJs);
      if (url.pathname === '/ocs_wasm_bg.wasm') return ok('application/wasm', wasmBin);
      if (url.pathname === '/fixture.css') return ok('text/css; charset=utf-8', FIXTURE_CSS);
      if (url.pathname === '/') {
        return ok('text/html; charset=utf-8', FIXTURE_HTML(url.searchParams.has('ok')));
      }
      res.writeHead(404, { 'content-type': 'text/plain' });
      res.end('not found');
    });
    server.listen(0, '127.0.0.1', () => resolve(server));
  });
}

async function startChrome() {
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'ocs-wasm-ui-'));
  const child = spawn(CHROME, [
    '--headless=new', '--no-sandbox', '--disable-gpu', '--hide-scrollbars',
    '--disable-dev-shm-usage', '--remote-debugging-port=0',
    '--user-data-dir=' + profile,
    '--window-size=1440,900',
    'about:blank',
  ], { stdio: ['ignore', 'ignore', 'pipe'] });

  const portFile = path.join(profile, 'DevToolsActivePort');
  let port = 0;
  for (let i = 0; i < 150; i++) {
    if (fs.existsSync(portFile)) {
      port = Number(fs.readFileSync(portFile, 'utf8').split('\n')[0]);
      if (port) break;
    }
    await sleep(100);
  }
  if (!port) { child.kill(); throw new Error('Chrome 未启动: ' + CHROME); }

  const target = await (await fetch(`http://127.0.0.1:${port}/json/new?about:blank`, { method: 'PUT' })).json();
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });

  let seq = 0;
  const pending = new Map();
  const events = [];
  ws.onmessage = (ev) => {
    const msg = JSON.parse(ev.data);
    if (msg.id && pending.has(msg.id)) {
      const { resolve, reject } = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error) reject(new Error(JSON.stringify(msg.error)));
      else resolve(msg.result);
    } else if (msg.method) {
      events.push(msg);
    }
  };
  const send = (method, params = {}) => new Promise((resolve, reject) => {
    const id = ++seq;
    pending.set(id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params }));
  });
  const evalv = async (expression) => {
    const res = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (res.exceptionDetails) throw new Error(JSON.stringify(res.exceptionDetails));
    return res.result && res.result.value;
  };
  return { child, ws, send, evalv, events, close: () => { ws.close(); child.kill(); } };
}

(async () => {
  const server = await serveFixture();
  const pagePort = server.address().port;
  const base = `http://127.0.0.1:${pagePort}`;

  let chrome;
  try {
    chrome = await startChrome();
    const { send, evalv, events } = chrome;

    const open = async (url) => {
      await send('Page.navigate', { url });
      await sleep(1200);
      // wasm 实例化结束后 start() 才跑，多等一轮确认交互已接管。
      for (let i = 0; i < 20; i++) {
        if (await evalv(`document.querySelector('#input').placeholder.includes('Enter 发送')`)) break;
        await sleep(100);
      }
    };
    const atBottom = () => evalv(`(() => { const b = document.querySelector('#messages'); return b.scrollHeight - b.scrollTop - b.clientHeight < 2; })()`);

    await send('Page.enable');
    await send('Runtime.enable');
    await send('Log.enable');
    await send('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });

    /* 1. 首次进入 */
    await open(base + '/');
    ckTrue('首次进入贴在底部', await atBottom());
    ckTrue('脚本就位后提示 Enter 发送', (await evalv(`document.querySelector('#input').placeholder`)).includes('Enter 发送'));
    ckTrue('贴底时隐藏跳到最新', await evalv(`document.querySelector('.jump').hasAttribute('hidden')`));

    /* 2. 滚动记忆 */
    await evalv(`document.querySelector('#messages').scrollTop = 0`);
    await sleep(300);
    ckTrue('离开底部后显示跳到最新', !(await evalv(`document.querySelector('.jump').hasAttribute('hidden')`)));
    await open(base + '/');
    const top1 = await evalv(`Math.round(document.querySelector('#messages').scrollTop)`);
    ckTrue('滚到顶部后刷新仍在顶部', top1 < 5, top1);
    await evalv(`document.querySelector('#messages').scrollTop = document.querySelector('#messages').scrollHeight`);
    await sleep(300);
    await open(base + '/');
    ckTrue('滚到底部后刷新仍在底部', await atBottom());

    /* 3. 拖拽分栏 */
    const before = await evalv(`Math.round(document.querySelector('#listpane').getBoundingClientRect().width)`);
    await evalv(`(() => {
      const el = document.querySelector('#resizer-mid');
      const r = el.getBoundingClientRect();
      const y = r.top + 120;
      el.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, clientX: r.left + 4, clientY: y, pointerId: 1 }));
      el.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, clientX: r.left + 144, clientY: y, pointerId: 1 }));
      el.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, clientX: r.left + 144, clientY: y, pointerId: 1 }));
    })()`);
    await sleep(300);
    const after = await evalv(`Math.round(document.querySelector('#listpane').getBoundingClientRect().width)`);
    ckTrue('拖拽后分栏变宽', after > before + 80, { before, after });
    await open(base + '/');
    const afterReload = await evalv(`Math.round(document.querySelector('#listpane').getBoundingClientRect().width)`);
    ckTrue('刷新后宽度保持', Math.abs(afterReload - after) <= 2, { after, afterReload });

    const tooNarrow = await evalv(`(() => {
      const el = document.querySelector('#resizer-mid');
      const r = el.getBoundingClientRect();
      el.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, clientX: r.left + 4, clientY: r.top + 120, pointerId: 2 }));
      el.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, clientX: 0, clientY: r.top + 120, pointerId: 2 }));
      el.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, clientX: 0, clientY: r.top + 120, pointerId: 2 }));
      return Math.round(document.querySelector('#listpane').getBoundingClientRect().width);
    })()`);
    ckTrue('拖到窗口左侧不窄于 280', tooNarrow >= 280, tooNarrow);

    await evalv(`(() => {
      const el = document.querySelector('#resizer-mid');
      const r = el.getBoundingClientRect();
      el.dispatchEvent(new MouseEvent('dblclick', { bubbles: true, clientX: r.left + 4, clientY: r.top + 120 }));
    })()`);
    await sleep(200);
    const reset = await evalv(`Math.round(document.querySelector('#listpane').getBoundingClientRect().width)`);
    ckTrue('双击复位到 560', Math.abs(reset - 560) <= 2, reset);

    /* 4. 收起与恢复 */
    await evalv(`document.querySelector('#btnList').click()`);
    await sleep(200);
    ckTrue('点手柄收起左栏', !(await evalv(`document.querySelector('#chat-shell').classList.contains('side-open')`)));
    ckTrue('收起后写 cookie', (await evalv(`document.cookie`)).includes('ocs_side=0'));
    await open(base + '/');
    ckTrue('刷新后保持收起', !(await evalv(`document.querySelector('#chat-shell').classList.contains('side-open')`)));
    await evalv(`document.querySelector('#btnList').click()`);
    await sleep(200);
    ckTrue('再次点击展开', await evalv(`document.querySelector('#chat-shell').classList.contains('side-open')`));
    ckTrue('展开后 cookie 复位', (await evalv(`document.cookie`)).includes('ocs_side=1'));

    /* 5. Enter 发送 */
    await evalv(`(() => {
      window.__submitted = 0;
      document.querySelector('#sendform').addEventListener('submit', (e) => { e.preventDefault(); window.__submitted++; });
      const i = document.querySelector('#input');
      i.focus();
      i.value = '回车发送';
      i.setSelectionRange(i.value.length, i.value.length);
    })()`);
    await send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13 });
    await send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13 });
    await sleep(300);
    ck('Enter 提交表单', await evalv(`window.__submitted`), 1);

    await evalv(`(() => {
      window.__submitted = 0;
      const i = document.querySelector('#input');
      i.focus();
      i.value = '换行';
      i.setSelectionRange(i.value.length, i.value.length);
    })()`);
    await send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Enter', code: 'Enter', modifiers: 8, windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13 });
    await send('Input.dispatchKeyEvent', { type: 'char', text: '\n' });
    await send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Enter', code: 'Enter', modifiers: 8, windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13 });
    await sleep(300);
    ck('Shift+Enter 不提交', await evalv(`window.__submitted`), 0);

    /* 6. 提示条 */
    await open(base + '/?ok=' + encodeURIComponent('已发送'));
    ck('提示条显示服务端消息', await evalv(`document.querySelector('#toast').textContent`), '已发送');
    ck('提示条从地址栏移除 ok', await evalv(`location.search`), '');
    await sleep(2000);
    ckTrue('2.6 秒后提示条隐藏', await evalv(`document.querySelector('#toast').hasAttribute('hidden')`));

    /* 7. 页面无异常 */
    const errors = events.filter((e) => e.method === 'Runtime.exceptionThrown'
      || (e.method === 'Log.entryAdded' && e.params.entry.level === 'error'));
    ck('页面无脚本异常', errors, []);
  } finally {
    if (chrome) chrome.close();
    server.close();
  }

  console.log('结果: ' + pass + ' 通过, ' + fail + ' 失败');
  process.exit(fail ? 1 : 0);
})().catch((err) => {
  console.error('FAIL: 测试异常 —', err && err.message);
  console.log('结果: ' + pass + ' 通过, ' + (fail + 1) + ' 失败');
  process.exit(1);
});
