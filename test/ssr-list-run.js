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
    agent: 'build',
    model: { providerID: 'p', id: 'm1' },
    tokens: { input: 1234, output: 66 },
    location: { directory: '/proj/a' },
    metadata: { other: 'keep', sessionManager: { pinned: false } },
    time: { created: now - 3 * 86400000, updated: now - 120000, idle: now - 130000, busy: now - 125000 },
  },
  {
    id: 'ses_b1',
    title: 'Beta 会话',
    model: { providerID: 'anthropic', id: 'claude-x' },
    location: { directory: '/proj/b' },
    metadata: { sessionManager: { pinned: true } },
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
    agent: 'sub',
    location: { directory: '/proj/a' },
    time: { created: now - 60000, updated: now - 30000 },
  },
  {
    id: 'ses_grand',
    parentID: 'ses_child',
    title: '孙会话',
    location: { directory: '/proj/a' },
    time: { created: now - 20000, updated: now - 10000 },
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
  agent: 'build',
  model: { providerID: 'p', id: 'm1' },
  finish: 'stop',
  time: { created: now - 300000, completed: now - 240000 },
  content: [
    { type: 'reasoning', text: '先确认目录。' },
    { type: 'text', text: '目录里有一个 `<script>` 标签示例。' },
    { type: 'text', text: '运行结果:\n\n```sh\nls -l\n```\n\n完。' },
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
const MSG_EDIT = {
  id: 'msg_e',
  type: 'assistant',
  time: { created: now - 200000 },
  content: [
    {
      type: 'tool',
      name: 'edit',
      state: {
        status: 'completed',
        input: { filePath: '/proj/a/src/a.txt' },
        metadata: {
          files: [{
            file: 'src/a.txt',
            status: 'modified',
            additions: 2,
            deletions: 1,
            patch: '@@ -1 +1,2 @@\n-old\n+new\n+more',
          }],
        },
      },
    },
  ],
};

const MSG_OLD = {
  id: 'msg_o',
  type: 'user',
  time: { created: now - 900000 },
  text: '更早的消息内容',
};

const FORM_FIELDS = [
  { key: 'path', type: 'string', title: '路径', required: true, default: '/proj/a' },
  { key: 'count', type: 'integer', title: '数量', minimum: 1, maximum: 9 },
  { key: 'ok', type: 'boolean', title: '同意', default: true },
  { key: 'tags', type: 'multiselect', title: '标签', options: [{ value: 'x', label: 'X' }, { value: 'y', label: 'Y' }], default: ['x'] },
];

function startUpstream() {
  return new Promise((resolve) => {
    const state = { lastQuery: '', lastListQuery: '', lastRequest: null, requests: [], undoLong: false, messageQueries: [], fullList: false, force409: false, forkDelay: 0, statsTools: null, import409: 0, importIds: [], activePayload: null, failActive: false, failForm: false, failPerm: false, failMessage: false, failInbox: false, promptBodies: [], promptRewriteId: '', listFail: false, wtDeleteBlocked: false, wtStatusDown: false, coldModel: 0, coldAgent: 0, hideModelOnce: '', vcsFiles: [
      { file: '/proj/.wt/a/src/a.txt', status: 'modified', additions: 2, deletions: 1 },
      { file: '/proj/.wt/a/new.txt', status: 'added', additions: 5, deletions: 0 },
    ], inbox: [
      { id: 'msg_q1', sessionID: 'ses_a1', type: 'user', delivery: 'queue', payload: { text: '接着看下\n内存占用' } },
      { id: 'msg_q2', sessionID: 'ses_a1', type: 'user', delivery: 'steer', payload: { text: '先跑一遍测试' } },
    ] };
    const server = http.createServer((req, res) => {
      const chunks = [];
      req.on('data', (c) => chunks.push(c));
      req.on('end', () => {
        const u = new URL(req.url, 'http://x');
        const p = u.searchParams;
        const bodyText = Buffer.concat(chunks).toString('utf8');
        state.lastQuery = u.search;
        // 列表查询单独记一份：并发的 /api/model 等请求会覆盖 lastQuery。
        if (req.method === 'GET' && u.pathname === '/api/session') state.lastListQuery = u.search;
        state.lastRequest = { method: req.method, path: u.pathname, query: u.search, body: bodyText };
        state.requests.push(req.method + ' ' + u.pathname + u.search);
        const send = (code, obj) => {
          res.writeHead(code, { 'content-type': 'application/json' });
          res.end(obj === undefined ? '' : JSON.stringify(obj));
        };
        const sessionMatch = u.pathname.match(/^\/api\/session\/([^/]+)$/);
        if (req.method === 'DELETE' && sessionMatch) { send(204); return; }
        if (req.method === 'PATCH' && sessionMatch) {
          const item = SESSIONS.find((x) => x.id === sessionMatch[1]);
          if (item && bodyText) {
            try {
              const body = JSON.parse(bodyText);
              if (body.metadata) item.metadata = body.metadata;
            } catch (_) { /* 保持原样 */ }
          }
          send(204);
          return;
        }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/interrupt') { send(200, {}); return; }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/compact') {
          if (state.force409) send(409, { error: 'busy' });
          else send(200, {});
          return;
        }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/revert/stage') { send(200, {}); return; }
        if (req.method === 'DELETE' && u.pathname === '/api/session/ses_a1/revert') { send(204); return; }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/move') { send(204); return; }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/fork') {
          if (state.forkDelay > 0) setTimeout(() => send(200, { data: { id: 'ses_fork1' } }), state.forkDelay);
          else send(200, { data: { id: 'ses_fork1' } });
          return;
        }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/prompt') {
          let promptBody = {};
          try { promptBody = JSON.parse(bodyText || '{}'); } catch (_) {}
          state.promptBodies.push(promptBody);
          if (state.prompt409) send(409, { error: 'busy' });
          else send(200, { data: { id: state.promptRewriteId || promptBody.id || 'msg_s_a1' } });
          return;
        }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/command') { send(204); return; }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/model') { send(204); return; }
        if (req.method === 'POST' && u.pathname === '/api/session/ses_a1/agent') { send(204); return; }
        if (req.method === 'POST' && u.pathname === '/api/session') {
          send(200, { data: { id: 'ses_new1' } });
          return;
        }
        if (req.method === 'GET' && u.pathname === '/api/config') {
          send(200, [{ type: 'document', path: '/cfg/a.json', info: { model: 'p/m1', providers: { p: { name: 'P', models: { m1: {} } } } } }]);
          return;
        }
        if (req.method === 'GET' && u.pathname === '/api/mcp') {
          send(200, { data: [
            { name: 'pw', title: 'Playwright', status: { status: 'connected' } },
            { name: 'broken', status: { status: 'failed', error: 'boom' } },
          ] });
          return;
        }
        if (u.pathname.startsWith('/api/experimental/mcp/')) {
          if (req.method === 'PUT' || req.method === 'DELETE') { send(204); return; }
          if (req.method === 'POST') { send(204); return; }
        }
        if (req.method === 'GET' && u.pathname === '/api/skill') {
          send(200, { data: [{ id: 'sk1', name: '技能一', description: '技能说明', autoinvoke: true, path: '/sk.md', content: '' }] });
          return;
        }
        if (req.method === 'GET' && u.pathname === '/api/command') {
          send(200, { data: [{ name: 'compact', description: '压缩上下文' }] });
          return;
        }
        if (req.method === 'GET' && u.pathname === '/api/experimental/session/stats') {
          state.statsTools = u.searchParams.get('tools');
          send(200, { data: { sessions: 3, prompts: 7, steps: 9, activeDays: 2, cost: { amount: 1.5 } } });
          return;
        }
        if (req.method === 'GET' && u.pathname === '/api/project') {
          send(200, [{ id: 'p1', canonical: '/proj', name: '项目一' }]);
          return;
        }
        if (u.pathname === '/api/worktree') {
          if (req.method === 'GET') { send(200, [{ directory: '/proj/.wt/a', strategy: 'git' }]); return; }
          if (req.method === 'POST') { send(200, { directory: '/proj/.wt/new' }); return; }
          if (req.method === 'DELETE') {
            let wtBody = {};
            try { wtBody = bodyText ? JSON.parse(bodyText) : {}; } catch (_) {}
            if (!wtBody.force && state.wtDeleteBlocked) {
              send(409, { error: 'dirty worktree', data: { forceRequired: true } });
              return;
            }
            send(204);
            return;
          }
        }
        if (req.method === 'GET' && u.pathname === '/api/model') {
          if (state.coldModel > 0) {
            state.coldModel--;
            send(200, { data: [] });
            return;
          }
          const hide = state.hideModelOnce;
          state.hideModelOnce = '';
          const list = [
            { providerID: 'anthropic', modelID: 'claude-x', name: 'Claude X', type: 'chat', enabled: true, variants: [{ id: 'low' }, { id: 'high' }] },
            { providerID: 'openai', modelID: 'gpt-x', name: 'GPT X', type: 'chat', enabled: true },
            { providerID: 'openai', modelID: 'embed', name: 'Embed', type: 'embedding', enabled: true },
          ];
          send(200, { data: hide ? list.filter((m) => m.providerID + '/' + m.modelID !== hide) : list });
          return;
        }
        if (req.method === 'GET' && u.pathname === '/api/agent') {
          if (state.coldAgent > 0) {
            state.coldAgent--;
            send(200, { data: [] });
            return;
          }
          send(200, { data: [
            { id: 'build', name: 'Build', mode: 'primary' },
            { id: 'plan', name: 'Plan', mode: 'primary' },
            { id: 'hidden', name: 'Hidden', mode: 'primary', hidden: true },
            { id: 'sub', name: 'Sub', mode: 'subagent' },
          ] });
          return;
        }
        if (req.method === 'GET' && u.pathname === '/api/session/active') {
          if (state.failActive) send(500, { error: 'active boom' });
          else if (state.activePayload) send(200, { data: state.activePayload });
          else send(404, {});
          return;
        }
        if (req.method === 'GET' && u.pathname === '/api/vcs/diff') {
          const mode = p.get('mode');
          send(200, { data: [{
            file: 'src/v-' + mode + '.txt',
            patch: '@@ -1 +1 @@\n-old\n+new',
            additions: 1,
            deletions: 1,
            status: 'modified',
          }] });
          return;
        }
        if (req.method === 'GET' && u.pathname === '/api/vcs/status') {
          if (state.wtStatusDown) { send(500, { error: 'vcs down' }); return; }
          send(200, { data: state.vcsFiles });
          return;
        }
        if (req.method === 'GET' && u.pathname === '/api/vcs/branch') {
          send(200, { data: ['refs/heads/main', 'origin/dev'] });
          return;
        }
        if (req.method === 'GET' && u.pathname === '/api/vcs/base') {
          send(404, { error: 'choose' });
          return;
        }
        if (req.method === 'POST' && u.pathname === '/api/experimental/session/import') {
          try { state.importIds.push(JSON.parse(bodyText).info.id); } catch (_) { /* 忽略 */ }
          if (state.import409 > 0) {
            state.import409 -= 1;
            send(409, { error: 'exists' });
            return;
          }
          send(200, { data: { id: 'ses_imp1' } });
          return;
        }
        if (u.pathname === '/api/session/ses_a1/form') {
          if (req.method === 'POST') { send(200, { data: { id: 'frm_9' } }); return; }
          if (state.failForm) { send(500, { error: 'form boom' }); return; }
          send(200, { data: [{ id: 'frm_1', sessionID: 'ses_a1', title: '确认目录', fields: FORM_FIELDS }] });
          return;
        }
        if (u.pathname === '/api/session/ses_a1/form/frm_1') {
          if (req.method === 'DELETE') { send(204); return; }
          send(200, { data: { id: 'frm_1', sessionID: 'ses_a1', title: '确认目录', state: { status: 'pending' }, fields: FORM_FIELDS } });
          return;
        }
        if (u.pathname === '/api/session/ses_a1/form/frm_1/reply') { send(200, { data: {} }); return; }
        if (u.pathname === '/api/session/ses_a1/permission') {
          if (state.failPerm) { send(500, { error: 'perm boom' }); return; }
          send(200, { data: [{ id: 'per_1', sessionID: 'ses_a1', action: 'bash', resources: ['/tmp/a', '/tmp/b'], message: '需要执行' }] });
          return;
        }
        if (u.pathname === '/api/session/ses_a1/permission/per_1/reply') { send(200, {}); return; }
        if (u.pathname === '/api/session/ses_b1/form' || u.pathname === '/api/session/ses_b1/permission') {
          // 没有待答项的真实上游同样回 200 空表；上游失败才由代理回 204。
          send(200, { data: [] });
          return;
        }
        if (u.pathname === '/api/session/ses_a1/diff') {
          send(200, { data: [{
            file: 'src/a.txt',
            patch: '@@ -1 +1 @@\n-old line\n+new line',
            additions: 1,
            deletions: 1,
            status: 'modified',
          }] });
          return;
        }
        if (u.pathname === '/api/experimental/session/ses_a1/export') {
          const item = SESSIONS.find((x) => x.id === 'ses_a1');
          send(200, { data: { info: item, messages: [MSG_OLD, MSG_USER, MSG_ASSISTANT, MSG_EDIT] } });
          return;
        }
        if (u.pathname === '/api/session/ses_a1/inbox') {
          if (state.failInbox) send(500, { error: 'inbox boom' });
          else send(200, { data: state.inbox });
          return;
        }
        if (u.pathname.startsWith('/api/session/ses_a1/inbox/')) {
          const itemID = u.pathname.split('/').pop();
          if (req.method === 'PATCH') {
            const index = state.inbox.findIndex((x) => x.id === itemID);
            if (index >= 0) {
              try {
                const body = JSON.parse(bodyText);
                if (body.delivery) state.inbox[index].delivery = body.delivery;
              } catch (_) { /* 保持原样 */ }
            }
            send(204);
            return;
          }
          if (req.method === 'DELETE') {
            state.inbox = state.inbox.filter((x) => x.id !== itemID);
            send(204);
            return;
          }
        }
        if (u.pathname === '/api/session/ses_a1/message') {
          state.messageQueries.push(u.search);
          if (state.failMessage) { send(500, { error: 'message boom' }); return; }
          if (state.undoLong) {
            if (p.get('cursor') === 'u_old') {
              send(200, { data: [{ id: 'msg_u_long', type: 'user', time: { created: now - 500000 }, text: '更早的用户消息' }] });
            } else if (p.get('order') === 'desc' && !p.get('cursor')) {
              send(200, {
                data: [{ id: 'msg_a_latest', type: 'assistant', time: { created: now - 400000 }, content: [] }],
                cursor: { next: 'u_old' },
              });
            } else {
              send(400, { error: 'Cursor cannot be combined with order' });
            }
            return;
          }
          const body = p.get('cursor') === 'older'
            ? { data: [MSG_OLD] }
            : { data: [MSG_ASSISTANT, MSG_USER], cursor: { next: 'older' } };
          send(200, body);
          return;
        }
        if (u.pathname === '/api/session/ses_child/message') {
          send(200, { data: [] });
          return;
        }
        if (u.pathname === '/api/session/ses_b1/message') {
          send(200, { data: [] });
          return;
        }
        if (u.pathname === '/api/session/ses_a1/message/msg_a') {
          send(200, { data: MSG_ASSISTANT });
          return;
        }
        if (req.method === 'GET' && u.pathname === '/api/session') {
          if (state.listFail) { send(500, { error: 'upstream boom' }); return; }
          const archived = p.get('archived');
          const parent = p.get('parentID');
          // 不传 archived 表示全部；archived=true/false 才是过滤。
          let list = SESSIONS.filter((x) =>
            archived === null ? true : !!x.time.archived === (archived === 'true'),
          );
          if (parent === 'null') list = list.filter((x) => !x.parentID);
          else if (parent) list = list.filter((x) => x.parentID === parent);
          const search = (p.get('search') || '').toLowerCase();
          if (search) list = list.filter((x) => String(x.title || '').toLowerCase().includes(search));
          const dir = p.get('directory');
          if (dir) list = list.filter((x) => x.location && x.location.directory === dir);
          const order = p.get('order') || 'desc';
          list.sort((a, b) => (order === 'asc' ? a.time.updated - b.time.updated : b.time.updated - a.time.updated));
          let next = null;
          if (state.fullList) {
            list = list.slice(0, Number(p.get('limit') || list.length));
          } else if (p.get('cursor') === 'p2') {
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

  let tmp = null;
  let upstream = null;
  let proc = null;
  let cleaned = false;
  const cleanup = () => {
    if (cleaned) return;
    cleaned = true;
    try { if (proc) proc.child.kill('SIGKILL'); } catch (_) {}
    try { if (upstream) upstream.server.close(); } catch (_) {}
    try { if (tmp) fs.rmSync(tmp, { recursive: true, force: true }); } catch (_) {}
  };
  process.on('exit', cleanup);
  process.on('SIGINT', () => { cleanup(); process.exit(130); });
  process.on('SIGTERM', () => { cleanup(); process.exit(143); });
  process.on('SIGHUP', () => { cleanup(); process.exit(129); });

  tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'ocs-list-'));
  const binDir = path.join(tmp, 'bin');
  fs.mkdirSync(binDir, { recursive: true });
  fs.writeFileSync(path.join(tmp, 'service.json'), JSON.stringify({ password: 'test-pw' }));

  upstream = await startUpstream();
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
  proc = startProxy({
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
    ckTrue('列表页只加载一个同源脚本', (home.raw.match(/<script/g) || []).length === 1 && home.raw.includes('<script src="/ocs_wasm.js"></script>') && !home.raw.includes('<script>'));
    ckTrue('含 Alpha', home.raw.includes('Alpha 会话'));
    ckTrue('含 Beta', home.raw.includes('Beta 会话'));
    ckTrue('不含子会话', !home.raw.includes('子会话'));
    ckTrue('不含已归档', !home.raw.includes('href="/s/ses_ar"'));
    ckTrue('运行中徽标', home.raw.includes('运行中'));
    upstream.state.activePayload = { ses_b1: { type: 'retry' } };
    const retryHome = await request(port, 'GET', '/');
    ckTrue('活动状态补重试徽标', retryHome.raw.includes('◌ 重试中'));
    ckTrue('未在重试的行不带重试', retryHome.raw.split('◌ 重试中').length === 2);
    upstream.state.activePayload = null;
    ckTrue('下发 CSRF cookie', /ocs_csrf=[0-9a-f]{64}/.test(String(home.headers['set-cookie'])));
    ckTrue('CSRF cookie 一年有效', String(home.headers['set-cookie']).includes('Max-Age=31536000'));
    ckTrue('上游查询带 parentID=null', upstream.state.lastListQuery.includes('parentID=null'));
    ckTrue('上游查询带 archived=false', upstream.state.lastListQuery.includes('archived=false'));
    ckTrue('首页是两栏（左列表 + 分栏条 + 右会话区）', home.raw.includes('class="home-shell side-open"') && home.raw.includes('class="home-side"') && home.raw.includes('class="home-chat"') && home.raw.includes('id="resizer-mid"'));
    ckTrue('列表页分栏条带收起手柄', home.raw.includes('id="btnList"') && home.raw.includes('收起会话列表'));
    ckTrue('列表页默认展开时手柄链接收起', home.raw.includes('href="/?side=0"'));
    ckTrue('列表页左栏带 listpane 与状态行节点', home.raw.includes('id="listpane"') && home.raw.includes('id="listState"') && home.raw.includes('id="lsRetry"'));
    const homeSideClosed = await request(port, 'GET', '/?side=0');
    ck('side=0 正常渲染', homeSideClosed.status, 200);
    ckTrue('side=0 收起左栏', !homeSideClosed.raw.includes('home-shell side-open') && homeSideClosed.raw.includes('aria-expanded="false"'));
    ckTrue('收起时手柄链接展开', homeSideClosed.raw.includes('href="/?side=1"'));
    ckTrue('首页右栏是未选择会话空态', home.raw.includes('>未选择会话</h1>') && home.raw.includes('从左侧选择一个会话'));
    ckTrue('首页列表只有三列', home.raw.includes('>标题</th>') && home.raw.includes('>更新</th>') && home.raw.includes('>Tokens</th>') && !home.raw.includes('>模型</th>') && !home.raw.includes('>操作</th>'));
    ckTrue('首页标题固定为面板名', home.raw.includes('<title>OpenCode 会话管理器</title>'));
    ckTrue('列表行标题包在省略容器内', home.raw.includes('<div class="tmain"><span class="ttitle">Alpha 会话</span>'));
    ckTrue('首页列表不含行内操作（进会话页处理）', !home.raw.includes('action="/s/ses_a1/archive"') && !home.raw.includes('action="/s/ses_a1/pin"') && !home.raw.includes('href="/s/ses_a1/delete"'));
    ckTrue('列表显示置顶徽标', home.raw.includes('badge pin') && home.raw.includes('置顶'));
    ckTrue('置顶会话排在前面', home.raw.indexOf('Beta 会话') < home.raw.indexOf('Alpha 会话'));
    ckTrue('列表显示 Tokens 合计', home.raw.includes('>1,300<'));
    const headerEnd = home.raw.indexOf('</header>');
    const at = (needle) => home.raw.indexOf(needle);
    ckTrue('筛选条在顶栏内', at('class="topbar-form"') > 0 && at('class="topbar-form"') < headerEnd);
    ckTrue(
      '顶栏顺序为搜索新建导入刷新目录排序归档筛选计数状态',
      at('id="search"') < at('href="/new"') &&
        at('href="/new"') < at('href="/new#import"') &&
        at('id="search"') < at('id="dirFilter"') &&
        at('id="dirFilter"') < at('id="order"') &&
        at('id="order"') < at('id="showArchived"') &&
        at('id="showArchived"') < at('class="chip nf apply"') &&
        at('class="chip nf apply"') < at('id="count"') &&
        at('id="count"') < at('id="status"'),
    );
    // 新建在窄屏也常驻，不进「筛选」抽屉，所以不带 nf。
    ckTrue('顶栏有新建入口', home.raw.includes('class="chip primary" href="/new"'));
    ckTrue('顶栏有导入与刷新', home.raw.includes('href="/new#import"') && home.raw.includes('title="重新拉取会话列表"'));
    ckTrue('顶栏新建与导入可被脚本接管', home.raw.includes('id="btnNewOpen"') && home.raw.includes('id="btnImportOpen"'));
    ckTrue('列表页内嵌新建与导入弹窗',
      home.raw.includes('<dialog id="dlgNew"') && home.raw.includes('<dialog id="dlgImport"') && home.raw.includes('<dialog id="dlgBrowse"'));
    ckTrue('新建弹窗字段齐全',
      ['id="newDir"', 'id="newBrowse"', 'id="newWt"', 'id="newWtName"', 'id="newWtGen"', 'id="newTitle"', 'id="newAgent"', 'id="newModel"', 'id="newVariant"', 'id="newOk"']
        .every((needle) => home.raw.includes(needle)));
    ckTrue('目录弹窗字段齐全',
      ['id="browseUp"', 'id="browsePath"', 'id="browseQuick"', 'id="browseFilter"', 'id="browseList"', 'id="browseNewFolder"', 'id="browseNewName"', 'id="browsePick"']
        .every((needle) => home.raw.includes(needle)));
    ckTrue('导入弹窗字段齐全',
      ['id="importFile"', 'id="importDir"', 'id="importBrowse"', 'id="importOk"'].every((needle) => home.raw.includes(needle)));
    ckTrue('顶栏目录下拉含 Alpha 目录', home.raw.includes('<option value="/proj/a"'));
    ckTrue('顶栏计数文案', home.raw.includes('共') && home.raw.includes('个会话'));
    ckTrue('顶栏有连接状态', home.raw.includes('id="status"') && /class="status (ok|bad)"/.test(home.raw));
    ckTrue('无更新时不显示更新条', home.raw.includes('id="updateBar" hidden'));
    ckTrue('列表页有 What\'s new 弹窗', home.raw.includes('id="dlgWhatsNew"') && home.raw.includes('id="wnClose"'));
    ckTrue('顶栏有筛选提交按钮', home.raw.includes('class="chip nf apply"') && home.raw.includes('>筛选</button>'));
    const nextHref = (home.raw.match(/href="([^"]*cursor=p2[^"]*)"/) || [])[1];
    ckTrue('有下一页链接', !!nextHref);
    ckTrue('下一页链接不带 order', nextHref && !nextHref.includes('order='));

    /* 2. 搜索 */
    const search = await request(port, 'GET', '/?q=beta');
    ckTrue('搜索只留 Beta', search.raw.includes('Beta 会话') && !search.raw.includes('Alpha 会话'));

    /* 2a. 原位刷新片段 */
    const partial = await request(port, 'GET', '/?q=beta&partial=1');
    ck('片段接口 200', partial.status, 200);
    ckTrue('片段是 JSON', (partial.headers['content-type'] || '').startsWith('application/json'));
    const pv = JSON.parse(partial.raw);
    ckTrue('片段含左栏与匹配行', pv.side.includes('class="home-side"') && pv.side.includes('Beta 会话'));
    ckTrue('片段不含整页外壳', !pv.side.includes('<!doctype') && !pv.side.includes('home-chat'));
    ckTrue('片段含行操作按钮', pv.side.includes('class="rowops"'));
    ckTrue('片段含计数', pv.count.includes('共') && pv.count.includes('个会话'));
    ckTrue('片段含目录选项', pv.dirs.includes('<option value="/proj/b"'));
    ckTrue('片段刷新链接带当前筛选', pv.refresh.includes('q=beta'));
    const partialDir = JSON.parse((await request(port, 'GET', '/?dir=%2Fproj%2Fa&partial=1')).raw);
    ckTrue('片段保留目录选中', partialDir.dirs.includes('value="/proj/a" selected'));

    /* 2b. 上游失败时片段接口回 JSON 错误（前端内联「加载失败 + 重试」的数据源） */
    upstream.state.listFail = true;
    const partialFail = await request(port, 'GET', '/?q=beta&partial=1');
    ck('上游失败片段状态码透传', partialFail.status, 500);
    ckTrue('片段错误是 JSON', (partialFail.headers['content-type'] || '').startsWith('application/json'));
    const pfv = JSON.parse(partialFail.raw);
    ckTrue('片段错误带原因', String(pfv.error).startsWith('读取会话失败：'));
    ckTrue('片段错误不含 side 片段', pfv.side === undefined);
    upstream.state.listFail = false;
    const partialOk = await request(port, 'GET', '/?q=beta&partial=1');
    ckTrue('恢复后片段正常', partialOk.status === 200 && JSON.parse(partialOk.raw).side.includes('Beta 会话'));

    /* 3. 目录筛选 */
    const byDir = await request(port, 'GET', '/?dir=%2Fproj%2Fa');
    ckTrue('目录筛选含 Alpha', byDir.raw.includes('Alpha 会话'));
    ckTrue('目录筛选排除 Beta', !byDir.raw.includes('Beta 会话'));

    /* 4. 归档切换 */
    const archived = await request(port, 'GET', '/?archived=1');
    ckTrue('包含已归档时同时列出归档与未归档', /href="\/s\/ses_ar(\?[^"]*)?"/.test(archived.raw) && archived.raw.includes('Alpha 会话'));
    ckTrue('包含已归档时仍标已归档', archived.raw.includes('<span class="badge">已归档</span>'));
    ckTrue('包含已归档时不传上游 archived', !upstream.state.lastListQuery.includes('archived='));
    ckTrue('归档视图勾选归档框', archived.raw.includes('name="archived" value="1" checked'));
    ckTrue('未勾选时归档框不带 checked', home.raw.includes('id="showArchived" name="archived" value="1">'));

    /* 5. 排序 */
    const asc = await request(port, 'GET', '/?order=asc');
    ckTrue('升序查询下发 order=asc', upstream.state.lastListQuery.includes('order=asc'));
    ckTrue('升序页含 Beta', asc.raw.includes('Beta 会话'));
    ckTrue('升序首屏不含 Alpha', !asc.raw.includes('Alpha 会话'));

    /* 6. 翻页 */
    const page2 = await request(port, 'GET', '/?cursor=p2');
    ckTrue('第二页含剩余会话', page2.raw.includes('alert(1)'));
    ckTrue('第二页有回到最新', page2.raw.includes('回到最新'));
    ckTrue('有 cursor 时计数写本页', page2.raw.includes('本页') && page2.raw.includes('个会话'));

    /* 7. 转义 */
    const escaped = await request(port, 'GET', '/?dir=%2Fproj%2Fa');
    ckTrue('标题被转义', escaped.raw.includes('&#60;script&#62;alert(1)&#60;/script&#62;'));
    ckTrue('原始 script 未出现', !escaped.raw.includes('<script>alert(1)'));

    /* 8. 空结果 */
    const empty = await request(port, 'GET', '/?q=zzz');
    ckTrue('空结果提示', empty.raw.includes('没有匹配的会话'));

    /* 9. 会话页 */
    upstream.state.fullList = true;
    const session = await request(port, 'GET', '/s/ses_a1');
    ck('会话页 200', session.status, 200);
    ckTrue('会话页含标题', session.raw.includes('Alpha 会话'));
    ckTrue('会话页 title 不随会话名变化', session.raw.includes('<title>OpenCode 会话管理器</title>'));
    ckTrue('会话页含模型', session.raw.includes('p/m1'));
    ckTrue('会话页含目录', session.raw.includes('/proj/a'));
    ckTrue('会话页含状态', session.raw.includes('运行中'));
    ckTrue('会话页只加载一个同源脚本', session.raw.includes('<script src="/ocs_wasm.js"></script>') && (session.raw.match(/<script/g) || []).length === 1);
    ckTrue('会话页没有内联脚本', !session.raw.includes('<script>'));
    ckTrue('会话页带 wasm 数据属性', session.raw.includes('data-session-id="ses_a1"'));
    ckTrue('会话页有分栏与滚动锚点', session.raw.includes('id="resizer-mid"') && session.raw.includes('id="messages"') && session.raw.includes('id="input"'));
    ckTrue('会话页内联待答表单', session.raw.includes('class="ask ask-form"') && session.raw.includes('确认目录') && session.raw.includes('name="formID" value="frm_1"'));
    ckTrue('会话页表单回会话页', session.raw.includes('name="next" value="/s/ses_a1"'));
    ckTrue('会话页内联权限请求', session.raw.includes('class="ask ask-perm"') && session.raw.includes('name="requestID" value="per_1"'));
    ckTrue('会话页问询容器带拖动条与最小化按钮',
      session.raw.includes('<div id="asksWrap" class="asks-wrap">') &&
      session.raw.includes('<div class="asks-bar" id="asksBar" title="上下拖动调整高度">') &&
      session.raw.includes('<button type="button" class="asks-min" id="asksMin"') &&
      session.raw.includes('>待回答 2 项</span>'));
    ckTrue('会话页标题行显示待答问询数',
      session.raw.includes('<span id="headAsk" class="ask-badge head-ask" title="有待处理问询">⚑ 2</span>'));
    const noAskSession = await request(port, 'GET', '/s/ses_b1');
    ck('无问询会话页 200', noAskSession.status, 200);
    ckTrue('无问询会话隐藏标题行徽标与问询容器',
      noAskSession.raw.includes('<span id="headAsk" class="ask-badge head-ask" title="有待处理问询" hidden>⚑ 0</span>') &&
      /<div id="asksWrap" class="asks-wrap" hidden>/.test(noAskSession.raw) &&
      /<div id="asks" class="asks" data-h="[0-9a-f]+" hidden>/.test(noAskSession.raw));
    const noAskAsks = await request(port, 'GET', '/s/ses_b1/asks?h=stale');
    ck('无问询片段标隐藏', JSON.parse(noAskAsks.raw).hidden, true);
    ck('无问询片段为空', JSON.parse(noAskAsks.raw).html.trim(), '');
    ckTrue('会话页有图片预览框', session.raw.includes('id="dlgImage"') && session.raw.includes('id="imgView"') && session.raw.includes('id="imgViewClose"'));
    ckTrue('代码块带语言名与复制按钮',
      session.raw.includes('<div class="codeblock"><div class="cbhead"><span class="cblang">sh</span>') &&
      session.raw.includes('class="cbcopy"') && session.raw.includes('>复制</button>'));
    ckTrue('会话页有 What\'s new 弹窗', session.raw.includes('id="dlgWhatsNew"') && session.raw.includes('id="wnBody"') && session.raw.includes('id="wnClose"'));
    const askHash = (session.raw.match(/id="asks" class="asks" data-h="([0-9a-f]+)"/) || [])[1];
    ckTrue('会话页带问询指纹', !!askHash);
    const asksSame = await request(port, 'GET', '/s/ses_a1/asks?h=' + askHash);
    ck('问询未变 204', asksSame.status, 204);
    const asks = await request(port, 'GET', '/s/ses_a1/asks?h=stale');
    ck('问询变化 200', asks.status, 200);
    const asksBody = JSON.parse(asks.raw);
    ckTrue('问询片段含题目与选项', asksBody.html.includes('确认目录') && asksBody.html.includes('name="next" value="/s/ses_a1"'));
    ckTrue('问询片段带 CSRF', asksBody.html.includes('name="csrf" value="'));
    ckTrue('问询片段带新指纹', /[0-9a-f]{16}/.test(asksBody.h));
    const asksNext = await request(port, 'GET', '/s/ses_a1/asks?h=stale&next=' + encodeURIComponent('/s/ses_a1?side=0'));
    ckTrue('问询片段回同会话地址', JSON.parse(asksNext.raw).html.includes('name="next" value="/s/ses_a1?side=0"'));
    const asksEvil = await request(port, 'GET', '/s/ses_a1/asks?h=stale&next=' + encodeURIComponent('https://evil.example/'));
    ckTrue('问询片段拒绝外部地址', JSON.parse(asksEvil.raw).html.includes('name="next" value="/s/ses_a1"'));
    // 上游任一失败都不能当成「没有待答项」返回空片段，否则页面会清掉现有卡片。
    upstream.state.failForm = true;
    const asksFormFail = await request(port, 'GET', '/s/ses_a1/asks?h=stale');
    ck('问询表单上游失败 204', asksFormFail.status, 204);
    ck('问询表单失败不返回空片段', asksFormFail.raw, '');
    upstream.state.failForm = false;
    upstream.state.failPerm = true;
    const asksPermFail = await request(port, 'GET', '/s/ses_a1/asks?h=stale');
    ck('问询权限上游失败 204', asksPermFail.status, 204);
    ck('问询权限失败不返回空片段', asksPermFail.raw, '');
    upstream.state.failPerm = false;

    /* 9b. 待发送队列（inbox） */
    ckTrue('会话页显示待发送队列行', session.raw.includes('id="inbox"') && session.raw.includes('2 queued') && session.raw.includes('class="ibCount"'));
    ckTrue('待发送行头压掉换行', session.raw.includes('<span class="ibNext"> · 接着看下 内存占用</span>'));
    ckTrue('待发送行带待发送种类与正文', session.raw.includes('class="ib-kind">待发送') && session.raw.includes('title="接着看下\n内存占用"') && session.raw.includes('>接着看下\n内存占用</span>'));
    ckTrue('待发送行标出排队与插话', session.raw.includes('class="ib-delivery queue">排队') && session.raw.includes('class="ib-delivery steer">插话'));
    ckTrue('待发送行有改投递与取消', session.raw.includes('data-inbox-op="toggle"') && session.raw.includes('data-inbox-op="cancel"'));
    ckTrue('会话页带队列指纹', /id="ocsSession"[^>]*data-ib="[0-9a-f]{16}"/.test(session.raw));
    const inboxHash = (session.raw.match(/data-ib="([0-9a-f]{16})"/) || [])[1];
    // `/api/session/active` 404 是正常空表，其余上游失败都回 204 保留页面旧状态。
    const liveInbox = await request(port, 'GET', '/s/ses_a1/live?since=stale');
    ck('活动状态 404 时轮询正常', liveInbox.status, 200);
    const liveInboxBody = JSON.parse(liveInbox.raw);
    ck('轮询带新队列指纹', /^[0-9a-f]{16}$/.test(liveInboxBody.ib || ''), true);
    ck('轮询回传更旧消息游标', liveInboxBody.cursor, 'older');
    ckTrue('轮询片段含队列行', liveInboxBody.inbox.includes('2 queued') && liveInboxBody.inbox.includes('id="inbox"'));
    const liveInboxSame = await request(port, 'GET', '/s/ses_a1/live?since=stale&ib=' + inboxHash);
    ckTrue('队列未变不重传片段', JSON.parse(liveInboxSame.raw).inbox === '');
    const liveGrouped = await request(port, 'GET', '/s/ses_a1/live?since=stale&ex=1');
    ckTrue('轮询沿用探索并组', JSON.parse(liveGrouped.raw).html.includes('class="explore"'));
    const liveFlat = await request(port, 'GET', '/s/ses_a1/live?since=stale&ex=0');
    ckTrue('轮询可逐条显示探索', !JSON.parse(liveFlat.raw).html.includes('class="explore"'));
    upstream.state.inbox = upstream.state.inbox.slice(1);
    const liveInboxOne = await request(port, 'GET', '/s/ses_a1/live?since=stale&ib=' + inboxHash);
    ckTrue('队列变化后重传一条', JSON.parse(liveInboxOne.raw).inbox.includes('1 queued') && !JSON.parse(liveInboxOne.raw).inbox.includes('msg_q1'));
    const inboxPatch = await request(port, 'PATCH', '/api/session/ses_a1/inbox/msg_q2', {
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ delivery: 'queue' }),
    });
    ck('改投递返回 204', inboxPatch.status, 204);
    const inboxDelete = await request(port, 'DELETE', '/api/session/ses_a1/inbox/msg_q2');
    ck('取消待发送返回 204', inboxDelete.status, 204);
    upstream.state.failActive = true;
    const liveActiveFail = await request(port, 'GET', '/s/ses_a1/live?since=stale');
    ck('活动状态 500 时轮询 204', liveActiveFail.status, 204);
    ck('活动状态失败不返回片段', liveActiveFail.raw, '');
    upstream.state.failActive = false;
    upstream.state.failMessage = true;
    const liveMsgFail = await request(port, 'GET', '/s/ses_a1/live?since=stale');
    ck('消息上游失败时轮询 204', liveMsgFail.status, 204);
    ck('消息失败不返回片段', liveMsgFail.raw, '');
    upstream.state.failMessage = false;
    upstream.state.failInbox = true;
    const liveInboxFail = await request(port, 'GET', '/s/ses_a1/live?since=stale');
    ck('队列上游失败时轮询 204', liveInboxFail.status, 204);
    ck('队列失败不返回片段', liveInboxFail.raw, '');
    upstream.state.failInbox = false;
    upstream.state.inbox = [];
    const emptyInbox = await request(port, 'GET', '/s/ses_a1');
    ckTrue('队列为空时整块隐藏', emptyInbox.raw.includes('<div id="inbox" hidden>'));
    upstream.state.inbox = [
      { id: 'msg_q1', sessionID: 'ses_a1', type: 'user', delivery: 'queue', payload: { text: '接着看下\n内存占用' } },
      { id: 'msg_q2', sessionID: 'ses_a1', type: 'user', delivery: 'steer', payload: { text: '先跑一遍测试' } },
    ];
    ckTrue('CSP 放行同源 wasm', String(session.headers['content-security-policy']).includes("'wasm-unsafe-eval'") && String(session.headers['content-security-policy']).includes("connect-src 'self'"));
    const wasmJs = await request(port, 'GET', '/ocs_wasm.js');
    ck('wasm 胶水 200', wasmJs.status, 200);
    ckTrue('wasm 胶水类型', String(wasmJs.headers['content-type']).startsWith('text/javascript'));
    ckTrue('wasm 胶水加载模块', wasmJs.raw.includes('/ocs_wasm_bg.wasm'));
    const wasmBin = await request(port, 'GET', '/ocs_wasm_bg.wasm');
    ck('wasm 模块 200', wasmBin.status, 200);
    ck('wasm 模块类型', String(wasmBin.headers['content-type']), 'application/wasm');
    ckTrue('会话页是左列表右聊天两栏', session.raw.includes('class="chat-shell side-open"') && session.raw.includes('class="side"'));
    ckTrue('左栏表头是标题更新Tokens', session.raw.includes('class="side-table"') && session.raw.includes('>标题</th>') && session.raw.includes('>Tokens</th>'));
    ckTrue('左栏当前会话高亮', /<tr class="current"[^>]*data-id="ses_a1"/.test(session.raw) && session.raw.includes('class="tmain"'));
    const sideHtml = (session.raw.match(/<aside class="side" id="listpane">[\s\S]*?<\/aside>/) || [''])[0];
    const sideIds = [...sideHtml.matchAll(/<tr[^>]*data-id="([^"]+)"/g)].map((m) => m[1]);
    ckTrue('会话页左栏默认不含已归档', !sideIds.includes('ses_ar') && !sideHtml.includes('已归档会话'));
    ck('会话页左栏置顶会话排在前面', sideIds, ['ses_b1', 'ses_a1', 'ses_sc']);
    const sessionArchived = await request(port, 'GET', '/s/ses_a1?archived=1');
    const sideArchived = (sessionArchived.raw.match(/<aside class="side" id="listpane">[\s\S]*?<\/aside>/) || [''])[0];
    ckTrue('会话页含已归档时列出已归档会话', sideArchived.includes('data-id="ses_ar"') && sideArchived.includes('已归档会话'));
    ckTrue('会话页含已归档时不传上游 archived', !upstream.state.lastListQuery.includes('archived='));
    upstream.state.fullList = false;
    ckTrue('会话页左栏行标题包在省略容器内', session.raw.includes('<div class="tmain"><span class="ttitle">Alpha 会话</span>'));
    ckTrue('会话页筛选提交回会话页', session.raw.includes('class="topbar-form"') && session.raw.includes('action="/s/ses_a1"'));
    ckTrue('会话页不再有左栏筛选', !session.raw.includes('class="side-filters"'));
    ckTrue('会话页有 TUI 命令', session.raw.includes('opencode --session ses_a1') && session.raw.includes('/proj/a') && session.raw.includes('在 TUI 打开'));
    ckTrue('会话页有标签栏骨架', session.raw.includes('id="sessionTabs"') && session.raw.includes('id="tabStrip"'));
    ckTrue('首帧标签栏已可见', !/<nav id="sessionTabs"[^>]*\shidden[\s>]/.test(session.raw));
    ckTrue('首帧标签栏含当前会话', session.raw.includes('<div class="tab active" data-id="ses_a1"><a class="tabmain" draggable="false" href="/s/ses_a1" title="Alpha 会话" aria-current="page">') && session.raw.includes('<span class="tabtitle">Alpha 会话</span>'));
    ckTrue('标签项与 WASM 同构', session.raw.includes('<button type="button" class="tabx" title="关闭标签页" aria-label="关闭标签页">×</button>'));
    // 标签列表在浏览器本地，SSR 靠 cookie 拿到同一份列表，整页导航后标签栏
    // 首帧就是完整的一排，不会再等 WASM 补出其余标签。
    const tabsCookie = 'ocs_tabs=' + encodeURIComponent('ses_b\t乙 会话\nses_a1\tAlpha 会话');
    const tabbed = await request(port, 'GET', '/s/ses_a1', { headers: { cookie: tabsCookie } });
    ckTrue('首帧按 cookie 渲染全部标签', tabbed.raw.includes('data-id="ses_b"') && tabbed.raw.includes('data-id="ses_a1"'));
    ckTrue('cookie 里的标签顺序保留', tabbed.raw.indexOf('<div class="tab" data-id="ses_b"') < tabbed.raw.indexOf('<div class="tab active" data-id="ses_a1"'));
    ckTrue('当前会话标为 active', /<div class="tab active" data-id="ses_a1">/.test(tabbed.raw) && !/<div class="tab active" data-id="ses_b">/.test(tabbed.raw));
    const homeTabbed = await request(port, 'GET', '/', { headers: { cookie: tabsCookie } });
    ckTrue('首页右栏也按 cookie 渲染标签', homeTabbed.raw.includes('<a class="tabmain" draggable="false" href="/s/ses_b" title="乙 会话">') && homeTabbed.raw.includes('<a class="tabmain" draggable="false" href="/s/ses_a1" title="Alpha 会话">'));
    ckTrue('首页标签没有当前会话', !/<div class="tab active"/.test(homeTabbed.raw));
    ckTrue('首页没有标签时不占位', /<nav id="sessionTabs"[^>]*\shidden[\s>]/.test(home.raw));
    ckTrue('标签名进 title', tabbed.raw.includes('title="乙 会话"'));
    ckTrue('响应回写标签 cookie', String(tabbed.headers['set-cookie']).includes('ocs_tabs=' + encodeURIComponent('ses_b\t乙 会话')));
    const badTabs = await request(port, 'GET', '/s/ses_a1', { headers: { cookie: 'ocs_tabs=' + encodeURIComponent('bad id\t坏标签') } });
    ckTrue('cookie 里的坏 id 被丢掉', !badTabs.raw.includes('坏标签') && badTabs.raw.includes('data-id="ses_a1"'));
    const appended = await request(port, 'GET', '/s/ses_a1', { headers: { cookie: 'ocs_tabs=' + encodeURIComponent('ses_b\t乙 会话') } });
    ckTrue('当前会话不在列表时追加到最右边', appended.raw.indexOf('<div class="tab" data-id="ses_b"') < appended.raw.indexOf('<div class="tab active" data-id="ses_a1"') && String(appended.headers['set-cookie']).includes(encodeURIComponent('ses_b\t乙 会话\nses_a1\tAlpha 会话')));
    const manyTabs = Array.from({ length: 10 }, (_, i) => `ses_n${i}\t标签${i}`).join('\n');
    const capped = await request(port, 'GET', '/s/ses_a1', { headers: { cookie: 'ocs_tabs=' + encodeURIComponent(manyTabs) } });
    ck('标签最多 8 个', (capped.raw.match(/data-id="ses_n/g) || []).length, 7);
    ckTrue('丢掉最左边的标签', !capped.raw.includes('data-id="ses_n0"') && capped.raw.includes('data-id="ses_n9"'));
    ckTrue('会话页有标签数据节点', session.raw.includes('id="ocsSession" data-csrf="') && session.raw.includes('data-id="ses_a1" data-title="Alpha 会话"'));
    ckTrue('输入区收起按钮默认隐藏', session.raw.includes('id="btnComposer"') && session.raw.includes('hidden'));
    ckTrue('会话页有更新条位置', session.raw.includes('id="updateBar"'));
    ckTrue('左栏可回完整列表', session.raw.includes('>查看全部 →</a>'));
    ckTrue('有收起分栏手柄', session.raw.includes('class="handle"') && session.raw.includes('side=0'));
    const sideOpen = await request(port, 'GET', '/s/ses_a1?side=1');
    ckTrue('side=1 展开左栏', sideOpen.raw.includes('chat-shell side-open'));
    ckTrue('展开后写 cookie', String(sideOpen.headers['set-cookie']).includes('ocs_side=1'));
    ckTrue('展开后手柄切回收起', sideOpen.raw.includes('side=0'));
    const sideCookie = await request(port, 'GET', '/s/ses_a1', { headers: { cookie: 'ocs_side=1' } });
    ckTrue('cookie 记住展开', sideCookie.raw.includes('chat-shell side-open'));
    const sideClosed = await request(port, 'GET', '/s/ses_a1?side=0');
    ckTrue('side=0 收起左栏', !sideClosed.raw.includes('chat-shell side-open') && sideClosed.raw.includes('side=1'));
    ckTrue('有跳到最新按钮', session.raw.includes('class="jump"') && session.raw.includes('href="#latest"'));

    /* 10. 消息渲染 */
    const convo = await request(port, 'GET', '/s/ses_a1');
    ckTrue('会话页同样内嵌新建与导入弹窗', convo.raw.includes('<dialog id="dlgNew"') && convo.raw.includes('<dialog id="dlgImport"') && convo.raw.includes('<dialog id="dlgBrowse"'));
    ckTrue('会话页顶栏入口可被脚本接管', convo.raw.includes('id="btnNewOpen"') && convo.raw.includes('id="btnImportOpen"'));
    ck('带消息的会话页 200', convo.status, 200);
    ckTrue('按时间顺序:用户在前', convo.raw.indexOf('class="msg user"') < convo.raw.indexOf('class="msg assistant"'));
    ckTrue('用户正文按纯文本转义', convo.raw.includes('帮我看看 **这个** 目录'));
    ckTrue('正文里的 script 被转义', convo.raw.includes('&lt;script&gt;') && !convo.raw.includes('<script>'));
    ckTrue('工具卡片含名称与参数', convo.raw.includes('class="tool"') && convo.raw.includes('ls -l'));
    ckTrue('工具行有行首标记', convo.raw.includes('class="tmark"') && convo.raw.includes('$'));
    ckTrue('长输出完整给出', convo.raw.includes('x'.repeat(2500)) && !convo.raw.includes('内容已截断'));
    ckTrue('连续探索工具并组', convo.raw.includes('class="explore"') && convo.raw.includes('1 read, 1 search'));
    ckTrue('页面带探索并组偏好', convo.raw.includes('data-explore="1"'));
    const noExplore = await request(port, 'GET', '/s/ses_a1', { headers: { cookie: 'ocs_explore=0' } });
    ckTrue('cookie 关闭探索并组', !noExplore.raw.includes('class="explore"') && !noExplore.raw.includes('1 read, 1 search'));
    ckTrue('关闭后逐条显示探索工具', noExplore.raw.includes('>Read<') && noExplore.raw.includes('>Grep<'));
    ckTrue('关闭后页面记下偏好', noExplore.raw.includes('data-explore="0"'));
    ckTrue('改动卡片默认按宽度输出两套', convo.raw.includes('class="diff-auto"') && convo.raw.includes('diff auto-unified') && convo.raw.includes('diff split auto-split'));
    ckTrue('diff 增删行着色', convo.raw.includes('<tr class="del">') && convo.raw.includes('<tr class="add">'));
    ckTrue('diff 行文本', convo.raw.includes('two') && convo.raw.includes('TWO'));
    ckTrue('write 显示正文与路径', convo.raw.includes('hello write') && convo.raw.includes('new.txt'));
    ckTrue('超长正文完整给出', convo.raw.includes('Z'.repeat(13000)) && !convo.raw.includes('已截断'));
    ckTrue('有更早的消息链接', convo.raw.includes('加载更旧消息'));
    ckTrue('思考块默认收起', convo.raw.includes('class="reasoning"') && !convo.raw.includes('class="reasoning" open'));
    ckTrue('消息行头有标记与身份', convo.raw.includes('class="marker"') && convo.raw.includes('>你</span>') && convo.raw.includes('>助手</span>'));
    ckTrue('输入区在聊天栏底部', convo.raw.includes('class="chat-composer"') && convo.raw.includes('class="cinput"'));

    const thinkHide = await request(port, 'GET', '/s/ses_a1', { headers: { cookie: 'ocs_thinking=hide' } });
    ckTrue('cookie 收起思考块', !thinkHide.raw.includes('class="reasoning" open'));
    const thinkShow = await request(port, 'GET', '/s/ses_a1?thinking=show', { headers: { cookie: 'ocs_thinking=hide' } });
    ckTrue('查询参数覆盖 cookie', thinkShow.raw.includes('class="reasoning" open'));

    const split = await request(port, 'GET', '/s/ses_a1?diff=split');
    ckTrue('并排视图表格', split.raw.includes('class="diff split"'));
    ckTrue('并排把删增配成一行', split.raw.includes('<tr class="change">'));
    ckTrue('并排保留统一入口', split.raw.includes('统一'));
    ckTrue('显式并排不再输出自动双套', !split.raw.includes('diff-auto'));
    const unifiedDiff = await request(port, 'GET', '/s/ses_a1?diff=unified');
    ckTrue('显式统一只输出统一表', unifiedDiff.raw.includes('class="diff"') && !unifiedDiff.raw.includes('diff split') && !unifiedDiff.raw.includes('diff-auto'));
    const autoDiff = await request(port, 'GET', '/s/ses_a1?diff=auto');
    ckTrue('显式 auto 输出两套', autoDiff.raw.includes('diff-auto') && autoDiff.raw.includes('auto-split'));
    ckTrue('自动档视图链接不锁定', autoDiff.raw.includes('自动 ·'))

    const older = await request(port, 'GET', '/s/ses_a1?cursor=older');
    ckTrue('翻到更早一页', older.raw.includes('更早的消息内容'));
    ckTrue('更早一页有回到最新', older.raw.includes('回到最新'));

    const partHref = '/s/ses_a1/part/msg_a/3';
    const part = await request(port, 'GET', partHref);
    ck('全文页 200', part.status, 200);
    ckTrue('全文页含完整输出', part.raw.includes('x'.repeat(2500)) && !part.raw.includes('内容已截断'));
    const badPart = await request(port, 'GET', '/s/ses_a1/part/msg_nope/0');
    ck('不存在的 part 404', badPart.status, 404);

    /* 11. 未知会话与非法 ID */
    // 脚本请求（fetch 带 Sec-Fetch-Mode: same-origin）仍拿 404 自己处理。
    const missing = await request(port, 'GET', '/s/ses_zzz', { headers: { 'sec-fetch-mode': 'same-origin' } });
    ck('未知会话（脚本）404', missing.status, 404);
    ckTrue('未知会话提示', missing.raw.includes('会话不存在'));
    // 不发 Sec-Fetch-* 的客户端（旧内核、内嵌 WebView、代理剥头）按整页处理：
    // 不能把用户留在错误页上（2026-12-09 录屏复现）。
    const missingNav = await request(port, 'GET', '/s/ses_zzz');
    ck('未知会话（无 Sec-Fetch）303', missingNav.status, 303);
    ck('未知会话（无 Sec-Fetch）回列表页', missingNav.headers.location.startsWith('/?'), true);
    const badId = await request(port, 'GET', '/s/..%2Fetc', { headers: { 'sec-fetch-mode': 'same-origin' } });
    ck('非法 ID（脚本）404', badId.status, 404);
    const badIdNav = await request(port, 'GET', '/s/..%2Fetc');
    ck('非法 ID（无 Sec-Fetch）303', badIdNav.status, 303);

    /* 11b. 整页导航到已删除的会话：回列表页并清理标签 */
    const deadTabsCookie = 'ocs_tabs=' + encodeURIComponent('ses_a1\tAlpha 会话\nses_ghost\t已删除');
    const deadNav = await request(port, 'GET', '/s/ses_ghost?q=Alpha&order=asc', {
      headers: { 'sec-fetch-mode': 'navigate', cookie: deadTabsCookie },
    });
    ck('整页导航到已删除会话 303', deadNav.status, 303);
    const deadUrl = new URL('http://x' + deadNav.headers.location);
    ck('回列表页', deadUrl.pathname, '/');
    ck('保留列表筛选', [deadUrl.searchParams.get('q'), deadUrl.searchParams.get('order')], ['Alpha', 'asc']);
    ck('带不存在提示', deadUrl.searchParams.get('err'), '会话不存在，已关闭该标签。');
    ck('带待清理标签', deadUrl.searchParams.get('dead'), 'ses_ghost');
    const deadCookies = [].concat(deadNav.headers['set-cookie'] || []);
    const keptTabs = deadCookies.find((c) => c.startsWith('ocs_tabs='));
    const keptText = keptTabs ? decodeURIComponent(keptTabs.split(';')[0].slice('ocs_tabs='.length)) : '';
    ckTrue('标签 cookie 一并清理', !!keptTabs && keptText.includes('ses_a1') && !keptText.includes('ses_ghost'));
    const deadFetch = await request(port, 'GET', '/s/ses_ghost', { headers: { 'sec-fetch-mode': 'same-origin' } });
    ck('脚本请求仍是 404', deadFetch.status, 404);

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
    const act = (path, extra, cookieText) => request(port, 'POST', path, {
      headers: {
        'content-type': 'application/x-www-form-urlencoded',
        origin: 'http://127.0.0.1:' + port,
        cookie: cookieText || cookie,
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

    upstream.state.undoLong = true;
    upstream.state.messageQueries = [];
    const undoLong = await act('/s/ses_a1/undo');
    ck('长回合撤销 303', undoLong.status, 303);
    ck('长回合撤销用分页找到的用户消息', JSON.parse(upstream.state.lastRequest.body).messageID, 'msg_u_long');
    const undoQueries = upstream.state.messageQueries;
    ckTrue('长回合撤销首屏按倒序取 100 条',
      undoQueries.length > 0 && undoQueries[0].includes('limit=100') && undoQueries[0].includes('order=desc') && !undoQueries[0].includes('cursor='),
      undoQueries);
    ckTrue('长回合撤销后续页只带游标',
      undoQueries.length > 1 && undoQueries[1].includes('cursor=u_old') && !undoQueries[1].includes('order='),
      undoQueries);
    upstream.state.undoLong = false;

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

    const pinned = await act('/s/ses_a1/pin', { back: 'list' });
    ckTrue('置顶回列表', pinned.headers.location.startsWith('/?ok='));
    const pinBody = JSON.parse(upstream.state.lastRequest.body);
    ck('置顶写入 metadata', pinBody.metadata.sessionManager.pinned, true);
    ck('置顶保留其它 metadata', pinBody.metadata.other, 'keep');
    await act('/s/ses_a1/pin');
    ck('再次置顶取消', JSON.parse(upstream.state.lastRequest.body).metadata.sessionManager.pinned, false);

    const archivedFromList = await act('/s/ses_a1/archive', { back: 'list' });
    ckTrue('列表归档回列表', archivedFromList.headers.location.startsWith('/?ok='));
    const archiveBody = JSON.parse(upstream.state.lastRequest.body);
    ckTrue('归档写入 metadata', !!archiveBody.metadata.ocs.archived);
    ckTrue('归档不写顶层 archived', !('archived' in archiveBody));
    await act('/s/ses_a1/archive');
    ckTrue('归档请求体仍只写 metadata', !!JSON.parse(upstream.state.lastRequest.body).metadata.ocs.archived);
    await act('/s/ses_a1/unarchive');
    ck('取消归档请求体', JSON.parse(upstream.state.lastRequest.body).archived, false);
    ckTrue('取消归档同时清 metadata',
      !JSON.parse(upstream.state.lastRequest.body).metadata.ocs);

    const fork = await act('/s/ses_a1/fork');
    ck('分叉 303', fork.status, 303);
    ckTrue('分叉跳到新会话', fork.headers.location.startsWith('/s/ses_fork1?ok='));
    ckTrue('整段分叉不带 before', !('before' in JSON.parse(upstream.state.lastRequest.body)));

    const forkBefore = await act('/s/ses_a1/fork', { before: 'msg_u' });
    ck('按消息分叉 303', forkBefore.status, 303);
    ck('按消息分叉带 before', JSON.parse(upstream.state.lastRequest.body).before, 'msg_u');

    // 大会话在上游复制历史可能远超默认 10 秒写超时：服务端分叉动作单独放宽。
    upstream.state.forkDelay = 10500;
    const slowForkStart = Date.now();
    const slowFork = await act('/s/ses_a1/fork');
    const slowForkMs = Date.now() - slowForkStart;
    upstream.state.forkDelay = 0;
    ck('慢分叉 303', slowFork.status, 303);
    ckTrue('慢分叉耗时超过默认写超时', slowForkMs >= 10000);
    ckTrue('慢分叉跳到新会话', slowFork.headers.location.startsWith('/s/ses_fork1?ok='));

    upstream.state.lastRequest = null;
    const badFork = await act('/s/ses_a1/fork', { before: 'https://evil.example/x' });
    ckTrue('非法分叉点被拒', badFork.headers.location.includes('err='));
    ck('非法分叉点不打上游', upstream.state.lastRequest, null);

    upstream.state.force409 = true;
    const busy = await act('/s/ses_a1/compact');
    ckTrue('409 转成错误提示', busy.headers.location.includes('err='));
    ckTrue('409 提示会话正忙', decodeURIComponent(busy.headers.location).includes('会话正忙'));
    upstream.state.force409 = false;

    const confirmPage = await request(port, 'GET', '/s/ses_a1/delete');
    ck('删除确认页 200', confirmPage.status, 200);
    ckTrue('确认页含会话标题', confirmPage.raw.includes('Alpha 会话'));
    ckTrue('确认页表单指向删除', confirmPage.raw.includes('/s/ses_a1/delete'));
    ckTrue('会话页进入时取消回会话', confirmPage.raw.includes('href="/s/ses_a1">取消</a>'));
    ckTrue('会话页带删除确认弹窗', convo.raw.includes('id="dlgDelete"'));
    ckTrue('会话页删除链接留给无脚本', convo.raw.includes('href="/s/ses_a1/delete"'));
    const listPage = await request(port, 'GET', '/');
    ckTrue('列表页也带删除确认弹窗', listPage.raw.includes('id="dlgDelete"'));
    const confirmBack = await request(port, 'GET', '/s/ses_a1/delete?back=list');
    ckTrue('列表进入时返回列表', confirmBack.raw.includes('<a href="/">返回列表</a>'));
    ckTrue('列表进入时取消回列表', confirmBack.raw.includes('href="/">取消</a>'));
    const goneTabs = 'ocs_tabs=' + encodeURIComponent('ses_a1\tAlpha 会话\nses_b\t乙 会话');
    const deleted = await act('/s/ses_a1/delete', {}, cookie + '; ' + goneTabs);
    const delUrl = new URL('http://x' + deleted.headers.location);
    ck('删除 303 回列表', delUrl.pathname, '/');
    ck('删除回列表带提示', delUrl.searchParams.get('ok'), '已删除会话');
    ck('删除带待清理标签', delUrl.searchParams.get('drop'), 'ses_a1');
    const delCookies = [].concat(deleted.headers['set-cookie'] || []);
    const delTabLine = delCookies.find((c) => c.startsWith('ocs_tabs='));
    const delTabText = delTabLine ? decodeURIComponent(delTabLine.split(';')[0].slice('ocs_tabs='.length)) : '';
    ckTrue('删除时标签 cookie 一并清理', !!delTabLine && delTabText.includes('ses_b') && !delTabText.includes('ses_a1'));
    ck('删除发 DELETE', upstream.state.lastRequest.method + ' ' + upstream.state.lastRequest.path, 'DELETE /api/session/ses_a1');

    /* 13a. 家族页 */
    ckTrue('会话页有家族链接', convo.raw.includes('/s/ses_a1/family'));
    const family = await request(port, 'GET', '/s/ses_a1/family');
    ck('家族页 200', family.status, 200);
    ckTrue('家族页列出子会话', family.raw.includes('子会话') && family.raw.includes('/s/ses_child'));
    ckTrue('家族页列出孙会话', family.raw.includes('孙会话') && family.raw.includes('class="d1"'));
    const timeline = await request(port, 'GET', '/s/ses_a1/timeline');
    ck('时间线 200', timeline.status, 200);
    ckTrue('时间线链接到消息锚点', timeline.raw.includes('/s/ses_a1#msg_u'));
    ckTrue('时间线含用户消息', timeline.raw.includes('帮我看看') && timeline.raw.includes('更早的消息内容'));
    ckTrue('时间线最新在前', timeline.raw.indexOf('帮我看看') < timeline.raw.indexOf('更早的消息内容'));
    const parentFamily = await request(port, 'GET', '/s/ses_child/family');
    ck('子会话家族页 200', parentFamily.status, 200);
    ckTrue('家族页显示父链', parentFamily.raw.includes('Alpha 会话') && parentFamily.raw.includes('class="chain"'));
    ckTrue('家族页显示孙会话', parentFamily.raw.includes('孙会话'));

    /* 13c. 变更页 */
    ckTrue('会话页有变更链接', convo.raw.includes('/s/ses_a1/diff'));
    const diffPage = await request(port, 'GET', '/s/ses_a1/diff');
    ck('变更页 200', diffPage.status, 200);
    ckTrue('变更页列出文件', diffPage.raw.includes('src/a.txt') && diffPage.raw.includes('+1'));
    ckTrue('变更页默认自动输出两套', diffPage.raw.includes('diff-scope') && diffPage.raw.includes('diff auto-unified') && diffPage.raw.includes('diff split auto-split') && diffPage.raw.includes('class="hl">new</span>'));
    const unifiedDiffPage = await request(port, 'GET', '/s/ses_a1/diff?view=unified');
    ckTrue('变更页显式统一单套', unifiedDiffPage.raw.includes('<table class="diff">') && !unifiedDiffPage.raw.includes('diff-auto'));
    const splitDiff = await request(port, 'GET', '/s/ses_a1/diff?view=split&from=msg_u');
    ckTrue('变更页并排视图', splitDiff.raw.includes('table class="diff split"') && splitDiff.raw.includes('class="hl">old</span>'));
    ckTrue('变更页显式并排单套', !splitDiff.raw.includes('diff-auto'));
    ckTrue('并排切换保留区间', splitDiff.raw.includes('from=msg_u') && splitDiff.raw.includes('区间'));
    ckTrue('变更查询带上游 from', upstream.state.requests.some((r) => r.includes('/diff?') && r.includes('from=msg_u')));
    const changes = await request(port, 'GET', '/s/ses_a1/changes');
    ck('变更总览 200', changes.status, 200);
    ckTrue('变更总览合并文件', changes.raw.includes('src/a.txt') && changes.raw.includes('+2') && changes.raw.includes('-1'));
    ckTrue('变更总览显示补丁', changes.raw.includes('>more<'));
    ckTrue('会话页有总览链接', convo.raw.includes('/s/ses_a1/changes'));

    ckTrue('变更总览有来源切换', changes.raw.includes('来源：') && changes.raw.includes('/s/ses_a1/changes?mode=working'));
    upstream.state.lastRequest = null;
    const changesWorking = await request(port, 'GET', '/s/ses_a1/changes?mode=working');
    ck('变更总览未提交 200', changesWorking.status, 200);
    ck('未提交走 vcs/diff', upstream.state.lastRequest.path, '/api/vcs/diff');
    const workingQuery = new URLSearchParams(upstream.state.lastRequest.query);
    ck('未提交带目录', workingQuery.get('location[directory]'), '/proj/a');
    ck('未提交带模式', workingQuery.get('mode'), 'working');
    ck('未提交带 context', workingQuery.get('context'), '3');
    ckTrue('未提交渲染文件', changesWorking.raw.includes('src/v-working.txt') && changesWorking.raw.includes('>new<'));

    upstream.state.lastRequest = null;
    const changesBranch = await request(port, 'GET', '/s/ses_a1/changes?mode=branch');
    ck('无基线时提示选择', changesBranch.status, 200);
    ckTrue('无基线回退到分支列表', changesBranch.raw.includes('选择对比分支') &&
      changesBranch.raw.includes('refs/heads/main') === false && changesBranch.raw.includes('>main<'));
    ckTrue('无基线不打 vcs/diff', upstream.state.requests.filter((x) => x.startsWith('GET /api/vcs/diff')).length === 1);

    const changesBased = await request(port, 'GET', '/s/ses_a1/changes?mode=branch&base=refs%2Fheads%2Fmain');
    const basedQuery = new URLSearchParams(upstream.state.lastRequest.query);
    ck('选基线后走 vcs/diff', upstream.state.lastRequest.path, '/api/vcs/diff');
    ck('带基线 ref', basedQuery.get('base'), 'refs/heads/main');
    ck('基线模式 branch', basedQuery.get('mode'), 'branch');
    ckTrue('页面显示对比基线', changesBased.raw.includes('对比 main'));

    upstream.state.lastRequest = null;
    const badDiff = await request(port, 'GET', '/s/ses_a1/diff?from=bad/x');
    ck('非法消息 ID 400', badDiff.status, 400);

    /* 13b. 导出 */
    const exportMd = await request(port, 'GET', '/s/ses_a1/export.md');
    ck('导出 Markdown 200', exportMd.status, 200);
    ckTrue('导出 Markdown 类型', String(exportMd.headers['content-type']).startsWith('text/markdown'));
    ckTrue('导出作为附件下载', String(exportMd.headers['content-disposition']).includes('attachment; filename="session-ses_a1.md"'));
    ckTrue('导出含标题', exportMd.raw.includes('# Alpha 会话'));
    ckTrue('导出含用户消息', exportMd.raw.includes('## 用户') && exportMd.raw.includes('帮我看看'));
    ckTrue('导出含工具行', exportMd.raw.includes('- **bash**'));
    ckTrue('导出默认不含思考', !exportMd.raw.includes('先确认目录'));

    const exportThink = await request(port, 'GET', '/s/ses_a1/export.md?thinking=show');
    ckTrue('导出可选思考', exportThink.raw.includes('> **思考**') && exportThink.raw.includes('先确认目录'));
    const exportNoTools = await request(port, 'GET', '/s/ses_a1/export.md?tools=hide');
    ckTrue('导出可关闭工具行', !exportNoTools.raw.includes('- **bash**'));

    const exportJson = await request(port, 'GET', '/s/ses_a1/export.json');
    ck('导出 JSON 200', exportJson.status, 200);
    ckTrue('导出 JSON 类型', String(exportJson.headers['content-type']).startsWith('application/json'));
    const exportPayload = JSON.parse(exportJson.raw);
    ck('导出 JSON 带会话 ID', exportPayload.data.info.id, 'ses_a1');
    ck('导出 JSON 带全部消息', exportPayload.data.messages.length, 4);

    /* 14. 提示 */
    const listFlash = await request(port, 'GET', '/?ok=%E5%B7%B2%E5%88%A0%E9%99%A4%E4%BC%9A%E8%AF%9D');
    ckTrue('列表显示成功提示', listFlash.raw.includes('已删除会话'));
    const sessionFlash = await request(port, 'GET', '/s/ses_a1?err=%E4%BC%9A%E8%AF%9D%E6%AD%A3%E5%BF%99');
    ckTrue('会话页显示错误提示', sessionFlash.raw.includes('会话正忙') && sessionFlash.raw.includes('id="toast"') && sessionFlash.raw.includes('class="bad"'));

    /* 15. 发送与命令 */
    ckTrue('会话页有发送表单', convo.raw.includes('/s/ses_a1/send') && convo.raw.includes('<textarea name="text"'));
    ckTrue('输入框不再限制粘贴长度', !/<textarea[^>]*id="input"[^>]*maxlength=/.test(convo.raw));
    ckTrue('顶层会话的父会话为空', convo.raw.includes('data-parent=""'));
    ckTrue('用户消息带创建时刻', convo.raw.includes('data-created="' + (now - 600000) + '"'));
    const childPage = await request(port, 'GET', '/s/ses_child');
    ck('子会话页 200', childPage.status, 200);
    ckTrue('子会话页带父会话 ID', childPage.raw.includes('data-parent="ses_a1"'));

    /* 13c. 页内导出与技能界面 */
    const exportDlg = convo.raw.includes('id="dlgExport"') &&
      convo.raw.includes('id="exportFormatMarkdown"') &&
      convo.raw.includes('id="exportFormatJson"') &&
      convo.raw.includes('id="exportSanitize"');
    ckTrue('会话页有导出弹窗', exportDlg);
    ckTrue('帮助里有页内命令', ['/new', '/sessions', '/timeline', '/subagents', '/parent', '/skills', '/export']
      .every((name) => convo.raw.includes('>' + name + '<')));

    upstream.state.lastRequest = null;
    await request(port, 'GET', '/s/ses_a1/export.json?raw=1');
    ck('原样导出请求 sanitize=false',
      new URLSearchParams(upstream.state.lastRequest.query).get('sanitize'), 'false');
    upstream.state.lastRequest = null;
    await request(port, 'GET', '/s/ses_a1/export.json');
    ck('默认脱敏请求 sanitize=true',
      new URLSearchParams(upstream.state.lastRequest.query).get('sanitize'), 'true');
    ckTrue('会话页有引用补全容器', convo.raw.includes('id="mentions"'));
    ckTrue('运行中显示投递方式', convo.raw.includes('name="delivery"'));
    ckTrue('会话页有命令表单', convo.raw.includes('/s/ses_a1/command'));

    const sent = await act('/s/ses_a1/send', { text: '你好 @sk1 ，**世界**', delivery: 'queue', skill: 'sk1' });
    ck('发送 303', sent.status, 303);
    ck('发送打到 prompt', upstream.state.lastRequest.path, '/api/session/ses_a1/prompt');
    const sentBody = JSON.parse(upstream.state.lastRequest.body);
    ck('发送保留 Markdown 原文', sentBody.text, '你好 @sk1 ，**世界**');
    ck('发送带投递方式', sentBody.delivery, 'queue');
    ck('发送带技能', sentBody.skills[0].id, 'sk1');
    ck('技能带 UTF-16 偏移', JSON.stringify(sentBody.skills[0].mention), JSON.stringify({ start: 3, end: 7, text: '@sk1' }));

    // 长文本：超过旧版 10 万字符上限与 1 MB 请求体后仍要能发送。
    const longText = '长'.repeat(150_000);
    const longSend = await act('/s/ses_a1/send', { text: longText });
    ck('长文本发送 303', longSend.status, 303);
    const longBody = JSON.parse(upstream.state.lastRequest.body);
    ck('长文本完整到达上游', longBody.text.length, longText.length);

    const noSkill = await act('/s/ses_a1/send', { text: '正文没提技能', skill: 'sk1' });
    ck('未出现在正文的技能不发送', noSkill.status, 303);
    const noSkillBody = JSON.parse(upstream.state.lastRequest.body);
    ck('未出现在正文时没有 skills 字段', noSkillBody.skills, undefined);

    const skillWins = await act('/s/ses_a1/send', {
      text: '看 @sk1 就好',
      skill: 'sk1',
      mentions: JSON.stringify([{ path: 'sk1', abs: '/proj/sk1' }]),
    });
    ck('技能优先发送 303', skillWins.status, 303);
    const skillWinsBody = JSON.parse(upstream.state.lastRequest.body);
    ck('同名时只发技能', skillWinsBody.skills.length, 1);
    ck('同名时不再进 files', skillWinsBody.files, undefined);

    const beforeBadSkill = upstream.state.requests.length;
    const badSkill = await act('/s/ses_a1/send', { text: 'x @bad skill', skill: 'bad/skill' });
    ck('非法技能仍回会话页', badSkill.status, 303);
    ckTrue('非法技能带错误提示', decodeURIComponent(badSkill.headers.location).includes('技能标识不合法'));
    ck('非法技能不请求上游', upstream.state.requests.length, beforeBadSkill);

    // 输入区补全确认过的 @ 引用：服务端按 trim 后的正文计算偏移，合并进 files[]。
    const mentionSent = await act('/s/ses_a1/send', {
      text: '看 @src/a.txt，再改',
      mentions: JSON.stringify([{ path: 'src/a.txt', abs: '/proj/src/a.txt' }]),
    });
    ck('引用发送 303', mentionSent.status, 303);
    const mentionBody = JSON.parse(upstream.state.lastRequest.body);
    ck('正文保留 @ 原文', mentionBody.text, '看 @src/a.txt，再改');
    ck('引用文件用 file:// URI', mentionBody.files[0].uri, 'file:///proj/src/a.txt');
    ck('引用文件名取 basename', mentionBody.files[0].name, 'a.txt');
    ck('引用带 UTF-16 偏移', JSON.stringify(mentionBody.files[0].mention), JSON.stringify({ start: 2, end: 12, text: '@src/a.txt' }));

    const requestsBeforeBad = upstream.state.requests.length;
    const badMention = await act('/s/ses_a1/send', { text: 'x', mentions: '不是 JSON' });
    ck('非法引用仍回会话页', badMention.status, 303);
    ckTrue('非法引用带错误提示', decodeURIComponent(badMention.headers.location).includes('引用格式不合法'));
    ck('非法引用不请求上游', upstream.state.requests.length, requestsBeforeBad);

    const nextSend = await act('/s/ses_a1/send', { text: '带回跳', next: '/s/ses_a1?side=0&q=alpha' });
    ckTrue('发送保留 side 与筛选参数', nextSend.headers.location.startsWith('/s/ses_a1?side=0&q=alpha'));
    ckTrue('发送保留成功提示', decodeURIComponent(nextSend.headers.location).includes('ok=已发送'));
    const badNext = await act('/s/ses_a1/send', { text: '非法回跳', next: 'https://evil.example/x' });
    ckTrue('非法 next 回到默认页', badNext.headers.location.startsWith('/s/ses_a1?ok='));

    ckTrue('发送表单支持附件', convo.raw.includes('enctype="multipart/form-data"') && convo.raw.includes('type="file" name="files"'));
    const boundary = '----ocs' + Date.now();
    const mpParts = [];
    for (const [k, v] of Object.entries({ csrf: token, text: '带附件 @src/a.txt' })) {
      mpParts.push(Buffer.from('--' + boundary + '\r\nContent-Disposition: form-data; name="' + k + '"\r\n\r\n' + v + '\r\n'));
    }
    mpParts.push(Buffer.from('--' + boundary + '\r\nContent-Disposition: form-data; name="files"; filename="note.txt"\r\nContent-Type: text/plain\r\n\r\n'));
    mpParts.push(Buffer.from('附件正文'));
    mpParts.push(Buffer.from('\r\n--' + boundary + '\r\nContent-Disposition: form-data; name="mentions"\r\n\r\n'));
    mpParts.push(Buffer.from(JSON.stringify([{ path: 'src/a.txt', abs: '/proj/src/a.txt' }])));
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
    ck('附件与引用合并', fileBody.files.length, 2);
    ck('multipart 引用也用 file:// URI', fileBody.files[1].uri, 'file:///proj/src/a.txt');
    ck('multipart 引用偏移按正文计算', JSON.stringify(fileBody.files[1].mention), JSON.stringify({ start: 4, end: 14, text: '@src/a.txt' }));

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

    const idSend = await act('/s/ses_a1/send', { text: '带幂等标识', msg_id: 'msg_ocs_1700000000000_1' });
    ck('带消息标识发送 303', idSend.status, 303);
    const idBody = JSON.parse(upstream.state.lastRequest.body);
    ck('消息标识作为上游幂等 ID', idBody.id, 'msg_ocs_1700000000000_1');
    const idLocation = new URL('http://x' + idSend.headers.location);
    ck('回跳带回消息 ID', idLocation.searchParams.get('mid'), 'msg_ocs_1700000000000_1');
    ck('回跳仍带成功提示', idLocation.searchParams.get('ok'), '已发送');
    upstream.state.promptRewriteId = 'msg_rewritten_9';
    const rewriteSend = await act('/s/ses_a1/send', { text: '服务端改写 ID', msg_id: 'msg_ocs_1700000000000_2' });
    ck('改写后回跳带回实际 ID', new URL('http://x' + rewriteSend.headers.location).searchParams.get('mid'), 'msg_rewritten_9');
    upstream.state.promptRewriteId = '';

    const beforeBadId = upstream.state.requests.length;
    const badId1 = await act('/s/ses_a1/send', { text: '非法标识一', msg_id: 'bad' });
    ck('非法消息标识仍回会话页', badId1.status, 303);
    ckTrue('非法消息标识带提示', decodeURIComponent(badId1.headers.location).includes('消息标识不合法'));
    const badId2 = await act('/s/ses_a1/send', { text: '非法标识二', msg_id: 'msg_a b' });
    ck('含空格的标识被拒', decodeURIComponent(badId2.headers.location).includes('消息标识不合法'), true);
    ck('非法消息标识不请求上游', upstream.state.requests.length, beforeBadId);

    ckTrue('模型下拉列出对话模型', convo.raw.includes('value="anthropic/claude-x"') && convo.raw.includes('Claude X'));
    ckTrue('模型下拉排除非对话模型', !convo.raw.includes('value="openai/embed"'));
    ckTrue('模型下拉按 provider 分组', convo.raw.includes('<optgroup label="anthropic">') && convo.raw.includes('<optgroup label="openai">'));
    ckTrue('模型下拉只写显示名', convo.raw.includes('>Claude X</option>') && !convo.raw.includes('Claude X · anthropic'));
    ckTrue('模型项带变体清单', convo.raw.includes('data-variants="low high"'));
    ckTrue('当前模型不在模型表时补一项并选中', convo.raw.includes('<option value="p/m1" selected>p/m1(当前)</option>'));
    const knownModel = await request(port, 'GET', '/s/ses_b1');
    ckTrue('当前模型在模型表里时不补重复项',
      /<option value="anthropic\/claude-x"[^>]*selected>Claude X<\/option>/.test(knownModel.raw)
      && !knownModel.raw.includes('>anthropic/claude-x(当前)</option>'));
    ckTrue('智能体列表排除隐藏与子代理', convo.raw.includes('value="build"') && !convo.raw.includes('value="hidden"') && !convo.raw.includes('value="sub"'));
    ckTrue('智能体显示名首字母大写', convo.raw.includes('value="build"') && convo.raw.includes('>Build</option>'));
    ckTrue('当前智能体在列表里时选中且不补重复项',
      /<option value="build" selected>Build<\/option>/.test(convo.raw) && !convo.raw.includes('build(当前)'));
    const subAgentPage = await request(port, 'GET', '/s/ses_child');
    ckTrue('当前智能体不在列表时补一项并选中',
      subAgentPage.raw.includes('<option value="sub" selected>sub(当前)</option>'));
    /* 上游按目录懒加载 location 服务：冷目录第一次打开时 /api/model、/api/agent
     * 会先返回空表或半张表，页面要重新取样到完整表再渲染。 */
    const modelCalls = () => upstream.state.requests.filter((x) => x.startsWith('GET /api/model')).length;
    upstream.state.coldModel = 1;
    let before = modelCalls();
    const coldModelPage = await request(port, 'GET', '/s/ses_b1');
    ckTrue('模型表先空后齐时下拉完整',
      /<option value="anthropic\/claude-x"[^>]*selected>Claude X<\/option>/.test(coldModelPage.raw));
    ck('模型表空后重取一次', modelCalls() - before, 2);

    upstream.state.coldAgent = 1;
    const coldAgentPage = await request(port, 'GET', '/s/ses_a1');
    ckTrue('智能体表先空后齐时选中当前项',
      /<option value="build" selected>Build<\/option>/.test(coldAgentPage.raw)
      && !coldAgentPage.raw.includes('build(当前)'));

    upstream.state.hideModelOnce = 'anthropic/claude-x';
    const partialModelPage = await request(port, 'GET', '/s/ses_b1');
    ckTrue('模型表缺当前模型时重取',
      /<option value="anthropic\/claude-x"[^>]*selected>Claude X<\/option>/.test(partialModelPage.raw)
      && !partialModelPage.raw.includes('>anthropic/claude-x(当前)</option>'));

    before = modelCalls();
    const warmModelPage = await request(port, 'GET', '/s/ses_b1');
    ckTrue('模型表已齐时不再重取',
      /<option value="anthropic\/claude-x"[^>]*selected>Claude X<\/option>/.test(warmModelPage.raw));
    ck('模型表已齐只取一次', modelCalls() - before, 1);
    ckTrue('模型表单指向 model 动作', convo.raw.includes('/s/ses_a1/model') && convo.raw.includes('name="model"'));
    ckTrue('输入区只有旧版那一条工具栏', convo.raw.includes('id="ctoolbar"') && !convo.raw.includes('class="send-row"'));
    ckTrue('工具栏顺序为智能体模型变体投递中断', (() => {
      const order = ['id="agentSel"', 'id="modelSel"', 'id="variantWrap"', 'id="delivery"', 'id="interruptForm"']
        .map((needle) => convo.raw.indexOf(needle));
      return order.every((idx, i) => idx >= 0 && (i === 0 || order[i - 1] < idx));
    })());
    ckTrue('无脚本时保留应用按钮', convo.raw.includes('class="chip apply"'));
    ckTrue('无脚本时保留命令入口', convo.raw.includes('<noscript>') && convo.raw.includes('class="cmdbox"'));
    ckTrue('页脚有快捷键提示', convo.raw.includes('tab agents') && convo.raw.includes('ctrl+p commands'));
    ckTrue('智能体表单指向 agent 动作', convo.raw.includes('/s/ses_a1/agent') && convo.raw.includes('value="build"'));

    const switchModel = await act('/s/ses_a1/model', { model: 'openai/gpt-x' });
    ck('切换模型 303', switchModel.status, 303);
    ck('切换模型打到 model', upstream.state.lastRequest.path, '/api/session/ses_a1/model');
    const modelBody = JSON.parse(upstream.state.lastRequest.body);
    ck('切换模型带 providerID', modelBody.model.providerID, 'openai');
    ck('切换模型带 id', modelBody.model.id, 'gpt-x');
    ckTrue('默认档位不带 variant', !('variant' in modelBody.model));

    const withVariant = await act('/s/ses_a1/model', { model: 'openai/gpt-x', variant: 'high' });
    ck('带档位切换模型 303', withVariant.status, 303);
    ck('切换模型带 variant', JSON.parse(upstream.state.lastRequest.body).model.variant, 'high');

    upstream.state.lastRequest = null;
    const badVariant = await act('/s/ses_a1/model', { model: 'openai/gpt-x', variant: 'bad variant' });
    ckTrue('非法档位被拒', badVariant.headers.location.includes('err='));
    ck('非法档位不打上游', upstream.state.lastRequest, null);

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

    const cmdBoundary = '----ocscmd' + Date.now();
    const cmdText = '看 @src/a.txt';
    const cmdParts = [];
    for (const [k, v] of Object.entries({ csrf: token, name: 'review', args: cmdText, next: '/s/ses_a1' })) {
      cmdParts.push(Buffer.from('--' + cmdBoundary + '\r\nContent-Disposition: form-data; name="' + k + '"\r\n\r\n' + v + '\r\n'));
    }
    cmdParts.push(Buffer.from('--' + cmdBoundary + '\r\nContent-Disposition: form-data; name="files"; filename="cmd.txt"\r\nContent-Type: text/plain\r\n\r\n'));
    cmdParts.push(Buffer.from('命令附件'));
    cmdParts.push(Buffer.from('\r\n--' + cmdBoundary + '\r\nContent-Disposition: form-data; name="mentions"\r\n\r\n'));
    cmdParts.push(Buffer.from(JSON.stringify([{ path: 'src/a.txt', abs: '/proj/src/a.txt' }])));
    cmdParts.push(Buffer.from('\r\n--' + cmdBoundary + '--\r\n'));
    const cmdFilesBefore = fs.readdirSync(uploadDir).length;
    const cmdWithFile = await request(port, 'POST', '/s/ses_a1/command', {
      headers: {
        'content-type': 'multipart/form-data; boundary=' + cmdBoundary,
        origin: 'http://127.0.0.1:' + port,
        cookie,
      },
      body: Buffer.concat(cmdParts),
    });
    ck('命令带附件 303', cmdWithFile.status, 303);
    const cmdFileBody = JSON.parse(upstream.state.lastRequest.body);
    ck('命令名与参数', cmdFileBody.name + '|' + cmdFileBody.text, 'review|' + cmdText);
    ck('命令附件与引用合并', cmdFileBody.files.length, 2);
    ck('命令附件落盘', cmdFileBody.files[0].name, 'cmd.txt');
    ck('命令暂存目录多一个文件', fs.readdirSync(uploadDir).length, cmdFilesBefore + 1);
    ck('命令引用用 file:// URI', cmdFileBody.files[1].uri, 'file:///proj/src/a.txt');
    ck('命令引用偏移按参数正文计算', JSON.stringify(cmdFileBody.files[1].mention), JSON.stringify({ start: 2, end: 12, text: '@src/a.txt' }));

    upstream.state.lastRequest = null;
    const badCommand = await act('/s/ses_a1/command', { name: 'rm -rf', args: '' });
    ckTrue('非法命令名被拒', badCommand.headers.location.includes('err='));
    ck('非法命令不打上游', upstream.state.lastRequest, null);

    /* 14. worktree */
    const trees = await request(port, 'GET', '/worktrees');
    ck('worktree 页 200', trees.status, 200);
    ckTrue('worktree 页列项目', trees.raw.includes('/worktrees?project=p1') && trees.raw.includes('项目一'));
    const treeList = await request(port, 'GET', '/worktrees?project=p1');
    ckTrue('worktree 页列目录', treeList.raw.includes('/proj/.wt/a') && treeList.raw.includes('name="action" value="delete"'));
    const treePost = (extra) => request(port, 'POST', '/worktrees', {
      headers: {
        'content-type': 'application/x-www-form-urlencoded',
        origin: 'http://127.0.0.1:' + port,
        cookie,
      },
      body: form(extra),
    });
    const created = await treePost({ action: 'create', projectID: 'p1', directory: '/proj/.wt/new', name: 'n1', branch: 'b1', from: '/proj' });
    ck('创建 worktree 303', created.status, 303);
    ckTrue('创建后回项目页', created.headers.location.startsWith('/worktrees?project=p1&ok='));
    const treeBody = JSON.parse(upstream.state.lastRequest.body);
    ck('创建请求带项目', treeBody.projectID, 'p1');
    ck('创建请求带目录', treeBody.directory, '/proj/.wt/new');
    ck('创建请求带名称', treeBody.name, 'n1');
    ck('创建请求带分支', treeBody.branch, 'b1');
    upstream.state.lastRequest = null;
    const badTree = await treePost({ action: 'create', projectID: 'p1', directory: 'relative' });
    ckTrue('相对目录被拒', badTree.headers.location.includes('err='));
    ck('相对目录不打上游', upstream.state.lastRequest, null);
    const removed = await treePost({ action: 'delete', projectID: 'p1', directory: '/proj/.wt/a', force: '1' });
    ck('删除 worktree 303', removed.status, 303);
    ck('删除发 DELETE', upstream.state.lastRequest.method + ' ' + upstream.state.lastRequest.path, 'DELETE /api/worktree');
    ck('删除带 force', JSON.parse(upstream.state.lastRequest.body).force, true);

    /* 14b. D 批：删除 worktree 先列未提交文件清单（对照 JS §8.61） */
    upstream.state.wtDeleteBlocked = true;
    const blocked = await treePost({ action: 'delete', projectID: 'p1', directory: '/proj/.wt/a' });
    ck('删除被拦返回确认页 200', blocked.status, 200);
    ckTrue('确认页列出改动文件', blocked.raw.includes('src/a.txt') && blocked.raw.includes('new.txt'));
    ckTrue('确认页显示文件数', blocked.raw.includes('这个工作树有 2 个文件改动。'));
    ckTrue('确认页有 M/A 状态标记', blocked.raw.includes('wtf-s mod') && blocked.raw.includes('wtf-s add'));
    ckTrue('确认页显示 +/- 行数', blocked.raw.includes('+2') && blocked.raw.includes('+5'));
    ckTrue('确认页带 force 表单', blocked.raw.includes('value="delete_force"') && blocked.raw.includes('name="force" value="1"'));
    ckTrue('确认页带取消链接', blocked.raw.includes('>取消</a>'));
    upstream.state.lastRequest = null;
    const forced = await treePost({ action: 'delete_force', projectID: 'p1', directory: '/proj/.wt/a' });
    ck('强制删除 303', forced.status, 303);
    ck('强制删除发 DELETE', upstream.state.lastRequest.method + ' ' + upstream.state.lastRequest.path, 'DELETE /api/worktree');
    ck('强制删除带 force=true', JSON.parse(upstream.state.lastRequest.body).force, true);
    ckTrue('强制删除成功回项目页', forced.headers.location.includes('ok='));
    upstream.state.wtStatusDown = true;
    const blocked2 = await treePost({ action: 'delete', projectID: 'p1', directory: '/proj/.wt/a' });
    ckTrue('清单拉不到降级纯文案确认', blocked2.raw.includes('这个工作树有未提交改动，强制删除？') && !blocked2.raw.includes('wtfiles'));
    upstream.state.wtStatusDown = false;
    upstream.state.wtDeleteBlocked = false;
    const noTreeCsrf = await request(port, 'POST', '/worktrees', {
      headers: { 'content-type': 'application/x-www-form-urlencoded', origin: 'http://127.0.0.1:' + port },
      body: 'action=delete&projectID=p1&directory=%2Fproj',
    });
    ck('worktree 缺 CSRF 403', noTreeCsrf.status, 403);
    const badProject = await request(port, 'GET', '/worktrees?project=bad/x');
    ck('非法项目 ID 400', badProject.status, 400);

    /* 15. 管理页 */
    ckTrue('导航有新页面链接', home.raw.includes('href="/new"') && home.raw.includes('href="/settings"'));
    const statusPage = await request(port, 'GET', '/status');
    ck('状态页 200', statusPage.status, 200);
    ckTrue('状态页显示统计', statusPage.raw.includes('会话数') && statusPage.raw.includes('>3<') && statusPage.raw.includes('$1.50'));
    ck('状态页统计只要计数', upstream.state.statsTools, 'none');
    ckTrue('状态页显示配置摘要', statusPage.raw.includes('1 个 · 1 个模型') && statusPage.raw.includes('p/m1'));
    ckTrue('状态页显示 MCP 摘要', statusPage.raw.includes('2 个 · 1 已连接 · 1 异常'));
    ckTrue('状态页显示鉴权与目录', statusPage.raw.includes('鉴权') && statusPage.raw.includes('配置目录'));
    const autoStatus = await request(port, 'GET', '/status?auto=1');
    ckTrue('状态页自动刷新', autoStatus.raw.includes('http-equiv="refresh" content="3"'));
    const skills = await request(port, 'GET', '/skills');
    ck('技能页 200', skills.status, 200);
    ckTrue('技能页列出技能', skills.raw.includes('技能一') && skills.raw.includes('自动调用'));
    const commandsPage = await request(port, 'GET', '/commands');
    ck('命令页 200', commandsPage.status, 200);
    ckTrue('命令页列出命令', commandsPage.raw.includes('/compact') && commandsPage.raw.includes('压缩上下文'));
    const settings = await request(port, 'GET', '/settings');
    ck('设置页 200', settings.status, 200);
    ckTrue('设置页显示版本', settings.raw.includes('0.1.0'));
    const pref = await request(port, 'POST', '/prefs/thinking', {
      headers: {
        'content-type': 'application/x-www-form-urlencoded',
        origin: 'http://127.0.0.1:' + port,
        cookie,
      },
      body: form({ value: 'show', next: '/settings' }),
    });
    ck('设置保存 303', pref.status, 303);
    ck('设置保存回设置页', pref.headers.location, '/settings?ok=%E5%B7%B2%E4%BF%9D%E5%AD%98');
    ckTrue('设置保存写 cookie', String(pref.headers['set-cookie']).includes('ocs_thinking=show'));
    ckTrue('设置页有 Diff 视图', settings.raw.includes('/settings/diff') && settings.raw.includes('value="auto"'));
    const diffPref = await request(port, 'POST', '/settings/diff', {
      headers: {
        'content-type': 'application/x-www-form-urlencoded',
        origin: 'http://127.0.0.1:' + port,
        cookie,
      },
      body: form({ view: 'split' }),
    });
    ck('保存 Diff 视图 303', diffPref.status, 303);
    ckTrue('保存后回设置页', diffPref.headers.location.startsWith('/settings?ok='));
    const cli = JSON.parse(fs.readFileSync(path.join(tmp, 'cli.json'), 'utf8'));
    ck('Diff 视图写入 cli.json', cli.diffs.view, 'split');
    const settingsAfter = await request(port, 'GET', '/settings');
    ckTrue('设置页显示已保存视图', settingsAfter.raw.includes('value="split" selected'));
    const splitSession = await request(port, 'GET', '/s/ses_a1');
    ckTrue('会话页沿用 Diff 视图设置', splitSession.raw.includes('table class="diff split auto-split"') && splitSession.raw.includes('diff-auto'));
    const badDiffPref = await request(port, 'POST', '/settings/diff', {
      headers: {
        'content-type': 'application/x-www-form-urlencoded',
        origin: 'http://127.0.0.1:' + port,
        cookie,
      },
      body: form({ view: 'wide' }),
    });
    ckTrue('非法 Diff 视图被拒', badDiffPref.headers.location.includes('err='));
    const savedCli = JSON.parse(fs.readFileSync(path.join(tmp, 'cli.json'), 'utf8'));
    ck('非法 Diff 视图不写文件', savedCli.diffs.view, 'split');
    const noDiffCsrf = await request(port, 'POST', '/settings/diff', {
      headers: { 'content-type': 'application/x-www-form-urlencoded', origin: 'http://127.0.0.1:' + port },
      body: 'view=auto',
    });
    ck('Diff 视图缺 CSRF 403', noDiffCsrf.status, 403);

    upstream.state.coldModel = 1;
    const beforeNewModels = modelCalls();
    const coldNewPage = await request(port, 'GET', '/new');
    ck('新建页冷模型表 200', coldNewPage.status, 200);
    ckTrue('新建页模型表先空后齐时仍完整', coldNewPage.raw.includes('value="anthropic/claude-x"') && coldNewPage.raw.includes('value="build"'));
    ckTrue('新建页模型表空后重取', modelCalls() - beforeNewModels >= 2);
    const newPage = await request(port, 'GET', '/new');
    ck('新建页 200', newPage.status, 200);
    ckTrue('新建页有模型与智能体', newPage.raw.includes('value="anthropic/claude-x"') && newPage.raw.includes('value="build"'));
    const newToken = (newPage.raw.match(/name="csrf" value="([0-9a-f]{64})"/) || [])[1];
    const createdSession = await request(port, 'POST', '/new', {
      headers: {
        'content-type': 'application/x-www-form-urlencoded',
        origin: 'http://127.0.0.1:' + port,
        cookie: 'ocs_csrf=' + newToken,
      },
      body: 'csrf=' + encodeURIComponent(newToken) + '&title=' + encodeURIComponent('新会话') + '&directory=' + encodeURIComponent('/proj/a') + '&model=' + encodeURIComponent('openai/gpt-x') + '&agent=build',
    });
    ck('新建会话 303', createdSession.status, 303);
    ckTrue('新建后跳到会话页', createdSession.headers.location.startsWith('/s/ses_new1?ok='));
    const newBody = JSON.parse(upstream.state.lastRequest.body);
    ck('新建请求带目录', newBody.location.directory, '/proj/a');
    ck('新建请求带标题', newBody.title, '新会话');
    ck('新建请求带模型', newBody.model.providerID + '/' + newBody.model.id, 'openai/gpt-x');
    ck('新建请求带智能体', newBody.agent, 'build');
    upstream.state.lastRequest = null;
    const badNew = await request(port, 'POST', '/new', {
      headers: {
        'content-type': 'application/x-www-form-urlencoded',
        origin: 'http://127.0.0.1:' + port,
        cookie: 'ocs_csrf=' + newToken,
      },
      body: 'csrf=' + encodeURIComponent(newToken) + '&directory=relative',
    });
    ck('新建相对目录 400', badNew.status, 400);
    ck('新建相对目录不打上游', upstream.state.lastRequest, null);
    const noNewCsrf = await request(port, 'POST', '/new', {
      headers: { 'content-type': 'application/x-www-form-urlencoded', origin: 'http://127.0.0.1:' + port },
      body: 'directory=%2Fproj%2Fa',
    });
    ck('新建缺 CSRF 403', noNewCsrf.status, 403);

    /* 16b. 导入会话 */
    ckTrue('新建页有导入表单', newPage.raw.includes('action="/new/import"') && newPage.raw.includes('enctype="multipart/form-data"'));
    const impBoundary = '----imp' + Date.now();
    const impBody = (fields, fileText, filename) => {
      const parts = [];
      for (const [k, v] of Object.entries(fields)) {
        parts.push(Buffer.from('--' + impBoundary + '\r\nContent-Disposition: form-data; name="' + k + '"\r\n\r\n' + v + '\r\n'));
      }
      if (fileText !== undefined) {
        parts.push(Buffer.from('--' + impBoundary + '\r\nContent-Disposition: form-data; name="file"; filename="' + (filename || 'session.json') + '"\r\nContent-Type: application/json\r\n\r\n'));
        parts.push(Buffer.from(fileText));
        parts.push(Buffer.from('\r\n'));
      }
      parts.push(Buffer.from('--' + impBoundary + '--\r\n'));
      return Buffer.concat(parts);
    };
    const impHeaders = (withCookie) => {
      const h = {
        'content-type': 'multipart/form-data; boundary=' + impBoundary,
        origin: 'http://127.0.0.1:' + port,
      };
      if (withCookie) h.cookie = cookie;
      return h;
    };
    const importPayload = JSON.stringify({ data: { info: { id: 'ses_src', title: '源会话' }, messages: [MSG_USER] } });
    upstream.state.lastRequest = null;
    const imported = await request(port, 'POST', '/new/import', {
      headers: impHeaders(true),
      body: impBody({ csrf: token, directory: '/proj/imp' }, importPayload),
    });
    ck('导入 303', imported.status, 303);
    ckTrue('导入后跳到新会话', imported.headers.location.startsWith('/s/ses_imp1?ok='));
    ck('导入打上游接口', upstream.state.lastRequest.path, '/api/experimental/session/import');
    const importBody = JSON.parse(upstream.state.lastRequest.body);
    ckTrue('导入换新会话 ID', importBody.info.id !== 'ses_src' && String(importBody.info.id).startsWith('ses_'));
    ck('导入保留标题', importBody.info.title, '源会话');
    ck('导入保留消息', importBody.messages.length, 1);
    ck('导入带目标目录', importBody.location && importBody.location.directory, '/proj/imp');

    upstream.state.lastRequest = null;
    const importNoCsrf = await request(port, 'POST', '/new/import', {
      headers: impHeaders(false),
      body: impBody({ csrf: 'bad', directory: '' }, importPayload),
    });
    ck('导入缺 CSRF 403', importNoCsrf.status, 403);
    ck('导入缺 CSRF 不打上游', upstream.state.lastRequest, null);

    const importBadJson = await request(port, 'POST', '/new/import', {
      headers: impHeaders(true),
      body: impBody({ csrf: token }, '{bad'),
    });
    ckTrue('导入非法 JSON 回错误', importBadJson.headers.location.includes('/new?err=') &&
      decodeURIComponent(importBadJson.headers.location).includes('不是合法 JSON'));
    const importNoShape = await request(port, 'POST', '/new/import', {
      headers: impHeaders(true),
      body: impBody({ csrf: token }, JSON.stringify({ foo: 1 })),
    });
    ckTrue('导入缺字段回错误', decodeURIComponent(importNoShape.headers.location).includes('缺少 info / messages'));

    upstream.state.lastRequest = null;
    const importBadDir = await request(port, 'POST', '/new/import', {
      headers: impHeaders(true),
      body: impBody({ csrf: token, directory: 'rel/path' }, importPayload),
    });
    ckTrue('导入相对目录回错误', decodeURIComponent(importBadDir.headers.location).includes('绝对路径'));
    ck('导入相对目录不打上游', upstream.state.lastRequest, null);

    upstream.state.lastRequest = null;
    const importNoFile = await request(port, 'POST', '/new/import', {
      headers: impHeaders(true),
      body: impBody({ csrf: token }, undefined),
    });
    ckTrue('导入缺文件回错误', decodeURIComponent(importNoFile.headers.location).includes('请选择要导入'));

    upstream.state.importIds = [];
    upstream.state.import409 = 1;
    const importRetry = await request(port, 'POST', '/new/import', {
      headers: impHeaders(true),
      body: impBody({ csrf: token }, importPayload),
    });
    ck('导入 409 后重试成功', importRetry.status, 303);
    ck('导入 409 重试两次', upstream.state.importIds.length, 2);
    ckTrue('导入重试换 ID', upstream.state.importIds[0] !== upstream.state.importIds[1]);

    /* 16. MCP */
    const mcps = await request(port, 'GET', '/mcps');
    ck('MCP 页 200', mcps.status, 200);
    ckTrue('MCP 页列服务与状态', mcps.raw.includes('pw') && mcps.raw.includes('connected') && mcps.raw.includes('boom'));
    const mcpPost = (extra) => request(port, 'POST', '/mcps', {
      headers: {
        'content-type': 'application/x-www-form-urlencoded',
        origin: 'http://127.0.0.1:' + port,
        cookie,
      },
      body: form(extra),
    });
    const connected = await mcpPost({ action: 'connect', name: 'pw' });
    ck('MCP 连接 303', connected.status, 303);
    ck('MCP 连接路径', upstream.state.lastRequest.path, '/api/experimental/mcp/pw/connect');
    const disconnected = await mcpPost({ action: 'disconnect', name: 'pw' });
    ck('MCP 断开路径', upstream.state.lastRequest.path, '/api/experimental/mcp/pw/disconnect');
    const savedMcp = await mcpPost({ action: 'put', name: 'new', config: '{"type":"local","command":["echo"]}' });
    ck('MCP 保存 303', savedMcp.status, 303);
    ck('MCP 保存发 PUT', upstream.state.lastRequest.method, 'PUT');
    ck('MCP 保存包 config', JSON.parse(upstream.state.lastRequest.body).config.type, 'local');
    upstream.state.lastRequest = null;
    const badMcp = await mcpPost({ action: 'put', name: 'new', config: '{bad' });
    ckTrue('MCP 非法 JSON 被拒', badMcp.headers.location.includes('err='));
    ck('MCP 非法 JSON 不打上游', upstream.state.lastRequest, null);
    const deletedMcp = await mcpPost({ action: 'delete', name: 'pw' });
    ck('MCP 删除 303', deletedMcp.status, 303);
    ck('MCP 删除发 DELETE', upstream.state.lastRequest.method + ' ' + upstream.state.lastRequest.path, 'DELETE /api/experimental/mcp/pw');
    const noMcpCsrf = await request(port, 'POST', '/mcps', {
      headers: { 'content-type': 'application/x-www-form-urlencoded', origin: 'http://127.0.0.1:' + port },
      body: 'action=connect&name=pw',
    });
    ck('MCP 缺 CSRF 403', noMcpCsrf.status, 403);

    /* 17. 表单与权限 */
    const formsPage = await request(port, 'GET', '/s/ses_a1/form');
    ck('表单页 200', formsPage.status, 200);
    ckTrue('表单页列出表单与字段', formsPage.raw.includes('确认目录') && formsPage.raw.includes('name="f_path"') && formsPage.raw.includes('name="f_tags"'));
    ckTrue('表单页回填默认值', formsPage.raw.includes('value="/proj/a"') && formsPage.raw.includes('checked'));
    const formToken = (formsPage.raw.match(/name="csrf" value="([0-9a-f]{64})"/) || [])[1];
    const formCookie = 'ocs_csrf=' + formToken;
    const formAct = (extra) => request(port, 'POST', '/s/ses_a1/form', {
      headers: {
        'content-type': 'application/x-www-form-urlencoded',
        origin: 'http://127.0.0.1:' + port,
        cookie: formCookie,
      },
      body: (() => {
        const parts = ['csrf=' + encodeURIComponent(formToken)];
        for (const k of Object.keys(extra || {})) {
          const values = Array.isArray(extra[k]) ? extra[k] : [extra[k]];
          for (const v of values) parts.push(encodeURIComponent(k) + '=' + encodeURIComponent(v));
        }
        return parts.join('&');
      })(),
    });
    const answered = await formAct({ formID: 'frm_1', action: 'reply', f_path: '/proj/b', f_count: '2', f_ok: '1', f_tags: ['x', 'y'] });
    ck('表单应答 303', answered.status, 303);
    ckTrue('表单应答回表单页', answered.headers.location.startsWith('/s/ses_a1/form?ok='));
    const replyBody = JSON.parse(upstream.state.lastRequest.body).answer;
    ck('表单应答字符串', replyBody.path, '/proj/b');
    ck('表单应答整数', replyBody.count, 2);
    ck('表单应答布尔', replyBody.ok, true);
    ck('表单应答多选', replyBody.tags.join(','), 'x,y');
    const beforeMissing = upstream.state.requests.length;
    const missingField = await formAct({ formID: 'frm_1', action: 'reply', f_count: '2' });
    ckTrue('必填缺失被拒', missingField.headers.location.includes('err='));
    ckTrue('必填缺失不提交', !upstream.state.requests.slice(beforeMissing).some((r) => r.includes('/reply')));
    const badNumber = await formAct({ formID: 'frm_1', f_path: '/p', f_count: 'abc' });
    ckTrue('非法数字被拒', badNumber.headers.location.includes('err='));
    const cancelledForm = await formAct({ formID: 'frm_1', action: 'cancel' });
    ck('取消表单 303', cancelledForm.status, 303);
    ck('取消发 DELETE', upstream.state.lastRequest.method + ' ' + upstream.state.lastRequest.path, 'DELETE /api/session/ses_a1/form/frm_1');
    const noFormCsrf = await request(port, 'POST', '/s/ses_a1/form', {
      headers: { 'content-type': 'application/x-www-form-urlencoded', origin: 'http://127.0.0.1:' + port },
      body: 'formID=frm_1&action=cancel',
    });
    ck('表单缺 CSRF 403', noFormCsrf.status, 403);

    const permissionsPage = await request(port, 'GET', '/s/ses_a1/permission');
    ck('权限页 200', permissionsPage.status, 200);
    ckTrue('权限页列请求', permissionsPage.raw.includes('bash') && permissionsPage.raw.includes('/tmp/a') && permissionsPage.raw.includes('需要执行'));
    const permToken = (permissionsPage.raw.match(/name="csrf" value="([0-9a-f]{64})"/) || [])[1];
    const permAct = (decision) => request(port, 'POST', '/s/ses_a1/permission', {
      headers: {
        'content-type': 'application/x-www-form-urlencoded',
        origin: 'http://127.0.0.1:' + port,
        cookie: 'ocs_csrf=' + permToken,
      },
      body: 'csrf=' + encodeURIComponent(permToken) + '&requestID=per_1&decision=' + decision,
    });
    const allowedOnce = await permAct('once');
    ck('权限应答 303', allowedOnce.status, 303);
    ck('权限应答带决定', JSON.parse(upstream.state.lastRequest.body).decision, 'once');
    ck('权限应答路径', upstream.state.lastRequest.path, '/api/session/ses_a1/permission/per_1/reply');
    const badPerm = await permAct('maybe');
    ckTrue('非法决定被拒', badPerm.headers.location.includes('err='));
    const noPermCsrf = await request(port, 'POST', '/s/ses_a1/permission', {
      headers: { 'content-type': 'application/x-www-form-urlencoded', origin: 'http://127.0.0.1:' + port },
      body: 'requestID=per_1&decision=once',
    });
    ck('权限缺 CSRF 403', noPermCsrf.status, 403);
    const badFormSession = await request(port, 'GET', '/s/..%2Fetc/form');
    ck('表单页非法会话 404', badFormSession.status, 404);

    /* 18. 转录页 */
    ckTrue('会话页有转录链接', convo.raw.includes('/s/ses_a1/transcript'));
    ckTrue('会话页技能下拉', convo.raw.includes('name="skill"') && convo.raw.includes('value="sk1"'));
    const transcript = await request(port, 'GET', '/s/ses_a1/transcript');
    ck('转录页 200', transcript.status, 200);
    ckTrue('转录页含标题与正文', transcript.raw.includes('Alpha 会话') && transcript.raw.includes('帮我看看'));
    ckTrue('转录页默认隐去思考', !transcript.raw.includes('先确认目录'));
    ckTrue('转录页默认含工具行', transcript.raw.includes('**bash**') && transcript.raw.includes('ls -l'));
    ckTrue('转录页有下载链接', transcript.raw.includes('/s/ses_a1/export.md?'));
    const transcriptThinking = await request(port, 'GET', '/s/ses_a1/transcript?thinking=show&tools=hide');
    ckTrue('转录页显示思考', transcriptThinking.raw.includes('先确认目录'));
    ckTrue('转录页隐藏工具', !transcriptThinking.raw.includes('**bash**'));
    ckTrue('转录页切换保留另一开关', transcriptThinking.raw.includes('thinking=hide') && transcriptThinking.raw.includes('tools=show'));
    const missingTranscript = await request(port, 'GET', '/s/ses_zzz/transcript');
    ck('未知会话转录 404', missingTranscript.status, 404);

    /* 19. 上游不可用 */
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
    cleanup();
  }

  console.log('结果: ' + pass + ' 通过, ' + fail + ' 失败');
  process.exit(fail ? 1 : 0);
})();
