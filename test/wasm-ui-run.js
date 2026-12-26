'use strict';
/* 会话页交互的浏览器级断言：拖拽分栏、Enter 发送、滚动记忆、提示条。
 *
 * 用无头 Chromium 经 CDP 打开一份与 SSR 会话页同构的夹具（id 与
 * templates/session.html 一致），加载 rust/static 下已生成的 wasm 资源，
 * 逐条验证 WASM 客户端的实际行为：拖拽分栏、Enter 发送、滚动记忆、提示条、
 * 顶栏即时筛选、会话标签栏、输入区收起。不依赖线上 OpenCode 服务。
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

const CSP = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; style-src 'self'; img-src 'self' data: blob:";
const SSR_CSS = fs.readFileSync(path.join(STATIC, 'ssr.css'), 'utf8');
const PBAR_CSS = (() => {
  const from = SSR_CSS.indexOf('/* 8 格跑马灯');
  const to = SSR_CSS.indexOf('/* ---------- 提示', from);
  return from >= 0 && to > from ? SSR_CSS.slice(from, to) : '';
})();
const INBOX_CSS = (() => {
  const from = SSR_CSS.indexOf('/* ---------- 待发送队列');
  const to = SSR_CSS.indexOf('/* ---------- 语法着色', from);
  return from >= 0 && to > from ? SSR_CSS.slice(from, to) : '';
})();
// 问询卡片：单选行、自填框与置灰提示的样式。
const ASKS_CSS = (() => {
  const from = SSR_CSS.indexOf('/* ---------- 问询卡片');
  const to = SSR_CSS.indexOf('/* ---------- 待发送队列', from);
  return from >= 0 && to > from ? SSR_CSS.slice(from, to) : '';
})();
// 旋转标记的样式：断言 10 帧确实在轮播，而不是全都隐藏或全都显示。
const SPIN_CSS = (() => {
  const from = SSR_CSS.indexOf('/* 盲文 spinner');
  const to = SSR_CSS.indexOf('details.reasoning > summary .tmark', from);
  return from >= 0 && to > from ? SSR_CSS.slice(from, to) : '';
})();
const FIXTURE_CSS = `
:root { --bg: #fff; --fg: #333; --muted: #6f6f6f; --card: #fff; --line: #dcdcdc; --accent: #007acc; --bad: #b3261e; --mono: monospace; }
body { margin: 0; font: 14px/1.5 sans-serif; }
.chat-shell { display: grid; grid-template-columns: 560px 16px minmax(0, 1fr); height: 900px; }
.chat-shell.side-open,
.chat-shell:has(.side:hover) { grid-template-columns: var(--side-w, 560px) 16px minmax(0, 1fr); }
.side { position: relative; background: #eee; overflow: hidden; }
.home-shell { display: grid; grid-template-columns: 0 16px minmax(0, 1fr); height: 600px; }
.home-shell.side-open,
.home-shell:has(.rz:hover) { grid-template-columns: var(--side-w, 560px) 16px minmax(0, 1fr); }
.home-side { position: relative; background: #eee; overflow: hidden; }
.liststate { margin: 8px 10px 0; font-size: 12px; color: #b3261e; }
.liststate[hidden] { display: none; }
.rz { position: relative; cursor: col-resize; touch-action: none; background: #ddd; }
.handle { position: absolute; top: 0; right: 0; width: 16px; height: 40px; }
.chat { display: flex; flex-direction: column; min-height: 0; }
#messages { flex: 1; overflow-y: auto; min-height: 0; }
.filler { height: 3000px; }
.jump[hidden] { display: none; }
#sendform { display: flex; gap: 8px; padding: 6px; }
#input { flex: 1; height: 40px; max-height: 45vh; overflow-y: auto; box-sizing: border-box; }
#toast { position: fixed; top: 52px; right: 16px; padding: 6px 12px; background: #2e6b31; color: #fff; }
#toast[hidden] { display: none; }
html.js .topbar .apply { display: none; }
html.js .apply { display: none; }
#messages { position: relative; }
.tab.pending .tabmain { opacity: 0.55; }
#btnComposer[hidden] { display: none; }
.chat-composer { position: relative; }
#chatOps { position: absolute; left: -9999px; top: 0; }
#btnComposer { position: absolute; top: 3px; right: 10px; }
.tab { display: inline-flex; align-items: center; height: 32px; }
.tabmain, .tabx { height: 30px; }
#sessionTabs { height: 32px; }
#sessionTabs[hidden] { display: none; }
.tabx { width: 22px; }
.chat-composer.collapsed .cinput { display: none; }
.progress[hidden] { display: none; }
.ctl.interrupt[hidden] { display: none; }
.attach-list { display: flex; gap: 4px; }
#attachList:empty { display: none; }
.side-scroll { height: 100%; overflow-y: auto; }
.side-table { width: 100%; border-collapse: collapse; }
.side-table a { color: inherit; text-decoration: none; }
.row-link { display: block; padding: 4px 6px; }
${ASKS_CSS}
${INBOX_CSS}
${PBAR_CSS}
${SPIN_CSS}
`;

// 左栏会话表：40 行足以让 .side-scroll 溢出，用来验证切换后滚动位置不丢。
const SIDE_ROWS = (() => {
  const names = ['会话页交互夹具', '切换目标会话', '第二个会话'];
  const links = ['/s/ses_test', '/s/ses_1', '/s/ses_2'];
  let out = '<div class="side-scroll"><table class="side-table"><tbody>';
  for (let i = 0; i < 40; i++) {
    const k = i % 3;
    out +=
      '<tr' + (i === 0 ? ' class="current"' : '') +
      ' data-id="' + links[k].slice(3) + '"' +
      ' data-title="' + names[k] + ' ' + i + '"' +
      ' data-dir="/tmp/proj' + k + '"' +
      ' data-pinned="' + (i === 0 ? '1' : '0') + '"' +
      ' data-archived="' + (i === 1 ? '1' : '0') + '"><td class="title">' +
      '<a class="row-link" href="' + links[k] + '">' + names[k] + ' ' + i + '</a></td>' +
      '<td class="upd">刚刚</td><td class="tok">1</td></tr>';
  }
  return out + '</tbody></table></div>';
})();

const FIXTURE_HTML = (withToast, live, slow, order, wake, trim, trimup) => `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<title>会话页交互夹具</title>
<link rel="stylesheet" href="/fixture.css">
</head>
<body class="chat-page">
<header class="topbar" id="topbar"><form method="get" action="/" class="topbar-form">
<button type="button" id="btnFilters" class="chip" aria-expanded="false" aria-controls="topbar" hidden>筛选</button>
<label class="f"><span>搜索</span><input id="search" type="search" name="q" placeholder="标题关键字…"></label>
<span class="f nf" id="nfProbe"><select id="dirProbe"><option>全部</option></select></span>
<label class="f"><span>排序</span><select id="order" name="order"><option value="desc">最近更新</option><option value="asc">最早更新</option></select></label>
<label class="chk"><input type="checkbox" id="showArchived" name="archived" value="1"> 显示已归档</label>
<button type="submit" class="chip apply">筛选</button>
<span class="hint" id="count">共 3 个会话</span>
<span class="status ok" id="status">已连接</span>
</form></header>
<div id="updateBar" data-skip="0"><span id="updateText" class="ubtext">OpenCode 9.9.9 可用（当前 1.0.0）</span><form method="post" action="/update"><input type="hidden" name="csrf" value="test-csrf"><button type="submit" id="btnUpdateNow">更新</button></form><form method="post" action="/update/later"><input type="hidden" name="csrf" value="test-csrf"><button type="submit" id="btnUpdateLater">稍后</button></form></div>
<div id="ocsSession" data-csrf="test-csrf" data-id="ses_test" data-parent="" data-title="会话页交互夹具" data-dir="/tmp/proj" data-fp="${trim ? 'trim-stale' : trimup ? 'trimup-stale' : wake ? 'wake-stale' : live ? 'stale' : order ? 'order-stale' : 'fixture-fp'}" data-ib="v1"${trim || trimup ? ' data-n="10"' : ''} data-thinking="hide" data-diff="unified" data-explore="1" hidden></div>
<div class="chat-shell side-open" id="chat-shell" data-session-id="ses_test">
<aside class="side" id="listpane">
<a class="handle" id="btnList" href="?side=0">‹</a>
${SIDE_ROWS}
</aside>
<div class="rz" id="resizer-mid"></div>
<section class="chat" id="chatpane">
<nav id="sessionTabs" aria-label="最近打开的会话"><div id="tabStrip"><div class="tab active" data-id="ses_test"><a class="tabmain" href="/s/ses_test" title="会话页交互夹具" aria-current="page"><span class="tabtitle">会话页交互夹具</span></a><button type="button" class="tabx" title="关闭标签页" aria-label="关闭标签页">×</button></div></div></nav>
<header class="chat-head"><div class="chat-titleline"><h1>会话页交互夹具</h1><span id="headAsk" class="ask-badge head-ask" title="有待处理问询">⚑ 1</span></div></header>
<div class="chat-body" id="messages"><div id="msgList"><div class="filler">消息正文</div><article class="msg user" id="msg_u1" data-h="u1" data-created="1700000000000"><div class="content">第一条用户消息</div></article><article class="msg user" id="msg_u2" data-h="u2" data-created="1700000060000"><div class="content">第二条用户消息</div></article><article class="msg assistant" id="msg_keep" data-h="keep" data-created="1700000120000">保持不变<img class="att-img" id="att_img" data-img-id="msg_keep:0" alt="截图.png" src="data:image/png;base64,iVBORw0KGgo="></article><article class="msg assistant live" id="msg_tool3" data-h="live" data-created="1700000130000"><div class="toolrow" data-tool-id="call_t3"><span class="tmark">$</span><span class="tname">ls</span></div></article><article class="msg assistant live" id="msg_tool4" data-h="live" data-created="1700000140000"></article><article class="msg assistant live" id="msg_reason2" data-h="live" data-created="1700000150000"><details class="reasoning" open><summary><span class="rWord">Thinking</span></summary><div class="content">运行中的思考</div></details></article><article class="msg assistant" id="msg_reason" data-h="reason" data-created="1700000160000"><details class="reasoning"><summary><span class="rWord rDone">Thought</span></summary></details></article><article class="msg assistant" id="msg_old" data-h="old" data-created="1700000170000">旧消息</article><article class="msg assistant" id="msg_code" data-h="code" data-created="1700000180000"><div class="content"><div class="codeblock"><div class="cbhead"><span class="cblang">sh</span><button type="button" class="cbcopy" title="复制代码" aria-label="复制代码">复制</button></div><pre><code class="language-sh">ls -l
</code></pre></div></div></article></div><a class="jump" href="#latest" hidden>跳到最新</a><div id="latest"></div></div>
<a class="jump" href="#latest" hidden>跳到最新</a>
<div id="asksWrap" class="asks-wrap">
<div class="asks-bar" id="asksBar" title="上下拖动调整高度">
<span class="asks-drag" aria-hidden="true"></span><span class="asks-bar-text" id="asksBarText">待回答 1 项</span><button type="button" class="asks-min" id="asksMin" title="最小化问询" aria-label="最小化问询" aria-expanded="true" aria-controls="asks">▾ 最小化</button>
</div>
<div id="asks" class="asks" data-h="ask-1">
<div class="ask ask-form">
<div class="ask-head"><span class="ask-icon">❓</span>Questions</div>
<form method="post" action="/s/ses_test/form" id="askForm">
<input type="hidden" name="csrf" value="test-csrf">
<input type="hidden" name="formID" value="frm_test">
<div class="ask-body">
<div class="ask-field" data-idx="0">
<div class="fld-title">目标分辨率</div>
<div class="fld-desc">这一轮驱动配置按哪个输出几何改？</div>
<div class="opts">
<label class="opt"><input type="radio" name="f_q0" value="按 1920×384 @50fps 改（推荐）" checked><span class="opt-body"><span class="opt-label">按 1920×384 @50fps 改（推荐）</span></span></label>
<label class="opt"><input type="radio" name="f_q0" value="先 1920×384，再切 1936×1552"><span class="opt-body"><span class="opt-label">先 1920×384，再切 1936×1552</span></span></label>
<label class="opt"><input type="radio" name="f_q0" value="直接保留 1936×1552"><span class="opt-body"><span class="opt-label">直接保留 1936×1552</span></span></label>
</div>
<input class="custom" type="text" name="f_q0" placeholder="其它(自填)…">
</div>
</div>
<div class="ask-foot">
<button type="submit" name="action" value="reply" class="ask-submit">提交</button>
<button type="submit" name="action" value="cancel" class="ask-cancel danger">取消</button>
</div>
</form>
</div>
</div>
</div>
<div id="inbox"><details class="ibdock" data-def="0">
<summary><span class="ibCount">2 queued</span><span class="ibNext"> · 第一条</span></summary>
<div class="iblist">
<div class="inbox-item" data-inbox-id="msg_q1" data-delivery="queue"><span class="ib-mark">↳</span><span class="ib-kind">待发送</span><span class="ib-delivery queue">排队</span><span class="ib-text" title="第一条">第一条</span><span class="ib-acts"><button type="button" data-inbox-op="toggle">改为插话</button><button type="button" data-inbox-op="cancel" class="danger">取消</button></span></div>
<div class="inbox-item" data-inbox-id="msg_q2" data-delivery="steer"><span class="ib-mark">↳</span><span class="ib-kind">待发送</span><span class="ib-delivery steer">插话</span><span class="ib-text" title="第二条">第二条</span><span class="ib-acts"><button type="button" data-inbox-op="toggle">改为排队</button><button type="button" data-inbox-op="cancel" class="danger">取消</button></span></div>
</div>
</details></div>
<div id="composer" class="chat-composer">
<div id="cmds" class="cmdpop" role="listbox" aria-label="命令" hidden></div>
<div id="mentions" class="cmdpop mentionpop" role="listbox" aria-label="文件" hidden></div>
<div class="composer-tools" id="ctoolbar">
<form method="post" action="/agent" class="ctl agentctl">
<input type="hidden" name="csrf" value="test-csrf">
<select name="agent" id="agentSel"><option value="">默认</option><option value="build" selected>Build</option><option value="plan">Plan</option></select>
<button type="submit" class="chip apply">应用</button>
</form>
<form method="post" action="/model" class="ctl modelctl">
<input type="hidden" name="csrf" value="test-csrf">
<select name="model" id="modelSel"><optgroup label="a"><option value="a/m1" data-variants="low high" selected>M1</option><option value="a/m2" data-variants="">M2</option></optgroup></select>
<label class="ctl" id="variantWrap"><select name="variant" id="variantSel"><option value="">默认</option><option value="low">low</option><option value="high" selected>high</option></select></label>
<button type="submit" class="chip apply">应用</button>
</form>
<span class="ctl-spacer"></span>
<div class="seg" id="delivery"><label><input type="radio" name="delivery" value="queue" form="sendform">排队</label><label><input type="radio" name="delivery" value="steer" form="sendform" checked>插话</label></div>
<form method="post" action="/interrupt" class="ctl interrupt" id="interruptForm"><button type="submit">■ 中断</button></form>
</div>
<p class="chat-meta"><span class="state" id="stateBadge">● 运行中</span> · 更新 <span id="updatedText">刚刚</span> · 夹具</p>
<div class="chat-ops" id="chatOps"><details class="info"><summary>会话信息</summary><dl class="meta"><dt>目录</dt><dd>/tmp/proj</dd></dl></details><input type="checkbox" id="opsToggle" class="ops-toggle" aria-label="展开更多会话操作"><details class="more"><summary class="chip">更多</summary><div class="more-menu">
<form method="post" action="/s/ses_test/compact" id="compactForm"><button type="submit">压缩上下文</button></form>
<form method="post" action="/s/ses_test/undo" id="undoForm"><button type="submit">撤销</button></form>
<form method="post" action="/s/ses_test/redo" id="redoForm"><button type="submit">重做</button></form>
<div class="more-forms"><form method="post" action="/s/ses_test/rename"><label>标题 <input type="text" name="title" value="夹具"></label><button type="submit">改名</button></form><form method="post" action="/s/ses_test/fork" id="forkForm"><input type="hidden" name="csrf" value="test-csrf"></form></div>
<a class="danger" href="/s/ses_test/delete">删除</a>
</div></details><details class="tui"><summary class="chip">在 TUI 打开</summary><div class="tui-box"><code>opencode</code></div></details></div>
${trimup ? '<a class="chip older-link" href="/s/ses_test?cursor=old-cursor">加载更旧消息</a>' : ''}
<form method="post" action="/send" id="sendform" enctype="multipart/form-data">
<label class="attach" hidden>📎<input type="file" name="files" multiple></label>
<textarea name="text" id="input" class="cinput" rows="2" placeholder="输入消息后点发送"></textarea>
<button type="submit" class="send-btn">发送</button>
<div class="attach-list" id="attachList" aria-live="polite"></div>
</form>
<div class="progress" id="progress"><span class="pbar"><i></i><i></i><i></i><i></i><i></i><i></i><i></i><i></i></span><span class="phint"><b>esc</b> interrupt</span></div>
<div class="prompt-footer"><span class="pfoot-agent">Build · M1 · high</span><span class="pfoot-dir">/tmp</span><button type="button" id="agentHint">tab agents</button><button type="button" id="cmdHint">ctrl+p commands</button></div>
<button type="button" id="btnComposer" class="chip" hidden>▾ 收起</button>
</div>
</section>
</div>
<dialog id="dlgCmd" class="dlgcmd" aria-label="命令与技能">
<form method="post" action="/command" class="cmdform"><label>命令 <input type="text" name="name" value=""></label><label>参数 <input type="text" name="args"></label><div class="cmdactions"><button type="submit" class="chip">执行</button><button type="button" class="chip" id="cmdClose">关闭</button></div></form>
</dialog>
<dialog id="dlgHelp" class="dlghelp" aria-label="命令与快捷键">
<div class="help-head"><b>命令与快捷键</b><button type="button" class="chip" id="helpClose">关闭</button></div>
<div class="keys-grid"><div class="keys-sec">命令</div><kbd>/</kbd><div>打开命令面板</div><kbd>Ctrl+P</kbd><div>随时打开命令面板</div>
<div class="keys-sec">会话</div><kbd>Esc</kbd><div>关命令面板；连按两下中断</div><kbd>End</kbd><div>跳回最新消息</div></div>
</dialog>
<dialog id="dlgPick" class="dlgcmd dlgpick" aria-label="选择">
<div class="pick-head"><b id="pickTitle">选择</b><button type="button" class="chip" id="pickClose">关闭</button></div>
<input type="search" id="pickFilter" class="pick-filter" placeholder="输入以过滤…" autocomplete="off">
<div id="pickList" class="pick-list" role="listbox" aria-label="选项"></div>
</dialog>
<dialog id="dlgExport" class="dlg" aria-label="导出会话">
<div class="dlgform">
<h3>导出会话</h3>
<div class="fldrow" id="exportFormats">
<label class="chkfld"><input type="radio" name="exportFormat" id="exportFormatMarkdown" value="markdown" checked><span>Markdown（转录）</span></label>
<label class="chkfld"><input type="radio" name="exportFormat" id="exportFormatJson" value="json"><span>JSON（原始数据）</span></label>
</div>
<label class="chkfld" id="exportSanitizeRow"><input type="checkbox" id="exportSanitize" checked><span>脱敏（隐藏标题、目录与 metadata）</span></label>
<p class="dlghint" id="exportHint">下载为 Markdown 转录（用户 + 助手正文 + 工具摘要，不含思考）。</p>
<p class="dlgerr" id="exportErr" hidden></p>
<div class="dlgacts">
<button type="button" class="chip" data-close>取消</button>
<button type="button" class="chip primary" id="exportOk">导出</button>
</div>
</div>
</dialog>
<dialog id="dlgNew" class="dlg"><div class="dlgform">
<h3>新建会话</h3>
<div class="fld"><span>工程目录</span><div class="dirrow"><input id="newDir" list="dirList" placeholder="/绝对/路径" autocomplete="off"><button type="button" class="chip" id="newBrowse">浏览…</button></div></div>
<label class="chkfld"><input type="checkbox" id="newWt"><span>在 worktree 中新建</span></label>
<div class="fldrow" id="newWtRow" hidden><label class="fld"><span>worktree 名字</span><div class="wtname"><input id="newWtName" placeholder="留空 = 随机" autocomplete="off"><button type="button" class="chip" id="newWtGen">生成</button></div></label></div>
<p class="dlghint" id="newWtHint" hidden>会另建一个工作树。</p>
<label class="fld"><span>标题（可空）</span><input id="newTitle" placeholder="留空则由 OpenCode 命名" autocomplete="off"></label>
<div class="fldrow"><label class="fld"><span>智能体</span><select id="newAgent"><option value="">默认</option></select></label><label class="fld"><span>模型</span><select id="newModel"><option value="">默认</option></select></label><label class="fld" id="newVariantWrap" hidden><span>变体</span><select id="newVariant"><option value="">默认</option></select></label></div>
<p class="dlgerr" id="newErr" hidden></p>
<div class="dlgacts"><button type="button" class="chip" data-close>取消</button><button type="button" class="chip primary" id="newOk">创建</button></div>
</div></dialog>
<dialog id="dlgImage" class="dlgimage" aria-label="图片预览">
<div class="imgview">
<div class="imgview-bar"><span id="imgViewName" class="imgview-name"></span><button type="button" class="chip" id="imgViewClose">关闭</button></div>
<img id="imgView" alt="">
</div>
</dialog>
<dialog id="dlgWhatsNew" class="dlg dlgwn" aria-labelledby="wnTitle">
<div class="wn"><div class="wn-head"><span class="wn-kicker">OpenCode 已更新</span><h3 id="wnTitle">What's new</h3><p class="wn-sub" id="wnSub"></p></div><div class="wn-body" id="wnBody"></div><div class="wn-foot"><a class="chip" id="wnLink" href="#" target="_blank" rel="noopener" hidden>在 GitHub 查看</a><button type="button" class="chip primary" id="wnClose">开始使用</button></div></div>
</dialog>
<dialog id="dlgDelete" class="dlg" aria-labelledby="dlgDeleteTitle">
<div class="dlgform">
<h3 id="dlgDeleteTitle">删除会话</h3>
<p class="dlgmsg" id="dlgDeleteText">即将删除「会话页交互夹具」。会话与消息会从 OpenCode 中移除，不能恢复。</p>
<form method="post" action="/s/ses_test/delete" id="dlgDeleteForm">
<input type="hidden" name="csrf" value="test-csrf">
<div class="dlgacts">
<button type="button" class="chip" data-close>取消</button>
<button type="submit" class="chip danger" id="dlgDeleteOk">确认删除</button>
</div>
</form>
</div>
</dialog>
<div id="toast" class="ok" role="status"${withToast ? '' : ' hidden'}>${withToast ? '已发送' : ''}</div>
<script src="/ocs_wasm.js${slow ? '?delay=800' : ''}"></script>
</body>
</html>
`;

const FIXTURE_LIST = `<!doctype html>
<html lang="zh-CN"><head><meta charset="utf-8"><title>列表夹具</title>
<link rel="stylesheet" href="/fixture.css"></head>
<body class="list-page">
<header class="topbar" id="topbar"><form method="get" action="/list" class="topbar-form">
<button type="button" id="btnFilters" class="chip" aria-expanded="false" aria-controls="topbar" hidden>筛选</button>
<label class="f"><span>搜索</span><input id="search" type="search" name="q" placeholder="标题关键字…" autocomplete="off"></label>
<label class="f nf"><span>工程目录</span><select id="dirFilter" name="dir"><option value="">全部</option><option value="/tmp/proj">/tmp/proj</option></select></label>
<label class="f nf"><span>排序</span><select id="order" name="order"><option value="desc">最近更新</option><option value="asc">最早更新</option></select></label>
<label class="chk nf"><input type="checkbox" id="showArchived" name="archived" value="1"> 显示已归档</label>
<button type="submit" class="chip nf apply">筛选</button>
<span class="hint nf" id="count">共 3 个会话</span>
<span class="status ok" id="status">已连接</span>
<a class="chip nf" href="/list" id="refreshLink">刷新</a>
</form></header>
<dialog id="dlgWhatsNew" class="dlg dlgwn" aria-labelledby="wnTitle">
<div class="wn"><div class="wn-head"><span class="wn-kicker">OpenCode 已更新</span><h3 id="wnTitle">What's new</h3><p class="wn-sub" id="wnSub"></p></div><div class="wn-body" id="wnBody"></div><div class="wn-foot"><a class="chip" id="wnLink" href="#" target="_blank" rel="noopener" hidden>在 GitHub 查看</a><button type="button" class="chip primary" id="wnClose">开始使用</button></div></div>
</dialog>
<div id="toast" role="status" hidden></div>
<div class="home-shell side-open" data-csrf="list-csrf">
<aside class="home-side" id="listpane" aria-label="会话列表">
<div class="side-inner">
<div id="listState" class="liststate" hidden><span id="listStateText"></span><button type="button" id="lsRetry" hidden>重试</button></div>
<table class="side-table"><thead><tr><th>标题</th><th>更新</th><th>Tokens</th><th class="ops"></th></tr></thead><tbody>
<tr data-id="ses_test" data-title="夹具" data-dir="/tmp/proj" data-pinned="1" data-archived="0"><td class="title"><a class="row-link" href="/s/ses_test"><div class="tmain">夹具</div></a></td><td>刚刚</td><td>1</td><td class="ops"><button type="button" class="rowops" aria-label="更多操作">⋯</button></td></tr>
<tr data-id="ses_1" data-title="甲" data-dir="/tmp/proj1" data-pinned="0" data-archived="1"><td class="title"><a class="row-link" href="/s/ses_1"><div class="tmain">甲</div></a></td><td>刚刚</td><td>1</td><td class="ops"><button type="button" class="rowops" aria-label="更多操作">⋯</button></td></tr>
<tr data-id="ses_2" data-title="乙" data-dir="/tmp/proj2" data-pinned="0" data-archived="0"><td class="title"><a class="row-link" href="/s/ses_2"><div class="tmain">乙</div></a></td><td>刚刚</td><td>1</td><td class="ops"><button type="button" class="rowops" aria-label="更多操作">⋯</button></td></tr>
</tbody></table>
</div>
</aside>
<div class="rz" id="resizer-mid" title="拖动调整宽度 · 双击复位">
<a class="handle" id="btnList" href="/list?side=0" aria-expanded="true" aria-label="收起会话列表" title="收起会话列表"><span class="ao">›</span><span class="ac">‹</span></a>
</div>
<section class="home-chat" aria-label="会话区">
<nav id="sessionTabs" aria-label="最近打开的会话"><div id="tabStrip"></div></nav>
<p>列表夹具</p>
</section>
</div>
<dialog id="dlgDelete" class="dlg" aria-labelledby="dlgDeleteTitle">
<div class="dlgform">
<h3 id="dlgDeleteTitle">删除会话</h3>
<p class="dlgmsg" id="dlgDeleteText">会话与消息会从 OpenCode 中移除，不能恢复。</p>
<form method="post" action="" id="dlgDeleteForm">
<input type="hidden" name="csrf" value="list-csrf">
<div class="dlgacts">
<button type="button" class="chip" data-close>取消</button>
<button type="submit" class="chip danger" id="dlgDeleteOk">确认删除</button>
</div>
</form>
</div>
</dialog>
<script src="/ocs_wasm.js"></script>
</body></html>`;

// 片段接口的返回：左栏结构与真实模板同构，data-probe 用来确认替换确实发生。
const PARTIAL_SIDE = `<aside class="home-side" id="listpane" data-probe="1" aria-label="会话列表">
<div class="side-inner"><div id="listState" class="liststate" hidden><span id="listStateText"></span><button type="button" id="lsRetry" hidden>重试</button></div><div class="side-scroll"><table class="sessions"><thead><tr><th>标题</th><th>更新</th><th>Tokens</th><th class="ops"></th></tr></thead><tbody>
<tr data-id="ses_1" data-title="甲" data-dir="/tmp/proj1" data-pinned="0" data-archived="1"><td class="title"><a href="/s/ses_1?q=abc"><div class="tmain">甲</div></a></td><td>刚刚</td><td>1</td><td class="ops"><button type="button" class="rowops" aria-label="更多操作">⋯</button></td></tr>
</tbody></table></div></div></aside>`;

// 新建 / 导入 / 选择目录弹窗的独立夹具：只保留这些流程要用的节点与顶栏入口。
const FIXTURE_DLG = `<!doctype html>
<html lang="zh-CN"><head><meta charset="utf-8"><title>弹窗夹具</title>
<link rel="stylesheet" href="/fixture.css"></head>
<body class="list-page">
<header class="topbar" id="topbar"><form method="get" action="/" class="topbar-form">
<a class="chip primary" href="/new" id="btnNewOpen">+ 新建</a>
<a class="chip nf" href="/new#import" id="btnImportOpen">导入</a>
</form></header>
<div class="home-shell" data-csrf="list-csrf">
<aside class="home-side" aria-label="会话列表">
<div class="side-inner"><div class="side-scroll">
<table class="sessions"><thead><tr><th>标题</th><th>更新</th><th>Tokens</th></tr></thead><tbody>
<tr data-id="ses_test" data-title="夹具" data-dir="/tmp/proj" data-pinned="1" data-archived="0"><td class="title"><a class="row-link" href="/s/ses_test"><div class="tmain">夹具</div></a></td><td>刚刚</td><td>1</td></tr>
</tbody></table>
</div></div>
</aside>
<section class="home-chat" aria-label="会话区"><p>弹窗夹具</p></section>
</div>
<datalist id="dirList"><option value="/tmp/proj"></option><option value="/home/tester/work"></option></datalist>
<dialog id="dlgNew" class="dlg"><div class="dlgform">
<h3>新建会话</h3>
<div class="fld"><span>工程目录</span><div class="dirrow"><input id="newDir" list="dirList" placeholder="/绝对/路径" autocomplete="off"><button type="button" class="chip" id="newBrowse">浏览…</button></div></div>
<label class="chkfld"><input type="checkbox" id="newWt"><span>在 worktree 中新建</span></label>
<div class="fldrow" id="newWtRow" hidden><label class="fld"><span>worktree 名字</span><div class="wtname"><input id="newWtName" placeholder="留空 = 随机,如 brave-panda" autocomplete="off"><button type="button" class="chip" id="newWtGen">生成</button></div></label></div>
<p class="dlghint" id="newWtHint" hidden>工程目录填 git 工程的源目录;会按 OpenCode 的 worktree 配置另建一个工作树,新会话开在那里。</p>
<label class="fld"><span>标题(可空)</span><input id="newTitle" placeholder="留空则由 OpenCode 命名" autocomplete="off"></label>
<div class="fldrow"><label class="fld"><span>智能体</span><select id="newAgent"><option value="">默认</option></select></label><label class="fld"><span>模型</span><select id="newModel"><option value="">默认</option></select></label><label class="fld" id="newVariantWrap" hidden><span>变体</span><select id="newVariant"><option value="">默认</option></select></label></div>
<p class="dlgerr" id="newErr" hidden></p>
<div class="dlgacts"><button type="button" class="chip" data-close>取消</button><button type="button" class="chip primary" id="newOk">创建</button></div>
</div></dialog>
<dialog id="dlgImport" class="dlg"><div class="dlgform">
<h3>导入会话</h3>
<label class="fld"><span>JSON 文件</span><input type="file" id="importFile" accept=".json,application/json"></label>
<div class="fld"><span>目标工程目录</span><div class="dirrow"><input id="importDir" list="dirList" placeholder="留空 = 用文件里记录的目录" autocomplete="off"><button type="button" class="chip" id="importBrowse">浏览…</button></div></div>
<p class="dlghint">接受本面板「导出」得到的文件(也可交给 <code>opencode session import</code>)。服务端会为新会话分配目录与项目,导入时<b>必须换新 ID</b>,因此文件名冲突时会自动重试。</p>
<p class="dlgerr" id="importErr" hidden></p>
<div class="dlgacts"><button type="button" class="chip" data-close>取消</button><button type="button" class="chip primary" id="importOk">导入</button></div>
</div></dialog>
<dialog id="dlgBrowse" class="dlg dlgbrowse" aria-label="选择目录"><div class="dlgform">
<h3>选择目录</h3>
<div class="browsebar"><button type="button" class="chip" id="browseUp" title="上一级" aria-label="上一级">↑</button><input id="browsePath" class="browsepath" autocomplete="off" spellcheck="false" placeholder="/绝对/路径"></div>
<div class="browsequick" id="browseQuick" aria-label="快捷入口"></div>
<input id="browseFilter" class="pickfilter" type="text" autocomplete="off" placeholder="筛选目录…">
<div id="browseList" class="browselist" role="listbox" aria-label="子目录" tabindex="-1"></div>
<p class="dlgerr" id="browseErr" hidden></p>
<div class="browsnew" id="browseNewRow" hidden><input id="browseNewName" placeholder="新文件夹名字" autocomplete="off"><button type="button" class="chip primary" id="browseNewOk">创建</button><button type="button" class="chip" id="browseNewCancel">取消</button></div>
<div class="dlgacts browses"><button type="button" class="chip" id="browseNewFolder">新建文件夹</button><span class="bspacer"></span><button type="button" class="chip" data-close>取消</button><button type="button" class="chip primary" id="browsePick">选择此目录</button></div>
</div></dialog>
<script src="/ocs_wasm.js"></script>
</body></html>`;

function serveFixture() {
  const wasmJs = fs.readFileSync(path.join(STATIC, 'ocs_wasm.js'));
  const wasmBin = fs.readFileSync(path.join(STATIC, 'ocs_wasm_bg.wasm'));
  // 待发送队列的夹具状态：改投递 / 取消后重新拼片段，模拟服务端 `/s/{id}/live`。
  let inboxItems = [
    { id: 'msg_q1', type: 'user', kind: '待发送', delivery: 'queue', text: '第一条' },
    { id: 'msg_q2', type: 'user', kind: '待发送', delivery: 'steer', text: '第二条' },
  ];
  let inboxVersion = 'v1';
  let inboxSeq = 1;
  // 服务端命令执行的请求体：用来断言走的是 JSON 命令通道。
  let cmdRequests = [];
  let actionRequests = [];
  // 分叉夹具：行菜单与 /fork 弹层直接请求上游接口，记录请求体并按需延迟/报错。
  let forkRequests = [];
  let forkDelay = 0;
  let forkFail = false;
  let partialRequests = [];
  // 列表页实时刷新夹具：只有带 live=1 打开列表时才在事件流里补一条会话更新。
  let listLive = false;
  // 事件流断线夹具：带 sse=dead 打开页面时 /api/event 直接 500。
  let sseDead = false;
  // 列表原位刷新失败夹具：partial 请求回 502 + JSON error，验证内联「加载失败 + 重试」。
  let listFail = false;
  let partialDelay = 0;
  // 更新流程夹具：记录 POST /__update 次数，结果由 /debug/update 切换。
  let updatePosts = 0;
  let updateCsrf = '';
  let mkdirCsrf = '';
  let updateResult = { ok: true, newVersion: '9.9.9' };
  let ctrlRequests = [];
  let ctrlDelay = 0;
  // 0 正常响应，1 全部失败，2 首次请求失败。
  let ctrlFailMode = 0;
  // 回到前台补拉的夹具：wakeReady 打开后 /live 才回新消息。
  let wakeReady = false;
  // 长会话贴底裁剪夹具：trimReady 打开后 /live 才回新消息与更旧消息游标。
  let trimReady = false;
  // /live 请求时刻：断言隐藏期间不轮询、回到前台只补一轮。
  let liveRequests = [];
  // /asks 请求时刻：断言 SSE 正常与断线时的轮询频率。
  let askRequests = [];
  let asksDelay = 0;
  // 导出延迟：验证连点防重与切页后旧响应不落到新页。
  let exportDelay = 0;
  // 服务端命令延迟：验证切页后旧响应不落到新页。
  let cmdDelay = 0;
  // 队列操作延迟与请求记录：验证连点防重。
  let inboxDelay = 0;
  let inboxRequests = [];
  // 中断延迟与请求次数：验证连点防重。
  let interruptDelay = 0;
  let interruptCount = 0;
  // 新建文件夹延迟与请求次数：验证连点防重与陈旧目录响应。
  let mkdirDelay = 0;
  let mkdirRequests = [];
  // 目录浏览按目录名延迟：验证切目录后旧列表响应被丢弃。
  let fsDelayMap = {};
  // 当前打开的 /api/event 连接：断言多标签只保留一条连接，并可按需推送事件。
  const sseClients = new Set();
  // 慢速会话页的请求记录：断言标签预取只在悬停时按需发起且单并发。
  let slowPages = [];
  // 新建 / 导入 / 目录浏览夹具的请求记录与「首次创建失败」开关。
  let dlgFailCreate = false;
  // 导出弹窗请求记录：格式、查询参数与是否真的走到下载接口。
  let exportRequests = [];
  // 行菜单「复制转录」的导出请求记录。
  let transcriptRequests = [];
  // 删除会话确认弹窗：每次提交记一条，用来断言「取消不发、确认只发一次」。
  let deleteRequests = [];
  // 带 ?ok= 的列表页载入次数：删除后的 303 应恰好落到一次成功提示。
  let okLoads = 0;
  let dlgBodies = { session: [], worktree: [], mkdir: [], import: [], fs: [] };
  const DLG_MODELS = [
    { providerID: 'anthropic', modelID: 'claude-x', name: 'Claude X', enabled: true, variants: [{ id: 'low' }, { id: 'high' }] },
    { providerID: 'openai', modelID: 'gpt-x', name: 'GPT X', enabled: true },
    { providerID: 'openai', modelID: 'embed', name: 'Embed', enabled: true, type: 'embedding' },
    { providerID: 'openai', modelID: 'off', name: 'Off', enabled: false },
  ];
  let dlgModelStages = [];
  // 发送夹具：延迟回包，方便观察「按下即清空 + 待发送气泡」的中间态。
  let sendCount = 0;
  let lastSendBody = '';
  let lastSendMsgId = '';
  let sendIds = [];
  let sendDelay = 400;
  let sendLiveHold = false;
  let sendRewriteId = false;
  let heldSends = [];
  let readySends = [];
  // 待应答卡片的轮询夹具：为 null 时回 204（内容没变），设了内容就整段替换。
  let asksPayload = null;
  const emitSse = (ev) => {
    const line = 'data: ' + JSON.stringify(ev) + '\n\n';
    for (const client of sseClients) {
      try { client.write(line); } catch (_) {}
    }
  };
  // 每次整页载入都回到初始队列：前面的用例可能改过投递方式/取消过条目。
  const resetInbox = () => {
    inboxItems = [
      { id: 'msg_q1', type: 'user', kind: '待发送', delivery: 'queue', text: '第一条' },
      { id: 'msg_q2', type: 'user', kind: '待发送', delivery: 'steer', text: '第二条' },
    ];
    inboxVersion = 'v1';
    inboxSeq = 1;
    asksPayload = null;
  };
  // 工具正式 part 落盘的时机由 step.ended 之后的一个标记模拟。
  let toolReady = false;
  const esc = (s) => String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
  const inboxHtml = () => {
    if (!inboxItems.length) return '<div id="inbox" hidden></div>';
    const rows = inboxItems.map((it) => {
      const steer = it.delivery === 'steer';
      return '<div class="inbox-item" data-inbox-id="' + it.id + '" data-delivery="' + it.delivery + '">' +
        '<span class="ib-mark">↳</span><span class="ib-kind">' + it.kind + '</span>' +
        '<span class="ib-delivery ' + it.delivery + '">' + (steer ? '插话' : '排队') + '</span>' +
        '<span class="ib-text" title="' + esc(it.text) + '">' + esc(it.text) + '</span>' +
        '<span class="ib-acts"><button type="button" data-inbox-op="toggle">' + (steer ? '改为排队' : '改为插话') + '</button>' +
        '<button type="button" data-inbox-op="cancel" class="danger">取消</button></span></div>';
    }).join('');
    return '<div id="inbox"><details class="ibdock" data-def="0"><summary><span class="ibCount">' +
      inboxItems.length + ' queued</span><span class="ibNext"> · ' + esc(inboxItems[0].text) +
      '</span></summary><div class="iblist">' + rows + '</div></details></div>';
  };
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
      if (url.pathname === '/ocs_wasm.js') {
        const delay = Number(url.searchParams.get('delay') || 0);
        if (delay > 0) {
          return setTimeout(() => ok('text/javascript; charset=utf-8', wasmJs), delay);
        }
        return ok('text/javascript; charset=utf-8', wasmJs);
      }
      if (url.pathname === '/ocs_wasm_bg.wasm') return ok('application/wasm', wasmBin);
      if (url.pathname === '/favicon.ico') { res.writeHead(204); return res.end(); }
      if (url.pathname === '/fixture.css') return ok('text/css; charset=utf-8', FIXTURE_CSS);
      if (url.pathname === '/api/event') {
        if (sseDead) {
          res.writeHead(500, { 'content-type': 'text/plain' });
          res.end('event stream down');
          return;
        }
        toolReady = false;
        res.writeHead(200, {
          'content-type': 'text/event-stream; charset=utf-8',
          'cache-control': 'no-store',
          'connection': 'keep-alive',
        });
        res.write(': connected\n\n');
        sseClients.add(res);
        const quiet = String(req.headers.referer || '').includes('quiet=1');
        // 依次推 started / delta / ended，再推 step.ended 让客户端拉一次增量对账：
        // 用来验证「文本逐字追加」和「替换整条时不丢已流出的正文」。
        // quiet=1 留给多标签/轮询用例：关闭自动事件，只由 /debug/emit 控制节奏。
        const timers = quiet ? [] : [
          [300, { type: 'session.reasoning.started', data: { sessionID: 'ses_test', assistantMessageID: 'msg_live', ordinal: 0 } }],
          [330, { type: 'session.reasoning.delta', data: { sessionID: 'ses_test', assistantMessageID: 'msg_live', ordinal: 0, delta: '思考' } }],
          [360, { type: 'session.reasoning.ended', data: { sessionID: 'ses_test', assistantMessageID: 'msg_live', ordinal: 0, text: '思考全文' } }],
          [420, { type: 'session.text.started', data: { sessionID: 'ses_test', assistantMessageID: 'msg_live', ordinal: 0 } }],
          [450, { type: 'session.text.delta', data: { sessionID: 'ses_test', assistantMessageID: 'msg_live', ordinal: 0, delta: '流式' } }],
          [500, { type: 'session.text.delta', data: { sessionID: 'ses_test', assistantMessageID: 'msg_live', ordinal: 0, delta: '文本' } }],
          [540, { type: 'session.text.ended', data: { sessionID: 'ses_test', assistantMessageID: 'msg_live', ordinal: 0, text: '流式文本' } }],
          [650, { type: 'session.step.ended', data: { sessionID: 'ses_test', assistantMessageID: 'msg_live' } }],
          // 第二次对账：验证用户折起的思考块不会被「运行中默认展开」顶回来。
          [2800, { type: 'session.step.streamed', data: { sessionID: 'ses_test', assistantMessageID: 'msg_live' } }],
          // 工具参数流式阶段：上游此时还没有 tool part，客户端要自己先占一行。
          [3500, { type: 'session.tool.input.started', data: { sessionID: 'ses_test', assistantMessageID: 'msg_tool', id: 'call_t1', name: 'shell' } }],
          [3520, { type: 'session.tool.input.delta', data: { sessionID: 'ses_test', assistantMessageID: 'msg_tool', id: 'call_t1', delta: '{"command"' } }],
          [3550, { type: 'session.tool.input.ended', data: { sessionID: 'ses_test', assistantMessageID: 'msg_tool', id: 'call_t1', text: '{"command": "echo hi"}' } }],
          [3620, { type: 'session.tool.called', data: { sessionID: 'ses_test', assistantMessageID: 'msg_tool', id: 'call_t1', input: { command: 'echo hi' } } }],
          // 参数落盘（input.ended）就先把命令写进临时行，不等 called。
          [3300, { type: 'session.tool.input.started', data: { sessionID: 'ses_test', assistantMessageID: 'msg_tool4', id: 'call_t4', name: 'shell' } }],
          [3320, { type: 'session.tool.input.ended', data: { sessionID: 'ses_test', assistantMessageID: 'msg_tool4', id: 'call_t4', text: '{"command": "git status"}' } }],
          [3720, { type: 'session.step.ended', data: { sessionID: 'ses_test', assistantMessageID: 'msg_tool' } }],
          [3800, { type: 'session.tool.input.started', data: { sessionID: 'ses_test', assistantMessageID: 'msg_tool2', id: 'call_t2', name: 'shell' } }],
          [3820, { type: 'session.tool.called', data: { sessionID: 'ses_test', assistantMessageID: 'msg_tool2', id: 'call_t2', name: 'shell', input: { command: 'pwd' } } }],
          [4000, { type: 'session.tool.success', data: { sessionID: 'ses_test', assistantMessageID: 'msg_tool2', id: 'call_t2', content: [] } }],
          // 正式行先落盘（上游常在参数还在流时就建出 tool part），后续事件不能
          // 再叠一行临时占位。
          [3860, { type: 'session.tool.input.started', data: { sessionID: 'ses_test', assistantMessageID: 'msg_tool3', id: 'call_t3', name: 'shell' } }],
          [3880, { type: 'session.tool.input.ended', data: { sessionID: 'ses_test', assistantMessageID: 'msg_tool3', id: 'call_t3', text: '{"command": "ls"}' } }],
          [3900, { type: 'session.tool.called', data: { sessionID: 'ses_test', assistantMessageID: 'msg_tool3', id: 'call_t3', input: { command: 'ls' } } }],
          [3700, { type: 'fixture.tool.ready', data: { sessionID: 'ses_test' } }],
        ].map(([at, ev]) => setTimeout(() => {
          if (ev.type === 'fixture.tool.ready') { toolReady = true; return; }
          res.write('data: ' + JSON.stringify(ev) + '\n\n');
        }, at));
        if (!quiet && listLive) {
          timers.push(setTimeout(() => {
            res.write('data: ' + JSON.stringify({ type: 'session.updated', data: { sessionID: 'ses_live' } }) + '\n\n');
          }, 900));
        }
        // 列表页夹具追加问询事件：验证行内 ⚑ 计数与回复后移除。
        if (!quiet && String(req.headers.referer || '').includes('/list')) {
          const asks = [
            [200, { type: 'form.created', data: { sessionID: 'ses_1', form: { id: 'form_a', sessionID: 'ses_1' } } }],
            [300, { type: 'permission.asked', data: { id: 'perm_a', sessionID: 'ses_2' } }],
            [400, { type: 'form.created', data: { sessionID: 'ses_1', form: { id: 'form_b', sessionID: 'ses_1' } } }],
            [520, { type: 'form.replied', data: { id: 'form_a', sessionID: 'ses_1' } }],
            [620, { type: 'permission.replied', data: { requestID: 'perm_a', sessionID: 'ses_2' } }],
          ];
          for (const [at, ev] of asks) {
            timers.push(setTimeout(() => {
              res.write('data: ' + JSON.stringify(ev) + '\n\n');
            }, at));
          }
        }
        res.on('close', () => {
          sseClients.delete(res);
          timers.forEach(clearTimeout);
        });
        return;
      }
      if (req.method === 'POST' && url.pathname === '/send') {
        let body = '';
        req.on('data', (c) => (body += c));
        req.on('end', () => {
          const text = body.toString('utf8');
          lastSendBody = text;
          const match = /name="text"\r?\n\r?\n([\s\S]*?)\r?\n--/.exec(text);
          const sent = match ? match[1].trim() : '发送内容';
          const idMatch = /name="msg_id"\r?\n\r?\n([^\r\n]*)/.exec(text);
          const clientId = idMatch ? idMatch[1].trim() : '';
          sendCount += 1;
          if (sent.includes('fail-me')) {
            return setTimeout(() => {
              res.writeHead(303, { location: '/s/ses_test?err=' + encodeURIComponent('发送失败：测试原因'), 'cache-control': 'no-store' });
              res.end();
            }, 300);
          }
          const mid = sendRewriteId
            ? 'msg_rewritten_' + sendCount
            : (clientId || 'msg_sent_' + sendCount);
          lastSendMsgId = mid;
          sendIds.push({ client: clientId, mid });
          const escape = (t) => t.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
          const html = '<article class="msg user" id="' + esc(mid) + '" data-h="sent"><div class="turn-head"><span class="marker">❯</span><span class="who">你</span></div><div class="content">' + escape(sent) + '</div></article>';
          const item = { id: mid, client: clientId, html, text: sent };
          if (sendLiveHold) heldSends.push(item);
          else readySends.push(item);
          setTimeout(() => {
            res.writeHead(303, {
              location: '/?ok=' + encodeURIComponent('已发送') + '&mid=' + encodeURIComponent(mid),
              'cache-control': 'no-store',
            });
            res.end();
          }, sendDelay);
        });
        return;
      }
      if (url.pathname === '/debug/sends' && req.method === 'GET') {
        return ok('application/json; charset=utf-8', JSON.stringify({ count: sendCount, body: lastSendBody, msgId: lastSendMsgId, ids: sendIds }));
      }
      if (url.pathname === '/debug/send' && req.method === 'GET') {
        if (url.searchParams.has('clear')) {
          sendCount = 0;
          lastSendBody = '';
          lastSendMsgId = '';
          sendIds = [];
          heldSends = [];
          readySends = [];
        }
        if (url.searchParams.has('delay')) sendDelay = Number(url.searchParams.get('delay')) || 0;
        if (url.searchParams.has('hold')) sendLiveHold = url.searchParams.get('hold') === '1';
        if (url.searchParams.has('rewrite')) sendRewriteId = url.searchParams.get('rewrite') === '1';
        if (url.searchParams.has('release')) {
          const raw = url.searchParams.get('release');
          if (raw === 'all') {
            readySends.push(...heldSends);
            heldSends = [];
          } else {
            const idx = Number(raw) || 0;
            const picked = heldSends.splice(idx, 1)[0];
            if (picked) readySends.push(picked);
          }
        }
        return ok('application/json; charset=utf-8', JSON.stringify({
          count: sendCount,
          msgId: lastSendMsgId,
          ids: sendIds,
          hold: sendLiveHold,
          rewrite: sendRewriteId,
          held: heldSends.map((x) => x.id),
          ready: readySends.map((x) => x.id),
        }));
      }
      if (req.method === 'POST' && /^\/s\/ses_[^/]+\/delete$/.test(url.pathname)) {
        let body = '';
        req.on('data', (c) => (body += c));
        req.on('end', () => {
          deleteRequests.push({ path: url.pathname, body });
          res.writeHead(303, { location: '/?ok=' + encodeURIComponent('已删除会话'), 'cache-control': 'no-store' });
          res.end();
        });
        return;
      }
      if (url.pathname === '/debug/deletes' && req.method === 'GET') {
        return ok('application/json; charset=utf-8', JSON.stringify({ count: deleteRequests.length, last: deleteRequests[deleteRequests.length - 1] || null, okLoads }));
      }
      if (req.method === 'POST' && /^\/api\/session\/ses_(test|1|2)\/fork$/.test(url.pathname)) {
        let body = '';
        req.on('data', (c) => (body += c));
        req.on('end', () => {
          forkRequests.push({ path: url.pathname, body, type: req.headers['content-type'] || '' });
          const reply = () => {
            if (forkFail) {
              res.writeHead(500, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' });
              res.end(JSON.stringify({ error: '上游繁忙' }));
              return;
            }
            ok('application/json; charset=utf-8', JSON.stringify({
              data: { id: 'ses_forked', info: { id: 'ses_forked', title: '已分叉会话', parentID: null } },
            }));
          };
          if (forkDelay > 0) setTimeout(reply, forkDelay);
          else reply();
        });
        return;
      }
      if (url.pathname === '/debug/fork' && req.method === 'GET') {
        if (url.searchParams.has('reset')) forkRequests = [];
        if (url.searchParams.has('delay')) forkDelay = Number(url.searchParams.get('delay')) || 0;
        if (url.searchParams.has('fail')) forkFail = url.searchParams.get('fail') === '1';
        return ok('application/json; charset=utf-8', JSON.stringify({ requests: forkRequests, delay: forkDelay, fail: forkFail }));
      }
      if (req.method === 'POST' && /^\/s\/ses_(test|1|2)\/(pin|archive|unarchive|fork|rename|move|undo|redo)$/.test(url.pathname)) {
        let body = '';
        req.on('data', (c) => (body += c));
        req.on('end', () => {
          actionRequests.push({ path: url.pathname, body, type: req.headers['content-type'] || '' });
          res.writeHead(303, { location: '/list?ok=done', 'cache-control': 'no-store' });
          res.end();
        });
        return;
      }
      if (req.method === 'POST' && (url.pathname === '/model' || url.pathname === '/agent' || url.pathname === '/command')) {
        let body = '';
        req.on('data', (c) => (body += c));
        req.on('end', () => {
          ctrlRequests.push({ path: url.pathname, body, type: req.headers['content-type'] || '', at: Date.now() });
          const fail = ctrlFailMode === 1 || (ctrlFailMode === 2 && (ctrlFailMode = 0, true));
          const httpFail = ctrlFailMode === 3;
          const reply = () => {
            if (httpFail) {
              res.writeHead(500, { 'content-type': 'text/plain; charset=utf-8', 'cache-control': 'no-store' });
              return res.end('boom');
            }
            if (fail) {
              res.writeHead(303, {
                location: url.pathname + '?err=' + encodeURIComponent('切换失败：模拟原因'),
                'cache-control': 'no-store',
              });
              return res.end();
            }
            ok('text/html; charset=utf-8', '<p>ok</p>');
          };
          if (ctrlDelay > 0) setTimeout(reply, ctrlDelay);
          else reply();
        });
        return;
      }
      if (req.method === 'GET' && (url.pathname === '/model' || url.pathname === '/agent')) {
        return ok('text/html; charset=utf-8', '<p>ok</p>');
      }
      if (url.pathname === '/s/ses_dead') {
        // 上游已删除的会话：服务端对脚本请求仍回 404，页面自己弹提示并摘标签。
        res.writeHead(404, { 'content-type': 'text/html; charset=utf-8' });
        return res.end('<!doctype html><html><head><title>会话不存在</title></head><body><h1>会话不存在</h1></body></html>');
      }
      if (/^\/s\/ses_(test|1|2|3|4|forked|a|b|c|slow1|slow2)$/.test(url.pathname)) {
        // 切标签/点左栏要同文档换 body，目标页得是真正的 ses_1 / ses_2 页面
        // （SSR 里 id 与正文都不同），且慢 700ms 返回，方便采到加载态。
        // 只让真正的整页导航重置队列；后台预热标签页是 fetch，不能把夹具状态清掉。
        if (req.headers['sec-fetch-mode'] === 'navigate') resetInbox();
        const sid = url.pathname.slice(3);
        if (sid === 'ses_slow1' || sid === 'ses_slow2') slowPages.push(url.pathname);
        let html = FIXTURE_HTML(false, false);
        if (sid !== 'ses_test') {
          html = html
            .replace(/data-session-id="ses_test"/g, `data-session-id="${sid}"`)
            .replace(/data-id="ses_test"/g, `data-id="${sid}"`)
            .replace('会话页交互夹具', sid === 'ses_1' ? '切换目标会话' : sid === 'ses_forked' ? '分叉会话' : '第二个会话')
            .replace('消息正文', sid === 'ses_1' ? '目标会话正文' : '第二个会话正文');
        }
        if (String(req.headers.cookie || '').includes('ocs_explore=0')) {
          html = html.replace('data-explore="1"', 'data-explore="0"');
        }
        // ses_a / ses_b 只用于标签悬停预取与拖拽，不参与「切换加载态」用例，直接返回。
        return setTimeout(() => ok('text/html; charset=utf-8', html), /^ses_(a|b)$/.test(sid) ? 0 : 700);
      }
      if (url.pathname === '/api/session/ses_test/interrupt' && req.method === 'POST') {
        req.resume();
        interruptCount += 1;
        if (interruptDelay > 0) {
          return setTimeout(() => ok('application/json', JSON.stringify({ interrupted: true })), interruptDelay);
        }
        return ok('application/json', JSON.stringify({ interrupted: true }));
      }
      if (url.pathname.startsWith('/api/session/ses_test/inbox')) {
        const id = url.pathname.split('/').pop();
        if (req.method === 'GET') {
          return ok('application/json; charset=utf-8', JSON.stringify({ data: inboxItems }));
        }
        if (req.method === 'PATCH' || req.method === 'DELETE') {
          let body = '';
          req.on('data', (c) => (body += c));
          req.on('end', () => {
            inboxRequests.push({ op: req.method, id });
            if (req.method === 'DELETE') {
              inboxItems = inboxItems.filter((it) => it.id !== id);
            } else {
              const index = inboxItems.findIndex((it) => it.id === id);
              if (index >= 0) {
                try {
                  const next = JSON.parse(body);
                  if (next.delivery) inboxItems[index].delivery = next.delivery;
                } catch (_) { /* 保持原样 */ }
              }
            }
            inboxVersion = 'v' + (++inboxSeq);
            const reply = () => {
              res.writeHead(204, { 'cache-control': 'no-store' });
              res.end();
            };
            if (inboxDelay > 0) setTimeout(reply, inboxDelay);
            else reply();
          });
          return;
        }
      }
      if (url.pathname === '/s/ses_test/asks') {
        askRequests.push(Date.now());
        const payload = asksPayload;
        const delay = asksDelay;
        const reply = () => {
          // 内容没变时与线上一致回 204，避免 3 秒轮询反复替换卡片。
          if (!payload) {
            res.writeHead(204, { 'cache-control': 'no-store' });
            return res.end();
          }
          return ok('application/json; charset=utf-8', JSON.stringify(payload));
        };
        if (delay > 0) return setTimeout(reply, delay);
        return reply();
      }
      if (url.pathname === '/debug/asks-delay') {
        asksDelay = Number(url.searchParams.get('ms') || 0) || 0;
        return ok('application/json; charset=utf-8', JSON.stringify({ delay: asksDelay }));
      }
      if (url.pathname === '/debug/trim') {
        trimReady = url.searchParams.get('on') === '1';
        return ok('application/json; charset=utf-8', JSON.stringify({ trimReady }));
      }
      if (url.pathname === '/debug/asks') {
        if (url.searchParams.get('empty') === '1') {
          asksPayload = { h: 'ask-0', hidden: true, html: '' };
        } else if (url.searchParams.get('on') === '1') {
          const options = [
            '按 1920×384 @50fps 改（推荐）',
            '先 1920×384，再切 1936×1552',
            '直接保留 1936×1552',
          ];
          const text = url.searchParams.get('text') || '';
          const checked = Number(url.searchParams.get('i') || 0);
          const count = Math.max(1, Math.min(3, Number(url.searchParams.get('n') || 1)));
          const cards = Array.from({ length: count }, (_, idx) => {
            const key = 'f_q' + idx;
            const radios = options.map((v, i) =>
              '<label class="opt"><input type="radio" name="' + key + '" value="' + esc(v) + '"' +
              (i === checked ? ' checked' : '') +
              '><span class="opt-body"><span class="opt-label">' + esc(v) + '</span></span></label>').join('');
            return '<div class="ask ask-form"><div class="ask-head"><span class="ask-icon">❓</span>Questions</div>' +
              '<form method="post" action="/s/ses_test/form"><div class="ask-body">' +
              '<div class="ask-field" data-idx="0"><div class="fld-title">目标分辨率</div>' +
              '<div class="opts">' + radios + '</div>' +
              '<input class="custom" type="text" name="' + key + '" value="' + esc(text) + '"></div>' +
              '</div></form></div>';
          }).join('');
          asksPayload = { h: 'ask-2', hidden: false, html: cards };
        } else {
          asksPayload = null;
        }
        if (url.searchParams.get('empty') === '1') {
          emitSse({ type: 'form.replied', data: { id: 'form_fixture', sessionID: 'ses_test' } });
        } else if (url.searchParams.get('on') === '1') {
          emitSse({ type: 'form.created', data: { sessionID: 'ses_test', form: { id: 'form_fixture', sessionID: 'ses_test' } } });
        } else {
          emitSse({ type: 'form.replied', data: { id: 'form_fixture', sessionID: 'ses_test' } });
        }
        return ok('application/json; charset=utf-8', JSON.stringify({ on: !!asksPayload }));
      }
      if (url.pathname === '/s/ses_test/live') {
        liveRequests.push(Date.now());
        const since = url.searchParams.get('since') || '';
        const ib = url.searchParams.get('ib') || '';
        const hashes = url.searchParams.get('hashes') || '';
        // 发送成功后轮询：把已放行的用户消息补进来，待发送气泡据此退场。
        if (since === 'fixture-fp' && readySends.length > 0) {
          const items = readySends;
          readySends = [];
          res.writeHead(200, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' });
          return res.end(JSON.stringify({
            fp: 'fixture-fp',
            state_text: '空闲',
            state_class: '',
            running: false,
            retrying: false,
            updated: '刚刚',
            drop: [],
            html: items.map((x) => x.html).join(''),
            ib: inboxVersion,
            inbox: '',
          }));
        }
        // 贴底裁剪与上翻不裁：trimReady 打开后补一条新消息并带回更旧消息游标。
        if ((since === 'trim-stale' || since === 'trimup-stale') && ib === inboxVersion) {
          if (!trimReady) {
            res.writeHead(204, { 'cache-control': 'no-store' });
            return res.end();
          }
          res.writeHead(200, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' });
          return res.end(JSON.stringify({
            fp: since === 'trim-stale' ? 'trim-fresh' : 'trimup-fresh',
            state_text: '空闲',
            state_class: '',
            running: false,
            retrying: false,
            updated: '刚刚',
            drop: [],
            html: [0, 1, 2, 3, 4].map((i) =>
              '<article class="msg assistant" id="msg_trim' + i + '" data-h="trim">' +
              '<div class="content">裁剪对账新消息 ' + i + '</div></article>').join(''),
            cursor: 'trim-cursor',
            ib: inboxVersion,
            inbox: '',
          }));
        }
        // 回到前台：隐藏期间上游已经有了新消息，wakeReady 打开后补回来。
        if (since === 'wake-stale') {
          if (!wakeReady || ib !== inboxVersion) {
            res.writeHead(204, { 'cache-control': 'no-store' });
            return res.end();
          }
          res.writeHead(200, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' });
          return res.end(JSON.stringify({
            fp: 'wake-fresh',
            state_text: '空闲',
            state_class: '',
            running: false,
            retrying: false,
            updated: '刚刚',
            drop: [],
            html: '<article class="msg assistant" id="msg_wake" data-h="wake">回到前台后补上的内容</article>',
            ib: inboxVersion,
            inbox: '',
          }));
        }
        // 工具正式 part 在这时落盘：用它替换临时行，并检查不会同时留下两行。
        if (toolReady && ib === inboxVersion && hashes.includes('msg_tool.live') && !since.startsWith('wake-')) {
          res.writeHead(200, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' });
          return res.end(JSON.stringify({
            fp: 'fresh',
            state_text: '● 运行中',
            state_class: 'running',
            running: true,
            retrying: false,
            updated: '刚刚',
            drop: [],
            html: '<article class="msg assistant" id="msg_tool" data-h="tool-official">' +
              '<div class="toolrow" data-tool-id="call_t1"><span class="tmark">$</span>' +
              '<span class="tname">echo hi</span></div></article>',
            ib: inboxVersion,
            inbox: '',
          }));
        }
        // 后台标签页暂停轮询期间漏掉的旧消息：补进来时要按 data-created 插回原位，
        // 不能追加到页尾（页尾可能已经有 SSE 先写出的最新一条）。
        if (since === 'order-stale' && ib === inboxVersion) {
          res.writeHead(200, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' });
          return res.end(JSON.stringify({
            fp: 'order-fp',
            state_text: '空闲',
            state_class: '',
            running: false,
            retrying: false,
            updated: '刚刚',
            drop: [],
            html: '<article class="msg assistant" id="msg_mid" data-h="mid" data-created="1700000040000">' +
              '<div class="content">补进来的旧消息</div></article>',
            ib: inboxVersion,
            inbox: '',
          }));
        }
        if (since !== 'stale' && ib === inboxVersion) {
          res.writeHead(204, { 'cache-control': 'no-store' });
          return res.end();
        }
        res.writeHead(200, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' });
        return res.end(JSON.stringify({
          fp: 'fresh',
          state_text: '● 运行中',
          state_class: 'running',
          running: true,
          retrying: false,
          updated: '刚刚',
          drop: since === 'stale' ? ['msg_old'] : [],
          html: since === 'stale' ? '<article class="msg assistant" id="msg_live" data-h="live">' +
            '<details class="reasoning"><summary><span class="rWord rDone">Thought</span></summary>' +
            '<div class="content">思考全文</div></details>实时更新</article>' +
            '<article class="msg assistant live" id="msg_reason2" data-h="live">' +
            '<details class="reasoning" open><summary><span class="rWord">Thinking</span></summary>' +
            '<div class="content">运行中的思考</div></details></article>' : '',
          ib: inboxVersion,
          inbox: ib === inboxVersion ? '' : inboxHtml(),
        }));
      }
      // ses_1 / ses_2 的页面同样会起轮询，但夹具只需要「有应答」：
      // 204 不改页面，也不会在控制台留下 404。
      if (/^\/s\/ses_[^/]+\/live$/.test(url.pathname)) {
        res.writeHead(204, { 'cache-control': 'no-store' });
        return res.end();
      }
      if (url.pathname === '/debug/actions' && req.method === 'GET') {
        return ok('application/json; charset=utf-8', JSON.stringify(actionRequests));
      }
      if (url.pathname === '/debug/controls' && req.method === 'GET') {
        if (url.searchParams.has('clear')) ctrlRequests.length = 0;
        if (url.searchParams.has('delay')) ctrlDelay = Number(url.searchParams.get('delay')) || 0;
        if (url.searchParams.has('fail')) ctrlFailMode = Number(url.searchParams.get('fail')) || 0;
        return ok('application/json; charset=utf-8', JSON.stringify(ctrlRequests));
      }
      if (url.pathname === '/debug/cmd' && req.method === 'GET') {
        if (url.searchParams.has('delay')) cmdDelay = Number(url.searchParams.get('delay')) || 0;
        return ok('application/json; charset=utf-8', JSON.stringify(cmdRequests));
      }
      if (url.pathname === '/debug/export' && req.method === 'GET') {
        if (url.searchParams.has('delay')) exportDelay = Number(url.searchParams.get('delay')) || 0;
        if (url.searchParams.has('clear')) exportRequests.length = 0;
        return ok('application/json; charset=utf-8', JSON.stringify(exportRequests));
      }
      if (url.pathname === '/debug/inbox' && req.method === 'GET') {
        if (url.searchParams.has('delay')) inboxDelay = Number(url.searchParams.get('delay')) || 0;
        if (url.searchParams.has('clear')) inboxRequests.length = 0;
        return ok('application/json; charset=utf-8', JSON.stringify({
          delay: inboxDelay,
          count: inboxRequests.length,
          requests: inboxRequests,
        }));
      }
      if (url.pathname === '/debug/interrupt' && req.method === 'GET') {
        if (url.searchParams.has('delay')) interruptDelay = Number(url.searchParams.get('delay')) || 0;
        if (url.searchParams.has('clear')) interruptCount = 0;
        return ok('application/json; charset=utf-8', JSON.stringify({ delay: interruptDelay, count: interruptCount }));
      }
      if (url.pathname === '/debug/mkdir' && req.method === 'GET') {
        if (url.searchParams.has('delay')) mkdirDelay = Number(url.searchParams.get('delay')) || 0;
        if (url.searchParams.has('clear')) mkdirRequests = [];
        return ok('application/json; charset=utf-8', JSON.stringify({ delay: mkdirDelay, count: mkdirRequests.length }));
      }
      if (url.pathname === '/debug/transcript' && req.method === 'GET') {
        return ok('application/json; charset=utf-8', JSON.stringify(transcriptRequests));
      }
      if (url.pathname === '/api/session' && url.searchParams.get('parentID') === 'ses_test') {
        return ok('application/json; charset=utf-8', JSON.stringify({
          data: [{
            id: 'ses_1',
            parentID: 'ses_test',
            title: '子会话甲',
            location: { directory: '/tmp/proj/sub' },
            time: { created: 1700000000000, updated: 1700000060000 },
          }],
        }));
      }
      if (url.pathname === '/api/skill' && req.method === 'GET') {
        return ok('application/json; charset=utf-8', JSON.stringify({
          data: [{ id: 'sk_demo', name: '演示技能', description: '技能说明' }],
        }));
      }
      if (url.pathname === '/s/ses_test/export.md') {
        exportRequests.push({ format: 'md', query: url.search });
        const reply = () => ok('text/markdown; charset=utf-8', '# 会话导出\n\n正文');
        if (exportDelay > 0) return setTimeout(reply, exportDelay);
        return reply();
      }
      if (url.pathname === '/s/ses_1/export.md') {
        transcriptRequests.push({ path: url.pathname, query: url.search });
        return ok('text/markdown; charset=utf-8', '# 会话导出\n\n转录正文');
      }
      if (url.pathname === '/s/ses_test/export.json') {
        exportRequests.push({ format: 'json', query: url.search });
        const reply = () => ok('application/json; charset=utf-8', JSON.stringify({ data: { info: { id: 'ses_test' }, messages: [] } }));
        if (exportDelay > 0) return setTimeout(reply, exportDelay);
        return reply();
      }
      if (url.pathname === '/api/command' && req.method === 'GET') {
        // 慢 300ms：验证面板等待工程命令时仍能输入，且先显示内置命令。
        const dir = url.searchParams.get('location[directory]') || '';
        return setTimeout(() => ok('application/json; charset=utf-8', JSON.stringify({
          data: dir ? [
            { name: 'review', description: '审查本轮改动' },
            { name: 'undo', description: '服务端撤销' },
          ] : [],
        })), 300);
      }
      if (url.pathname === '/s/ses_test/command' && req.method === 'POST') {
        let body = '';
        req.on('data', (c) => (body += c));
        req.on('end', () => {
          cmdRequests.push({ path: url.pathname, type: req.headers['content-type'] || '', body });
          const reply = () => {
            res.writeHead(303, {
              location: '/s/ses_test?ok=' + encodeURIComponent('已执行 /review'),
              'cache-control': 'no-store',
            });
            res.end();
          };
          if (cmdDelay > 0) setTimeout(reply, cmdDelay);
          else reply();
        });
        return;
      }
      if (url.pathname === '/__health') {
        // sse=dead 场景：health 比 SSE onerror 晚到，避免两者写状态条的竞态，
        // 让「事件流断开」文案有稳定可观察的窗口（应用行为本身与 JS 版一致）。
        if (sseDead) {
          return setTimeout(() => ok('application/json; charset=utf-8', JSON.stringify({
            ok: true,
            home: '/home/tester',
            base: 'http://127.0.0.1:49374',
            configDir: '/home/tester/.config/opencode',
          })), 1500);
        }
        return ok('application/json; charset=utf-8', JSON.stringify({
          ok: true,
          home: '/home/tester',
          base: 'http://127.0.0.1:49374',
          configDir: '/home/tester/.config/opencode',
        }));
      }
      if (req.method === 'POST' && url.pathname === '/__update') {
        updatePosts += 1;
        updateCsrf = String(req.headers['x-ocs-csrf'] || '');
        return ok('application/json; charset=utf-8', JSON.stringify(updateResult));
      }
      if (url.pathname === '/debug/csrf') {
        return ok('application/json; charset=utf-8', JSON.stringify({ update: updateCsrf, mkdir: mkdirCsrf }));
      }
      if (url.pathname === '/debug/update') {
        if (url.searchParams.get('ok') === '0') {
          updateResult = { ok: false, step: 'update', error: url.searchParams.get('error') || '模拟失败' };
        } else {
          updateResult = { ok: true, newVersion: '9.9.9' };
        }
        return ok('application/json; charset=utf-8', JSON.stringify(updateResult));
      }
      if (url.pathname === '/debug/update-requests') {
        return ok('application/json; charset=utf-8', String(updatePosts));
      }
      if (url.pathname === '/debug/wake') {
        wakeReady = url.searchParams.get('on') === '1';
        return ok('application/json; charset=utf-8', JSON.stringify({ wakeReady }));
      }
      if (url.pathname === '/debug/live') {
        if (url.searchParams.has('clear')) liveRequests = [];
        return ok('application/json; charset=utf-8', JSON.stringify({ count: liveRequests.length }));
      }
      if (url.pathname === '/debug/sse') {
        return ok('application/json; charset=utf-8', JSON.stringify({ count: sseClients.size }));
      }
      if (url.pathname === '/debug/askcalls') {
        if (url.searchParams.has('clear')) askRequests = [];
        return ok('application/json; charset=utf-8', JSON.stringify({ count: askRequests.length, times: askRequests }));
      }
      if (url.pathname === '/debug/pages') {
        if (url.searchParams.has('clear')) slowPages = [];
        return ok('application/json; charset=utf-8', JSON.stringify({ pages: slowPages }));
      }
      if (url.pathname === '/debug/emit') {
        const type = url.searchParams.get('type') || 'session.step.ended';
        let data = {};
        try { data = JSON.parse(url.searchParams.get('data') || '{}'); } catch (_) {}
        emitSse({ type, data });
        return ok('application/json; charset=utf-8', JSON.stringify({ ok: true, count: sseClients.size }));
      }
      if (url.pathname === '/__release-notes') {
        const v = url.searchParams.get('version') || '9.9.9';
        return ok('application/json; charset=utf-8', JSON.stringify({
          ok: true,
          version: v,
          name: 'v' + v,
          body: '## 测试更新说明\n- 第一项\n- 第二项',
          url: 'https://github.com/anomalyco/opencode/releases/tag/v' + v,
          html: '<h2>测试更新说明</h2><ul><li>第一项</li><li>第二项</li></ul>',
        }));
      }
      if (url.pathname === '/api/agent') {
        dlgBodies.fs.push({ agent: url.search });
        return ok('application/json; charset=utf-8', JSON.stringify({
          data: [
            { id: 'build', name: 'Build', mode: 'primary' },
            { id: 'plan', name: 'Plan', mode: 'primary' },
            { id: 'hidden-one', name: '隐藏', hidden: true },
            { id: 'sub-one', name: '子智能体', mode: 'subagent' },
          ],
        }));
      }
      if (url.pathname === '/api/model') {
        const data = dlgModelStages.length ? dlgModelStages.shift() : DLG_MODELS;
        return ok('application/json; charset=utf-8', JSON.stringify({ data }));
      }
      if (url.pathname === '/api/fs/find') {
        const query = url.searchParams.get('query') || '';
        const dir = url.searchParams.get('location[directory]') || '/tmp/proj';
        const all = [
          { path: 'src/', type: 'directory' },
          { path: 'src/a.txt', type: 'file' },
          { path: 'src/b.txt', type: 'file' },
          { path: 'README.md', type: 'file' },
        ];
        const data = all.filter((e) => !query || e.path.includes(query));
        return ok('application/json; charset=utf-8', JSON.stringify({ location: { directory: dir }, data }));
      }
      if (url.pathname === '/api/fs/list') {
        const dir = url.searchParams.get('location[directory]') || '';
        dlgBodies.fs.push({ dir });
        const map = {
          '/': ['tmp/', 'home/'],
          '/tmp/proj': ['alpha/', 'beta10/', 'beta2/', '.hidden/', 'file.txt'],
          '/tmp/proj/alpha': ['child/'],
        };
        const data = (map[dir] || []).map((path) => ({
          path,
          type: path.endsWith('/') ? 'directory' : 'file',
        }));
        const delay = Number(fsDelayMap[dir] || 0);
        const reply = () => ok('application/json; charset=utf-8', JSON.stringify({ location: { directory: dir }, data }));
        if (delay > 0) return setTimeout(reply, delay);
        return reply();
      }
      if (url.pathname === '/debug/fsdelay') {
        if (url.searchParams.has('clear')) fsDelayMap = {};
        const dir = url.searchParams.get('dir');
        if (dir) fsDelayMap[dir] = Number(url.searchParams.get('ms') || 0) || 0;
        return ok('application/json; charset=utf-8', JSON.stringify({ map: fsDelayMap }));
      }
      if (url.pathname === '/__fs/mkdir' && req.method === 'POST') {
        mkdirCsrf = String(req.headers['x-ocs-csrf'] || '');
        let body = '';
        req.on('data', (c) => (body += c));
        req.on('end', () => {
          dlgBodies.mkdir.push(body);
          mkdirRequests.push(body);
          const reply = () => ok('application/json; charset=utf-8', JSON.stringify({ ok: true }));
          if (mkdirDelay > 0) setTimeout(reply, mkdirDelay);
          else reply();
        });
        return;
      }
      if (url.pathname === '/api/location') {
        return ok('application/json; charset=utf-8', JSON.stringify({ project: { id: 'proj_1' } }));
      }
      if (url.pathname === '/api/worktree' && req.method === 'POST') {
        let body = '';
        req.on('data', (c) => (body += c));
        req.on('end', () => {
          dlgBodies.worktree.push(body);
          let name = '';
          try { name = JSON.parse(body).name || ''; } catch (_) { /* 保持空 */ }
          ok('application/json; charset=utf-8', JSON.stringify({ directory: '/tmp/proj/.wt/' + name }));
        });
        return;
      }
      if (url.pathname === '/api/session' && req.method === 'POST') {
        let body = '';
        req.on('data', (c) => (body += c));
        req.on('end', () => {
          dlgBodies.session.push(body);
          if (dlgFailCreate) {
            res.writeHead(400, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' });
            return res.end(JSON.stringify({ message: '创建被拒绝' }));
          }
          ok('application/json; charset=utf-8', JSON.stringify({ data: { id: 'ses_created', title: '新会话' } }));
        });
        return;
      }
      if (url.pathname === '/api/experimental/session/import' && req.method === 'POST') {
        let body = '';
        req.on('data', (c) => (body += c));
        req.on('end', () => {
          dlgBodies.import.push(body);
          ok('application/json; charset=utf-8', JSON.stringify({ data: { id: 'ses_imported', title: '导入会话' } }));
        });
        return;
      }
      if (url.pathname === '/debug/dlg') {
        if (url.searchParams.has('fail')) dlgFailCreate = url.searchParams.get('fail') === '1';
        if (url.searchParams.has('cold')) {
          dlgModelStages = [DLG_MODELS.slice(0, 1), DLG_MODELS.slice(0, 2), DLG_MODELS.slice(0, 3)];
        }
        if (url.searchParams.has('reset')) {
          dlgFailCreate = false;
          dlgModelStages = [];
          dlgBodies = { session: [], worktree: [], mkdir: [], import: [], fs: [] };
        }
        return ok('application/json; charset=utf-8', JSON.stringify({ fail: dlgFailCreate, ...dlgBodies }));
      }
      if (url.pathname === '/dlg') {
        listLive = false;
        fsDelayMap = {};
        return ok('text/html; charset=utf-8', FIXTURE_DLG);
      }
      if (url.pathname === '/s/ses_created' || url.pathname === '/s/ses_imported') {
        return ok('text/html; charset=utf-8', '<!doctype html><html><head><meta charset="utf-8"><title>目标会话</title></head><body><p id="target">' + url.pathname + '</p></body></html>');
      }
      if (url.pathname === '/debug/partials') {
        return ok('application/json; charset=utf-8', JSON.stringify(partialRequests));
      }
      if (url.pathname === '/debug/listFail') {
        listFail = url.searchParams.get('on') === '1';
        if (url.searchParams.has('delay')) partialDelay = Number(url.searchParams.get('delay')) || 0;
        return ok('application/json; charset=utf-8', JSON.stringify({ listFail, delay: partialDelay }));
      }
      if (url.pathname === '/list' && url.searchParams.get('partial') === '1') {
        const fail = listFail;
        const delay = partialDelay;
        partialRequests.push({ q: url.searchParams.get('q') || '', search: url.search, fail });
        const reply = () => {
          if (fail) {
            res.writeHead(502, {
              'content-type': 'application/json; charset=utf-8',
              'content-security-policy': CSP,
              'cache-control': 'no-store',
            });
            return res.end(JSON.stringify({ error: '读取会话失败：上游不可用（模拟）' }));
          }
          ok('application/json; charset=utf-8', JSON.stringify({
            side: PARTIAL_SIDE,
            count: '共 1 个会话',
            dirs: '<option value="">全部</option><option value="/tmp/proj" selected>/tmp/proj</option>',
            refresh: '/list?q=' + encodeURIComponent(url.searchParams.get('q') || ''),
          }));
        };
        if (delay > 0) return setTimeout(reply, delay);
        return reply();
      }
      if (url.pathname === '/list') {
        partialRequests = [];
        partialDelay = 0;
        updatePosts = 0;
        listLive = url.searchParams.get('live') === '1';
        sseDead = url.searchParams.get('sse') === 'dead';
        listFail = url.searchParams.get('listFail') === '1';
        return ok('text/html; charset=utf-8', FIXTURE_LIST);
      }
      if (url.pathname === '/') {
        // 发送后的 303 会带 ?ok=/?err= 回到这里，不能把那一次请求的记录清掉。
        if (!url.searchParams.has('ok') && !url.searchParams.has('err')) {
          resetInbox();
          cmdRequests = [];
          sendCount = 0;
          lastSendBody = '';
          lastSendMsgId = '';
          sendIds = [];
          sendDelay = 400;
          sendLiveHold = false;
          sendRewriteId = false;
          heldSends = [];
          readySends = [];
          ctrlDelay = 0;
          ctrlFailMode = 0;
          exportDelay = 0;
          cmdDelay = 0;
          inboxDelay = 0;
          inboxRequests = [];
          interruptDelay = 0;
          interruptCount = 0;
          mkdirDelay = 0;
          mkdirRequests = [];
          asksDelay = 0;
          deleteRequests = [];
          okLoads = 0;
          listLive = false;
          sseDead = url.searchParams.get('sse') === 'dead';
          updatePosts = 0;
          wakeReady = false;
          trimReady = false;
          liveRequests = [];
        } else {
          okLoads += 1;
        }
        return ok('text/html; charset=utf-8', FIXTURE_HTML(url.searchParams.has('ok'), url.searchParams.has('live'), url.searchParams.has('slow'), url.searchParams.has('order'), url.searchParams.has('wake'), url.searchParams.has('trim'), url.searchParams.has('trimup')));
      }
      res.writeHead(404, { 'content-type': 'text/plain' });
      res.end('not found');
    });
    server.listen(0, '127.0.0.1', () => resolve(server));
  });
}

let startingChrome = null;

function stopChrome(child) {
  if (!child) return;
  if (process.platform !== 'win32') {
    try { process.kill(-child.pid, 'SIGKILL'); } catch (_) {}
  }
  try { child.kill('SIGKILL'); } catch (_) {}
}

async function startChrome() {
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'ocs-wasm-ui-'));
  const child = spawn(CHROME, [
    '--headless=new', '--no-sandbox', '--disable-gpu', '--hide-scrollbars',
    '--disable-dev-shm-usage', '--remote-debugging-port=0',
    '--user-data-dir=' + profile,
    '--window-size=1440,900',
    'about:blank',
  ], { stdio: ['ignore', 'ignore', 'pipe'], detached: process.platform !== 'win32' });
  startingChrome = { child, profile };

  try {
    const portFile = path.join(profile, 'DevToolsActivePort');
    let port = 0;
    for (let i = 0; i < 150; i++) {
      if (fs.existsSync(portFile)) {
        port = Number(fs.readFileSync(portFile, 'utf8').split('\n')[0]);
        if (port) break;
      }
      await sleep(100);
    }
    if (!port) throw new Error('Chrome 未启动: ' + CHROME);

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
    let closed = false;
    const close = async () => {
      if (closed) return;
      closed = true;
      try { ws.close(); } catch (_) {}
      stopChrome(child);
      if (child.exitCode === null && child.signalCode === null) {
        await new Promise((resolve) => {
          const timer = setTimeout(resolve, 1000);
          child.once('exit', () => {
            clearTimeout(timer);
            resolve();
          });
        });
      }
      try { fs.rmSync(profile, { recursive: true, force: true }); } catch (_) {}
    };
    startingChrome = null;
    return { child, ws, send, evalv, events, port, targetId: target.id, close };
  } catch (e) {
    startingChrome = null;
    stopChrome(child);
    try { fs.rmSync(profile, { recursive: true, force: true }); } catch (_) {}
    throw e;
  }
}

async function attachTarget(target) {
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
  let seq = 0;
  const pending = new Map();
  ws.onmessage = (ev) => {
    const msg = JSON.parse(ev.data);
    if (msg.id && pending.has(msg.id)) {
      const { resolve, reject } = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error) reject(new Error(JSON.stringify(msg.error)));
      else resolve(msg.result);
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
  await send('Page.enable');
  await send('Runtime.enable');
  return { ws, send, evalv, targetId: target.id };
}

(async () => {
  const server = await serveFixture();
  const pagePort = server.address().port;
  const base = `http://127.0.0.1:${pagePort}`;

  let chrome;
  let exiting = false;
  const onSignal = (code) => {
    if (exiting) return;
    exiting = true;
    try { server.close(); } catch (_) {}
    if (!chrome) {
      if (startingChrome) {
        stopChrome(startingChrome.child);
        const profile = startingChrome.profile;
        setTimeout(() => {
          try { fs.rmSync(profile, { recursive: true, force: true }); } catch (_) {}
          process.exit(code);
        }, 150);
        return;
      }
      process.exit(code);
    }
    chrome.close().finally(() => process.exit(code));
  };
  process.on('SIGINT', () => onSignal(130));
  process.on('SIGTERM', () => onSignal(143));
  process.on('SIGHUP', () => onSignal(129));
  try {
    chrome = await startChrome();
    const { send, evalv, events } = chrome;
    const cdpPort = chrome.port;

    const resetAttachments = async () => {
      // 附件在 IndexedDB 里跨刷新保留；每组用例开始前清掉，避免上一组留下的 chip
      // 影响后面的发送断言。需要验证持久化的用例用 keepAttachments 跳过这一步。
      try {
        await evalv(`new Promise((resolve) => {
          let done = false;
          const finish = () => { if (!done) { done = true; resolve(true); } };
          try { sessionStorage.removeItem('ocs.attachTab'); } catch (_) {}
          try {
            const req = indexedDB.deleteDatabase('ocs-attach');
            req.onsuccess = req.onerror = req.onblocked = finish;
          } catch (_) { finish(); return; }
          setTimeout(finish, 1500);
        })`);
      } catch (_) {}
    };
    const open = async (url, keepAttachments = false) => {
      if (!keepAttachments) await resetAttachments();
      await send('Page.navigate', { url });
      await sleep(1200);
      // wasm 实例化结束后 start() 才跑；等它写在 <html> 上的就绪标记，
      // 避免在交互接管前断言面板、提示条或滚动位置。
      const started = Date.now();
      let ready = false;
      while (Date.now() - started < 10000) {
        try {
          if (await evalv(`document.documentElement.dataset.ocsReady === '1'`)) {
            ready = true;
            break;
          }
        } catch (_) { /* 导航尚未落地，重试 */ }
        await sleep(100);
      }
      if (!ready) throw new Error('wasm 未就绪: ' + url);
    };
    const atBottom = () => evalv(`(() => { const b = document.querySelector('#messages'); return b.scrollHeight - b.scrollTop - b.clientHeight < 2; })()`);
    const waitFor = async (expression, timeout = 5000) => {
      const started = Date.now();
      while (Date.now() - started < timeout) {
        if (await evalv(expression)) return true;
        await sleep(50);
      }
      return false;
    };
    const waitOn = async (tab, expression, timeout = 5000) => {
      const started = Date.now();
      while (Date.now() - started < timeout) {
        try {
          if (await tab.evalv(expression)) return true;
        } catch (_) { /* 导航尚未落地，重试 */ }
        await sleep(50);
      }
      return false;
    };
    const waitTabReady = async (tab, timeout = 10000) => {
      const started = Date.now();
      let ready = false;
      while (Date.now() - started < timeout) {
        try {
          if (await tab.evalv(`document.documentElement.dataset.ocsReady === '1'`)) {
            ready = true;
            break;
          }
        } catch (_) { /* 导航尚未落地，重试 */ }
        await sleep(100);
      }
      if (!ready) throw new Error('新标签页 wasm 未就绪');
    };
    const api = async (p) => (await fetch(base + p)).json();
    const waitNode = async (fn, timeout = 5000) => {
      const started = Date.now();
      while (Date.now() - started < timeout) {
        if (await fn()) return true;
        await sleep(100);
      }
      return false;
    };
    const emit = (type, data) => fetch(base + '/debug/emit?type=' + encodeURIComponent(type)
      + '&data=' + encodeURIComponent(JSON.stringify(data || {})));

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
    /* 2b. 刷新后锚消息还在原来的屏幕位置（不靠纯像素） */
    await open(base + '/');
    // 先等夹具 SSE 流式消息（#msg_live）写完、滚动高度稳定，避免测到流式中间态。
    await waitFor(`(() => {
      const b = document.querySelector('#messages');
      if (!document.querySelector('#msg_live')) return false;
      if (window.__sh1 === undefined) { window.__sh1 = b.scrollHeight; return false; }
      const ok = b.scrollHeight === window.__sh1;
      window.__sh1 = b.scrollHeight;
      return ok;
    })()`, 5000);
    await evalv(`(() => {
      const b = document.querySelector('#messages');
      const k = document.querySelector('#msg_keep');
      // 锚点取离底 190px：必须在 80px 贴底跟随区之外（JS 版 §8.76 同语义：
      // 离开时离底不足 80px 会被记为「贴底」，刷新后直接回底部而非还原锚点）。
      b.scrollTop += k.getBoundingClientRect().top - b.getBoundingClientRect().top - 190;
      return true;
    })()`);
    await sleep(350);
    const anchorBefore = await evalv(`Math.round(document.querySelector('#msg_keep').getBoundingClientRect().top - document.querySelector('#messages').getBoundingClientRect().top)`);
    ck('锚点已设到离底 190px', anchorBefore, 190);
    await open(base + '/');
    const anchorAfter = await evalv(`Math.round(document.querySelector('#msg_keep').getBoundingClientRect().top - document.querySelector('#messages').getBoundingClientRect().top)`);
    ckTrue('刷新后锚消息仍在原位置', Math.abs(anchorAfter - anchorBefore) <= 2, { anchorBefore, anchorAfter });

    /* 2c. 底部栏对齐旧版：无「应用」、有变体与投递方式、页脚有快捷键提示 */
    ck('有脚本时隐藏应用按钮', await evalv(`getComputedStyle(document.querySelector('.agentctl .apply')).display`), 'none');
    ckTrue('工具栏顺序为智能体模型变体投递中断', await evalv(`(() => {
      const ids = ['agentSel', 'modelSel', 'variantWrap', 'delivery', 'interruptForm'];
      const nodes = ids.map((id) => document.getElementById(id));
      return nodes.every((n, i) => i === 0 || !!(nodes[i - 1].compareDocumentPosition(n) & Node.DOCUMENT_POSITION_FOLLOWING));
    })()`));
    ckTrue('页脚有 tab agents 与 ctrl+p commands', await evalv(`!!document.querySelector('#agentHint') && document.querySelector('#cmdHint').textContent.includes('ctrl+p commands')`));
    ckTrue('投递方式是分段按钮', await evalv(`document.querySelector('#delivery input[name="delivery"]').getAttribute('form') === 'sendform'`));

    /* 2d. 模型切换时变体跟着换，切到无变体模型时收起 */
    await evalv(`(() => { const m = document.querySelector('#modelSel'); m.value = 'a/m2'; m.dispatchEvent(new Event('change', { bubbles: true })); })()`);
    await sleep(350);
    ckTrue('切到无变体模型后隐藏变体下拉', await evalv(`document.querySelector('#variantWrap').hasAttribute('hidden')`));
    ckTrue('页脚模型名同步', await evalv(`document.querySelector('.pfoot-agent').textContent.includes('M2')`));
    const modelCtrl = await evalv(`fetch('/debug/controls').then((r) => r.json()).then((a) => a[a.length - 1])`);
    ckTrue('模型切换用 urlencoded 提交', String(modelCtrl && modelCtrl.type || '').startsWith('application/x-www-form-urlencoded'), modelCtrl && modelCtrl.type);
    ckTrue('模型切换表单带 CSRF 与模型', !!modelCtrl && modelCtrl.path === '/model' && modelCtrl.body.includes('csrf=test-csrf') && modelCtrl.body.includes('model=a%2Fm2'), modelCtrl && modelCtrl.body);
    ck('模型切换成功提示', await evalv(`document.getElementById('toast').textContent`), '已切换到 M2');
    ck('模型切换提示为 ok', await evalv(`document.getElementById('toast').className`), 'ok');
    await evalv(`(() => { const m = document.querySelector('#modelSel'); m.value = 'a/m1'; m.dispatchEvent(new Event('change', { bubbles: true })); })()`);
    await sleep(350);
    ckTrue('切回有变体模型后显示变体下拉', !(await evalv(`document.querySelector('#variantWrap').hasAttribute('hidden')`)));

    await evalv(`(() => { const m = document.querySelector('#modelSel'); m.value = ''; m.dispatchEvent(new Event('change', { bubbles: true })); })()`);
    await sleep(120);
    ck('模型置空回填原值', await evalv(`document.querySelector('#modelSel').value`), 'a/m1');
    ck('置空提示为 warn', await evalv(`document.querySelector('#toast').className`), 'warn');

    /* 2e. tab agents 按下一个智能体 */
    await evalv(`fetch('/debug/controls?clear=1').then(() => true)`);
    await evalv(`document.querySelector('#agentHint').click()`);
    await sleep(350);
    ck('tab agents 切换到下一个', await evalv(`document.querySelector('#agentSel').value`), 'plan');
    const agentCtrl = await evalv(`fetch('/debug/controls').then((r) => r.json()).then((a) => a[a.length - 1])`);
    ckTrue('智能体切换用 urlencoded 提交', String(agentCtrl && agentCtrl.type || '').startsWith('application/x-www-form-urlencoded'), agentCtrl && agentCtrl.type);
    ckTrue('智能体切换表单带 CSRF 与智能体', !!agentCtrl && agentCtrl.path === '/agent' && agentCtrl.body.includes('csrf=test-csrf') && agentCtrl.body.includes('agent=plan'), agentCtrl && agentCtrl.body);
    ck('智能体切换成功提示', await evalv(`document.getElementById('toast').textContent`), '已切换到智能体 Plan');

    /* 2f. ctrl+p commands 打开命令面板 */
    await evalv(`document.querySelector('#cmdHint').click()`);
    await sleep(100);
    ck('命令面板打开', await evalv(`!document.querySelector('#cmds').hidden`), true);
    ck('页脚入口把焦点放回输入框', await evalv(`document.activeElement.id`), 'input');
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))`);
    await sleep(60);
    ck('Esc 收起命令面板', await evalv(`document.querySelector('#cmds').hidden`), true);
    ck('命令面板关闭', await evalv(`document.querySelector('#dlgCmd').open`), false);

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

    /* 5c. 输入框自动长高：跟正文走、45vh 封顶、手动拖过的高度不缩回 */
    const grow = await evalv(`(async () => {
      const i = document.querySelector('#input');
      const fire = () => i.dispatchEvent(new Event('input', { bubbles: true }));
      const frame = () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
      i.value = ''; fire(); await frame();
      const baseH = i.clientHeight;
      i.value = Array.from({ length: 6 }, (_, k) => '第' + k + '行').join('\\n');
      fire(); await frame();
      const six = { h: i.clientHeight, sh: i.scrollHeight };
      i.value = ('一行足够长的正文'.repeat(8) + '\\n').repeat(60);
      fire(); await frame();
      const cap = { h: i.clientHeight, sh: i.scrollHeight, vh: Math.round(innerHeight * 0.45) };
      i.value = '回到一行'; fire(); await frame();
      const one = i.clientHeight;
      i.style.height = '200px';
      i.dispatchEvent(new UIEvent('resize', { bubbles: true }));
      i.dispatchEvent(new Event('input', { bubbles: true }));
      await frame();
      const manual = i.clientHeight;
      i.style.height = ''; i.value = ''; fire();
      return { baseH, six, cap, one, manual };
    })()`);
    ckTrue('空输入框保持基线高度', grow.baseH > 20 && grow.baseH < 100, grow.baseH);
    ckTrue('多行正文自动长高且无需框内滚动',
      grow.six.h > grow.baseH + 2 && grow.six.sh <= grow.six.h + 2, grow.six);
    ckTrue('超长正文停在 45vh 上限', grow.cap.h <= grow.cap.vh + 2, grow.cap);
    ckTrue('到顶后框内可滚', grow.cap.sh > grow.cap.h + 1, grow.cap);
    ckTrue('删回一行缩回基线', Math.abs(grow.one - grow.baseH) <= 2, { one: grow.one, base: grow.baseH });
    ckTrue('手动拖过的高度不被自动调整缩回', grow.manual >= 195, grow.manual);

    /* 5b. 发送：按下即清空并先显示消息 */
    await open(base + '/');
    await evalv(`(() => {
      const i = document.querySelector('#input');
      i.focus();
      i.value = '即时发送';
      i.setSelectionRange(4, 4);
      i.dispatchEvent(new Event('input', { bubbles: true }));
      i.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
    })()`);
    await sleep(80);
    ck('按下发送后输入框立即清空', await evalv(`document.querySelector('#input').value`), '');
    ckTrue('发送中气泡立即出现', await evalv(`!!document.querySelector('article.msg.user.pending-send')`));
    ck('气泡先显示正文', await evalv(`document.querySelector('article.msg.user.pending-send .content').textContent`), '即时发送');
    ck('发送中按钮不可点', await evalv(`document.querySelector('.send-btn').disabled`), true);
    ck('发送中按钮文案', await evalv(`document.querySelector('.send-btn').textContent.trim()`), '发送中…');
    ckTrue('发送请求已到达夹具', await waitNode(async () => (await api('/debug/sends')).count === 1, 3000));
    const firstSend = await api('/debug/sends');
    const firstClientId = firstSend.ids[0] && firstSend.ids[0].client;
    ckTrue('发送表单带客户端消息标识', /^msg_ocs_\d+_\d+$/.test(firstClientId || '') && firstSend.body.includes('name="msg_id"') && firstSend.body.includes(firstClientId));
    ckTrue('真实消息随后到达', await waitFor(`!!document.querySelector('#${firstSend.ids[0].mid}')`, 5000));
    // 轮询可能先补上真实消息；发送回包的处理还没跑完时要等按钮恢复，
    // 否则会读到还没弹出的提示和「发送中…」。
    await waitFor(`!document.querySelector('.send-btn').disabled`, 5000);
    ck('真实消息替换气泡', await evalv(`document.querySelectorAll('article.pending-send').length`), 0);
    ck('发送成功提示', await evalv(`document.querySelector('#toast').textContent`), '已发送');
    ck('发送按钮恢复', await evalv(`document.querySelector('.send-btn').disabled`), false);
    ck('发送按钮文案恢复', await evalv(`document.querySelector('.send-btn').textContent.trim()`), '发送');
    ck('只提交一次', await evalv(`fetch('/debug/sends').then((r) => r.json()).then((v) => v.count)`), 1);

    // 连点两下 Enter 也只提交一次。
    await open(base + '/');
    await evalv(`(() => {
      const i = document.querySelector('#input');
      i.focus();
      i.value = '连点';
      i.dispatchEvent(new Event('input', { bubbles: true }));
      const enter = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true });
      i.dispatchEvent(enter);
      i.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
    })()`);
    await sleep(1200);
    ck('连点只提交一次', await evalv(`fetch('/debug/sends').then((r) => r.json()).then((v) => v.count)`), 1);

    // 失败：气泡退场，正文与草稿回到输入框。
    await open(base + '/');
    await evalv(`(() => {
      const i = document.querySelector('#input');
      i.focus();
      i.value = 'fail-me';
      i.setSelectionRange(7, 7);
      i.dispatchEvent(new Event('input', { bubbles: true }));
      i.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
    })()`);
    await sleep(80);
    ckTrue('失败前也先显示气泡', await evalv(`!!document.querySelector('article.msg.user.pending-send')`));
    await waitFor(`document.querySelector('#input').value === 'fail-me'`, 5000);
    ck('失败后正文恢复', await evalv(`document.querySelector('#input').value`), 'fail-me');
    ck('失败后气泡移除', await evalv(`document.querySelectorAll('article.pending-send').length`), 0);
    ckTrue('失败提示带服务端原因', await evalv(`document.querySelector('#toast').textContent.includes('测试原因')`));
    ck('失败后草稿保留', await evalv(`(JSON.parse(sessionStorage.getItem('ocs.drafts') || '{}')).ses_test || ''`), 'fail-me');
    ck('失败后按钮恢复', await evalv(`document.querySelector('.send-btn').disabled`), false);

    /* 6. 提示条 */
    await open(base + '/?ok=' + encodeURIComponent('已发送'));
    ck('提示条显示服务端消息', await evalv(`document.querySelector('#toast').textContent`), '已发送');
    ck('提示条从地址栏移除 ok', await evalv(`location.search`), '');
    // 自动隐藏由 wasm 的 2600ms 定时器负责，页面载入慢时不能按固定睡眠判。
    ckTrue('提示条 2.6 秒后自动隐藏',
      await waitFor(`document.querySelector('#toast').hasAttribute('hidden')`, 4000));

    /* 7. 顶栏即时筛选 */
    await open(base + '/');
    ck('脚本标记 html.js', await evalv(`document.documentElement.classList.contains('js')`), true);
    ck('滚动还原后才揭晓首屏', await evalv(`document.documentElement.classList.contains('js-ready')`), true);
    await evalv(`document.documentElement.classList.remove('js')`);
    ck('无脚本时保留应用按钮', await evalv(`getComputedStyle(document.querySelector('.agentctl .apply')).display !== 'none'`), true);
    await evalv(`document.documentElement.classList.add('js')`);
    ck('有脚本时隐藏筛选按钮', await evalv(`getComputedStyle(document.querySelector('.topbar .apply')).display`), 'none');
    // 窄屏「筛选」按钮：脚本就位才露出，点一下展开次要筛选字段，再点收起。
    ck('脚本就位后露出筛选按钮', await evalv(`document.querySelector('#btnFilters').hasAttribute('hidden')`), false);
    ck('筛选字段默认不展开', await evalv(`document.querySelector('#topbar').classList.contains('filters-open')`), false);
    await evalv(`document.querySelector('#btnFilters').click()`);
    ck('点筛选展开次要字段', await evalv(`document.querySelector('#topbar').classList.contains('filters-open')`), true);
    ck('筛选用 aria-expanded 报告状态', await evalv(`document.querySelector('#btnFilters').getAttribute('aria-expanded')`), 'true');
    await evalv(`document.querySelector('#btnFilters').click()`);
    ck('再点筛选收起', await evalv(`document.querySelector('#topbar').classList.contains('filters-open')`), false);
    await evalv(`(() => {
      window.__submits = 0;
      document.querySelector('.topbar-form').addEventListener('submit', (e) => {
        e.preventDefault();
        window.__submits++;
      });
      const s = document.querySelector('#search');
      s.focus();
      s.value = 'abc';
      s.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(600);
    ck('搜索输入 250ms 后自动提交', await evalv(`window.__submits`), 1);
    await evalv(`(() => {
      window.__submits = 0;
      const o = document.querySelector('#order');
      o.value = 'asc';
      o.dispatchEvent(new Event('change', { bubbles: true }));
    })()`);
    await sleep(150);
    ck('下拉变更立即提交', await evalv(`window.__submits`), 1);
    await evalv(`(() => {
      window.__submits = 0;
      const c = document.querySelector('#showArchived');
      c.checked = true;
      c.dispatchEvent(new Event('change', { bubbles: true }));
    })()`);
    await sleep(150);
    ck('勾选归档立即提交', await evalv(`window.__submits`), 1);

    /* 8. 会话标签栏 */
    // 首帧就要有标签栏占位。若 SSR 先写 hidden、等 WASM 再显示，导航后整个
    // 聊天区会先上跳 32px 再落回，看起来就是标签栏突然变大又缩小。
    await send('Page.navigate', { url: base + '/?slow=1' });
    await sleep(300);
    const earlyBar = await evalv(`(() => {
      const nav = document.querySelector('#sessionTabs');
      const tab = document.querySelector('#tabStrip .tab');
      return {
        h: nav ? Math.round(nav.getBoundingClientRect().height) : -1,
        tabs: document.querySelectorAll('#tabStrip .tab').length,
        text: tab ? tab.querySelector('.tabtitle').textContent.trim() : '',
        head: Math.round(document.querySelector('#messages').getBoundingClientRect().top
          - document.querySelector('#chatpane').getBoundingClientRect().top),
      };
    })()`);
    ck('WASM 未就位时标签栏已占高度', earlyBar.h, 32);
    ck('WASM 未就位时标签栏含当前会话', [earlyBar.tabs, earlyBar.text], [1, '会话页交互夹具']);
    await sleep(1500);
    const readyBar = await evalv(`(() => {
      const nav = document.querySelector('#sessionTabs');
      return {
        h: nav ? Math.round(nav.getBoundingClientRect().height) : -1,
        head: Math.round(document.querySelector('#messages').getBoundingClientRect().top
          - document.querySelector('#chatpane').getBoundingClientRect().top),
      };
    })()`);
    ck('标签栏就位后高度不变', [earlyBar.h, readyBar.h], [32, 32]);
    ck('标签栏就位后聊天区不位移', earlyBar.head, readyBar.head);

    // JS 版把标签存成 JSON 数组；同一端口切到 Rust 后要能读出来并改写为 TSV。
    await evalv(`localStorage.setItem('ocs.tabs', ${JSON.stringify('[{"id":"ses_a","title":"甲"},{"id":"ses_b","title":"乙"}]')})`);
    await open(base + '/');
    ck('JS 数组格式标签可读', await evalv(`[...document.querySelectorAll('.tab')].map((t) => t.dataset.id).join(',')`), 'ses_a,ses_b,ses_test');
    ck('JS 数组格式读后改写 TSV', await evalv(`localStorage.getItem('ocs.tabs')`), 'ses_a\t甲\nses_b\t乙\nses_test\t会话页交互夹具');

    const seededTabs = JSON.stringify('ses_a\t甲\nses_b\t乙');
    await evalv(`localStorage.setItem('ocs.tabs', ${seededTabs})`);
    await open(base + '/');
    ckTrue('标签栏可见', !(await evalv(`document.querySelector('#sessionTabs').hasAttribute('hidden')`)));
    ck('当前会话追加到标签', await evalv(`[...document.querySelectorAll('.tab')].map((t) => t.dataset.id).join(',')`), 'ses_a,ses_b,ses_test');
    ck('当前标签高亮', await evalv(`document.querySelector('.tab.active').dataset.id`), 'ses_test');
    await open(base + '/');
    ck('重复打开不重复添加', await evalv(`document.querySelectorAll('.tab').length`), 3);
    await evalv(`document.querySelector('.tab[data-id="ses_b"] .tabx').click()`);
    await sleep(150);
    ck('× 移出非当前标签', await evalv(`[...document.querySelectorAll('.tab')].map((t) => t.dataset.id).join(',')`), 'ses_a,ses_test');
    ck('× 后写回存储', await evalv(`localStorage.getItem('ocs.tabs')`), 'ses_a\t甲\nses_test\t会话页交互夹具');
    const firstLeft = await evalv(`Math.round(document.querySelector('.tab').getBoundingClientRect().left)`);
    await evalv(`(() => {
      const tab = document.querySelector('.tab[data-id="ses_test"]');
      const strip = document.querySelector('#tabStrip');
      const r = tab.getBoundingClientRect();
      const y = r.top + 8;
      tab.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, isPrimary: true, clientX: r.left + 20, clientY: y, pointerId: 7 }));
      strip.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, clientX: ${firstLeft} + 2, clientY: y, pointerId: 7 }));
      strip.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, clientX: ${firstLeft} + 2, clientY: y, pointerId: 7 }));
    })()`);
    await sleep(200);
    ck('拖拽调整标签顺序', await evalv(`[...document.querySelectorAll('.tab')].map((t) => t.dataset.id).join(',')`), 'ses_test,ses_a');
    ck('拖拽后写回存储', await evalv(`localStorage.getItem('ocs.tabs').startsWith('ses_test\t')`), true);

    /* 8b. 标签右键菜单 */
    await evalv(`localStorage.setItem('ocs.tabs', ${JSON.stringify('ses_test\t夹具\nses_1\t甲\nses_2\t乙')})`);
    await open(base + '/');
    const tabMenu1 = await evalv(`(() => {
      const tab = document.querySelector('.tab[data-id="ses_1"]');
      const r = tab.getBoundingClientRect();
      tab.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 12, clientY: r.top + 8, button: 2 }));
      const m = document.querySelector('#tabMenu');
      return {
        hidden: m.hidden,
        items: [...m.querySelectorAll('.ctxmenu-item')].map((x) => x.textContent.trim()),
        disabled: m.querySelector('[data-act="close-others"]').classList.contains('disabled'),
      };
    })()`);
    ck('标签右键菜单弹出', tabMenu1.hidden, false);
    ck('标签右键菜单两项', tabMenu1.items, ['关闭此标签', '关闭其他标签']);
    ck('两个标签时关闭其他可用', tabMenu1.disabled, false);
    await evalv(`document.querySelector('#tabMenu [data-act="close-others"]').click()`);
    ckTrue('关闭其他标签后切到保留的会话', await waitFor(`location.pathname === '/s/ses_1'`, 5000));
    ck('关闭其他标签后只剩一个', await evalv(`document.querySelectorAll('#tabStrip .tab').length`), 1);
    const tabMenu2 = await evalv(`(() => {
      const tab = document.querySelector('.tab');
      const r = tab.getBoundingClientRect();
      tab.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 12, clientY: r.top + 8, button: 2 }));
      const m = document.querySelector('#tabMenu');
      const disabled = m.querySelector('[data-act="close-others"]').classList.contains('disabled');
      document.body.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }));
      return { disabled, hidden: m.hidden };
    })()`);
    ck('单标签时关闭其他置灰', tabMenu2.disabled, true);
    ck('点菜单外收起标签菜单', tabMenu2.hidden, true);

    /* 8b2. 标签指向已删除的会话：不跳转，提示并摘掉残留标签 */
    await evalv(`localStorage.setItem('ocs.tabs', ${JSON.stringify('ses_test\t夹具\nses_dead\t已删除')})`);
    await open(base + '/s/ses_test');
    const deadBody = await evalv(`document.querySelector('#messages').textContent`);
    await evalv(`document.querySelector('.tab[data-id="ses_dead"] .tabmain').click()`);
    await sleep(800);
    ck('点失效标签不离开当前会话', await evalv(`location.pathname`), '/s/ses_test');
    ck('点失效标签保留当前正文', await evalv(`document.querySelector('#messages').textContent`), deadBody);
    ck('点失效标签给出提示', await evalv(`document.querySelector('#toast').textContent`), '会话不存在，已关闭该标签。');
    ck('失效标签移出标签栏', await evalv(`[...document.querySelectorAll('.tab')].map((t) => t.dataset.id).join(',')`), 'ses_test');
    ck('失效标签移出存储', await evalv(`localStorage.getItem('ocs.tabs')`), 'ses_test\t会话页交互夹具');

    /* 8b3. 删除会话后回到列表页：服务端带 drop，客户端据它清掉残留标签 */
    await evalv(`localStorage.setItem('ocs.tabs', ${JSON.stringify('ses_a\t甲\nses_ghost\t已删除')})`);
    await open(base + '/list?drop=ses_ghost&ok=' + encodeURIComponent('已删除会话'));
    ck('删除后残留标签移出存储', await evalv(`localStorage.getItem('ocs.tabs')`), 'ses_a\t甲');
    ck('删除后残留标签不出现在标签栏', await evalv(`[...document.querySelectorAll('#tabStrip .tab')].map((t) => t.dataset.id).join(',')`), 'ses_a');
    ck('删除后停在列表页', await evalv(`location.pathname`), '/list');
    ck('删除后地址栏去掉 drop', await evalv(`location.search`), '');

    /* 8c. 会话行右键菜单 */
    await open(base + '/s/ses_test');
    const rowMenu = await evalv(`(() => {
      const row = document.querySelector('tr[data-id="ses_1"]');
      const r = row.getBoundingClientRect();
      row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 8, button: 2 }));
      const m = document.querySelector('#rowMenu');
      return {
        hidden: m.hidden,
        items: [...m.querySelectorAll('.ctxmenu-item')].map((x) => x.textContent.trim()),
        left: m.getBoundingClientRect().left,
        top: m.getBoundingClientRect().top,
      };
    })()`);
    ck('会话行右键菜单弹出', rowMenu.hidden, false);
    ck('会话行右键菜单多项', rowMenu.items, ['打开', '改名', '移动', '分叉', '置顶', '复制会话 ID', '复制转录', '取消归档', '删除']);
    ckTrue('菜单落在视口内', rowMenu.left >= 0 && rowMenu.top >= 0);
    const rowMenuPin = await evalv(`(() => {
      const row = document.querySelector('tr[data-id="ses_test"]');
      const r = row.getBoundingClientRect();
      row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 8, button: 2 }));
      return [...document.querySelectorAll('#rowMenu .ctxmenu-item')].map((x) => x.textContent.trim());
    })()`);
    ck('已置顶行显示取消置顶', rowMenuPin[4], '取消置顶');
    await evalv(`document.body.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }))`);
    ck('点菜单外收起会话菜单', await evalv(`document.querySelector('#rowMenu').hidden`), true);
    await evalv(`(() => {
      const row = document.querySelector('tr[data-id="ses_2"]');
      const r = row.getBoundingClientRect();
      row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 8, button: 2 }));
      document.querySelector('#rowMenu [data-act="open"]').click();
    })()`);
    ckTrue('右键菜单「打开」进入会话', await waitFor(`location.pathname === '/s/ses_2'`, 5000));

    const sessionHist = await evalv(`history.length`);
    await evalv(`(() => {
      const row = document.querySelector('tr[data-id="ses_1"]');
      const r = row.getBoundingClientRect();
      row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 8, button: 2 }));
      document.querySelector('#rowMenu [data-act="pin"]').click();
    })()`);
    await sleep(1600);
    ck('会话页动作留在当前会话', await evalv(`location.pathname`), '/s/ses_2');
    ck('会话页动作不新增历史条目', await evalv(`history.length`), sessionHist);
    ckTrue('会话页动作提示参数用完即清', !(await evalv(`location.search.includes('ok=')`)));
    const pinActs = await evalv(`fetch('/debug/actions').then((r) => r.json())`);
    const pinReq = pinActs.filter((a) => a.path === '/s/ses_1/pin').pop();
    ckTrue('会话页置顶提交动作带 CSRF',
      !!pinReq && pinReq.type.startsWith('application/x-www-form-urlencoded') && pinReq.body.includes('csrf=test-csrf'));

    // 行菜单「分叉」：浏览器直接请求上游接口，等待期间提示，完成后留在当前页刷新并提示。
    await evalv(`fetch('/debug/fork?reset=1&delay=800&fail=0').then((r) => r.json())`);
    await evalv(`(() => {
      const row = document.querySelector('tr[data-id="ses_1"]');
      const r = row.getBoundingClientRect();
      row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 8, button: 2 }));
      document.querySelector('#rowMenu [data-act="fork"]').click();
    })()`);
    await sleep(200);
    ck('行菜单分叉显示等待提示', await evalv(`document.querySelector('#toast').textContent`), '正在分叉…');
    ck('行菜单分叉等待提示保持显示', await evalv(`!document.querySelector('#toast').hidden && document.querySelector('#toast').classList.contains('warn') && document.querySelector('#toast').classList.contains('busy')`), true);
    const rowForkReq = await evalv(`fetch('/debug/fork').then((r) => r.json())`);
    ck('行菜单分叉直接请求上游接口', rowForkReq.requests[0] && rowForkReq.requests[0].path, '/api/session/ses_1/fork');
    ck('行菜单整段分叉请求体', rowForkReq.requests[0] && rowForkReq.requests[0].body, '{}');
    ckTrue('行菜单分叉完成后提示已分叉', await waitFor(`document.querySelector('#toast') && document.querySelector('#toast').textContent === '已从末尾分叉会话'`, 5000));
    ck('行菜单分叉后留在当前会话', await evalv(`location.pathname`), '/s/ses_2');
    ck('行菜单分叉后刷新当前会话', await evalv(`document.querySelector('#ocsSession') && document.querySelector('#ocsSession').dataset.id`), 'ses_2');

    // 上游报错时提示原因，不离开当前会话。
    await evalv(`fetch('/debug/fork?reset=1&delay=0&fail=1').then((r) => r.json())`);
    await evalv(`(() => {
      const row = document.querySelector('tr[data-id="ses_1"]');
      const r = row.getBoundingClientRect();
      row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 8, button: 2 }));
      document.querySelector('#rowMenu [data-act="fork"]').click();
    })()`);
    ckTrue('行菜单分叉失败提示原因', await waitFor(`document.querySelector('#toast') && document.querySelector('#toast').textContent === '分叉失败：上游繁忙'`, 3000));
    ck('行菜单分叉失败留在当前会话', await evalv(`location.pathname`), '/s/ses_2');
    await evalv(`fetch('/debug/fork?reset=1&delay=0&fail=0').then((r) => r.json())`);

    /* 8c2. 行菜单其余动作：复制会话 ID、复制转录、改名、移动、归档、删除弹窗 */
    const actsBase = (await evalv(`fetch('/debug/actions').then((r) => r.json())`)).length;
    const menuActs = async () => (await evalv(`fetch('/debug/actions').then((r) => r.json())`)).slice(actsBase);
    const menuClick = (id, act) => evalv(`(() => {
      const row = document.querySelector('tr[data-id="${id}"]');
      const r = row.getBoundingClientRect();
      row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 8, button: 2 }));
      document.querySelector('#rowMenu [data-act="${act}"]').click();
    })()`);
    const settleAction = () => sleep(1400);

    await evalv(`(() => {
      window.__copied = null;
      Object.defineProperty(navigator, 'clipboard', {
        configurable: true,
        value: { writeText: (t) => { window.__copied = t; return Promise.resolve(); } },
      });
    })()`);
    await menuClick('ses_1', 'copyid');
    await sleep(250);
    ck('行菜单复制会话 ID 写入剪贴板', await evalv(`window.__copied`), 'ses_1');
    ck('行菜单复制会话 ID 提示', await evalv(`document.getElementById('toast').textContent`), '已复制到剪贴板');

    const txBefore = (await evalv(`fetch('/debug/transcript').then((r) => r.json())`)).length;
    await menuClick('ses_1', 'transcript');
    ckTrue('行菜单复制转录请求导出接口', await waitFor(`fetch('/debug/transcript').then((r) => r.json()).then((a) => a.length > ${txBefore})`, 3000));
    ckTrue('行菜单复制转录写入剪贴板', await waitFor(`window.__copied === ${JSON.stringify('# 会话导出\n\n转录正文')}`, 3000));
    const txReq = await evalv(`fetch('/debug/transcript').then((r) => r.json())`);
    const txLast = txReq[txReq.length - 1];
    ck('复制转录请求该会话', txLast && txLast.path, '/s/ses_1/export.md');
    ck('复制转录默认隐去思考与工具', txLast && txLast.query, '?thinking=hide&tools=hide');
    ck('复制转录成功提示', await evalv(`document.getElementById('toast').textContent`), '已复制到剪贴板');

    await evalv(`window.prompt = () => null`);
    await menuClick('ses_1', 'rename');
    await sleep(300);
    ck('改名取消不发请求', (await menuActs()).filter((a) => a.path === '/s/ses_1/rename').length, 0);

    await evalv(`window.prompt = () => '   '`);
    await menuClick('ses_1', 'rename');
    await sleep(300);
    ck('改名空白标题不发请求', (await menuActs()).filter((a) => a.path === '/s/ses_1/rename').length, 0);

    await evalv(`(() => {
      window.__renamePrompt = null;
      window.prompt = (msg, def) => { window.__renamePrompt = { msg, def }; return ' 改名后的标题 '; };
    })()`);
    await menuClick('ses_1', 'rename');
    await sleep(400);
    const renameReq = (await menuActs()).filter((a) => a.path === '/s/ses_1/rename').pop();
    ck('改名弹层带提示与当前标题', await evalv(`window.__renamePrompt && window.__renamePrompt.msg + '|' + window.__renamePrompt.def`), '新的标题|切换目标会话 1');
    ck('改名提交标题与 CSRF', renameReq
      ? new URLSearchParams(renameReq.body).get('title') + '|' + new URLSearchParams(renameReq.body).get('csrf')
      : 'none', '改名后的标题|test-csrf');
    await settleAction();

    await evalv(`window.prompt = () => 'relative/dir'`);
    await menuClick('ses_1', 'move');
    await sleep(300);
    ck('移动拒绝相对路径', await evalv(`document.getElementById('toast').textContent`), '目标目录必须是绝对路径');
    ck('移动相对路径不发请求', (await menuActs()).filter((a) => a.path === '/s/ses_1/move').length, 0);

    await evalv(`(() => {
      window.__movePrompt = null;
      window.prompt = (msg, def) => { window.__movePrompt = { msg, def }; return ' /tmp/moved '; };
    })()`);
    await menuClick('ses_1', 'move');
    await sleep(400);
    const moveReq = (await menuActs()).filter((a) => a.path === '/s/ses_1/move').pop();
    ck('移动弹层带当前目录', await evalv(`window.__movePrompt && window.__movePrompt.def`), '/tmp/proj1');
    ck('移动提交目标目录与 CSRF', moveReq
      ? new URLSearchParams(moveReq.body).get('directory') + '|' + new URLSearchParams(moveReq.body).get('csrf')
      : 'none', '/tmp/moved|test-csrf');
    await settleAction();

    await evalv(`(() => {
      window.__confirmCalled = 0;
      window.confirm = () => { window.__confirmCalled++; return false; };
    })()`);
    await menuClick('ses_1', 'archive');
    await sleep(400);
    ck('取消归档不弹确认', await evalv(`window.__confirmCalled`), 0);
    const unarchiveReq = (await menuActs()).filter((a) => a.path === '/s/ses_1/unarchive').pop();
    ck('已归档行提交取消归档', !!unarchiveReq && unarchiveReq.body.includes('csrf=test-csrf'), true);
    await settleAction();

    await evalv(`(() => {
      window.__archiveConfirm = null;
      window.confirm = (msg) => { window.__archiveConfirm = msg; return true; };
    })()`);
    await menuClick('ses_2', 'archive');
    await sleep(400);
    ck('归档弹确认说明', await evalv(`window.__archiveConfirm`), '归档后该会话默认从列表隐藏(仅本面板记录,OpenCode 本身不感知)。继续?');
    const archiveReq = (await menuActs()).filter((a) => a.path === '/s/ses_2/archive').pop();
    ck('未归档行确认后提交归档', !!archiveReq && archiveReq.body.includes('csrf=test-csrf'), true);
    await settleAction();

    const delBefore = await evalv(`fetch('/debug/deletes').then((r) => r.json()).then((v) => v.count)`);
    await menuClick('ses_1', 'del');
    await sleep(150);
    ck('会话页行菜单删除打开确认框', await evalv(`document.getElementById('dlgDelete').open`), true);
    ck('会话页删除确认框带行标题', await evalv(`document.getElementById('dlgDeleteText').textContent`), '即将删除「切换目标会话 1」。会话与消息会从 OpenCode 中移除，不能恢复。');
    await evalv(`document.querySelector('#dlgDelete [data-close]').click()`);
    await sleep(150);
    ck('会话页删除取消关闭弹窗', await evalv(`document.getElementById('dlgDelete').open`), false);
    ck('会话页删除取消不发请求', await evalv(`fetch('/debug/deletes').then((r) => r.json()).then((v) => v.count)`), delBefore);
    ck('会话页删除取消不前跳', await evalv(`location.pathname`), '/s/ses_2');

    /* 8d. 真实鼠标拖动标签（回归：<a> 的原生拖链接不能抢走 pointer） */
    await evalv(`localStorage.setItem('ocs.tabs', ${JSON.stringify('ses_test\t夹具\nses_a\t甲\nses_b\t乙')})`);
    await open(base + '/s/ses_test');
    const dragGeo = await evalv(`(() => {
      const a = document.querySelector('.tab[data-id="ses_b"]').getBoundingClientRect();
      const b = document.querySelector('.tab[data-id="ses_test"]').getBoundingClientRect();
      return { x1: Math.round(a.left + 10), y: Math.round(a.top + a.height / 2), x2: Math.round(b.left + 10) };
    })()`);
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: dragGeo.x1, y: dragGeo.y, button: 'left', buttons: 1, clickCount: 1 });
    for (const x of [dragGeo.x1 - 20, dragGeo.x1 - 60, dragGeo.x2 + 20, dragGeo.x2]) {
      await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y: dragGeo.y, button: 'left', buttons: 1 });
      await sleep(30);
    }
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: dragGeo.x2, y: dragGeo.y, button: 'left', buttons: 0, clickCount: 1 });
    await sleep(250);
    ck('真实鼠标拖动调整标签顺序', await evalv(`[...document.querySelectorAll('.tab')].map((t) => t.dataset.id).join(',')`), 'ses_b,ses_test,ses_a');
    ck('真实拖动后写回存储', await evalv(`localStorage.getItem('ocs.tabs').startsWith('ses_b\\t')`), true);


    /* 8e. 列表页：标签、行菜单与动作 */
    await evalv(`localStorage.setItem('ocs.tabs', ${JSON.stringify('ses_test\t夹具\nses_1\t甲\nses_2\t乙')})`);
    await open(base + '/list?q=abc');
    ck('列表页渲染标签', await evalv(`[...document.querySelectorAll('#tabStrip .tab')].map((t) => t.dataset.id).join(',')`), 'ses_test,ses_1,ses_2');
    const listRowMenu = await evalv(`(() => {
      const row = document.querySelector('tr[data-id="ses_1"]');
      const r = row.getBoundingClientRect();
      row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 8, button: 2 }));
      const m = document.querySelector('#rowMenu');
      return {
        hidden: m.hidden,
        items: [...m.querySelectorAll('.ctxmenu-item')].map((x) => x.textContent.trim()),
      };
    })()`);
    ck('列表页会话行菜单弹出', listRowMenu.hidden, false);
    ck('列表页会话行菜单九项', listRowMenu.items, ['打开', '改名', '移动', '分叉', '置顶', '复制会话 ID', '复制转录', '取消归档', '删除']);
    const listHist = await evalv(`history.length`);
    await evalv(`(() => {
      const row = document.querySelector('tr[data-id="ses_test"]');
      const r = row.getBoundingClientRect();
      row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 8, button: 2 }));
      document.querySelector('#rowMenu [data-act="pin"]').click();
    })()`);
    await sleep(1500);
    const listActs = await evalv(`fetch('/debug/actions').then((r) => r.json())`);
    const pinAct = listActs.find((a) => a.path === '/s/ses_test/pin');
    ck('列表页置顶走 POST 动作', pinAct ? pinAct.path : 'none', '/s/ses_test/pin');
    ckTrue('列表页动作表单带 CSRF', !!pinAct && pinAct.body.includes('list-csrf'));
    ckTrue('动作按 urlencoded 提交', !!pinAct && pinAct.type.startsWith('application/x-www-form-urlencoded'));
    ck('列表页动作保留筛选', await evalv(`new URLSearchParams(location.search).get('q')`), 'abc');
    ckTrue('提示参数用完即清', !(await evalv(`location.search.includes('ok=')`)));
    ck('动作不新增历史条目', await evalv(`history.length`), listHist);

    const archiveBefore = (await evalv(`fetch('/debug/actions').then((r) => r.json())`))
      .filter((a) => a.path.endsWith('/archive')).length;
    await evalv(`(() => {
      window.confirm = () => false;
      const row = document.querySelector('tr[data-id="ses_test"]');
      const r = row.getBoundingClientRect();
      row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 8, button: 2 }));
      document.querySelector('#rowMenu [data-act="archive"]').click();
    })()`);
    await sleep(300);
    const archiveAfterCancel = (await evalv(`fetch('/debug/actions').then((r) => r.json())`))
      .filter((a) => a.path.endsWith('/archive')).length;
    ck('归档确认取消不发请求', archiveAfterCancel, archiveBefore);
    ckTrue('取消归档不弹确认', await evalv(`(() => {
      window.confirm = () => { window.__confirmCalled = true; return false; };
      window.__confirmCalled = false;
      const row = document.querySelector('tr[data-id="ses_1"]');
      const r = row.getBoundingClientRect();
      row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 8, button: 2 }));
      document.querySelector('#rowMenu [data-act="archive"]').click();
      return !window.__confirmCalled;
    })()`));
    await evalv(`window.confirm = () => true`);

    // 列表页行菜单「分叉」：留在列表原位刷新左栏并提示。
    await open(base + '/list?q=abc');
    await evalv(`fetch('/debug/fork?reset=1&delay=0&fail=0').then((r) => r.json())`);
    await evalv(`(() => {
      const row = document.querySelector('tr[data-id="ses_test"]');
      const r = row.getBoundingClientRect();
      row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 8, button: 2 }));
      document.querySelector('#rowMenu [data-act="fork"]').click();
    })()`);
    ckTrue('列表页分叉后提示已分叉', await waitFor(`document.querySelector('#toast') && document.querySelector('#toast').textContent === '已从末尾分叉会话'`, 3000));
    await sleep(400);
    const listForkReq = await evalv(`fetch('/debug/fork').then((r) => r.json())`);
    ck('列表页分叉直接请求上游接口', listForkReq.requests[0] && listForkReq.requests[0].path, '/api/session/ses_test/fork');
    ck('列表页分叉后原位刷新左栏', await evalv(`document.querySelector('aside.home-side').dataset.probe || ''`), '1');
    ck('列表页分叉后保留筛选', await evalv(`new URLSearchParams(location.search).get('q')`), 'abc');
    ck('列表页分叉后留在列表', await evalv(`location.pathname`), '/list');

    await open(base + '/list?q=abc');
    const listTabMenu = await evalv(`(() => {
      const tab = document.querySelector('.tab[data-id="ses_1"]');
      const r = tab.getBoundingClientRect();
      tab.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 12, clientY: r.top + 8, button: 2 }));
      const m = document.querySelector('#tabMenu');
      return {
        hidden: m.hidden,
        items: [...m.querySelectorAll('.ctxmenu-item')].map((x) => x.textContent.trim()),
      };
    })()`);
    ck('列表页标签菜单弹出', listTabMenu.hidden, false);
    ck('列表页标签菜单两项', listTabMenu.items, ['关闭此标签', '关闭其他标签']);
    await evalv(`document.querySelector('#tabMenu [data-act="close"]').click()`);
    ck('列表页关闭标签后留在列表', await evalv(`location.pathname`), '/list');
    ck('列表页关闭标签后剩两个', await evalv(`document.querySelectorAll('#tabStrip .tab').length`), 2);

    await open(base + '/list?q=abc');
    const listDrag = await evalv(`(() => {
      const a = document.querySelector('.tab[data-id="ses_2"]').getBoundingClientRect();
      const b = document.querySelector('.tab[data-id="ses_test"]').getBoundingClientRect();
      return { x1: Math.round(a.left + 10), y: Math.round(a.top + a.height / 2), x2: Math.round(b.left + 10) };
    })()`);
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: listDrag.x1, y: listDrag.y, button: 'left', buttons: 1, clickCount: 1 });
    for (const x of [listDrag.x1 - 20, listDrag.x1 - 60, listDrag.x2 + 20, listDrag.x2]) {
      await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y: listDrag.y, button: 'left', buttons: 1 });
      await sleep(30);
    }
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: listDrag.x2, y: listDrag.y, button: 'left', buttons: 0, clickCount: 1 });
    await sleep(250);
    ck('列表页拖动调整标签顺序', await evalv(`[...document.querySelectorAll('.tab')].map((t) => t.dataset.id).join(',')`), 'ses_2,ses_test');

    await open(base + '/list?q=abc');
    await evalv(`(() => { window.__mark = 7; document.querySelector('.tab[data-id="ses_2"] .tabmain').click(); })()`);
    ckTrue('列表页点标签进入会话', await waitFor(`location.pathname === '/s/ses_2'`, 5000));
    ckTrue('列表页点标签整页跳转', await evalv(`typeof window.__mark === 'undefined'`));
    // 等新页的 start() 跑完再改存储，否则它稍后写完标签会把种子覆盖掉。
    await waitFor(`document.documentElement.dataset.ocsReady === '1'`, 5000);

    /* 8e2. 服务端 303 回列表时按 dead 参数清掉残留标签 */
    await evalv(`localStorage.setItem('ocs.tabs', ${JSON.stringify('ses_test\t夹具\nses_dead\t已删除')})`);
    await open(base + '/list?dead=ses_dead&err=' + encodeURIComponent('会话不存在，已关闭该标签。'));
    ck('列表页按 dead 参数清理标签', await evalv(`[...document.querySelectorAll('#tabStrip .tab')].map((t) => t.dataset.id).join(',')`), 'ses_test');
    ck('列表页清理后写回存储', await evalv(`localStorage.getItem('ocs.tabs')`), 'ses_test\t夹具');
    ckTrue('清理后地址栏去掉 dead', !(await evalv(`location.search.includes('dead=')`)));
    // 左栏会被事件流整块重绘，服务端 banner 通常一闪就没，提示改由提示条承担。
    ck('列表页清理后提示条给出原因', await evalv(`document.getElementById('toast').textContent`), '会话不存在，已关闭该标签。');
    ckTrue('提示条可见', !(await evalv(`document.getElementById('toast').hidden`)));

    /* 8f. 列表页搜索原位刷新 */
    await open(base + '/list?q=abc');
    const listFilterHist = await evalv(`history.length`);
    await evalv(`(() => {
      const s = document.getElementById('search');
      s.focus();
      s.value = 'abc';
      s.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(700);
    const partials = await evalv(`fetch('/debug/partials').then((r) => r.json())`);
    ckTrue('搜索触发片段请求', partials.some((p) => p.q === 'abc'));
    ck('片段替换左栏', await evalv(`document.querySelector('aside.home-side').dataset.probe || ''`), '1');
    ck('片段更新计数', await evalv(`document.getElementById('count').textContent`), '共 1 个会话');
    ck('片段更新目录选项',
      await evalv(`[...document.querySelectorAll('#dirFilter option')].map((o) => o.value).join(',')`),
      ',/tmp/proj');
    ck('片段后焦点留在搜索框', await evalv(`document.activeElement.id`), 'search');
    ck('片段地址同步', await evalv(`new URLSearchParams(location.search).get('q')`), 'abc');
    ck('片段不新增历史', await evalv(`history.length`), listFilterHist);
    ckTrue('片段替换后行操作仍在', await evalv(`!!document.querySelector('aside.home-side .rowops')`));

    /* 8g. 行尾「⋯」打开同一份菜单 */
    const opsMenu = await evalv(`(() => {
      document.querySelector('aside.home-side tr[data-id="ses_1"] .rowops').click();
      const m = document.querySelector('#rowMenu');
      return {
        hidden: m.hidden,
        items: [...m.querySelectorAll('.ctxmenu-item')].map((x) => x.textContent.trim()),
      };
    })()`);
    ck('行操作按钮打开菜单', opsMenu.hidden, false);
    ck('行操作菜单首项为打开', opsMenu.items[0], '打开');

    /* 8h. 列表页 SSE 实时刷新 */
    await open(base + '/list?live=1');
    const liveHist = await evalv(`history.length`);
    await sleep(2200);
    ck('事件触发左栏原位刷新', await evalv(`document.querySelector('aside.home-side').dataset.probe || ''`), '1');
    const liveCalls = await evalv(`fetch('/debug/partials').then((r) => r.json())`);
    ckTrue('实时刷新走片段接口', liveCalls.length >= 1);
    ck('实时刷新不新增历史', await evalv(`history.length`), liveHist);
    ck('实时刷新保留当前地址', await evalv(`location.pathname`), '/list');

    /* 8i. 翻到更旧一页时不自动刷新 */
    await open(base + '/list?live=1&cursor=p2');
    await sleep(2200);
    ckTrue('翻页视图不自动刷新', !(await evalv(`document.querySelector('aside.home-side').dataset.probe`)));

    /* 8j. 状态条实时刷新（SSE 连上 → health 文案；事件流 500 → 重连中文案） */
    await open(base + '/');
    ckTrue('SSE 连上后状态条带服务地址',
      await waitFor(`document.getElementById('status').textContent.includes('已连接 http://127.0.0.1:49374')`, 5000));
    await open(base + '/?sse=dead');
    // health 与 SSE onerror 都会写状态条，类名和文案要在同一次取值里判，
    // 否则两条消息之间切走会读到上一次的文案。
    ckTrue('事件流断开后状态条置红', await waitFor(`(() => {
      const s = document.getElementById('status');
      return s.classList.contains('bad') && s.textContent === '事件流断开,重连中…';
    })()`, 5000));
    ckTrue('事件流断开文案',
      await waitFor(`document.getElementById('status').textContent === '事件流断开,重连中…'`, 5000));

    /* 8k. 代码块复制按钮 */
    await open(base + '/');
    await evalv(`(() => {
      window.__copied = null;
      Object.defineProperty(navigator, 'clipboard', {
        configurable: true,
        value: { writeText: (t) => { window.__copied = t; return Promise.resolve(); } },
      });
    })()`);
    await evalv(`document.querySelector('#msg_code .cbcopy').click()`);
    await sleep(400);
    ck('代码块复制进剪贴板', await evalv(`window.__copied`), 'ls -l\n');
    ck('复制按钮反馈已复制', await evalv(`document.querySelector('#msg_code .cbcopy').textContent`), '已复制');
    ck('复制成功提示', await evalv(`document.getElementById('toast').textContent`), '已复制到剪贴板');
    await sleep(1600);
    ck('复制按钮 1.5s 后复原', await evalv(`document.querySelector('#msg_code .cbcopy').textContent`), '复制');

    /* 8l. 更新前确认与原地进度、What's new 弹窗 */
    await open(base + '/');
    await evalv(`window.confirm = () => false`);
    await evalv(`document.querySelector('#updateBar form[action="/update"]').requestSubmit()`);
    await sleep(400);
    ck('确认取消时不发起更新请求', await evalv(`fetch('/debug/update-requests').then((r) => r.json())`), 0);
    ck('确认取消后文案不变', await evalv(`document.getElementById('updateText').textContent`), 'OpenCode 9.9.9 可用（当前 1.0.0）');
    await evalv(`fetch('/debug/update?ok=1').then(() => true)`);
    await evalv(`window.confirm = () => true`);
    await evalv(`document.querySelector('#updateBar form[action="/update"]').requestSubmit()`);
    ckTrue('更新成功后条上带版本号',
      await waitFor(`document.getElementById('updateText').textContent.includes('已更新到 v9.9.9')`, 5000));
    ck('更新请求只发一次', await evalv(`fetch('/debug/update-requests').then((r) => r.json())`), 1);
    ck('原地更新带 CSRF 头', await evalv(`fetch('/debug/csrf').then((r) => r.json()).then((j) => j.update)`), 'test-csrf');
    ckTrue("What's new 弹窗打开", await waitFor(`document.getElementById('dlgWhatsNew').open`, 5000));
    ck('弹窗标题带版本号', await evalv(`document.getElementById('wnTitle').textContent`), "What's new in v9.9.9");
    ckTrue('弹窗正文来自服务端渲染', await evalv(`document.getElementById('wnBody').textContent.includes('测试更新说明')`));
    ck('弹窗带 GitHub 链接', await evalv(`document.getElementById('wnLink').getAttribute('href')`),
      'https://github.com/anomalyco/opencode/releases/tag/v9.9.9');
    await evalv(`document.getElementById('wnClose').click()`);
    await sleep(200);
    ck('「开始使用」关闭弹窗', await evalv(`document.getElementById('dlgWhatsNew').open`), false);
    // 失败路径：先还原更新条（成功 3 秒后会自动收起）。
    await evalv(`document.getElementById('updateBar').removeAttribute('hidden')`);
    await evalv(`fetch('/debug/update?ok=0&error=模拟失败').then(() => true)`);
    await evalv(`document.querySelector('#updateBar form[action="/update"]').requestSubmit()`);
    ckTrue('更新失败条上显示原因',
      await waitFor(`document.getElementById('updateText').textContent.includes('更新失败')`, 5000));
    ck('更新失败文案', await evalv(`document.getElementById('updateText').textContent`), '更新失败:模拟失败');

    /* 8m. 列表页左栏：宽度拖动 / 双击复位 / 手柄收起展开（D 批，ocs.listW 与 JS 版共享） */
    await evalv(`localStorage.removeItem('ocs.listW')`);
    await open(base + '/list');
    const listWBefore = await evalv(`Math.round(document.getElementById('listpane').getBoundingClientRect().width)`);
    await evalv(`(() => {
      const el = document.getElementById('resizer-mid');
      const r = el.getBoundingClientRect();
      const y = r.top + 120;
      el.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, clientX: r.left + 4, clientY: y, pointerId: 91 }));
      el.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, clientX: r.left + 144, clientY: y, pointerId: 91 }));
      el.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, clientX: r.left + 144, clientY: y, pointerId: 91 }));
    })()`);
    await sleep(300);
    const listWAfter = await evalv(`Math.round(document.getElementById('listpane').getBoundingClientRect().width)`);
    ckTrue('列表页拖拽加宽左栏', listWAfter > listWBefore + 80, { listWBefore, listWAfter });
    ck('列表页宽度写入 ocs.listW', await evalv(`localStorage.getItem('ocs.listW')`), String(listWAfter));
    await open(base + '/list');
    const listWReload = await evalv(`Math.round(document.getElementById('listpane').getBoundingClientRect().width)`);
    ckTrue('列表页刷新后宽度保持', Math.abs(listWReload - listWAfter) <= 2, { listWAfter, listWReload });
    await evalv(`(() => {
      const el = document.getElementById('resizer-mid');
      const r = el.getBoundingClientRect();
      el.dispatchEvent(new MouseEvent('dblclick', { bubbles: true, clientX: r.left + 4, clientY: r.top + 120 }));
    })()`);
    await sleep(200);
    ckTrue('列表页双击复位 560', Math.abs((await evalv(`Math.round(document.getElementById('listpane').getBoundingClientRect().width)`)) - 560) <= 2);
    await evalv(`document.getElementById('btnList').click()`);
    await sleep(200);
    ckTrue('列表页手柄收起左栏', await evalv(`!document.querySelector('.home-shell').classList.contains('side-open')`));
    ck('收起同步 side=0 参数', await evalv(`new URLSearchParams(location.search).get('side')`), '0');
    await evalv(`document.getElementById('btnList').click()`);
    await sleep(200);
    ckTrue('再点手柄展开左栏', await evalv(`document.querySelector('.home-shell').classList.contains('side-open')`));
    ck('展开同步 side=1 参数', await evalv(`new URLSearchParams(location.search).get('side')`), '1');

    /* 8n. 列表原位刷新失败：内联「加载失败 + 重试」，成功恢复（D 批，对照 JS #listState） */
    await open(base + '/list?listFail=1');
    await evalv(`(() => {
      const s = document.getElementById('search');
      s.value = 'z1';
      s.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    ckTrue('失败显示内联状态行', await waitFor(`(() => { const el = document.getElementById('listState'); return el && !el.hidden; })()`, 8000));
    ckTrue('状态行文案含原因', (await evalv(`document.getElementById('listStateText').textContent`)).includes('读取会话失败'));
    ckTrue('状态行出现重试按钮', await evalv(`!document.getElementById('lsRetry').hidden`));
    ck('失败不整页跳转', await evalv(`location.pathname`), '/list');
    ckTrue('失败不清除当前地址参数', await evalv(`location.search.includes('listFail=1')`));
    await evalv(`fetch('/debug/listFail?on=0').then(() => true)`);
    await evalv(`document.getElementById('lsRetry').click()`);
    // 点击时先隐藏状态行再发请求，故以「左栏被片段替换」作为重试完成信号，再断言状态行收起。
    ckTrue('重试原位替换左栏', await waitFor(`(() => { const a = document.querySelector('aside.home-side'); return a && a.dataset.probe === '1'; })()`, 8000));
    ckTrue('重试成功后状态行收起', await evalv(`(() => { const el = document.getElementById('listState'); return !el || el.hidden; })()`));

    /* 8o. 列表行 ⚑ 问询徽标：SSE 增量计入、回复后移除、片段替换后重放 */
    await open(base + '/list');
    ckTrue('问询事件后行内出现计数', await waitFor(`(() => {
      const el = document.querySelector('tr[data-id="ses_1"] .ask-badge');
      return !!el && el.textContent.trim() === '⚑ 1';
    })()`, 8000));
    ck('已回复的行不留徽标', await evalv(`document.querySelectorAll('tr[data-id="ses_2"] .ask-badge').length`), 0);
    ck('徽标带说明 title', await evalv(`document.querySelector('tr[data-id="ses_1"] .ask-badge').getAttribute('title')`), '有待处理问询');
    await evalv(`(() => { const s = document.getElementById('search'); s.value = 'x1'; s.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    ckTrue('片段替换后重放徽标', await waitFor(`(() => {
      const a = document.querySelector('aside.home-side');
      if (!a || a.dataset.probe !== '1') return false;
      const el = a.querySelector('tr[data-id="ses_1"] .ask-badge');
      return !!el && el.textContent.trim() === '⚑ 1';
    })()`, 8000));

    const manyTabs = Array.from({ length: 8 }, (_, i) => `ses_${i + 1}\t标签${i + 1}`).join('\n');
    await evalv(`localStorage.setItem('ocs.tabs', ${JSON.stringify(manyTabs)})`);
    await open(base + '/');
    ck('标签最多 8 个', await evalv(`document.querySelectorAll('.tab').length`), 8);
    ck('超出后丢最左边的', await evalv(`document.querySelectorAll('.tab')[0].dataset.id`), 'ses_2');

    // 标签列表同时写 cookie：整页导航后 SSR 靠它渲染首帧，标签栏不会先少后多。
    const cookieTabs = 'ses_c\t丙\nses_test\t会话页交互夹具';
    await evalv(`localStorage.removeItem('ocs.tabs');
      document.cookie = 'ocs_tabs=' + encodeURIComponent(${JSON.stringify(cookieTabs)});`);
    await open(base + '/');
    ck('localStorage 为空时按 cookie 恢复标签',
      await evalv(`[...document.querySelectorAll('.tab')].map((t) => t.dataset.id).join(',')`),
      'ses_c,ses_test');
    ck('恢复后仍把当前会话标为 active',
      await evalv(`document.querySelector('.tab.active').dataset.id`), 'ses_test');
    ck('标签列表同步写 cookie',
      await evalv(`decodeURIComponent(document.cookie).includes(${JSON.stringify(cookieTabs)})`), true);

    /* 8p. 删除会话：页内确认弹窗，链接保留给无脚本兜底 */
    ck('删除链接仍在（无脚本兜底）', await evalv(`!!document.querySelector('a.danger[href="/s/ses_test/delete"]')`), true);
    await evalv(`document.querySelector('a.danger[href="/s/ses_test/delete"]').click()`);
    await sleep(150);
    ck('点删除不跳转', await evalv(`location.pathname`), '/');
    ck('弹出删除确认框', await evalv(`document.getElementById('dlgDelete').open`), true);
    ck('确认框用模板渲染的标题', await evalv(`document.getElementById('dlgDeleteText').textContent`), '即将删除「会话页交互夹具」。会话与消息会从 OpenCode 中移除，不能恢复。');
    ck('默认焦点在取消', await evalv(`document.activeElement.textContent`), '取消');
    await evalv(`document.querySelector('#dlgDelete [data-close]').click()`);
    await sleep(100);
    ck('取消关闭弹窗', await evalv(`document.getElementById('dlgDelete').open`), false);
    ck('取消不发删除请求', await evalv(`fetch('/debug/deletes').then((r) => r.json()).then((v) => v.count)`), 0);
    await evalv(`document.querySelector('a.danger[href="/s/ses_test/delete"]').click()`);
    await sleep(100);
    await evalv(`document.getElementById('dlgDelete').dispatchEvent(new MouseEvent('click', { bubbles: true }))`);
    await sleep(100);
    ck('点遮罩关闭弹窗', await evalv(`document.getElementById('dlgDelete').open`), false);

    // 行菜单的「删除」走同一个弹窗，标题取该行的 data-title。
    const rowTitle = await evalv(`document.querySelector('tr[data-id="ses_1"]').dataset.title`);
    await evalv(`(() => {
      const tr = document.querySelector('tr[data-id="ses_1"]');
      tr.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
    })()`);
    await sleep(100);
    await evalv(`document.querySelector('#rowMenu [data-act="del"]').click()`);
    await sleep(100);
    ck('行菜单删除也弹窗', await evalv(`document.getElementById('dlgDelete').open`), true);
    ck('行菜单用该行标题', await evalv(`document.getElementById('dlgDeleteText').textContent`), `即将删除「${rowTitle}」。会话与消息会从 OpenCode 中移除，不能恢复。`);
    ck('行菜单不跳转', await evalv(`location.pathname`), '/');
    ck('行菜单填对提交地址', await evalv(`document.getElementById('dlgDeleteForm').getAttribute('action')`), '/s/ses_1/delete');
    await evalv(`document.getElementById('dlgDeleteOk').click()`);
    await sleep(1000);
    ck('确认后只提交一次', await evalv(`fetch('/debug/deletes').then((r) => r.json()).then((v) => v.count)`), 1);
    ck('提交带 csrf', await evalv(`fetch('/debug/deletes').then((r) => r.json()).then((v) => v.last.body.includes('csrf=test-csrf'))`), true);
    ck('提交地址是该行会话', await evalv(`fetch('/debug/deletes').then((r) => r.json()).then((v) => v.last.path)`), '/s/ses_1/delete');
    ck('删除后按 303 回到列表并带成功提示', await evalv(`fetch('/debug/deletes').then((r) => r.json()).then((v) => v.okLoads)`), 1);

    /* 9. 输入区收起 */
    await evalv(`localStorage.removeItem('ocs.composerHidden')`);
    await open(base + '/');
    ckTrue('收起按钮由脚本显示', !(await evalv(`document.querySelector('#btnComposer').hasAttribute('hidden')`)));
    await evalv(`document.querySelector('#btnComposer').click()`);
    await sleep(150);
    ck('点收起加 collapsed', await evalv(`document.querySelector('#composer').classList.contains('collapsed')`), true);
    ck('收起写 localStorage', await evalv(`localStorage.getItem('ocs.composerHidden')`), '1');
    ck('收起时保留中断按钮', await evalv(`getComputedStyle(document.querySelector('form.interrupt')).display !== 'none'`), true);
    await open(base + '/');
    ck('刷新后保持收起', await evalv(`document.querySelector('#composer').classList.contains('collapsed')`), true);
    await evalv(`document.querySelector('#composer').dispatchEvent(new MouseEvent('click', { bubbles: true }))`);
    await sleep(150);
    ck('点细边展开', await evalv(`document.querySelector('#composer').classList.contains('collapsed')`), false);
    ck('展开后回到输入框', await evalv(`document.activeElement.id`), 'input');
    await evalv(`localStorage.removeItem('ocs.composerHidden')`);

    /* 10. 粘贴与拖放附件 */
    await evalv(`localStorage.removeItem('ocs.composerHidden')`);
    await open(base + '/');
    ck('粘贴图片进待发送列表', await evalv(`(() => {
      const dt = new DataTransfer();
      dt.items.add(new File([new Uint8Array([1,2,3])], 'shot.png', { type: 'image/png' }));
      const ev = new Event('paste', { bubbles: true, cancelable: true });
      Object.defineProperty(ev, 'clipboardData', { value: dt });
      document.querySelector('#input').dispatchEvent(ev);
      const files = document.querySelector('#sendform input[type=file]').files;
      return { chips: document.querySelectorAll('#attachList .achip').length, files: files.length, name: files[0] && files[0].name, textIntact: !ev.defaultPrevented };
    })()`), { chips: 1, files: 1, name: 'shot.png', textIntact: true });
    ck('拖放文件追加到列表', await evalv(`(() => {
      const dt = new DataTransfer();
      dt.items.add(new File(['hello'], 'note.txt', { type: 'text/plain' }));
      document.querySelector('#composer').dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: dt }));
      const files = document.querySelector('#sendform input[type=file]').files;
      return { chips: document.querySelectorAll('#attachList .achip').length, names: [...files].map((f) => f.name) };
    })()`), { chips: 2, names: ['shot.png', 'note.txt'] });
    ck('移除附件重建 FileList', await evalv(`(() => {
      document.querySelector('#attachList button[data-index="0"]').click();
      const files = document.querySelector('#sendform input[type=file]').files;
      return { chips: document.querySelectorAll('#attachList .achip').length, names: [...files].map((f) => f.name) };
    })()`), { chips: 1, names: ['note.txt'] });
    ck('超过 20 MB 的文件被忽略', await evalv(`(() => {
      const big = new Uint8Array(21 * 1024 * 1024);
      const dt = new DataTransfer();
      dt.items.add(new File([big], 'big.bin', { type: 'application/octet-stream' }));
      document.querySelector('#composer').dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: dt }));
      return { files: document.querySelector('#sendform input[type=file]').files.length, note: !!document.querySelector('#attachList .attach-note') };
    })()`), { files: 1, note: true });
    await evalv(`document.querySelector('#btnComposer').click()`);
    await sleep(120);
    ckTrue('收起后拖放自动展开输入区', await evalv(`(() => {
      const dt = new DataTransfer();
      dt.items.add(new File(['x'], 'x.txt', { type: 'text/plain' }));
      document.querySelector('#composer').dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: dt }));
      return !document.querySelector('#composer').classList.contains('collapsed');
    })()`));

    /* 10k. 待发送附件跟会话走：切标签、刷新都不丢 */
    const pasteFile = (name, body, type) => evalv(`(() => {
      const dt = new DataTransfer();
      dt.items.add(new File([${JSON.stringify(body)}], ${JSON.stringify(name)}, { type: ${JSON.stringify(type)} }));
      const ev = new Event('paste', { bubbles: true, cancelable: true });
      Object.defineProperty(ev, 'clipboardData', { value: dt });
      document.querySelector('#input').dispatchEvent(ev);
      const files = document.querySelector('#sendform input[type=file]').files;
      return { chips: document.querySelectorAll('#attachList .achip').length, name: files[0] && files[0].name };
    })()`);
    const attachState = () => evalv(`(() => {
      const files = document.querySelector('#sendform input[type=file]').files;
      return {
        chips: document.querySelectorAll('#attachList .achip').length,
        name: files[0] && files[0].name,
        thumb: !!document.querySelector('#attachList .achip.img .achip-img'),
      };
    })()`);

    await open(base + '/s/ses_1');
    await open(base + '/s/ses_test');
    ck('粘贴图片进待发送列表（持久化用例）', await pasteFile('stay.png', 'abc', 'image/png'), { chips: 1, name: 'stay.png' });
    await evalv(`document.querySelector('.tab[data-id="ses_1"] .tabmain').click()`);
    ckTrue('切到另一个会话（附件用例）', await waitFor(`location.pathname === '/s/ses_1'`, 5000));
    ck('别的会话不显示这份附件', await evalv(`document.querySelectorAll('#attachList .achip').length`), 0);
    await evalv(`document.querySelector('.tab[data-id="ses_test"] .tabmain').click()`);
    ckTrue('切回原会话（附件用例）', await waitFor(`location.pathname === '/s/ses_test'`, 5000));
    ck('切回来附件还在', await attachState(), { chips: 1, name: 'stay.png', thumb: true });

    await sleep(300);
    await open(base + '/s/ses_test', true);
    ckTrue('刷新后从 IndexedDB 回填附件', await waitFor(`document.querySelectorAll('#attachList .achip').length === 1`, 3000));
    ck('刷新后文件名与缩略图恢复', await attachState(), { chips: 1, name: 'stay.png', thumb: true });
    await evalv(`(() => {
      const i = document.querySelector('#input');
      i.value = '附件刷新后发送';
      i.dispatchEvent(new Event('input', { bubbles: true }));
      i.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
    })()`);
    await sleep(800);
    ckTrue('刷新恢复的附件仍随消息提交', String(await evalv(`fetch('/debug/sends').then((r) => r.json()).then((v) => v.body || '')`)).includes('filename="stay.png"'));
    ckTrue('发送后附件清空', await waitFor(`document.querySelectorAll('#attachList .achip').length === 0`, 4000));
    await open(base + '/s/ses_test', true);
    await sleep(800);
    ck('发送后刷新不再回填附件', await evalv(`document.querySelectorAll('#attachList .achip').length`), 0);

    await pasteFile('gone.png', 'x', 'image/png');
    await sleep(300);
    await evalv(`document.querySelector('#attachList button[data-index="0"]').click()`);
    await sleep(300);
    await open(base + '/s/ses_test', true);
    await sleep(800);
    ck('移除后刷新不再回填附件', await evalv(`document.querySelectorAll('#attachList .achip').length`), 0);
    await open(base + '/');

    /* 10a. @ 文件补全 */
    await open(base + '/');
    const typeInput = (value) => evalv(`(() => {
      const inp = document.querySelector('#input');
      inp.value = ${JSON.stringify(value)};
      inp.setSelectionRange(inp.value.length, inp.value.length);
      inp.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    const pressKey = (key) => evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: ${JSON.stringify(key)}, bubbles: true, cancelable: true }))`);

    await typeInput('@');
    ckTrue('词首 @ 弹出文件补全', await waitFor(`!document.querySelector('#mentions').hasAttribute('hidden') && document.querySelectorAll('#mentions .mention-item').length === 4`, 3000));
    await pressKey('ArrowDown');
    ck('方向键移动补全高亮', await evalv(`document.querySelector('#mentions .mention-item.active').getAttribute('data-i')`), '1');
    await pressKey('Enter');
    ck('Enter 插入相对路径', await evalv(`document.querySelector('#input').value`), '@src/a.txt ');
    ck('确认后关闭补全', await evalv(`document.querySelector('#mentions').hasAttribute('hidden')`), true);
    ck('正文引用显示在附件栏', await evalv(`(() => {
      const chip = document.querySelector('#attachList .achip.ref');
      return chip ? { name: chip.querySelector('.aname').textContent, tag: chip.querySelector('.asize').textContent } : null;
    })()`), { name: 'a.txt', tag: '@ 引用' });

    await typeInput('@src');
    ckTrue('查询词触发补全', await waitFor(`document.querySelectorAll('#mentions .mention-item').length === 3`, 3000));
    await pressKey('Escape');
    ck('Esc 关闭补全', await evalv(`document.querySelector('#mentions').hasAttribute('hidden')`), true);
    ck('Esc 关补全时不给中断上膛', await evalv(`document.querySelector('#progress .phint').textContent.trim()`), 'esc interrupt');

    await typeInput('看 a@b');
    await sleep(260);
    ck('非词首 @ 不弹补全', await evalv(`document.querySelector('#mentions').hasAttribute('hidden')`), true);

    await typeInput('@src');
    ckTrue('补全列表再次就绪', await waitFor(`document.querySelectorAll('#mentions .mention-item').length === 3`, 3000));
    await evalv(`document.querySelector('#mentions .mention-item[data-i="2"]').dispatchEvent(new MouseEvent('mousedown', { bubbles: true, cancelable: true }))`);
    ck('鼠标选中补全项', await evalv(`document.querySelector('#input').value`), '@src/b.txt ');
    ck('引用 chip 跟随正文', await evalv(`document.querySelectorAll('#attachList .achip.ref').length`), 1);

    await typeInput('@src/b.txt 看看');
    await pressKey('Enter');
    ckTrue('发送后清空输入', await waitFor(`document.querySelector('#input').value === ''`, 3000));
    const mentionSends = await evalv(`fetch('/debug/sends').then((r) => r.json())`);
    ck('发送带隐藏引用字段', mentionSends.body.includes('name="mentions"'), true);
    ck('引用字段记录相对与绝对路径', mentionSends.body.includes('"path":"src/b.txt"') && mentionSends.body.includes('"abs":"/tmp/proj/src/b.txt"'), true);
    ckTrue('发送后引用 chip 消失', await waitFor(`document.querySelectorAll('#attachList .achip.ref').length === 0`, 3000));

    /* 10b. 图片预览 */
    await open(base + '/');
    await evalv(`document.querySelector('#att_img').click()`);
    await sleep(120);
    ck('点消息图片打开预览', await evalv(`document.querySelector('#dlgImage').open`), true);
    ck('预览使用原图地址', await evalv(`document.querySelector('#imgView').getAttribute('src').startsWith('data:image/png')`), true);
    ck('预览显示文件名', await evalv(`document.querySelector('#imgViewName').textContent`), '截图.png');
    await evalv(`document.querySelector('#imgViewClose').click()`);
    await sleep(80);
    ck('关闭按钮收起预览', await evalv(`document.querySelector('#dlgImage').open`), false);
    await evalv(`(() => {
      const dt = new DataTransfer();
      dt.items.add(new File([new Uint8Array([1,2,3])], 'shot.png', { type: 'image/png' }));
      document.querySelector('#composer').dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: dt }));
    })()`);
    await sleep(120);
    ck('图片附件带缩略图', await evalv(`!!document.querySelector('#attachList .achip.img .achip-img')`), true);
    await evalv(`document.querySelector('#attachList .achip.img').click()`);
    await sleep(120);
    ck('点附件缩略图打开预览', await evalv(`document.querySelector('#dlgImage').open`), true);
    ck('附件预览显示文件名', await evalv(`document.querySelector('#imgViewName').textContent`), 'shot.png');
    await evalv(`document.querySelector('#imgViewClose').click()`);
    await sleep(80);

    /* 10c. 切换标签的加载反馈 */
    const manyTabs2 = Array.from({ length: 4 }, (_, i) => `ses_${i + 1}\t标签${i + 1}`).join('\n');
    await evalv(`localStorage.setItem('ocs.tabs', ${JSON.stringify(manyTabs2)})`);
    await open(base + '/');
    ck('标签夹具已就绪', await evalv(`!!document.querySelector('.tab[data-id="ses_1"]')`), true);
    // 等滚动恢复落定（on_load 二次应用 + 流式增高都会动滚动），前后两次采样一致再读数，
    // 保证「切换前」与「切换后 30ms」量在同一稳定态。
    await waitFor(`(() => {
      const t = Math.round(document.querySelector('#messages').scrollTop);
      if (window.__st1 === undefined) { window.__st1 = t; return false; }
      const ok = t === window.__st1;
      window.__st1 = t;
      return ok;
    })()`, 3000);
    // 目标页延迟 700ms 返回：点完 30ms 采一帧反馈，再等它自己换完。
    const tabTopBefore = await evalv(`Math.round(document.querySelector('#messages').scrollTop)`);
    await evalv(`(() => {
      window.__mark = 1;
      setTimeout(() => {
        document.querySelector('.tab[data-id="ses_1"] .tabmain').click();
        setTimeout(() => {
          window.__tabSnap = {
            active: document.querySelector('.tab.active') && document.querySelector('.tab.active').dataset.id,
            pending: (() => {
              const el = document.querySelector('.tab[data-id="ses_1"]');
              return !!el && el.classList.contains('pending');
            })(),
            text: document.querySelector('#msgList').textContent,
            visible: getComputedStyle(document.querySelector('#msgList')).visibility,
            top: Math.round(document.querySelector('#messages').scrollTop),
          };
        }, 30);
      }, 0);
    })()`);
    // 定时器在负载高时可能晚于固定等待才跑，等到快照真的落下再断言。
    ckTrue('标签切换反馈已采样', await waitFor(`!!window.__tabSnap`, 3000));
    ck('切换标签先高亮目标', await evalv(`window.__tabSnap && window.__tabSnap.active`), 'ses_1');
    ck('目标标签进入加载态', await evalv(`!!(window.__tabSnap && window.__tabSnap.pending)`), true);
    // 旧会话在新页面到达前必须照常可见：清空或遮住都会让用户以为内容丢了。
    ck('切换标签保留旧会话内容', await evalv(`!!(window.__tabSnap && window.__tabSnap.text.includes('消息正文'))`), true);
    ck('切换标签不遮挡消息区', await evalv(`window.__tabSnap && window.__tabSnap.visible`), 'visible');
    ck('切换标签不改变滚动位置', await evalv(`window.__tabSnap && window.__tabSnap.top`), tabTopBefore);
    // 换完后仍是同一份文档（不整页加载），内容与地址都切到目标会话。
    ckTrue('切标签不整页刷新', await waitFor(`location.pathname === '/s/ses_1' && window.__mark === 1`, 5000));
    ck('切标签换掉消息正文', await evalv(`document.querySelector('#msgList').textContent.includes('目标会话正文')`), true);
    ck('切标签后地址栏是目标会话', await evalv(`location.pathname`), '/s/ses_1');
    ck('切标签后目标标签高亮', await evalv(`document.querySelector('.tab.active').dataset.id`), 'ses_1');
    ck('切标签后加载态清掉', await evalv(`document.querySelectorAll('.tab.pending').length`), 0);
    ck('切标签后会话 id 换成目标', await evalv(`document.getElementById('ocsSession').dataset.id`), 'ses_1');
    // 再切到 ses_2，然后后退回 ses_1：前进/后退也必须同文档换内容。
    await evalv(`document.querySelector('.tab[data-id="ses_2"] .tabmain').click()`);
    ckTrue('切到第二个会话', await waitFor(`location.pathname === '/s/ses_2' && window.__mark === 1`, 5000));
    await evalv(`history.back()`);
    ckTrue('后退回到上一个会话', await waitFor(`location.pathname === '/s/ses_1' && window.__mark === 1 && document.getElementById('ocsSession').dataset.id === 'ses_1'`, 5000));
    ck('后退后正文回到上一个会话', await evalv(`document.querySelector('#msgList').textContent.includes('目标会话正文')`), true);
    // 换完页面后交互要按新 DOM 重新绑定：点消息图片应打开预览。
    await evalv(`document.querySelector('#att_img').click()`);
    await sleep(120);
    ck('切标签后图片预览仍可用', await evalv(`document.querySelector('#dlgImage').open`), true);
    await evalv(`document.querySelector('#imgViewClose').click()`);
    await open(base + '/');

    /* 10c-2. 悬停预取还在飞时点击：共用同一份请求 */
    await evalv(`performance.clearResourceTimings()`);
    await evalv(`(() => {
      const tab = document.querySelector('.tab[data-id="ses_1"] .tabmain');
      tab.dispatchEvent(new PointerEvent('pointerover', { bubbles: true }));
      tab.click();
    })()`);
    ckTrue('预取中点击仍切到目标', await waitFor(`location.pathname === '/s/ses_1' && document.getElementById('ocsSession').dataset.id === 'ses_1'`, 6000));
    const pageGets = await evalv(`performance.getEntriesByType('resource')
      .filter((e) => { try { return new URL(e.name).pathname === '/s/ses_1'; } catch (_) { return false; } }).length`);
    ck('预取与点击只发一次整页请求', pageGets, 1);

    /* 10d. 左栏会话行同文档切换 */
    await open(base + '/');
    await evalv(`(() => {
      window.__mark = 2;
      document.querySelector('#listpane .side-scroll').scrollTop = 300;
    })()`);
    await sleep(60);
    const sideTopBefore = await evalv(`Math.round(document.querySelector('#listpane .side-scroll').scrollTop)`);
    await evalv(`document.querySelector('.row-link[href="/s/ses_2"]').click()`);
    ckTrue('点左栏会话行同文档切换', await waitFor(`location.pathname === '/s/ses_2' && window.__mark === 2 && document.getElementById('ocsSession').dataset.id === 'ses_2'`, 5000));
    ck('左栏切换后正文换成目标', await evalv(`document.querySelector('#msgList').textContent.includes('第二个会话正文')`), true);
    ck('左栏切换保留列表滚动位置', await evalv(`Math.round(document.querySelector('#listpane .side-scroll').scrollTop)`), sideTopBefore);

    /* 10d-2. 反复切标签不积累旧页面
     * 旧 body 被 wasm 侧泄漏的闭包钉住时，每切一次就多留一份整页 DOM：
     * 节点与监听器只增不减，跑久了页面变卡。这里用 20 次往返量增量。 */
    await open(base + '/s/ses_test');
    await send('HeapProfiler.enable');
    const domCounters = async () => {
      await send('HeapProfiler.collectGarbage');
      return send('Memory.getDOMCounters');
    };
    const domBefore = await domCounters();
    const liveBefore = await evalv(`document.getElementsByTagName('*').length`);
    let switchFails = 0;
    for (let i = 0; i < 20; i++) {
      const id = i % 2 === 0 ? 'ses_1' : 'ses_test';
      await evalv(`(() => { const a = document.querySelector('.tab[data-id="${id}"] .tabmain'); if (a) a.click(); })()`);
      const arrived = await waitFor(
        `location.pathname === '/s/${id}' && document.getElementById('ocsSession') && document.getElementById('ocsSession').dataset.id === '${id}'`,
        5000);
      if (!arrived) switchFails++;
    }
    ck('反复切标签 20 次都能换到目标会话', switchFails, 0);
    ck('反复切标签后停在最后一个会话', await evalv(`location.pathname`), '/s/ses_test');
    const domAfter = await domCounters();
    const liveAfter = await evalv(`document.getElementsByTagName('*').length`);
    console.log('INFO: 切标签 20 次 DOM 增量 nodes=' + (domAfter.nodes - domBefore.nodes)
      + ' live=' + (liveAfter - liveBefore)
      + ' listeners=' + (domAfter.jsEventListeners - domBefore.jsEventListeners));
    ck('反复切标签不留下旧页面的节点', domAfter.nodes - domBefore.nodes < 2000, true);
    ck('反复切标签不堆积事件监听', domAfter.jsEventListeners - domBefore.jsEventListeners < 200, true);

    /* 10e. 每会话草稿 */
    await open(base + '/');
    await evalv(`(() => {
      const i = document.querySelector('#input');
      i.value = '没写完的草稿';
      i.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(80);
    ck('草稿写入 sessionStorage', await evalv(`JSON.parse(sessionStorage.getItem('ocs.drafts') || '{}').ses_test`), '没写完的草稿');
    await evalv(`document.querySelector('.tab[data-id="ses_1"] .tabmain').click()`);
    ckTrue('草稿夹具切到别的会话', await waitFor(`location.pathname === '/s/ses_1'`, 5000));
    ck('别的会话不会串到这份草稿', await evalv(`document.querySelector('#input').value`), '');
    await evalv(`window.__mark = 3`);
    await evalv(`document.querySelector('.row-link[href="/s/ses_test"]').click()`);
    ckTrue('切回原会话', await waitFor(`location.pathname === '/s/ses_test' && window.__mark === 3`, 5000));
    ck('切回来草稿已回填', await evalv(`document.querySelector('#input').value`), '没写完的草稿');
    await open(base + '/');
    ck('刷新后草稿已回填', await evalv(`document.querySelector('#input').value`), '没写完的草稿');
    await open(base + '/s/ses_test?ok=' + encodeURIComponent('已发送'));
    ck('发送成功后草稿被清掉', await evalv(`document.querySelector('#input').value`), '');
    ck('发送成功后存储里也没了', await evalv(`(JSON.parse(sessionStorage.getItem('ocs.drafts') || '{}')).ses_test || ''`), '');
    // 成功参数只能消费一次：留在地址里会让之后每次回到本页都清掉新草稿。
    ck('成功参数已从地址栏移除', await evalv(`location.search.includes('ok=')`), false);
    await evalv(`(() => {
      const i = document.querySelector('#input');
      i.value = '成功之后的新草稿';
      i.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(80);
    await evalv(`document.querySelector('.tab[data-id="ses_1"] .tabmain').click()`);
    ckTrue('带成功参数切走', await waitFor(`location.pathname === '/s/ses_1'`, 5000));
    await evalv(`window.__mark = 4`);
    await evalv(`document.querySelector('.row-link[href="/s/ses_test"]').click()`);
    ckTrue('切回带成功参数的会话', await waitFor(`location.pathname === '/s/ses_test' && window.__mark === 4`, 5000));
    ck('成功之后的新草稿切回来仍在', await evalv(`document.querySelector('#input').value`), '成功之后的新草稿');
    await evalv(`(() => {
      const i = document.querySelector('#input');
      i.focus();
      i.dispatchEvent(new KeyboardEvent('keydown', { key: 'c', ctrlKey: true, bubbles: true, cancelable: true }));
    })()`);
    ck('清理测试草稿', await evalv(`(JSON.parse(sessionStorage.getItem('ocs.drafts') || '{}')).ses_test || ''`), '');
    // 发送失败（?err=）时正文必须留着，别让用户重打一遍。
    await open(base + '/');
    await evalv(`(() => {
      const i = document.querySelector('#input');
      i.value = '失败也要留着';
      i.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(80);
    await open(base + '/s/ses_test?err=' + encodeURIComponent('发送失败：boom'));
    ck('发送失败后草稿保留', await evalv(`document.querySelector('#input').value`), '失败也要留着');

    /* 10f. Esc 中断与排队续发 */
    await open(base + '/');
    ck('中断前排队项是排队', await evalv(`document.querySelector('.inbox-item[data-inbox-id="msg_q1"]').dataset.delivery`), 'queue');
    await evalv(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))`);
    await sleep(80);
    ck('第一下 Esc 只上膛', await evalv(`document.querySelector('#progress .phint').textContent.includes('再按一次')`), true);
    ck('上膛时提示再按一次', await evalv(`document.querySelector('#toast').textContent.includes('再按一次')`), true);
    await evalv(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))`);
    ckTrue('第二下 Esc 触发中断', await waitFor(`document.querySelector('#toast').textContent.includes('已中断当前回合')`, 3000));
    ck('中断后提示条复位', await evalv(`document.querySelector('#progress .phint').textContent.includes('interrupt')`), true);
    ckTrue('中断后排队项改成插话', await waitFor(`(document.querySelector('.inbox-item[data-inbox-id="msg_q1"]') || {dataset:{}}).dataset.delivery === 'steer'`, 6000));

    // 工具栏「中断」也走 resume=true，不整页 POST。
    await open(base + '/');
    const toolbarPath = await evalv(`location.pathname`);
    await evalv(`document.querySelector('#interruptForm button').click()`);
    ckTrue('工具栏中断给出提示', await waitFor(`document.querySelector('#toast').textContent.includes('已中断当前回合')`, 3000));
    ck('工具栏中断不离开当前页', await evalv(`location.pathname`), toolbarPath);
    ckTrue('工具栏中断唤醒排队项', await waitFor(`(document.querySelector('.inbox-item[data-inbox-id="msg_q1"]') || {dataset:{}}).dataset.delivery === 'steer'`, 6000));

    // 上膛后继续打字应撤销上膛，第二次 Esc 只重新上膛，不中断。
    await open(base + '/');
    await evalv(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))`);
    await evalv(`(() => { const i = document.querySelector('#input'); i.value = '继续输入'; i.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    await evalv(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))`);
    await sleep(120);
    ckTrue('打字后 Esc 只重新上膛', await evalv(`document.querySelector('#progress .phint').textContent.includes('再按一次')`));
    ck('打字后 Esc 不中断', await evalv(`(document.querySelector('.inbox-item[data-inbox-id="msg_q1"]') || {dataset:{}}).dataset.delivery`), 'queue');

    // 撤销：运行中拒绝；取消确认不提交；确认后才提交。
    await open(base + '/');
    await evalv(`document.querySelector('#undoForm button').click()`);
    await sleep(120);
    ckTrue('运行中撤销被拒绝', await evalv(`document.querySelector('#toast').textContent.includes('会话正在运行')`));
    ck('运行中撤销不发请求', (await evalv(`fetch('/debug/actions').then((r) => r.json())`)).filter((a) => a.path.endsWith('/undo')).length, 0);

    await evalv(`document.querySelector('#progress').setAttribute('hidden', '')`);
    await evalv(`window.__submitted = false; window.confirm = () => false; document.querySelector('#undoForm').submit = () => { window.__submitted = true; }`);
    await evalv(`document.querySelector('#undoForm button').click()`);
    await sleep(80);
    ck('取消撤销不提交', await evalv(`window.__submitted`), false);
    await evalv(`window.confirm = () => true`);
    await evalv(`document.querySelector('#undoForm button').click()`);
    await sleep(80);
    ck('确认后提交撤销', await evalv(`window.__submitted`), true);

    /* 10g. 命令面板 */
    await open(base + '/');
    // 等工程命令预取完成（夹具故意慢 300ms）。
    await sleep(400);
    const typeIn = (value, pos) => evalv(`(() => { const i = document.querySelector('#input'); i.focus(); i.value = ${JSON.stringify(value)}; i.setSelectionRange(${pos}, ${pos}); i.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    await typeIn('/', 1);
    ck('行首斜杠打开命令面板', await evalv(`!document.querySelector('#cmds').hidden`), true);
    ck('面板最多显示 12 条', await evalv(`document.querySelectorAll('#cmds .cmd-item').length`), 12);
    // 行首 `/` 之后再出现 `/` 的是绝对路径，不当命令词。
    const absPath = '/media/sangfor/vdb/nxp/imx95/real-time-edge/';
    await typeIn(absPath, absPath.length);
    ck('行首绝对路径不弹命令面板', await evalv(`document.querySelector('#cmds').hidden`), true);
    await typeIn('看看 /cop', '看看 /cop'.length);
    ck('行中的 / 不弹命令面板', await evalv(`document.querySelector('#cmds').hidden`), true);
    await typeIn('/', 1);
    ck('面板命令带「面板」标记', await evalv(`[...document.querySelectorAll('#cmds .cmd-item')].some(e => e.textContent.includes('面板'))`), true);
    await typeIn('/rev', 4);
    ck('工程命令不带「面板」标记', await evalv(`(() => {
      const e = [...document.querySelectorAll('#cmds .cmd-item')].find(x => x.textContent.includes('/review'));
      return !!e && !e.querySelector('.ci-tag');
    })()`), true);
    await typeIn('/und', 4);
    ck('同名命令只出现一次', await evalv(`[...document.querySelectorAll('#cmds .cmd-item')].filter(e => e.textContent.includes('/undo')).length`), 1);
    ck('同名时采用服务端描述', await evalv(`(() => {
      const e = [...document.querySelectorAll('#cmds .cmd-item')].find(x => x.textContent.includes('/undo'));
      return !!e && e.textContent.includes('服务端撤销');
    })()`), true);

    await typeIn('/cop', 4);
    ck('按前缀过滤命令', await evalv(`[...document.querySelectorAll('#cmds .cmd-item .ci-name')].map(e => e.textContent).join(',')`), '/copy,/copyid');
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true }))`);
    ck('下键移动高亮', await evalv(`document.querySelector('#cmds .cmd-item.active').dataset.i`), '1');
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))`);
    ck('Esc 只关面板', await evalv(`document.querySelector('#cmds').hidden`), true);
    ck('Esc 关面板不上膛', await evalv(`document.querySelector('#progress .phint').textContent.includes('interrupt')`), true);

    await typeIn('/cop', 4);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true }))`);
    ck('Tab 补全命令名与空格', await evalv(`document.querySelector('#input').value`), '/copy ');
    ck('补全后收起面板', await evalv(`document.querySelector('#cmds').hidden`), true);

    // Ctrl+P：输入框里有正文也强开，Esc 关掉后正文还在。
    await typeIn('普通正文', 4);
    ck('行中正文不自动开面板', await evalv(`document.querySelector('#cmds').hidden`), true);
    await evalv(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'p', ctrlKey: true, bubbles: true, cancelable: true }))`);
    ck('Ctrl+P 强开面板', await evalv(`!document.querySelector('#cmds').hidden`), true);
    ck('强开面板不动正文', await evalv(`document.querySelector('#input').value`), '普通正文');
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))`);
    ck('Esc 收起强开的面板', await evalv(`document.querySelector('#cmds').hidden`), true);

    // Ctrl+C 清空输入与草稿。
    await evalv(`(() => { const i = document.querySelector('#input'); i.value = '要清掉'; i.setSelectionRange(3, 3); i.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'c', ctrlKey: true, bubbles: true, cancelable: true }))`);
    ck('Ctrl+C 清空输入', await evalv(`document.querySelector('#input').value`), '');
    ck('Ctrl+C 清空该会话草稿', await evalv(`(JSON.parse(sessionStorage.getItem('ocs.drafts') || '{}')).ses_test || ''`), '');

    /* 10h. 输入历史与 TUI 键位 */
    // 发送提交留在这里，别让整页导航打断后续断言。
    await evalv(`document.getElementById('sendform').addEventListener('submit', (e) => e.preventDefault())`);
    await evalv(`(() => { const i = document.querySelector('#input'); i.value = '历史一'; i.setSelectionRange(3, 3); i.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'c', ctrlKey: true, bubbles: true, cancelable: true }))`);
    ck('发送后输入框清空', await evalv(`document.querySelector('#input').value`), '');
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowUp', bubbles: true, cancelable: true }))`);
    ck('↑ 取回上一条发送内容', await evalv(`document.querySelector('#input').value`), '历史一');
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true }))`);
    ck('↓ 退回空草稿', await evalv(`document.querySelector('#input').value`), '');

    // 与 TUI 的 prompt-history 同口径：历史落 localStorage，刷新后还能翻。
    ck('输入历史按会话写入 localStorage', await evalv(`(JSON.parse(localStorage.getItem('ocs.history') || '{}').ses_test || []).slice(-1)[0]`), '历史一');
    // 等这次发送收尾，避免刷新时正在飞的请求把正文当失败草稿回填。
    await sleep(600);
    await open(base + '/');
    ck('刷新后输入框为空', await evalv(`document.querySelector('#input').value`), '');
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowUp', bubbles: true, cancelable: true }))`);
    ck('刷新后 ↑ 仍取回上一条', await evalv(`document.querySelector('#input').value`), '历史一');
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true }))`);
    ck('刷新后 ↓ 退回空草稿', await evalv(`document.querySelector('#input').value`), '');
    // 历史仍按会话隔开：别的会话不能翻到这个会话发过的话。
    await open(base + '/s/ses_1');
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowUp', bubbles: true, cancelable: true }))`);
    ck('别的会话翻不到本会话历史', await evalv(`document.querySelector('#input').value`), '');
    await evalv(`localStorage.removeItem('ocs.history')`);

    // Tab / Shift+Tab 都切智能体。
    ck('起始智能体是 Build', await evalv(`document.querySelector('#agentSel').value`), 'build');
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true }))`);
    await sleep(250);
    ck('Tab 切到下一个智能体', await evalv(`document.querySelector('#agentSel').value`), 'plan');
    await evalv(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Tab', shiftKey: true, bubbles: true, cancelable: true }))`);
    await sleep(250);
    ck('Shift+Tab 再切一个', await evalv(`document.querySelector('#agentSel').value`), 'build');

    // End 在页面焦点下回到底部；焦点在输入框里不抢。
    await evalv(`document.querySelector('#messages').scrollTop = 0; document.activeElement.blur()`);
    await evalv(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'End', bubbles: true, cancelable: true }))`);
    await sleep(120);
    ckTrue('End 跳回最新消息', await evalv(`document.querySelector('#messages').scrollTop > 100`), true);
    await evalv(`document.querySelector('#messages').scrollTop = 0; document.querySelector('#input').focus(); document.querySelector('#input').value = '一二三'; document.querySelector('#input').setSelectionRange(0, 0)`);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'End', bubbles: true, cancelable: true }))`);
    ck('输入框里的 End 不抢', await evalv(`document.querySelector('#messages').scrollTop`), 0);

    /* 10i. 面板命令执行 */
    await open(base + '/');
    await sleep(400);
    // /help 打开帮助对话框。
    await typeIn('/help', 5);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    ck('执行 /help 打开帮助', await evalv(`document.querySelector('#dlgHelp').open`), true);
    ck('/help 执行后清空输入', await evalv(`document.querySelector('#input').value`), '');
    await evalv(`document.querySelector('#helpClose').click()`);
    await sleep(60);
    ck('帮助对话框可关闭', await evalv(`document.querySelector('#dlgHelp').open`), false);

    // /rename 展开「更多」并聚焦标题。
    await typeIn('/rename', 7);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    await sleep(100);
    ck('/rename 展开更多操作', await evalv(`document.querySelector('details.more').hasAttribute('open')`), true);
    ck('/rename 聚焦标题输入框', await evalv(`document.activeElement.name`), 'title');

    // /compact 提交页面表单（拦下导航，只记一次提交）。
    await evalv(`window.__compact = 0; document.getElementById('compactForm').addEventListener('submit', (e) => { e.preventDefault(); window.__compact++; })`);
    await typeIn('/compact', 8);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    await sleep(100);
    ck('/compact 提交压缩表单', await evalv(`window.__compact`), 1);

    // /clear 同时清掉输入与待发送附件。
    await evalv(`(() => {
      const dt = new DataTransfer();
      dt.items.add(new File(['x'], 'x.txt', { type: 'text/plain' }));
      document.querySelector('#composer').dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: dt }));
      const i = document.querySelector('#input');
      i.value = '/clear';
      i.setSelectionRange(6, 6);
      i.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    await sleep(120);
    ck('/clear 清空输入', await evalv(`document.querySelector('#input').value`), '');
    ck('/clear 清空待发送附件', await evalv(`document.querySelector('#attachList').childElementCount`), 0);

    /* 10i-b. 模型 / 智能体 / 分叉选择弹层与探索组开关 */
    await open(base + '/');
    // 探索偏好用 cookie 记：先固定成折叠，翻页后从确定状态开始切。
    await evalv(`document.cookie = 'ocs_explore=1; Path=/; Max-Age=31536000'`);
    await open(base + '/');
    await sleep(400);
    await evalv(`fetch('/debug/controls?clear=1').then(() => true)`);
    const pickList = () => evalv(`[...document.querySelectorAll('#pickList .pick-item')].map((e) => e.textContent.trim())`);
    const pickKey = async (key) => evalv(`document.querySelector('#dlgPick').dispatchEvent(new KeyboardEvent('keydown', { key: '${key}', bubbles: true, cancelable: true }))`);

    await typeIn('/models', 7);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    await sleep(120);
    ck('打开模型选择弹层', await evalv(`document.querySelector('#dlgPick').open`), true);
    ck('模型弹层标题', await evalv(`document.querySelector('#pickTitle').textContent`), '选择模型');
    ck('模型弹层有过滤框', await evalv(`!document.querySelector('#pickFilter').hidden`), true);
    ck('模型按 provider 分组', await evalv(`[...document.querySelectorAll('#pickList .pick-group')].map((e) => e.textContent).join(',')`), 'a');
    await pickKey('Enter');
    await sleep(100);
    ck('有变体的模型再选档位', await evalv(`document.querySelector('#pickTitle').textContent`), '选择变体 · M1');
    await pickKey('ArrowUp');
    await pickKey('Enter');
    await sleep(300);
    const modelPick = await evalv(`fetch('/debug/controls').then((r) => r.json()).then((a) => a[a.length - 1])`);
    const modelPickBody = new URLSearchParams(modelPick.body);
    ck('模型两步选择只提交一次', modelPick.path, '/model');
    ck('模型与档位一起提交', modelPickBody.get('model') + '|' + modelPickBody.get('variant'), 'a/m1|low');

    await typeIn('/models', 7);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    await sleep(120);
    await evalv(`(() => { const f = document.querySelector('#pickFilter'); f.value = 'm2'; f.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    ck('模型弹层可过滤', (await pickList()).length, 1);
    ck('过滤后只剩 M2', (await pickList())[0].includes('M2'), true);
    await evalv(`document.querySelector('#pickFilter').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    await sleep(300);
    const modelPick2 = await evalv(`fetch('/debug/controls').then((r) => r.json()).then((a) => a[a.length - 1])`);
    const modelPickBody2 = new URLSearchParams(modelPick2.body);
    ck('无档位的模型直接提交', modelPickBody2.get('model') + '|' + modelPickBody2.get('variant'), 'a/m2|');

    await typeIn('/agents', 7);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    await sleep(120);
    ck('打开智能体弹层', await evalv(`document.querySelector('#pickTitle').textContent`), '选择智能体');
    ck('智能体弹层无过滤框', await evalv(`document.querySelector('#pickFilter').hidden`), true);
    await pickKey('ArrowDown');
    await pickKey('Enter');
    await sleep(300);
    const agentPick = await evalv(`fetch('/debug/controls').then((r) => r.json()).then((a) => a[a.length - 1])`);
    ck('智能体选择提交', agentPick.path, '/agent');
    ck('选中的智能体', new URLSearchParams(agentPick.body).get('agent'), 'plan');

    await evalv(`fetch('/debug/fork?reset=1&delay=900&fail=0').then((r) => r.json())`);
    await typeIn('/fork', 5);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    await sleep(120);
    ck('打开分叉弹层', await evalv(`document.querySelector('#pickTitle').textContent`), '分叉会话');
    ck('分叉选项含完整会话与两条用户消息', (await pickList()).length, 3);
    await evalv(`(() => { const f = document.querySelector('#pickFilter'); f.value = '第二条'; f.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    ck('分叉弹层可按消息内容过滤', (await pickList()).length, 1);
    await evalv(`document.querySelector('#pickFilter').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    await sleep(200);
    ck('分叉后关闭弹层', await evalv(`document.querySelector('#dlgPick').open`), false);
    ck('按消息分叉显示等待提示', await evalv(`document.querySelector('#toast').textContent`), '正在分叉…');
    const pickForkReq = await evalv(`fetch('/debug/fork').then((r) => r.json())`);
    ck('按消息分叉直接请求上游接口', pickForkReq.requests[0] && pickForkReq.requests[0].path, '/api/session/ses_test/fork');
    ck('选中消息后把分叉点放进请求体', pickForkReq.requests[0] && JSON.parse(pickForkReq.requests[0].body).before, 'msg_u2');
    ckTrue('分叉完成后打开新会话', await waitFor(`location.pathname === '/s/ses_forked'`, 5000));
    ckTrue('打开新会话后地址栏提示参数已清', await waitFor(`!location.search.includes('ok=')`, 2000));
    ck('分叉后打开新会话页', await evalv(`document.querySelector('#ocsSession') && document.querySelector('#ocsSession').dataset.id`), 'ses_forked');
    await evalv(`fetch('/debug/fork?reset=1&delay=0&fail=0').then((r) => r.json())`);

    // 探索开关换页要命中会话页路径（真实入口是 /s/{id}），夹具按 cookie 渲染偏好。
    await open(base + '/s/ses_test');
    await sleep(400);
    await typeIn('/exploration', 12);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    ckTrue('探索开关同文档换页', await waitFor(`document.querySelector('#ocsSession') && document.querySelector('#ocsSession').dataset.explore === '0'`, 4000));
    ck('探索开关写入 cookie', (await evalv(`document.cookie`)).includes('ocs_explore=0'), true);
    ckTrue('探索开关给出提示', await evalv(`document.querySelector('#toast').textContent.includes('逐条显示')`));
    await typeIn('/exploration', 12);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    ckTrue('再切一次恢复折叠', await waitFor(`document.querySelector('#ocsSession') && document.querySelector('#ocsSession').dataset.explore === '1'`, 4000));
    await sleep(400);

    /* 10i-c. 页内导航（/new、/sessions、/timeline、/subagents、/parent） */
    const pressEnter = () => evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    const clearExport = () => evalv(`fetch('/debug/export').then(() => true)`);

    await typeIn('/new', 4);
    await pressEnter();
    await sleep(150);
    ck('打开新建会话弹窗', await evalv(`document.getElementById('dlgNew').open`), true);
    await evalv(`document.getElementById('dlgNew').close()`);

    await typeIn('/sessions', 9);
    await pressEnter();
    await sleep(150);
    ck('打开会话切换弹层', await evalv(`document.querySelector('#pickTitle').textContent`), '切换会话');
    ck('会话弹层列出左栏会话', (await pickList()).length, 40);
    await evalv(`(() => { const f = document.querySelector('#pickFilter'); f.value = '切换目标'; f.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    ck('会话弹层可按标题过滤', (await pickList()).length, 13);
    await pickKey('Enter');
    ckTrue('选中会话后同文档切换', await waitFor(`document.querySelector('#ocsSession') && document.querySelector('#ocsSession').dataset.id === 'ses_1'`, 4000));

    await open(base + '/s/ses_test');
    await sleep(400);
    await typeIn('/timeline', 9);
    await pressEnter();
    await sleep(150);
    ck('打开时间线弹层', await evalv(`document.querySelector('#pickTitle').textContent`), '时间线');
    const timelineList = await pickList();
    ck('时间线只列用户消息且最新在前', timelineList.length, 2);
    ckTrue('时间线首项是最新用户消息', timelineList[0].includes('第二条用户消息'));
    await pickKey('ArrowDown');
    await pickKey('Enter');
    await sleep(150);
    const jumpOk = await evalv(`(() => {
      const b = document.querySelector('#messages');
      const el = document.getElementById('msg_u1');
      const want = Math.round(b.scrollTop + el.getBoundingClientRect().top - b.getBoundingClientRect().top);
      return Math.abs(b.scrollTop - want) <= 2;
    })()`);
    ck('时间线滚到目标消息', jumpOk, true);
    ck('时间线选中后关闭弹层', await evalv(`document.querySelector('#dlgPick').open`), false);

    await typeIn('/subagents', 10);
    await pressEnter();
    // 子会话列表同样要等一次接口；标题可能是上一个弹层留下的，必须同时看 open。
    ckTrue('打开子会话弹层', await waitFor(`(() => {
      const d = document.querySelector('#dlgPick');
      return d.open && document.querySelector('#pickTitle').textContent === '子会话';
    })()`, 5000));
    ckTrue('子会话弹层显示标题', (await pickList())[0].includes('子会话甲'));
    await pickKey('Enter');
    ckTrue('选中子会话后同文档切换', await waitFor(`document.querySelector('#ocsSession') && document.querySelector('#ocsSession').dataset.id === 'ses_1'`, 4000));

    await open(base + '/s/ses_test');
    await sleep(400);
    await typeIn('/parent', 7);
    await pressEnter();
    await sleep(120);
    ckTrue('顶层会话提示回到父会话失败', await evalv(`document.querySelector('#toast').textContent.includes('当前是顶层会话')`));
    await evalv(`document.querySelector('#ocsSession').dataset.parent = 'ses_2'`);
    await typeIn('/parent', 7);
    await pressEnter();
    ckTrue('父会话存在时页内回到父会话', await waitFor(`document.querySelector('#ocsSession') && document.querySelector('#ocsSession').dataset.id === 'ses_2'`, 4000));

    /* 10i-d. 导出弹窗 */
    await open(base + '/s/ses_test');
    await sleep(400);
    await clearExport();
    await typeIn('/export', 7);
    await pressEnter();
    await sleep(150);
    ck('打开导出弹窗', await evalv(`document.getElementById('dlgExport').open`), true);
    ck('Markdown 时隐藏脱敏项', await evalv(`document.getElementById('exportSanitizeRow').hidden`), true);
    await evalv(`document.getElementById('exportOk').click()`);
    ckTrue('Markdown 导出给出提示', await waitFor(`document.querySelector('#toast').textContent.endsWith('.md')`, 3000));
    ck('导出成功后关闭弹窗', await evalv(`document.getElementById('dlgExport').open`), false);

    await typeIn('/export', 7);
    await pressEnter();
    await sleep(150);
    await evalv(`(() => { const j = document.getElementById('exportFormatJson'); j.checked = true; j.dispatchEvent(new Event('change', { bubbles: true })); })()`);
    ck('JSON 时显示脱敏项', await evalv(`document.getElementById('exportSanitizeRow').hidden`), false);
    await evalv(`(() => { const s = document.getElementById('exportSanitize'); s.checked = false; s.dispatchEvent(new Event('change', { bubbles: true })); })()`);
    await evalv(`document.getElementById('exportOk').click()`);
    ckTrue('JSON 导出给出提示', await waitFor(`document.querySelector('#toast').textContent.endsWith('.json')`, 3000));
    const exported = await (await fetch(base + '/debug/export')).json();
    ck('先导出 Markdown', exported[0] && exported[0].format, 'md');
    ck('JSON 原样导出带 raw=1', exported[1] && exported[1].format + '|' + exported[1].query, 'json|?raw=1');

    /* 10i-e. /skills 插入、去重与发送载荷 */
    await open(base + '/s/ses_test');
    await sleep(400);
    await typeIn('/skills', 7);
    await pressEnter();
    // 技能列表要等 /api/skill 回来，慢机器上固定 400ms 不够。
    const skillPickerReady = `(() => {
      const d = document.querySelector('#dlgPick');
      return d.open && document.querySelector('#pickTitle').textContent === '选择技能';
    })()`;
    ckTrue('打开技能弹层', await waitFor(skillPickerReady, 5000));
    ckTrue('技能弹层按目录拉取', (await pickList())[0].includes('演示技能'));
    await pickKey('Enter');
    await sleep(120);
    ck('技能插入到正文', await evalv(`document.querySelector('#input').value`), '@sk_demo ');
    ckTrue('正文里有技能 chip', await evalv(`(() => { const c = document.querySelector('#attachList .achip.ref.skill'); return !!(c && c.textContent.includes('演示技能')); })()`));

    await typeIn('/skills', 7);
    await pressEnter();
    await waitFor(skillPickerReady, 5000);
    await pickKey('Enter');
    await sleep(120);
    ck('重新选择仍插入一个技能', await evalv(`document.querySelector('#input').value`), '@sk_demo ');
    ck('正文里仍只有一个技能 chip', await evalv(`document.querySelectorAll('#attachList .achip.ref.skill').length`), 1);

    // 删掉正文里的 @技能 后 chip 跟着消失；发送时也不该再带技能。
    await evalv(`(() => { const i = document.querySelector('#input'); i.value = '没有技能了'; i.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    ck('删掉 @技能 后 chip 消失', await evalv(`document.querySelectorAll('#attachList .achip.ref.skill').length`), 0);
    await evalv(`(() => { const i = document.querySelector('#input'); i.value = '@sk_demo '; i.setSelectionRange(10, 10); i.dispatchEvent(new Event('input', { bubbles: true })); })()`);

    await pressEnter();
    await sleep(900);
    const sends = await (await fetch(base + '/debug/sends')).json();
    ckTrue('发送请求带技能字段', sends.body.includes('name="skill"') && sends.body.includes('sk_demo'));

    // 服务端命令：走本站命令接口（multipart），成功后清空输入并提示。
    await typeIn('/review 重点', 10);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    ckTrue('服务端命令提示已执行', await waitFor(`document.querySelector('#toast').textContent.includes('已执行 /review')`, 3000));
    const cmdBodies = await (await fetch(base + '/debug/cmd')).json();
    const cmd1 = cmdBodies[cmdBodies.length - 1];
    ck('服务端命令走页面命令接口', cmd1.path, '/s/ses_test/command');
    ckTrue('命令请求是 multipart', String(cmd1.type).startsWith('multipart/form-data'));
    ckTrue('命令请求带命令名', cmd1.body.includes('name="name"') && cmd1.body.includes('review'));
    ckTrue('命令请求带参数', cmd1.body.includes('name="args"') && cmd1.body.includes('重点'));
    ck('服务端命令执行后清空输入', await evalv(`document.querySelector('#input').value`), '');

    // 带附件时一起提交，不再拒绝。
    const beforeAttachCmds = cmdBodies.length;
    await evalv(`(() => {
      const dt = new DataTransfer();
      dt.items.add(new File(['x'], 'x.txt', { type: 'text/plain' }));
      document.querySelector('#composer').dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: dt }));
      const i = document.querySelector('#input');
      i.value = '/review 带附件';
      i.setSelectionRange(10, 10);
      i.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    await sleep(400);
    const afterAttachCmds = await (await fetch(base + '/debug/cmd')).json();
    ck('命令带附件时照常发送', afterAttachCmds.length, beforeAttachCmds + 1);
    const cmd2 = afterAttachCmds[afterAttachCmds.length - 1];
    ckTrue('命令附件进 multipart', cmd2.body.includes('name="files"; filename="x.txt"'));
    ckTrue('命令发送后清空附件', await waitFor(`document.querySelector('#attachList').childElementCount === 0`, 4000));
    // 这一组用例把消息区拉回过顶部：离开前放回底部，别把「置顶」状态带给下一组。
    await evalv(`(() => { const b = document.querySelector('#messages'); b.scrollTop = b.scrollHeight; })()`);

    /* 10j. 地址栏状态 */
    const param = (key) =>
      evalv(`new URLSearchParams(location.search).get(${JSON.stringify(key)})`);
    const openDlg = (id) => evalv(`document.querySelector('#${id}').open`);

    await open(base + '/');
    ck('标签改用链接', await evalv(`document.querySelector('.tab[data-id="ses_test"] .tabmain').tagName`), 'A');
    ck('标签链接指向会话页', await evalv(`document.querySelector('.tab[data-id="ses_test"] .tabmain').getAttribute('href')`), '/s/ses_test');

    // 图片预览：打开压一条历史，返回键能关；刷新时按参数补开。
    // headless 下 history.length 有 50 条上限，到顶后 pushState 不再增长长度，
    // 因此「压历史」改用 pushState 调用计数验证，长度差仅作 replace 场景的不变量。
    let hist = await evalv(`history.length`);
    await evalv(`window.__pushes = 0; const __p0 = history.pushState.bind(history); history.pushState = function () { window.__pushes++; return __p0.apply(history, arguments); };`);
    await evalv(`document.querySelector('#att_img').click()`);
    await sleep(120);
    ck('图片预览写 img 参数', await param('img'), 'msg_keep:0');
    ck('图片预览新增历史', await evalv(`window.__pushes`), 1);
    await evalv(`history.back()`);
    await sleep(300);
    ck('返回键关闭预览', await openDlg('dlgImage'), false);
    ck('返回键撤掉 img 参数', await param('img'), null);
    await open(base + '/?img=msg_keep%3A0');
    ck('带 img 参数刷新直接打开预览', await openDlg('dlgImage'), true);
    ck('刷新还原同一张图', await evalv(`document.querySelector('#imgView').getAttribute('src').startsWith('data:image/png')`), true);
    await evalv(`document.querySelector('#imgViewClose').click()`);
    await sleep(80);
    ck('关闭预览撤掉参数', await param('img'), null);

    // 左栏开关用 replace：地址栏更新，历史不增长。
    await open(base + '/');
    hist = await evalv(`history.length`);
    await evalv(`document.querySelector('#btnList').click()`);
    await sleep(150);
    ck('左栏收起写 side=0', await param('side'), '0');
    ck('左栏开关不新增历史', await evalv(`history.length`), hist);
    await open(base + '/?side=0');
    ck('带 side=0 刷新保持收起', await evalv(`document.querySelector('#chat-shell').classList.contains('side-open')`), false);
    await open(base + '/?side=1');
    ck('URL 的 side=1 压过标签页存储', await evalv(`document.querySelector('#chat-shell').classList.contains('side-open')`), true);

    // 输入区收起同样用 replace。
    await open(base + '/');
    hist = await evalv(`history.length`);
    await evalv(`document.querySelector('#btnComposer').click()`);
    await sleep(120);
    ck('输入区收起写 composer=0', await param('composer'), '0');
    ck('输入区开关不新增历史', await evalv(`history.length`), hist);
    await open(base + '/?composer=0');
    ck('带 composer=0 刷新保持收起', await evalv(`document.querySelector('#composer').classList.contains('collapsed')`), true);
    await open(base + '/?composer=1');
    ck('URL 的 composer=1 压过本地存储', await evalv(`document.querySelector('#composer').classList.contains('collapsed')`), false);

    // 筛选面板：开关写 filters，表单补隐藏字段，刷新保持展开。
    await open(base + '/');
    hist = await evalv(`history.length`);
    await evalv(`document.querySelector('#btnFilters').click()`);
    await sleep(80);
    ck('筛选面板写 filters=1', await param('filters'), '1');
    ck('筛选开关不新增历史', await evalv(`history.length`), hist);
    ck('筛选表单补隐藏字段', await evalv(`!!document.querySelector('.topbar-form input[name="filters"]')`), true);
    await open(base + '/?filters=1');
    ck('带 filters=1 刷新保持展开', await evalv(`document.querySelector('#topbar').classList.contains('filters-open')`), true);
    ck('标签链接带上筛选面板状态', await evalv(`new URL(document.querySelector('.tab[data-id="ses_test"] .tabmain').getAttribute('href'), location.href).searchParams.get('filters')`), '1');

    // 展开项：详情用 toggle、复选框用 change，都以 replace 回写。
    await open(base + '/');
    await evalv(`document.querySelector('details.info > summary').click()`);
    await sleep(80);
    ck('会话信息展开写 info=1', await param('info'), '1');
    await open(base + '/?info=1');
    ck('带 info=1 刷新保持展开', await evalv(`document.querySelector('details.info').hasAttribute('open')`), true);
    await open(base + '/');
    await evalv(`document.querySelector('#opsToggle').click()`);
    await sleep(80);
    ck('更多操作展开写 ops=1', await param('ops'), '1');
    await open(base + '/?ops=1');
    ck('带 ops=1 刷新保持勾选', await evalv(`document.querySelector('#opsToggle').checked`), true);

    // 帮助与命令面板：显式打开压历史；关闭只撤参数。
    // headless 下 history.length 有 50 条上限，到顶后长度差不再增长，
    // 「压历史」用 pushState 调用计数验证（URL 变化仍单独断言）。
    await open(base + '/');
    await evalv(`window.__pushCount = 0; const __origPush = history.pushState.bind(history); history.pushState = function () { window.__pushCount++; return __origPush.apply(history, arguments); };`);
    await typeIn('/help', 5);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    await sleep(120);
    ck('帮助打开写 help=1', await param('help'), '1');
    ck('帮助打开新增历史', await evalv(`window.__pushCount`), 1);
    await evalv(`history.back()`);
    await sleep(300);
    ck('返回键关闭帮助', await openDlg('dlgHelp'), false);
    await open(base + '/?help=1');
    ck('带 help=1 刷新直接打开帮助', await openDlg('dlgHelp'), true);
    await evalv(`document.querySelector('#helpClose').click()`);
    await sleep(80);
    ck('关闭帮助撤掉参数', await param('help'), null);

    await open(base + '/');
    await evalv(`window.__pushCount = 0; const __origPush2 = history.pushState.bind(history); history.pushState = function () { window.__pushCount++; return __origPush2.apply(history, arguments); };`);
    await evalv(`document.querySelector('#cmdHint').click()`);
    await sleep(120);
    ck('命令面板打开写 cmd=1', await param('cmd'), '1');
    ck('命令面板新增历史', await evalv(`window.__pushCount`), 1);
    await evalv(`document.querySelector('#input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))`);
    await sleep(80);
    ck('Esc 关闭命令面板撤掉参数', await param('cmd'), null);
    await open(base + '/?cmd=1');
    ck('带 cmd=1 刷新直接打开面板', await evalv(`!document.querySelector('#cmds').hidden`), true);

    // 切会话只带布局与列表筛选，不带浮层。
    await open(base + '/?filters=1&side=1');
    await evalv(`document.querySelector('.tab[data-id="ses_1"] .tabmain').click()`);
    ckTrue('切会话完成', await waitFor(`location.pathname === '/s/ses_1'`, 5000));
    ck('切会话保留布局参数', await evalv(`new URLSearchParams(location.search).get('filters')`), '1');
    ck('切会话保留左栏状态', await evalv(`new URLSearchParams(location.search).get('side')`), '1');
    await open(base + '/');

    /* 11. 轮询刷新状态与消息 */
    await open(base + '/?live=1');
    // SSE 事件按连接后 300~650ms 推送，页面启动快时 open() 可能先于事件返回：先等流式与对账落定。
    ckTrue('SSE 正文增量直接写进消息区',
      await waitFor(`!!document.querySelector('#msgList #msg_live .content[data-stream="text"]')`, 8000));
    ckTrue('对账完成（思考块收起且正文落定）',
      await waitFor(`(() => {
        const d = document.querySelector('#msg_live details.reasoning');
        return !!d && !d.hasAttribute('open') && (d.querySelector('.content') || {}).textContent === '思考全文';
      })()`, 8000));
    ck('SSE 正文按增量拼出全文', await evalv(`(document.querySelector('#msg_live .content[data-stream=\"text\"]') || {}).textContent`), '流式文本');
    ck('SSE 思考增量写进思考块', await evalv(`(document.querySelector('#msg_live details.reasoning .content') || {}).textContent`), '思考全文');
    ck('对账替换后仍保留已流出的正文', await evalv(`(() => {
      const el = document.querySelector('#msg_live');
      return el && el.dataset.h === 'live' && el.textContent.includes('流式文本');
    })()`), true);
    ck('对账替换后思考块仍可展开', await evalv(`(() => {
      const d = document.querySelector('#msg_live details.reasoning');
      return !!d && !d.hasAttribute('open') && d.textContent.includes('思考全文');
    })()`), true);
    ck('思考全文记入本标签页', await evalv(`(JSON.parse(sessionStorage.getItem('ocs.reason.ses_test') || '{}').msg_live || [])[0]`), '思考全文');
    // 用户把运行中的思考块折起来后，下一次对账不能又把它撑开。
    await evalv(`document.querySelector('#msg_reason2 details.reasoning').removeAttribute('open')`);
    await sleep(2200);
    ck('用户折起的思考块对账后仍收起',
      await evalv(`document.querySelector('#msg_reason2 details.reasoning').hasAttribute('open')`), false);
    ck('折起后思考正文仍在',
      await evalv(`(document.querySelector('#msg_reason2 details.reasoning .content') || {}).textContent`),
      '运行中的思考');
    await open(base + '/?live=1');
    await evalv(`document.querySelector('#msg_keep').__ocs_keep = 1`);
    await sleep(3200);
    ck('轮询后状态文字更新', await evalv(`document.querySelector('#stateBadge').textContent`), '● 运行中');
    ckTrue('轮询后消息替换为最新内容', await evalv(`!!document.querySelector('#msgList #msg_live')`));
    ck('轮询后移除已消失的消息', await evalv(`!!document.querySelector('#msg_old')`), false);
    ckTrue('未变消息不重建节点', await evalv(`document.querySelector('#msg_keep').__ocs_keep === 1`));
    ckTrue('进度条关键帧完整', await evalv(`(() => {
      const a = document.querySelector('.pbar i').getAnimations()[0];
      return a.animationName === 'pbar0' && a.effect.getKeyframes().length >= 4;
    })()`));
    ckTrue('轮询后进度条可见', !(await evalv(`document.querySelector('#progress').hasAttribute('hidden')`)));
    ckTrue('运行中显示中断按钮', !(await evalv(`document.querySelector('#interruptForm').hasAttribute('hidden')`)));
    ckTrue('运行中显示投递方式', !(await evalv(`document.querySelector('#delivery').hasAttribute('hidden')`)));
    ckTrue('轮询响应不回退滚动', await atBottom());

    /* 11a. 后台标签页漏掉的旧消息补进来时按 data-created 插回原位 */
    await open(base + '/?order=1');
    ckTrue('漏掉的旧消息补进消息区',
      await waitFor(`!!document.querySelector('#msgList #msg_mid')`, 6000));
    ck('补进来的旧消息按时间插回两条用户消息之间',
      await evalv(`[...document.querySelectorAll('#msgList article.msg')].map(e => e.id).slice(0, 3)`),
      ['msg_u1', 'msg_mid', 'msg_u2']);

    /* 11a-2. 隐藏后回到前台：立即补拉一次，轮询不空转 */
    await open(base + '/?wake=1');
    await sleep(2800);
    ck('隐藏前没有新内容', await evalv(`!!document.querySelector('#msg_wake')`), false);
    // 另开一个标签页并激活，让会话页真正进入后台。
    const other = await (await fetch(`http://127.0.0.1:${cdpPort}/json/new?about:blank`, { method: 'PUT' })).json();
    await fetch(`http://127.0.0.1:${cdpPort}/json/activate/${other.id}`);
    ckTrue('会话页已转入后台',
      await waitFor(`document.visibilityState === 'hidden'`, 3000));
    await evalv(`fetch('/debug/live?clear=1')`);
    await sleep(1800);
    ck('后台不轮询',
      await evalv(`fetch('/debug/live').then((r) => r.json()).then((j) => j.count)`), 0);
    await evalv(`fetch('/debug/wake?on=1')`);
    // 只统计回到前台这一次补发：挂一个 fetch 探针，再激活会话页。
    // 轮询用 Request 对象发起，取 URL 要看 u.url，不能直接拼字符串。
    await evalv(`(() => {
      window.__wakeAt = 0;
      window.__origFetch = window.fetch;
      window.fetch = function (u, ...a) {
        const url = typeof u === 'string' ? u : (u && u.url) || '';
        if (url.includes('/live')) window.__wakeAt = performance.now();
        return window.__origFetch.call(this, u, ...a);
      };
      return true;
    })()`);
    await evalv(`(() => {
      window.__vis = 0;
      document.addEventListener('visibilitychange', () => { window.__vis += 1; });
      return true;
    })()`);
    await send('Page.bringToFront');
    ckTrue('回到前台', await waitFor(`document.visibilityState === 'visible'`, 3000));
    ckTrue('回到前台收到可见性事件', (await evalv(`window.__vis`)) >= 1);
    ckTrue('回到前台立即补发一次对账', await waitFor(`window.__wakeAt > 0`, 1500));
    ckTrue('补发后显示隐藏期间的新内容',
      await waitFor(`!!document.querySelector('#msgList #msg_wake')`, 1500));
    await evalv(`(() => { window.fetch = window.__origFetch; delete window.__origFetch; return true; })()`);
    await fetch(`http://127.0.0.1:${cdpPort}/json/close/${other.id}`);
    // 清掉计数后连发两次触发：请求结束后只能再补一轮，不能形成 120ms 空转。
    await evalv(`fetch('/debug/live?clear=1')`);
    await evalv(`document.dispatchEvent(new Event('visibilitychange')); document.dispatchEvent(new Event('visibilitychange')); true`);
    await sleep(6000);
    const burst = await evalv(`fetch('/debug/live').then((r) => r.json()).then((j) => j.count)`);
    ckTrue('回到前台后轮询不空转', burst <= 8, burst);

    /* 11a-3. 长会话贴底窗口：节点只留最新一页，上翻历史时不裁 */
    await open(base + '/?trim=1');
    ck('裁剪前消息节点已有一页', await evalv(`document.querySelectorAll('#msgList article.msg').length >= 10`), true);
    await evalv(`fetch('/debug/trim?on=1')`);
    await evalv(`document.dispatchEvent(new Event('visibilitychange'))`);
    ckTrue('贴底对账补进新消息', await waitFor(`!!document.querySelector('#msgList #msg_trim4')`, 4000));
    ck('贴底对账只保留最新一页', await evalv(`document.querySelectorAll('#msgList article.msg').length`), 10);
    ck('最旧消息节点被回收', await evalv(`!!document.querySelector('#msg_u1') && !!document.querySelector('#msg_u2')`), false);
    ck('最新消息节点保留', await evalv(`!!document.querySelector('#msg_trim4')`), true);
    ckTrue('补出更旧消息链接并带新游标', await evalv(`(() => {
      const a = document.querySelector('.older-link');
      return !!a && a.textContent === '加载更旧消息' && a.getAttribute('href').includes('cursor=trim-cursor');
    })()`));

    await open(base + '/?trimup=1');
    await evalv(`(() => {
      const b = document.querySelector('#messages');
      b.scrollTop = 0;
      b.dispatchEvent(new Event('scroll'));
      return true;
    })()`);
    await sleep(100);
    await evalv(`fetch('/debug/trim?on=1')`);
    await evalv(`document.dispatchEvent(new Event('visibilitychange'))`);
    ckTrue('上翻时对账仍补进新消息', await waitFor(`!!document.querySelector('#msgList #msg_trim4')`, 4000));
    ck('上翻时对账不裁剪消息', await evalv(`document.querySelectorAll('#msgList article.msg').length`), 15);
    ck('最旧消息节点保留', await evalv(`!!document.querySelector('#msg_u1')`), true);
    ckTrue('已有更旧消息链接换成新游标', await evalv(`(() => {
      const a = document.querySelector('.older-link');
      const href = a ? a.getAttribute('href') : '';
      return href.includes('cursor=trim-cursor') && !href.includes('old-cursor');
    })()`));

    /* 11b. 待发送队列 */
    await open(base + '/');
    ck('待发送队列行头', await evalv(`document.querySelector('#inbox .ibCount').textContent`), '2 queued');
    ck('待发送队列底色', await evalv(`getComputedStyle(document.querySelector('#inbox')).backgroundColor`), 'rgb(247, 249, 255)');
    ck('行头计数加粗', await evalv(`getComputedStyle(document.querySelector('#inbox .ibCount')).fontWeight`), '700');
    ck('排队徽章配色', await evalv(`(() => { const s = getComputedStyle(document.querySelector('.ib-delivery.queue')); return s.backgroundColor + ' / ' + s.color; })()`), 'rgb(238, 246, 255) / rgb(10, 92, 156)');
    ck('插话徽章配色', await evalv(`(() => { const s = getComputedStyle(document.querySelector('.ib-delivery.steer')); return s.backgroundColor + ' / ' + s.color; })()`), 'rgb(255, 248, 230) / rgb(138, 106, 0)');
    ck('展开后能看到逐条', await evalv(`(() => { const d = document.querySelector('#inbox .ibdock'); d.open = true; return document.querySelectorAll('.inbox-item').length; })()`), 2);
    await evalv(`document.querySelector('.inbox-item[data-inbox-id="msg_q1"] [data-inbox-op="cancel"]').click()`);
    await sleep(600);
    ck('取消后队列计数更新', await evalv(`document.querySelector('#inbox .ibCount').textContent`), '1 queued');
    ck('取消后条目消失', await evalv(`!!document.querySelector('.inbox-item[data-inbox-id="msg_q1"]')`), false);
    ck('取消提示', await evalv(`document.querySelector('#toast').textContent`), '已取消该条待发送消息');
    ckTrue('重绘后保持展开', await evalv(`document.querySelector('#inbox .ibdock').open`));
    await evalv(`document.querySelector('.inbox-item[data-inbox-id="msg_q2"] [data-inbox-op="toggle"]').click()`);
    await sleep(600);
    ck('改投递后徽章变排队', await evalv(`document.querySelector('.inbox-item[data-inbox-id="msg_q2"] .ib-delivery').textContent`), '排队');
    ck('改投递提示', await evalv(`document.querySelector('#toast').textContent`), '投递方式已改为:排队');
    await evalv(`document.querySelector('.inbox-item[data-inbox-id="msg_q2"] [data-inbox-op="cancel"]').click()`);
    await sleep(600);
    ck('清空后隐藏队列', await evalv(`document.querySelector('#inbox').hasAttribute('hidden')`), true);

    /* 11b2. 问询卡片：单选 + 自填，答案以最后动的一侧为准 */
    await open(base + '/s/ses_test');
    const askState = () => evalv(`(() => {
      const f = document.querySelector('.ask-field');
      const c = f.querySelector('input.custom');
      const rs = [...f.querySelectorAll('input[type=radio]')];
      return {
        checked: rs.findIndex((r) => r.checked),
        inactive: c.classList.contains('inactive'),
        name: c.getAttribute('name'),
        title: c.getAttribute('title') || '',
        text: c.value,
      };
    })()`);
    // 与截图同款：服务端已带出一项选中（或用户点过），自填框不能跟着提交。
    ck('卡片首帧的选中项不叠加自填值', await askState(), {
      checked: 0, inactive: false, name: null, title: '', text: '',
    });
    await evalv(`(() => {
      const c = document.querySelector('.ask-field input.custom');
      c.value = 'ad';
      c.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    ck('往自填框打字会取消已选项', await askState(), {
      checked: -1, inactive: false, name: 'f_q0', title: '', text: 'ad',
    });
    // radio 也会发 input：点选项不能连带把刚点的这一项抹掉。
    await evalv(`document.querySelectorAll('.ask-field input[type=radio]')[1].click()`);
    ck('点选项后文字保留并置灰', await askState(), {
      checked: 1, inactive: true, name: null, title: '已选中上面的选项，这里填的字不会提交', text: 'ad',
    });
    ck('置灰时提交值以选项为准', await evalv(`[...new FormData(document.getElementById('askForm')).entries()].filter(([k]) => k === 'f_q0').map(([, v]) => v)`), ['先 1920×384，再切 1936×1552']);
    // 文字与选项一致时不用置灰（答案本来就相同），但自填框仍不参与提交。
    await evalv(`(() => {
      const c = document.querySelector('.ask-field input.custom');
      c.value = '直接保留 1936×1552';
      c.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await evalv(`document.querySelectorAll('.ask-field input[type=radio]')[2].click()`);
    ck('文字与选项一致时不置灰', (await askState()).inactive, false);
    ck('一致时也只提交一份', await evalv(`[...new FormData(document.getElementById('askForm')).entries()].filter(([k]) => k === 'f_q0').map(([, v]) => v)`), ['直接保留 1936×1552']);
    // 卡片被轮询整段替换（服务端又带出选中项）后照样对齐。
    await evalv(`fetch('/debug/asks?on=1&i=0&text=别人填的').then(() => true)`);
    ckTrue('轮询替换后重新对齐', await waitFor(`(() => {
      const c = document.querySelector('.ask-field input.custom');
      return !!c && c.getAttribute('name') === null && c.classList.contains('inactive');
    })()`, 6000));
    ck('替换后选中项与文字都在', await askState(), {
      checked: 0, inactive: true, name: null, title: '已选中上面的选项，这里填的字不会提交', text: '别人填的',
    });
    await evalv(`fetch('/debug/asks?on=0').then(() => true)`);

    /* 11b3. 问询框：标题行徽标与计数条同步，卡片可上下拖动高度、可最小化 */
    await evalv(`(() => { localStorage.removeItem('ocs.asksH'); localStorage.removeItem('ocs.asksMin'); return true; })()`);
    await open(base + '/s/ses_test');
    ck('标题行显示待答问询数', await evalv(`(() => { const el = document.getElementById('headAsk'); return el && !el.hidden ? el.textContent.trim() : null; })()`), '⚑ 1');
    ck('控制条显示问询数', await evalv(`document.getElementById('asksBarText').textContent`), '待回答 1 项');
    ck('控制条在轮询替换范围之外', await evalv(`(() => {
      const w = document.getElementById('asksWrap');
      const bar = document.getElementById('asksBar');
      return bar.parentElement === w && document.getElementById('asks').parentElement === w;
    })()`), true);
    const askHeight = () => evalv(`Math.round(document.getElementById('asks').getBoundingClientRect().height)`);
    const askNatural = () => evalv(`(() => {
      const el = document.getElementById('asks');
      const prev = el.style.maxHeight;
      el.style.maxHeight = 'none';
      const h = Math.round(el.getBoundingClientRect().height);
      el.style.maxHeight = prev;
      return h;
    })()`);
    const dragAsks = (dy, pid) => evalv(`(() => {
      const bar = document.getElementById('asksBar');
      const r = bar.getBoundingClientRect();
      const x = r.left + 20;
      const y = r.top + r.height / 2;
      bar.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, cancelable: true, clientX: x, clientY: y, pointerId: ${pid} }));
      bar.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, cancelable: true, clientX: x, clientY: y + (${dy}), pointerId: ${pid} }));
      bar.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, cancelable: true, clientX: x, clientY: y + (${dy}), pointerId: ${pid} }));
      return true;
    })()`);
    const natHeight = await askNatural();
    ckTrue('问询框默认高度由内容撑开', (await askHeight()) <= natHeight + 1, natHeight);

    // 同一帧内连续移动只排一次动画帧：移动事件本身不立即改高度。
    const rafDrag = await evalv(`(async () => {
      const box = document.getElementById('asks');
      const bar = document.getElementById('asksBar');
      const r = bar.getBoundingClientRect();
      const x = r.left + 20;
      const y = r.top + r.height / 2;
      const before = Math.round(box.getBoundingClientRect().height);
      bar.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, cancelable: true, clientX: x, clientY: y, pointerId: 21 }));
      for (let i = 1; i <= 4; i++) {
        bar.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, cancelable: true, clientX: x, clientY: y + i * 10, pointerId: 21 }));
      }
      const sync = Math.round(box.getBoundingClientRect().height);
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      const frame = Math.round(box.getBoundingClientRect().height);
      bar.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, cancelable: true, clientX: x, clientY: y + 40, pointerId: 21 }));
      return { before, sync, frame };
    })()`);
    ck('同一帧内连续移动不立即改高度', rafDrag.sync, rafDrag.before);
    ckTrue('下一帧合并为一次高度更新', rafDrag.frame <= rafDrag.before - 30 && rafDrag.frame >= rafDrag.before - 40, JSON.stringify(rafDrag));
    ck('移动后高度写入 localStorage', await evalv(`Number(localStorage.getItem('ocs.asksH'))`), rafDrag.frame);
    ckTrue('拖动后带上允许调整的类', await evalv(`document.getElementById('asksWrap').classList.contains('sized')`));

    await dragAsks(4000, 12);
    ck('向下拖过头被最小高度兜住', await askHeight(), 96);
    await dragAsks(-4000, 13);
    const expandedH = await askHeight();
    ckTrue('向上拖过头不超过卡片内容高度（不留空白）', expandedH === natHeight, expandedH + ' / ' + natHeight);
    ck('高度用 max-height 约束而不是写死 height', await evalv(`document.getElementById('asks').style.height`), '');
    ckTrue('拖高后消息区仍保留可见高度', await evalv(`Math.round(document.getElementById('messages').getBoundingClientRect().height)`) >= 90,
      await evalv(`Math.round(document.getElementById('messages').getBoundingClientRect().height)`));
    // 缩回到中间高度，后续最小化/重开都按这个值核对。
    await dragAsks(100, 14);
    const savedHeight = await askHeight();
    ckTrue('再拖回后高度回到范围内', savedHeight > 96 && savedHeight < 432, savedHeight);
    ck('拖动后高度写入 localStorage', await evalv(`Number(localStorage.getItem('ocs.asksH'))`), savedHeight);

    await evalv(`document.getElementById('asksMin').click()`);
    ck('最小化后容器带 minimized 类', await evalv(`document.getElementById('asksWrap').classList.contains('minimized')`), true);
    ck('最小化后卡片收起', await evalv(`getComputedStyle(document.getElementById('asks')).display`), 'none');
    ck('最小化后按钮改为展开', await evalv(`document.getElementById('asksMin').textContent.trim()`), '▴ 展开');
    ck('最小化后 aria-expanded 为 false', await evalv(`document.getElementById('asksMin').getAttribute('aria-expanded')`), 'false');
    ck('最小化后仍显示计数条', await evalv(`(() => {
      const r = document.getElementById('asksBar').getBoundingClientRect();
      return r.height > 0 ? document.getElementById('asksBarText').textContent : null;
    })()`), '待回答 1 项');
    ck('最小化状态写入 localStorage', await evalv(`localStorage.getItem('ocs.asksMin')`), '1');

    // 轮询整段替换卡片内容：计数变为 2，控制条与最小化/高度状态都不丢。
    await evalv(`fetch('/debug/asks?on=1&n=2&i=1&text=轮询后').then(() => true)`);
    ckTrue('轮询后计数条更新为 2 项', await waitFor(`document.getElementById('asksBarText').textContent === '待回答 2 项'`, 6000));
    ck('轮询后标题行徽标计数更新', await evalv(`document.getElementById('headAsk').textContent.trim()`), '⚑ 2');
    ck('轮询替换不改变最小化状态', await evalv(`document.getElementById('asksWrap').classList.contains('minimized')`), true);
    ck('轮询替换后卡片仍收起', await evalv(`getComputedStyle(document.getElementById('asks')).display`), 'none');
    ck('轮询替换后控制条仍在', await evalv(`document.getElementById('asksBar').parentElement === document.getElementById('asksWrap') && document.getElementById('asksMin').textContent.trim() === '▴ 展开'`), true);
    ck('轮询替换后保留上次最大高度', await evalv(`document.getElementById('asks').style.maxHeight`), savedHeight + 'px');

    await evalv(`document.getElementById('asksMin').click()`);
    ck('展开后卡片恢复显示', await evalv(`getComputedStyle(document.getElementById('asks')).display !== 'none'`), true);
    ck('展开后按钮改回最小化', await evalv(`document.getElementById('asksMin').textContent.trim()`), '▾ 最小化');
    ck('展开后 aria-expanded 为 true', await evalv(`document.getElementById('asksMin').getAttribute('aria-expanded')`), 'true');
    ck('展开状态写入 localStorage', await evalv(`localStorage.getItem('ocs.asksMin')`), '0');
    ck('展开后沿用拖动后的高度', await askHeight(), savedHeight);

    // 最小化后重开，状态与高度从 localStorage 恢复。
    await evalv(`document.getElementById('asksMin').click()`);
    await open(base + '/s/ses_test');
    ck('重开后保持最小化', await evalv(`document.getElementById('asksWrap').classList.contains('minimized')`), true);
    ck('重开后按钮为展开', await evalv(`document.getElementById('asksMin').textContent.trim()`), '▴ 展开');
    ck('重开后高度沿用上次值', await evalv(`document.getElementById('asks').style.maxHeight`), savedHeight + 'px');
    ck('重开后标题行仍有徽标', await evalv(`document.getElementById('headAsk').textContent.trim()`), '⚑ 1');

    // 问询清空后徽标与整块容器一起隐藏，再次出现时恢复。
    await evalv(`fetch('/debug/asks?empty=1').then(() => true)`);
    ckTrue('问询清空后隐藏标题行徽标', await waitFor(`(() => { const el = document.getElementById('headAsk'); return !!el && el.hidden; })()`, 6000));
    ckTrue('问询清空后隐藏控制条与卡片', await evalv(`document.getElementById('asksWrap').hidden && document.getElementById('asks').hidden`));
    await evalv(`fetch('/debug/asks?on=1&n=1').then(() => true)`);
    ckTrue('问询重新出现后徽标恢复', await waitFor(`(() => {
      const el = document.getElementById('headAsk');
      return !!el && !el.hidden && el.textContent.trim() === '⚑ 1';
    })()`, 6000));
    ckTrue('问询重新出现后容器恢复', await evalv(`!document.getElementById('asksWrap').hidden && !document.getElementById('asks').hidden`));
    await evalv(`fetch('/debug/asks?on=0').then(() => true)`);
    await evalv(`(() => { localStorage.removeItem('ocs.asksH'); localStorage.removeItem('ocs.asksMin'); return true; })()`);

    /* 11c. 工具参数流式行：上游建出 tool part 之前也要先显示「Writing command…」 */
    await open(base + '/?live=1');
    // 「旋转标记 + Writing command…」只在 input.started(3500ms)→input.ended(3550ms)
    // 约 50ms 窗口内成立，50ms 轮询有概率整窗漏掉 → 改用 MutationObserver 确定性捕获。
    await evalv(`(() => {
      window.__t1seen = false; window.__t1mark = null;
      const mo = new MutationObserver(() => {
        if (window.__t1seen) return;
        const r = document.querySelector('#msg_tool [data-tool-live="call_t1"]');
        if (!r) return;
        const mark = r.querySelector('.tmark.spin');
        const desc = r.querySelector('.tdesc');
        if (mark && desc && desc.textContent === 'Writing command…') {
          window.__t1mark = mark.cloneNode(true);
          window.__t1seen = true;
          mo.disconnect();
        }
      });
      mo.observe(document.body, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ['class'] });
      return true;
    })()`);
    ckTrue('临时行显示 Writing command… 并使用旋转标记',
      await waitFor(`window.__t1seen`, 6000));
    // 旋转标记靠 CSS 逐帧轮播：把捕获到的那一份放到固定位置采样，
    // 后面的工具事件怎么推进都不影响。（未捕获到时跳过动画采样，不中断套件）
    if (await evalv(`!!window.__t1mark`)) {
      await evalv(`(() => {
        const probe = document.createElement('div');
        probe.id = 'spinProbe';
        probe.className = 'toolrow';
        probe.style.cssText = 'position:fixed;left:-9999px;top:0';
        probe.appendChild(window.__t1mark.cloneNode(true));
        document.body.appendChild(probe);
      })()`);
    }
    ckTrue('参数流完后临时行换成命令',
      await waitFor(`(document.querySelector('#msg_tool [data-tool-live="call_t1"] .tname') || {}).textContent === 'echo hi'`));
    ckTrue('正式工具行落盘后只剩一行',
      await waitFor(`(() => {
        const el = document.querySelector('#msg_tool');
        return !!el && el.querySelectorAll('.toolrow').length === 1
          && !el.querySelector('[data-tool-live]') && el.textContent.includes('echo hi');
      })()`));
    ckTrue('第二条工具临时行出现',
      await waitFor(`!!document.querySelector('#msg_tool2 [data-tool-live="call_t2"]')`));
    ckTrue('工具成功后撤掉临时行',
      await waitFor(`!document.querySelector('#msg_tool2 [data-tool-live="call_t2"]')`));
    ck('正式行已落盘时不再叠临时行',
      await evalv(`document.querySelectorAll('#msg_tool3 [data-tool-live="call_t3"]').length`), 0);
    ck('参数落盘后临时行直接显示命令',
      await evalv(`(document.querySelector('#msg_tool4 [data-tool-live="call_t4"] .tname') || {}).textContent`),
      'git status');

    /* 11c-2. 旋转标记的 CSS 动画：每帧只显示一个字形，且字形在变。 */
    const spinSamples = [];
    if (await evalv(`!!document.querySelector('#spinProbe')`)) {
      for (let i = 0; i < 14; i++) {
        spinSamples.push(await evalv(`(() => {
          const sp = document.querySelector('#spinProbe .tmark.spin');
          const vis = [...sp.querySelectorAll('i')].filter(
            (x) => parseFloat(getComputedStyle(x).opacity) > 0.5);
          const box = sp.getBoundingClientRect();
          return vis.length + ':' + vis.map((x) => x.textContent).join('') + ':' + Math.round(box.width);
        })()`));
        await sleep(70);
      }
      ck('旋转标记每帧只显示一个字形',
        spinSamples.every((s) => s.split(':')[0] === '1'), true);
      ck('旋转标记逐帧变化', new Set(spinSamples).size >= 8, true);
      ck('旋转标记只占一个字符宽',
        spinSamples.every((s) => Number(s.split(':')[2]) <= 20), true);
      await evalv(`document.querySelector('#spinProbe').remove()`);
    } else {
      console.log('11c-2 跳过：未捕获到旋转标记快照');
    }

    /* 11d. 刷新/切标签后补回服务端没落盘的思考正文 */
    await evalv(`sessionStorage.setItem('ocs.reason.ses_test', JSON.stringify({
      msg_reason: ['刷新后的思考'],
      msg_keep: ['补出的思考'],
    }))`);
    await open(base + '/');
    ck('空思考块补回正文',
      await evalv(`(document.querySelector('#msg_reason details.reasoning .content') || {}).textContent`),
      '刷新后的思考');
    ck('补回的思考块默认收起',
      await evalv(`document.querySelector('#msg_reason details.reasoning').hasAttribute('open')`),
      false);
    ck('整段缺失时补出思考块',
      await evalv(`(document.querySelector('#msg_keep details.reasoning .content') || {}).textContent`),
      '补出的思考');
    await evalv(`sessionStorage.removeItem('ocs.reason.ses_test')`);

    /* 11e. 新建 / 导入 / 选择目录弹窗（独立夹具） */
    const openDlgPage = async (path) => {
      await send('Page.navigate', { url: base + path });
      await sleep(300);
      await waitFor(`document.documentElement.getAttribute('data-newdlg') === '1'`, 5000);
    };

    await openDlgPage('/dlg');
    ckTrue('弹窗夹具三个对话框都在', await evalv(`!!(document.getElementById('dlgNew') && document.getElementById('dlgImport') && document.getElementById('dlgBrowse'))`));

    /* 导入：未选文件时给出提示；选好文件后提交新 ID、messages 与目标目录 */
    await evalv(`document.getElementById('btnImportOpen').click()`);
    await sleep(120);
    ck('列表页导入入口不跳页', await evalv(`location.pathname`), '/dlg');
    ck('导入弹窗打开', await evalv(`document.getElementById('dlgImport').open`), true);
    await evalv(`document.getElementById('importOk').click()`);
    await sleep(120);
    ck('未选文件提示', await evalv(`document.getElementById('importErr').textContent`), '请选择要导入的 JSON 文件');
    await evalv(`(() => {
      const dt = new DataTransfer();
      dt.items.add(new File([JSON.stringify({ info: { id: 'ses_old', directory: '/from/file' }, messages: [{ id: 'm1', role: 'user' }] })], 's.json', { type: 'application/json' }));
      const input = document.getElementById('importFile');
      input.files = dt.files;
      document.getElementById('importDir').value = '/tmp/proj';
      document.getElementById('importOk').click();
    })()`);
    ckTrue('导入成功后跳到会话页', await waitFor(`location.pathname === '/s/ses_imported'`, 8000));
    const imported = await evalv(`fetch('/debug/dlg').then((r) => r.json())`);
    const importBody = imported.import.length ? JSON.parse(imported.import[0]) : {};
    ckTrue('导入时换新会话 ID', /^ses_[a-z0-9]{24}$/.test((importBody.info || {}).id || ''), (importBody.info || {}).id);
    ck('导入保留消息', (importBody.messages || []).length, 1);
    ck('导入带上目标目录', (importBody.location || {}).directory, '/tmp/proj');

    /* 新建：默认目录、动态智能体/模型、变体、目录浏览与新建文件夹 */
    await openDlgPage('/dlg');
    await evalv(`document.getElementById('btnNewOpen').click()`);
    await sleep(120);
    ck('列表页新建入口不跳页', await evalv(`location.pathname`), '/dlg');
    ck('新建弹窗打开', await evalv(`document.getElementById('dlgNew').open`), true);
    ck('新建默认目录取列表首行', await evalv(`document.getElementById('newDir').value`), '/tmp/proj');
    ckTrue('智能体与模型异步加载', await waitFor(`document.getElementById('newAgent').options.length > 1 && document.getElementById('newModel').options.length > 1`, 5000));
    const meta = await evalv(`({
      agents: [...document.querySelectorAll('#newAgent option')].map((o) => o.value),
      models: [...document.querySelectorAll('#newModel option')].map((o) => o.value),
      groups: [...document.querySelectorAll('#newModel optgroup')].map((o) => o.label),
    })`);
    ck('智能体排除隐藏与子智能体', meta.agents, ['', 'build', 'plan']);
    ckTrue('模型排除停用的', !meta.models.includes('openai/off'), meta.models);
    ckTrue('模型保留非聊天类型（与 JS 版一致）', meta.models.includes('openai/embed'), meta.models);
    ck('模型按提供方分组', meta.groups, ['anthropic', 'openai']);
    await evalv(`(() => { const m = document.getElementById('newModel'); m.value = 'anthropic/claude-x'; m.dispatchEvent(new Event('change', { bubbles: true })); })()`);
    await sleep(80);
    ckTrue('选中带变体的模型显示变体', !(await evalv(`document.getElementById('newVariantWrap').hidden`)));
    ck('变体选项来自模型', await evalv(`[...document.querySelectorAll('#newVariant option')].map((o) => o.value)`), ['', 'low', 'high']);
    await evalv(`(() => { const m = document.getElementById('newModel'); m.value = 'openai/gpt-x'; m.dispatchEvent(new Event('change', { bubbles: true })); })()`);
    await sleep(80);
    ckTrue('切到无变体模型后收起变体', await evalv(`document.getElementById('newVariantWrap').hidden`));

    await evalv(`document.getElementById('newBrowse').click()`);
    ckTrue('目录浏览打开并列出子目录', await waitFor(`document.querySelectorAll('#browseList .browse-item').length >= 4`, 5000));
    ck('浏览起点取输入框目录', await evalv(`document.getElementById('browsePath').value`), '/tmp/proj');
    const browseNames = await evalv(`[...document.querySelectorAll('#browseList .bi-name')].map((x) => x.textContent)`);
    ck('目录列表去掉隐藏项与文件并按数字排序', browseNames, ['..', 'alpha', 'beta2', 'beta10']);
    const quick = await evalv(`[...document.querySelectorAll('#browseQuick button')].map((b) => b.dataset.path)`);
    ckTrue('快捷入口含主目录与根目录', quick[0] === '/home/tester' && quick[1] === '/', quick);

    await evalv(`(() => { const f = document.getElementById('browseFilter'); f.value = 'beta'; f.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    ck('筛选只留匹配目录', await evalv(`[...document.querySelectorAll('#browseList .bi-name')].map((x) => x.textContent)`), ['..', 'beta2', 'beta10']);
    await evalv(`(() => { const f = document.getElementById('browseFilter'); f.value = ''; f.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    await evalv(`(() => { const row = [...document.querySelectorAll('#browseList .browse-item')].find((r) => r.textContent.includes('alpha')); row.click(); })()`);
    ckTrue('点目录进入下一级', await waitFor(`document.getElementById('browsePath').value === '/tmp/proj/alpha'`, 5000));
    await evalv(`document.getElementById('browseUp').click()`);
    ckTrue('上一级回到父目录', await waitFor(`document.getElementById('browsePath').value === '/tmp/proj'`, 5000));
    await evalv(`document.getElementById('browseNewFolder').click()`);
    ckTrue('新建文件夹行展开', !(await evalv(`document.getElementById('browseNewRow').hidden`)));
    await evalv(`(() => { const n = document.getElementById('browseNewName'); n.value = 'made'; document.getElementById('browseNewOk').click(); })()`);
    ckTrue('新建文件夹后进入新目录', await waitFor(`document.getElementById('browsePath').value === '/tmp/proj/made'`, 5000));
    const mkdirBody = await evalv(`fetch('/debug/dlg').then((r) => r.json()).then((j) => j.mkdir[0])`);
    ck('新建文件夹提交绝对路径', mkdirBody && JSON.parse(mkdirBody).path, '/tmp/proj/made');
    ck('新建文件夹带 CSRF 头', await evalv(`fetch('/debug/csrf').then((r) => r.json()).then((j) => j.mkdir)`), 'list-csrf');
    await evalv(`document.getElementById('browsePick').click()`);
    await sleep(150);
    ck('选择此目录回填新建', await evalv(`document.getElementById('newDir').value`), '/tmp/proj/made');
    ck('选择后关闭浏览弹窗', await evalv(`document.getElementById('dlgBrowse').open`), false);

    await evalv(`(() => { const wt = document.getElementById('newWt'); wt.checked = true; wt.dispatchEvent(new Event('change', { bubbles: true })); })()`);
    ckTrue('勾选 worktree 显示名字行与提示', !(await evalv(`document.getElementById('newWtRow').hidden`)) && !(await evalv(`document.getElementById('newWtHint').hidden`)));
    ckTrue('勾选 worktree 自动生成名字', /^[a-z]+-[a-z]+$/.test(await evalv(`document.getElementById('newWtName').value`)));

    /* 创建失败留在弹窗；成功后按 worktree 目录建会话 */
    await evalv(`fetch('/debug/dlg?fail=1').then(() => true)`);
    await evalv(`(() => { const el = document.getElementById('newDir'); el.value = '/tmp/proj'; el.dispatchEvent(new Event('change', { bubbles: true })); })()`);
    await sleep(500);
    await evalv(`document.getElementById('newOk').click()`);
    ckTrue('创建失败留在弹窗', await waitFor(`!document.getElementById('newErr').hidden`, 5000));
    ck('创建失败显示上游原因', await evalv(`document.getElementById('newErr').textContent`), '创建失败:创建被拒绝');
    ck('失败后仍停在列表页', await evalv(`location.pathname`), '/dlg');
    ck('失败后弹窗仍打开', await evalv(`document.getElementById('dlgNew').open`), true);

    await evalv(`fetch('/debug/dlg?fail=0').then(() => true)`);
    await evalv(`(() => {
      const name = document.getElementById('newWtName');
      name.value = 'Test Tree';
      document.getElementById('newTitle').value = '弹窗创建';
      const a = document.getElementById('newAgent'); a.value = 'build';
      const m = document.getElementById('newModel'); m.value = 'anthropic/claude-x'; m.dispatchEvent(new Event('change', { bubbles: true }));
      const v = document.getElementById('newVariant'); v.value = 'high';
      document.getElementById('newOk').click();
    })()`);
    ckTrue('创建成功跳到会话页', await waitFor(`location.pathname === '/s/ses_created'`, 10000));
    const created = await evalv(`fetch('/debug/dlg').then((r) => r.json())`);
    const wtBody = created.worktree.length ? JSON.parse(created.worktree[created.worktree.length - 1]) : {};
    ck('worktree 提交工程 ID', wtBody.projectID, 'proj_1');
    ck('worktree 名字规范化', wtBody.name, 'test-tree');
    const sessionBodies = created.session.map((b) => JSON.parse(b));
    const okBody = sessionBodies.find((b) => (b.location || {}).directory === '/tmp/proj/.wt/test-tree') || {};
    ck('新会话建在 worktree 目录', (okBody.location || {}).directory, '/tmp/proj/.wt/test-tree');
    ck('新会话带标题', okBody.title, '弹窗创建');
    ck('新会话带智能体', okBody.agent, 'build');
    ck('新会话模型提供方', (okBody.model || {}).providerID, 'anthropic');
    ck('新会话模型 ID', (okBody.model || {}).id, 'claude-x');
    ck('新会话模型变体', (okBody.model || {}).variant, 'high');

    /* 冷目录分批返回模型表时，弹窗等待连续两次结果一致再落下拉，不能停在半张表 */
    await openDlgPage('/dlg');
    await evalv(`fetch('/debug/dlg?cold=1').then(() => true)`);
    await evalv(`document.getElementById('btnNewOpen').click()`);
    ckTrue('冷目录分批返回时模型表补齐', await waitFor(`(() => {
      const opts = [...document.querySelectorAll('#newModel option')].map((o) => o.value);
      const groups = [...document.querySelectorAll('#newModel optgroup')].map((o) => o.label);
      return opts.includes('anthropic/claude-x') && opts.includes('openai/gpt-x') &&
        groups.includes('anthropic') && groups.includes('openai');
    })()`, 5000));

    /* 11f. 标签预取按需触发且同一时间只取一页 */
    await evalv(`localStorage.setItem('ocs.tabs', ${JSON.stringify('ses_test\t夹具\nses_slow1\t慢一\nses_slow2\t慢二')})`);
    await api('/debug/pages?clear=1');
    await open(base + '/');
    await sleep(2200);
    ck('空闲时不自动预取其它标签', (await api('/debug/pages')).pages, []);
    await evalv(`(() => {
      const fire = (id) => document.querySelector('.tab[data-id="' + id + '"] .tabmain')
        .dispatchEvent(new PointerEvent('pointerover', { bubbles: true }));
      fire('ses_slow1');
      setTimeout(() => fire('ses_slow2'), 80);
      return true;
    })()`);
    await sleep(250);
    ck('悬停时先只取当前这一页', (await api('/debug/pages')).pages, ['/s/ses_slow1']);
    ckTrue('排队的页面等前一页取完再取',
      await waitNode(async () => (await api('/debug/pages')).pages.includes('/s/ses_slow2'), 3000));
    const prefetchHits = (await api('/debug/pages')).pages;
    ck('两页各只预取一次', prefetchHits.sort(), ['/s/ses_slow1', '/s/ses_slow2']);

    /* 11g. 列表页隐藏期间收到变化，回到前台立即刷新左栏 */
    await open(base + '/list?quiet=1');
    ckTrue('列表页事件流已连上', await waitFor(`fetch('/debug/sse').then((r) => r.json()).then((j) => j.count === 1)`, 3000));
    const blank = await (await fetch(`http://127.0.0.1:${cdpPort}/json/new?about:blank`, { method: 'PUT' })).json();
    await fetch(`http://127.0.0.1:${cdpPort}/json/activate/${blank.id}`);
    ckTrue('列表页转入后台', await waitFor(`document.visibilityState === 'hidden'`, 3000));
    await emit('session.updated', { sessionID: 'ses_live' });
    await sleep(900);
    ck('隐藏期间不刷新列表', await api('/debug/partials').then((j) => j.length), 0);
    await send('Page.bringToFront');
    ckTrue('列表页回到前台', await waitFor(`document.visibilityState === 'visible'`, 3000));
    ckTrue('回到前台补一次列表刷新', await waitFor(`fetch('/debug/partials').then((r) => r.json()).then((j) => j.length >= 1)`, 3000));
    ck('隐藏缓冲后片段替换左栏', await evalv(`document.querySelector('aside.home-side').dataset.probe || ''`), '1');
    await fetch(`http://127.0.0.1:${cdpPort}/json/close/${blank.id}`);

    /* 11h. 多标签共享一条事件流：隐藏页不写 DOM，回前台对账，主标签关闭后接管 */
    await send('Page.navigate', { url: 'about:blank' });
    ckTrue('旧页面事件流已关闭', await waitNode(async () => (await api('/debug/sse')).count === 0, 3000));
    const bTarget = await (await fetch(`http://127.0.0.1:${cdpPort}/json/new?about:blank`, { method: 'PUT' })).json();
    const tabB = await attachTarget(bTarget);
    await tabB.send('Page.navigate', { url: base + '/?quiet=1&wake=1' });
    await waitTabReady(tabB);
    ckTrue('主标签建起唯一事件流', await waitNode(async () => (await api('/debug/sse')).count === 1, 3000));
    await open(base + '/?quiet=1');
    await sleep(600);
    ck('两个标签只保留一条事件流', (await api('/debug/sse')).count, 1);
    await fetch(`http://127.0.0.1:${cdpPort}/json/activate/${chrome.targetId}`);
    await send('Page.bringToFront');
    ckTrue('原标签页在前台', await waitFor(`document.visibilityState === 'visible'`, 3000));
    ckTrue('主标签转入后台', await waitOn(tabB, `document.visibilityState === 'hidden'`, 3000));
    await emit('session.text.started', { sessionID: 'ses_test', assistantMessageID: 'msg_hub', ordinal: 0 });
    await emit('session.text.delta', { sessionID: 'ses_test', assistantMessageID: 'msg_hub', ordinal: 0, delta: '转发' });
    ckTrue('可见从标签收到主标签转发的增量',
      await waitFor(`(document.querySelector('#msg_hub .content') || {}).textContent === '转发'`, 3000));
    await sleep(300);
    ck('隐藏主标签不写流式 DOM', await tabB.evalv(`!!document.querySelector('#msg_hub')`), false);
    ck('隐藏主标签保留共享连接', (await api('/debug/sse')).count, 1);

    await fetch(base + '/debug/wake?on=1');
    await fetch(base + '/debug/asks?on=1&n=2&i=1&text=' + encodeURIComponent('隐藏后'));
    ckTrue('可见从标签收到问询事件后更新卡片',
      await waitFor(`document.getElementById('asksBarText').textContent === '待回答 2 项'`, 3000));
    await sleep(300);
    ck('隐藏主标签不直接改问询卡片',
      await tabB.evalv(`document.getElementById('asksBarText').textContent`), '待回答 1 项');
    await fetch(`http://127.0.0.1:${cdpPort}/json/activate/${bTarget.id}`);
    await tabB.send('Page.bringToFront');
    ckTrue('主标签回到前台', await waitOn(tabB, `document.visibilityState === 'visible'`, 3000));
    ckTrue('回前台后问询卡片对账', await waitOn(tabB,
      `document.getElementById('asksBarText').textContent === '待回答 2 项'`, 3000));
    ckTrue('回前台后补拉隐藏期间的消息', await waitOn(tabB,
      `!!document.querySelector('#msgList #msg_wake')`, 3000));

    // 关闭主标签：从标签接管事件流，后续事件照常收到。
    await fetch(`http://127.0.0.1:${cdpPort}/json/activate/${chrome.targetId}`);
    await send('Page.bringToFront');
    ckTrue('关闭前原标签页回到前台', await waitFor(`document.visibilityState === 'visible'`, 3000));
    await fetch(`http://127.0.0.1:${cdpPort}/json/close/${bTarget.id}`);
    try { tabB.ws.close(); } catch (_) {}
    await sleep(500);
    ckTrue('主标签关闭后从标签接管唯一事件流',
      await waitNode(async () => (await api('/debug/sse')).count === 1, 8000));
    await emit('session.text.started', { sessionID: 'ses_test', assistantMessageID: 'msg_after', ordinal: 0 });
    await emit('session.text.delta', { sessionID: 'ses_test', assistantMessageID: 'msg_after', ordinal: 0, delta: '接管' });
    ckTrue('接管后的事件流照常推送到页面',
      await waitFor(`(document.querySelector('#msg_after .content') || {}).textContent === '接管'`, 5000));

    /* 11i. SSE 正常时降低 /live 与 /asks 轮询，断线后恢复 */
    await open(base + '/?quiet=1');
    ckTrue('轮询用例的事件流已连上', await waitFor(`fetch('/debug/sse').then((r) => r.json()).then((j) => j.count === 1)`, 3000));
    await fetch(base + '/debug/live?clear=1');
    await fetch(base + '/debug/askcalls?clear=1');
    await sleep(6500);
    const healthyPoll = { live: (await api('/debug/live')).count, asks: (await api('/debug/askcalls')).count };
    ckTrue('SSE 正常时 /live 降频', healthyPoll.live <= 1, healthyPoll.live);
    ckTrue('SSE 正常时 /asks 降频', healthyPoll.asks <= 1, healthyPoll.asks);
    await open(base + '/?quiet=1&sse=dead');
    await sleep(500);
    await fetch(base + '/debug/live?clear=1');
    await fetch(base + '/debug/askcalls?clear=1');
    await sleep(6500);
    const deadPoll = { live: (await api('/debug/live')).count, asks: (await api('/debug/askcalls')).count };
    ckTrue('SSE 断线后 /live 恢复 2.5 秒轮询', deadPoll.live >= 2, deadPoll.live);
    ckTrue('SSE 断线后 /asks 恢复 3 秒轮询', deadPoll.asks >= 2, deadPoll.asks);

    /* 11j. 发送：服务端改写消息 ID 与同文连发的精确退场 */
    await open(base + '/?quiet=1');
    await api('/debug/send?clear=1&delay=100&rewrite=1&hold=1');
    await typeIn('改写ID', 4);
    await pressEnter();
    ckTrue('改写用例：待发送气泡出现', await waitFor(`!!document.querySelector('article.pending-send')`, 2000));
    const pending1 = await evalv(`document.querySelector('article.pending-send').getAttribute('data-pending-id')`);
    ckTrue('客户端消息标识格式正确', /^msg_ocs_\d+_\d+$/.test(pending1 || ''), pending1);
    ckTrue('发送请求已到达夹具', await waitNode(async () => (await api('/debug/sends')).count === 1, 3000));
    const send1 = await api('/debug/sends');
    ck('夹具按改写规则返回消息 ID', send1.ids[0] && send1.ids[0].mid, 'msg_rewritten_1');
    ckTrue('请求带本地消息标识', send1.body.includes('name="msg_id"') && send1.ids[0].client === pending1);
    ckTrue('发送成功后提示', await waitFor(`document.getElementById('toast').textContent === '已发送'`, 3000));
    ckTrue('发送按钮恢复', await waitFor(`!document.querySelector('.send-btn').disabled`, 3000));
    ck('改写 ID 后气泡换成真实 ID',
      await evalv(`(document.querySelector('article.pending-send') || {getAttribute: () => null}).getAttribute('data-pending-id')`),
      'msg_rewritten_1');
    await api('/debug/send?release=all');
    await emit('session.step.ended', { sessionID: 'ses_test', assistantMessageID: 'msg_rewritten_1' });
    ckTrue('改写的真实消息到达', await waitFor(`!!document.getElementById('msg_rewritten_1')`, 4000));
    ckTrue('真实消息到达后气泡按改写 ID 退场',
      await waitFor(`document.querySelectorAll('article.pending-send').length === 0`, 4000));

    await open(base + '/?quiet=1');
    await api('/debug/send?clear=1&delay=100&rewrite=0&hold=1');
    await typeIn('同文', 2);
    await pressEnter();
    ckTrue('同文第一条待发送气泡出现',
      await waitFor(`document.querySelectorAll('article.pending-send').length === 1`, 2000));
    await waitFor(`!document.querySelector('.send-btn').disabled`, 3000);
    const dup1 = await evalv(`document.querySelector('article.pending-send').getAttribute('data-pending-id')`);
    await typeIn('同文', 2);
    await pressEnter();
    ckTrue('同文第二条待发送气泡出现',
      await waitFor(`document.querySelectorAll('article.pending-send').length === 2`, 2000));
    await waitFor(`!document.querySelector('.send-btn').disabled`, 3000);
    const dupIds = await evalv(`[...document.querySelectorAll('article.pending-send')].map((e) => e.getAttribute('data-pending-id'))`);
    ck('同文两条的本地标识不同', dupIds.length === 2 && dupIds[0] !== dupIds[1], true);
    ck('第一条本地标识与夹具一致', dup1, dupIds[0]);
    await api('/debug/send?release=0');
    await emit('session.step.ended', { sessionID: 'ses_test', assistantMessageID: 'msg_x' });
    ckTrue('同文第一条真实消息到达', await waitFor(`!!document.getElementById(${JSON.stringify(dupIds[0])})`, 4000));
    ckTrue('只摘掉匹配的那一条气泡',
      await waitFor(`document.querySelectorAll('article.pending-send').length === 1`, 4000));
    ck('留存的待发送气泡是第二条',
      await evalv(`document.querySelector('article.pending-send').getAttribute('data-pending-id')`),
      dupIds[1]);
    await api('/debug/send?release=all');
    await emit('session.step.ended', { sessionID: 'ses_test', assistantMessageID: 'msg_y' });
    ckTrue('同文第二条真实消息到达', await waitFor(`!!document.getElementById(${JSON.stringify(dupIds[1])})`, 4000));
    ckTrue('第二条到达后气泡全部退场',
      await waitFor(`document.querySelectorAll('article.pending-send').length === 0`, 4000));

    /* 11k. 控制切换：串行队列、同 kind 去重、失败回滚与错误文案 */
    const setCtrl = (id, value) => evalv(`(() => {
      const s = document.getElementById(${JSON.stringify(id)});
      s.value = ${JSON.stringify(value)};
      s.dispatchEvent(new Event('change', { bubbles: true }));
    })()`);
    await open(base + '/?quiet=1');
    await api('/debug/controls?clear=1&delay=300&fail=0');
    await setCtrl('agentSel', 'plan');
    await sleep(30);
    await setCtrl('modelSel', 'a/m2');
    await sleep(30);
    await setCtrl('modelSel', 'a/m1');
    ckTrue('控制队列完成后提示最后一次切换',
      await waitFor(`document.getElementById('toast').textContent === '已切换到 M1'`, 4000));
    const ctrls = await api('/debug/controls');
    ck('控制队列只发两次', ctrls.length, 2);
    ck('第一项是智能体切换', ctrls[0] && ctrls[0].path, '/agent');
    ck('被覆盖的中间模型切换没有发出',
      ctrls.some((x) => x.path === '/model' && new URLSearchParams(x.body).get('model') === 'a/m2'),
      false);
    ck('第二项保留最后一次模型选择',
      ctrls[1] && (ctrls[1].path + '|' + new URLSearchParams(ctrls[1].body).get('model')),
      '/model|a/m1');
    ckTrue('两次切换串行发送', ctrls.length === 2 && ctrls[1].at - ctrls[0].at >= 270,
      ctrls.length === 2 ? ctrls[1].at - ctrls[0].at : null);
    ck('控制请求均为 urlencoded',
      ctrls.every((x) => String(x.type || '').startsWith('application/x-www-form-urlencoded')), true);
    ck('最终提示为 ok', await evalv(`document.getElementById('toast').className`), 'ok');
    ck('页脚同步最终模型', await evalv(`document.querySelector('.pfoot-agent').textContent`), 'Plan · M1');

    await open(base + '/?quiet=1');
    await api('/debug/controls?clear=1&delay=120&fail=1');
    await evalv(`window.__ctrlMark = 11`);
    await setCtrl('modelSel', 'a/m2');
    ckTrue('切换失败给出服务端原因',
      await waitFor(`document.getElementById('toast').textContent === '切换失败：模拟原因'`, 3000));
    ck('失败提示为 bad', await evalv(`document.getElementById('toast').className`), 'bad');
    ck('失败后模型回滚到确认值', await evalv(`document.getElementById('modelSel').value`), 'a/m1');
    ck('失败后变体回滚到确认值', await evalv(`document.getElementById('variantSel').value`), 'high');
    ck('失败后页脚保持原值', await evalv(`document.querySelector('.pfoot-agent').textContent`), 'Build · M1 · high');
    ck('失败不整页刷新', await evalv(`window.__ctrlMark`), 11);

    await api('/debug/controls?clear=1&delay=0&fail=3');
    await setCtrl('agentSel', 'plan');
    ckTrue('HTTP 500 给出错误文案',
      await waitFor(`document.getElementById('toast').textContent === '切换失败：HTTP 500'`, 3000));
    ck('HTTP 500 提示为 bad', await evalv(`document.getElementById('toast').className`), 'bad');
    ck('HTTP 500 回滚智能体', await evalv(`document.getElementById('agentSel').value`), 'build');

    await open(base + '/?quiet=1');
    await api('/debug/controls?clear=1&delay=250&fail=2');
    await evalv(`(() => {
      window.__ctrlToasts = [];
      const t = document.getElementById('toast');
      t.textContent = '';
      t.className = '';
      window.__ctrlRo = new MutationObserver(() => { window.__ctrlToasts.push(t.textContent); });
      window.__ctrlRo.observe(t, { childList: true, characterData: true, subtree: true });
    })()`);
    await setCtrl('agentSel', 'plan');
    await sleep(40);
    await setCtrl('agentSel', 'build');
    ckTrue('同 kind 后续请求成功给出提示',
      await waitFor(`document.getElementById('toast').textContent === '已切换到智能体 Build'`, 4000));
    ck('同 kind 覆盖后只发两次', (await api('/debug/controls')).length, 2);
    ck('失败被同 kind 后续请求吸收，不提示失败',
      await evalv(`window.__ctrlToasts.every((t) => !t.includes('切换失败'))`), true);
    ck('同 kind 最终选择 Build', await evalv(`document.getElementById('agentSel').value`), 'build');
    ckTrue('页脚同步为 Build',
      (await evalv(`document.querySelector('.pfoot-agent').textContent`)).startsWith('Build'));
    await evalv(`window.__ctrlRo.disconnect()`);

    /* 11l. 导出 / 队列 / 中断 / 新建文件夹：连点防重与按钮恢复 */
    await open(base + '/?quiet=1');
    await api('/debug/export?clear=1&delay=300');
    await typeIn('/export', 7);
    await pressEnter();
    ckTrue('连点导出用例：弹窗打开', await waitFor(`document.getElementById('dlgExport').open`, 2000));
    await evalv(`(() => {
      const b = document.getElementById('exportOk');
      const fire = () => b.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
      fire(); fire();
      window.__exportBusy = { disabled: b.disabled, text: b.textContent };
    })()`);
    ck('导出中按钮禁用', await evalv(`window.__exportBusy.disabled`), true);
    ck('导出中按钮文案', await evalv(`window.__exportBusy.text`), '导出中…');
    ckTrue('导出成功提示', await waitFor(`document.getElementById('toast').textContent.endsWith('.md')`, 3000));
    ck('连点导出只请求一次', (await api('/debug/export')).length, 1);
    ck('导出后按钮恢复', await evalv(`document.getElementById('exportOk').disabled`), false);
    ck('导出后按钮文案恢复', await evalv(`document.getElementById('exportOk').textContent`), '导出');
    ck('导出成功后关闭弹窗', await evalv(`document.getElementById('dlgExport').open`), false);

    await open(base + '/?quiet=1');
    await api('/debug/inbox?clear=1&delay=300');
    await evalv(`(() => {
      const b = document.querySelector('.inbox-item[data-inbox-id="msg_q1"] [data-inbox-op="cancel"]');
      const fire = () => b.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
      fire(); fire();
      window.__inboxBusy = b.disabled;
    })()`);
    ck('取消队列项在飞时按钮禁用', await evalv(`window.__inboxBusy`), true);
    ckTrue('取消队列项成功提示',
      await waitFor(`document.getElementById('toast').textContent === '已取消该条待发送消息'`, 3000));
    ck('连点取消队列项只请求一次', (await api('/debug/inbox')).count, 1);
    ckTrue('取消后队列剩一条', await waitFor(`document.querySelectorAll('.inbox-item').length === 1`, 3000));

    await open(base + '/?quiet=1');
    await api('/debug/interrupt?clear=1&delay=300');
    await evalv(`(() => {
      const b = document.querySelector('#interruptForm button');
      const fire = () => b.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
      fire(); fire();
    })()`);
    ckTrue('连点中断成功提示',
      await waitFor(`document.getElementById('toast').textContent.includes('已中断当前回合')`, 4000));
    ck('连点中断只请求一次', (await api('/debug/interrupt')).count, 1);

    await openDlgPage('/dlg');
    await api('/debug/dlg?reset=1');
    await api('/debug/mkdir?clear=1&delay=300');
    await evalv(`document.getElementById('btnNewOpen').click()`);
    await evalv(`document.getElementById('newBrowse').click()`);
    ckTrue('新建文件夹用例：浏览列出目录',
      await waitFor(`document.querySelectorAll('#browseList .browse-item').length >= 4`, 5000));
    await evalv(`document.getElementById('browseNewFolder').click()`);
    await evalv(`(() => {
      document.getElementById('browseNewName').value = 'dupmk';
      const b = document.getElementById('browseNewOk');
      const fire = () => b.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
      fire(); fire();
    })()`);
    ckTrue('新建文件夹成功进入新目录',
      await waitFor(`document.getElementById('browsePath').value === '/tmp/proj/dupmk'`, 5000));
    ck('连点新建文件夹只提交一次', (await api('/debug/mkdir')).count, 1);
    ck('新建文件夹提交绝对路径',
      JSON.parse(await evalv(`fetch('/debug/dlg').then((r) => r.json()).then((j) => j.mkdir[0])`)).path,
      '/tmp/proj/dupmk');

    /* 11m. 目录浏览：迟到的列表 / 建目录响应按序丢弃 */
    await openDlgPage('/dlg');
    await api('/debug/fsdelay?clear=1');
    await api('/debug/fsdelay?dir=' + encodeURIComponent('/tmp/proj/alpha') + '&ms=600');
    await evalv(`document.getElementById('btnNewOpen').click()`);
    await evalv(`document.getElementById('newBrowse').click()`);
    ckTrue('目录浏览初始列表',
      await waitFor(`document.querySelectorAll('#browseList .browse-item').length >= 4`, 5000));
    await evalv(`(() => {
      const row = [...document.querySelectorAll('#browseList .browse-item')].find((r) => r.textContent.includes('alpha'));
      row.click();
    })()`);
    await sleep(40);
    ck('进入 alpha 立即显示目标路径', await evalv(`document.getElementById('browsePath').value`), '/tmp/proj/alpha');
    await evalv(`document.getElementById('browseUp').click()`);
    ckTrue('延迟期间切回父目录',
      await waitFor(`document.getElementById('browsePath').value === '/tmp/proj' && [...document.querySelectorAll('#browseList .browse-item')].some((r) => r.textContent.includes('beta10'))`, 3000));
    await sleep(700);
    ck('迟到的旧目录响应被丢弃', await evalv(`document.getElementById('browsePath').value`), '/tmp/proj');
    ckTrue('旧响应未覆盖列表', await evalv(`(() => {
      const names = [...document.querySelectorAll('#browseList .bi-name')].map((e) => e.textContent);
      return names.includes('beta10') && !names.includes('child');
    })()`));
    await evalv(`(() => {
      const row = [...document.querySelectorAll('#browseList .browse-item')].find((r) => r.textContent.includes('beta2'));
      row.click();
    })()`);
    ckTrue('丢弃旧响应后可继续切目录',
      await waitFor(`document.getElementById('browsePath').value === '/tmp/proj/beta2'`, 3000));

    await openDlgPage('/dlg');
    await api('/debug/mkdir?clear=1&delay=400');
    await evalv(`document.getElementById('btnNewOpen').click()`);
    await evalv(`document.getElementById('newBrowse').click()`);
    ckTrue('建目录在飞用例：浏览初始列表',
      await waitFor(`document.querySelectorAll('#browseList .browse-item').length >= 4`, 5000));
    await evalv(`document.getElementById('browseNewFolder').click()`);
    await evalv(`(() => {
      document.getElementById('browseNewName').value = 'late';
      document.getElementById('browseNewOk').dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
    })()`);
    await sleep(50);
    await evalv(`document.getElementById('browseUp').click()`);
    ckTrue('建目录在飞时切到父目录',
      await waitFor(`document.getElementById('browsePath').value === '/tmp'`, 3000));
    await sleep(500);
    ck('迟到的建目录回调不再跳回新目录', await evalv(`document.getElementById('browsePath').value`), '/tmp');
    ck('建目录请求只提交一次', (await api('/debug/mkdir')).count, 1);

    /* 11n. 延迟响应跨 SPA 切会话：旧回调不得改写新页面 */
    await open(base + '/?quiet=1');
    await api('/debug/send?clear=1&delay=1200&rewrite=0&hold=1');
    await api('/debug/export?clear=1&delay=1200');
    await api('/debug/inbox?clear=1&delay=1200');
    await api('/debug/interrupt?clear=1&delay=1200');
    await api('/debug/cmd?delay=1200');
    await api('/debug/controls?clear=1&delay=1200&fail=0');
    await typeIn('切走前发送', 5);
    await pressEnter();
    await typeIn('/export', 7);
    await pressEnter();
    ckTrue('跨会话用例：导出弹窗已打开',
      await waitFor(`document.getElementById('dlgExport').open`, 2000));
    await evalv(`document.getElementById('exportOk').click()`);
    await evalv(`document.querySelector('.inbox-item[data-inbox-id="msg_q1"] [data-inbox-op="cancel"]').click()`);
    await evalv(`document.querySelector('#interruptForm button').click()`);
    await typeIn('/review 旧', '/review 旧'.length);
    await pressEnter();
    await setCtrl('agentSel', 'plan');
    await evalv(`document.querySelector('.row-link[href="/s/ses_1"]').click()`);
    ckTrue('切到目标会话完成',
      await waitFor(`location.pathname === '/s/ses_1' && document.getElementById('ocsSession') && document.getElementById('ocsSession').dataset.id === 'ses_1'`, 6000));
    await sleep(1000);
    ck('旧请求不向新页面弹提示', await evalv(`document.getElementById('toast').textContent`), '');
    ck('旧请求不改新页面地址', await evalv(`location.pathname`), '/s/ses_1');
    ck('旧请求不改新页面输入框', await evalv(`document.getElementById('input').value`), '');
    ck('旧发送请求不改新页面按钮', await evalv(`document.querySelector('.send-btn').disabled`), false);
    const staleSends = await api('/debug/sends');
    const staleExports = await api('/debug/export');
    const staleInbox = await api('/debug/inbox');
    const staleInterrupt = await api('/debug/interrupt');
    const staleCmd = await api('/debug/cmd');
    const staleCtrl = await api('/debug/controls');
    ck('旧页面延迟请求均已发出', [
      staleSends.count,
      staleExports.length,
      staleInbox.count,
      staleInterrupt.count,
      staleCmd.length,
      staleCtrl.length,
    ], [1, 1, 1, 1, 1, 1]);

    /* 11o. 列表原位刷新：迟到的失败响应被新查询丢弃 */
    await open(base + '/list');
    await api('/debug/listFail?on=1&delay=900');
    await evalv(`(() => {
      const s = document.getElementById('search');
      s.value = 'slow';
      document.querySelector('.topbar-form').requestSubmit();
    })()`);
    ckTrue('慢查询已到达片段接口',
      await waitNode(async () => (await api('/debug/partials')).some((p) => p.q === 'slow'), 3000));
    await api('/debug/listFail?on=0&delay=120');
    await evalv(`(() => {
      const s = document.getElementById('search');
      s.value = 'fast';
      document.querySelector('.topbar-form').requestSubmit();
    })()`);
    ckTrue('快查询替换左栏',
      await waitFor(`document.querySelector('aside.home-side').dataset.probe === '1'`, 3000));
    await evalv(`(() => {
      window.__listStateShown = 0;
      const el = document.getElementById('listState');
      if (el) {
        window.__lsRo = new MutationObserver(() => { if (!el.hidden) window.__listStateShown += 1; });
        window.__lsRo.observe(el, { attributes: true, attributeFilter: ['hidden'] });
      }
    })()`);
    await sleep(900);
    ck('迟到的失败响应不显示状态行', await evalv(`window.__listStateShown`), 0);
    ckTrue('状态行保持隐藏',
      await evalv(`(() => { const el = document.getElementById('listState'); return !el || el.hidden; })()`));
    ckTrue('地址保留快查询',
      await evalv(`location.search.includes('q=fast') && !location.search.includes('slow')`));
    ck('列表计数保持快查询结果', await evalv(`document.getElementById('count').textContent`), '共 1 个会话');
    await evalv(`window.__lsRo && window.__lsRo.disconnect()`);

    /* 11p. 问询轮询：wake 不打断在飞请求，完成后只补拉一轮 */
    await open(base + '/?quiet=1');
    await api('/debug/asks-delay?ms=500');
    await api('/debug/askcalls?clear=1');
    await emit('form.created', { sessionID: 'ses_test', form: { id: 'form_fixture', sessionID: 'ses_test' } });
    ckTrue('问询首轮请求已发出',
      await waitNode(async () => (await api('/debug/askcalls')).count === 1, 3000));
    await api('/debug/asks?on=1&n=1&text=' + encodeURIComponent('回拉'));
    await sleep(150);
    ck('在飞期间 wake 不并发新请求', (await api('/debug/askcalls')).count, 1);
    ckTrue('首轮完成后只补拉一轮',
      await waitNode(async () => (await api('/debug/askcalls')).count === 2, 2500));
    ckTrue('补拉结果写入卡片',
      await waitFor(`(document.querySelector('.ask-field input.custom') || {}).value === '回拉'`, 4000));
    const askCalls = await api('/debug/askcalls');
    const askGap = askCalls.times && askCalls.times.length === 2 ? askCalls.times[1] - askCalls.times[0] : -1;
    ckTrue('补拉轮次与首轮串行', askGap >= 400);
    await sleep(700);
    ck('补拉完成后不再空转发请求', (await api('/debug/askcalls')).count, 2);

    /* 11q. 问询轮询：挂起重发后旧响应按 seq 丢弃 */
    await open(base + '/?quiet=1');
    await api('/debug/asks-delay?ms=900');
    await api('/debug/askcalls?clear=1');
    await api('/debug/asks?on=1&n=1&text=' + encodeURIComponent('旧内容'));
    ckTrue('慢问询请求已到达',
      await waitNode(async () => (await api('/debug/askcalls')).count === 1, 3000));
    await evalv(`(() => {
      window.__realNow = Date.now;
      Date.now = () => window.__realNow() + 31000;
    })()`);
    await api('/debug/asks-delay?ms=0');
    await api('/debug/asks?on=1&n=1&text=' + encodeURIComponent('新内容'));
    ckTrue('问询挂起重发后新响应写入卡片',
      await waitFor(`(document.querySelector('.ask-field input.custom') || {}).value === '新内容'`, 4000));
    ck('挂起重发产生第二轮请求', (await api('/debug/askcalls')).count, 2);
    await sleep(950);
    ck('迟到的旧问询响应被丢弃',
      await evalv(`(document.querySelector('.ask-field input.custom') || {}).value`), '新内容');
    ck('旧响应到达后不再多发请求', (await api('/debug/askcalls')).count, 2);
    await evalv(`Date.now = window.__realNow`);

    /* 12. 页面无异常 */
    const errors = events.filter((e) => e.method === 'Runtime.exceptionThrown'
      || (e.method === 'Log.entryAdded' && e.params.entry.level === 'error'
        && !(String((e.params.entry || {}).url || '').endsWith('/api/session')
          && String((e.params.entry || {}).text || '').includes('400'))
        && !(String((e.params.entry || {}).url || '').endsWith('/api/event')
          && String((e.params.entry || {}).text || '').includes('500'))
        && !(String((e.params.entry || {}).url || '').includes('partial=1')
          && String((e.params.entry || {}).text || '').includes('502'))
        // 8b2 故意点一个上游已删除的会话：探测请求本身就是 404。
        && !(String((e.params.entry || {}).url || '').endsWith('/s/ses_dead')
          && String((e.params.entry || {}).text || '').includes('404'))
        // 8c 故意让分叉接口报错，验证失败提示且不离开当前会话。
        && !(String((e.params.entry || {}).url || '').endsWith('/api/session/ses_1/fork')
          && String((e.params.entry || {}).text || '').includes('500'))
        // 11k 故意让智能体切换返回 500，验证回滚与错误文案。
        && !(String((e.params.entry || {}).url || '').endsWith('/agent')
          && String((e.params.entry || {}).text || '').includes('500'))));
    ck('页面无脚本异常', errors, []);
  } finally {
    if (chrome) await chrome.close();
    server.close();
  }

  console.log('结果: ' + pass + ' 通过, ' + fail + ' 失败');
  process.exit(fail ? 1 : 0);
})().catch((err) => {
  console.error('FAIL: 测试异常 —', err && err.message);
  console.log('结果: ' + pass + ' 通过, ' + (fail + 1) + ' 失败');
  process.exit(1);
});
