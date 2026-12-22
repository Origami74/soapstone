// Runs the built napplet in headless Chrome the way the shell does: a
// `sandbox="allow-scripts"` srcdoc iframe with the shell's CSP and the shell's
// real `window.napplet` prelude, taken from a Myco checkout (MYCO_DIR). The
// runtime behind the postMessage bridge is `backend`, a function given each
// message the napplet sends.
import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { build } from '../build.mjs';

export const DOMAINS = ['cvm', 'identity', 'link', 'local', 'relay', 'resource', 'shell', 'theme', 'upload'];
const CHROME = process.env.CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function assemble() {
  const myco = process.env.MYCO_DIR;
  if (!myco) throw new Error('set MYCO_DIR to a Myco checkout: its napplet prelude is used');
  const asset = (path) => readFileSync(join(myco, 'myco-napplet-runtime/assets', path), 'utf8');
  const artifact = readFileSync(join(myco, 'myco-napplet-runtime/src/artifact.rs'), 'utf8');
  // The policy, as the runtime writes it.
  const start = artifact.indexOf('"default-src');
  const list = artifact.slice(start, artifact.indexOf('.join("; ")', start));
  const csp = list.split('\n').map((l) => /^\s*"(.*)",\s*$/.exec(l)?.[1]).filter(Boolean).join('; ');
  const domains = JSON.stringify({ domains: DOMAINS });
  const prelude = `${asset('vendor/napplet-shim-prelude.global.js')}\nNappletShimPrelude.install(${domains});\n${asset('myco-prelude.js')}\nMycoPrelude.install(${domains});\nparent.postMessage({ type: "shell.ready" }, "*");\n`;
  const body = build().replace(/^<!doctype html>\s*/i, '');
  return `<!doctype html>\n<meta http-equiv="Content-Security-Policy" content="${csp.replaceAll("'", '&#39;')}">\n<script>${prelude.replaceAll('</script', '<\\/script')}</script>\n${body}`;
}

const HOST = (srcdoc) => `<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<style>html,body{margin:0;height:100%}iframe{border:0;width:100%;height:100%}</style>
<body><script>
const frame = document.createElement('iframe');
frame.setAttribute('sandbox', 'allow-scripts');
window.deliver = (message) => {
  if (message.blobBase64 !== undefined) {
    const bytes = Uint8Array.from(atob(message.blobBase64), (c) => c.charCodeAt(0));
    message.blob = new Blob([bytes], { type: message.mime });
    delete message.blobBase64;
  }
  frame.contentWindow.postMessage(message, '*');
};
addEventListener('message', async (e) => {
  if (e.source !== frame.contentWindow) return;
  let data = e.data;
  // As the shell does: an upload's bytes cross as base64.
  if (data?.type === 'upload.upload') {
    const bytes = new Uint8Array(await data.request.data.arrayBuffer());
    data = { ...data, request: { ...data.request, data: undefined, dataBase64: btoa(String.fromCharCode(...bytes)) } };
  }
  toNode(JSON.stringify(data));
});
frame.srcdoc = ${JSON.stringify(srcdoc).replaceAll('<', '\\u003c')};
document.body.appendChild(frame);
</script>`;

export async function openNapplet(backend, { width = 390, height = 800 } = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'soapstone-napplet-'));
  writeFileSync(join(dir, 'host.html'), HOST(assemble()));
  const chrome = spawn(CHROME, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${join(dir, 'profile')}`,
    '--disable-features=IsolateSandboxedIframes', '--no-first-run', '--no-default-browser-check', '--disable-background-networking', 'about:blank'], { stdio: 'ignore' });
  const portFile = join(dir, 'profile', 'DevToolsActivePort');
  for (let i = 0; !existsSync(portFile); i++) {
    if (i > 200) throw new Error('Chrome did not start');
    await sleep(100);
  }
  await sleep(200);
  const port = readFileSync(portFile, 'utf8').split('\n')[0];
  const [target] = (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).filter((t) => t.type === 'page');
  const socket = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((r) => { socket.onopen = r; });

  let nextId = 0;
  const waiting = new Map();
  const contexts = [];
  const errors = [];
  const sent = [];
  const cdp = (method, params = {}) => new Promise((resolve, reject) => {
    const id = ++nextId;
    waiting.set(id, { resolve, reject });
    socket.send(JSON.stringify({ id, method, params }));
  });
  const deliver = (message) => cdp('Runtime.evaluate', { expression: `deliver(${JSON.stringify(message)})` });

  socket.onmessage = async ({ data }) => {
    const msg = JSON.parse(data);
    if (msg.id) {
      const p = waiting.get(msg.id);
      waiting.delete(msg.id);
      if (msg.error) p.reject(new Error(msg.error.message));
      else p.resolve(msg.result);
    } else if (msg.method === 'Runtime.executionContextCreated') contexts.push(msg.params.context);
    else if (msg.method === 'Runtime.exceptionThrown') errors.push(msg.params.exceptionDetails.exception?.description ?? msg.params.exceptionDetails.text);
    else if (msg.method === 'Log.entryAdded' && msg.params.entry.level === 'error') errors.push(msg.params.entry.text);
    else if (msg.method === 'Runtime.bindingCalled') {
      const request = JSON.parse(msg.params.payload);
      sent.push(request);
      try {
        if (request.type === 'shell.ready') await deliver({ type: 'shell.init', capabilities: { domains: DOMAINS }, services: [] });
        else await backend(request, deliver);
      } catch (error) {
        errors.push(`backend ${request.type}: ${error.stack}`);
      }
    }
  };

  await cdp('Runtime.enable');
  await cdp('Log.enable');
  await cdp('Page.enable');
  await cdp('Runtime.addBinding', { name: 'toNode' });
  await cdp('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 2, mobile: true });
  contexts.length = 0;
  await cdp('Page.navigate', { url: pathToFileURL(join(dir, 'host.html')).href });

  let child;
  for (let i = 0; !child && i < 100; i++) {
    await sleep(100);
    const { frameTree } = await cdp('Page.getFrameTree');
    const frameId = frameTree.childFrames?.[0]?.frame.id;
    child = contexts.find((c) => c.auxData?.frameId === frameId && c.auxData.isDefault);
  }
  if (!child) throw new Error('the napplet frame did not load');

  async function evaluate(expression) {
    const { result, exceptionDetails } = await cdp('Runtime.evaluate', { expression, contextId: child.id, returnByValue: true, awaitPromise: true });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  }
  async function until(expression, what = expression) {
    for (let i = 0; i < 150; i++) {
      if (await evaluate(expression)) return;
      await sleep(100);
    }
    throw new Error(`never happened: ${what}\n--- screen ---\n${await evaluate('document.body.innerText')}\n${errors.join('\n')}`);
  }
  const q = JSON.stringify;
  // Only what is on top: an open dialog covers the page.
  const scope = "(document.querySelector('dialog[open]:last-of-type') ?? document.body)";
  const sees = (text) => until(`${scope}.innerText.toLowerCase().includes(${q(text.toLowerCase())})`, `text “${text}”`);
  async function click(text, nth = 0) {
    const find = `[...${scope}.querySelectorAll('button, label')].filter((b) => !b.disabled && b.innerText.trim().toLowerCase().includes(${q(text.toLowerCase())}))[${nth}]`;
    await until(`!!${find}`, `button “${text}”`);
    await evaluate(`${find}.click()`);
  }
  const type = (selector, value) => evaluate(`(() => { const n = ${scope}.querySelector(${q(selector)}); n.value = ${q(value)}; n.dispatchEvent(new Event('input')); n.dispatchEvent(new Event('change')); })()`);
  async function escape() {
    await evaluate("document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))");
    await sleep(100);
  }
  async function screenshot(path) {
    const { data } = await cdp('Page.captureScreenshot', { format: 'png' });
    writeFileSync(path, Buffer.from(data, 'base64'));
  }
  const close = () => { socket.close(); chrome.kill(); };
  return { evaluate, until, sees, click, type, escape, screenshot, close, deliver, errors, sent };
}
