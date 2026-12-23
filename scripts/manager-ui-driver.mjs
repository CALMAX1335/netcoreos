// Drives the running NetCore OS Manager webview over the Chrome DevTools
// Protocol: adds a router, waits for reachability, signs in, checks the
// status and licence panels, switches theme, signs out and removes the router.
//
// Usage: node manager-ui-driver.mjs <cdp-ws-url> <router-port> <password> <screenshot-dir>
//
// Invoked by scripts/smoke-manager-ui.ps1.

import fs from 'node:fs';
import path from 'node:path';

const [wsUrl, routerPort, password, shotDir] = process.argv.slice(2);
if (!wsUrl || !routerPort || !password || !shotDir) {
  console.error('usage: manager-ui-driver.mjs <ws-url> <router-port> <password> <shot-dir>');
  process.exit(2);
}
fs.mkdirSync(shotDir, { recursive: true });

const ws = new WebSocket(wsUrl);
await new Promise((resolve, reject) => {
  ws.onopen = resolve;
  ws.onerror = () => reject(new Error('CDP websocket failed to open'));
});

let nextId = 1;
const pending = new Map();
ws.onmessage = (event) => {
  const msg = JSON.parse(event.data);
  if (msg.id && pending.has(msg.id)) {
    const { resolve, reject } = pending.get(msg.id);
    pending.delete(msg.id);
    if (msg.error) reject(new Error(JSON.stringify(msg.error)));
    else resolve(msg.result);
  }
};
function cdp(method, params = {}) {
  const id = nextId++;
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params }));
  });
}
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function evalValue(expression) {
  const r = await cdp('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
  if (r.exceptionDetails) {
    throw new Error('page exception: ' + (r.exceptionDetails.exception?.description || r.exceptionDetails.text));
  }
  return r.result.value;
}
async function bodyText() {
  return evalValue('document.body ? document.body.innerText : ""');
}
// innerText reflects CSS text-transform, so headings styled uppercase
// ("ADD A ROUTER", "ROUTER STATUS") arrive uppercased. Compare case-insensitively.
async function waitForText(text, timeoutMs = 90000) {
  const start = Date.now();
  const needle = text.toLowerCase();
  let body = '';
  while (Date.now() - start < timeoutMs) {
    body = await bodyText();
    if (body.toLowerCase().includes(needle)) return body;
    await sleep(400);
  }
  throw new Error(`timed out waiting for "${text}"; body was:\n${body.slice(0, 2000)}`);
}
async function clickButton(label) {
  const ok = await evalValue(`(() => {
    const b = Array.from(document.querySelectorAll('button')).find((x) => x.textContent.trim() === ${JSON.stringify(label)});
    if (!b) return false;
    b.click();
    return true;
  })()`);
  if (!ok) throw new Error(`button not found: ${label}`);
}
async function setInputByPlaceholder(placeholder, value) {
  const ok = await evalValue(`(() => {
    const el = Array.from(document.querySelectorAll('input')).find((x) => x.placeholder === ${JSON.stringify(placeholder)});
    if (!el) return false;
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
    setter.call(el, ${JSON.stringify(value)});
    el.dispatchEvent(new Event('input', { bubbles: true }));
    return true;
  })()`);
  if (!ok) throw new Error(`input not found by placeholder: ${placeholder}`);
}
async function setInputBySelector(selector, value) {
  const ok = await evalValue(`(() => {
    const el = document.querySelector(${JSON.stringify(selector)});
    if (!el) return false;
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
    setter.call(el, ${JSON.stringify(value)});
    el.dispatchEvent(new Event('input', { bubbles: true }));
    return true;
  })()`);
  if (!ok) throw new Error(`input not found: ${selector}`);
}
async function shot(name) {
  const r = await cdp('Page.captureScreenshot', { format: 'png' });
  const file = path.join(shotDir, name);
  fs.writeFileSync(file, Buffer.from(r.data, 'base64'));
  return file;
}
function assertIncludes(body, needles, step) {
  const haystack = body.toLowerCase();
  for (const needle of needles) {
    if (!haystack.includes(needle.toLowerCase())) throw new Error(`${step}: missing "${needle}"\nbody:\n${body.slice(0, 1500)}`);
  }
}

try {
  await cdp('Runtime.enable');
  for (let i = 0; i < 120; i++) {
    const href = await evalValue('location.href');
    if (href && href !== 'about:blank') break;
    await sleep(500);
  }
  const page = await evalValue('JSON.stringify({ href: location.href, title: document.title })');
  console.log('page              ', page);

  const empty = await waitForText('No routers yet');
  console.log('empty state       ', empty.split('\n').filter(Boolean).slice(0, 3).join(' / '));
  await shot('01-empty.png');

  await clickButton('Add the first router');
  await waitForText('Add a router');
  await setInputByPlaceholder('Head office', 'Lab router');
  await setInputByPlaceholder('http://192.168.10.1', `http://127.0.0.1:${routerPort}`);
  await clickButton('Add router');
  // "Sign in" also appears in the empty-state blurb, so wait for the probe badge first.
  const signin = await waitForText('health ok');
  assertIncludes(signin, ['Lab router', `http://127.0.0.1:${routerPort}`, 'reachable', 'health ok'], 'router detail');
  console.log('router added      reachable, health ok, sign-in form shown');
  await shot('02-signin.png');

  await setInputBySelector('input[autocomplete="username"]', 'admin');
  await setInputBySelector('input[type="password"]', password);
  await clickButton('Sign in');
  const status = await waitForText('Router status');
  const expected = [
    'Signed in as admin (business owner)',
    'adapter mock',
    'community',
    'commercial valid',
    'signature not required',
    '5 enabled',
    'Customers',
    'Licence',
  ];
  // The status/labels render with CSS text-transform in places; the licence
  // chips are lowercase strings straight from the API.
  assertIncludes(status, expected, 'status panel');
  console.log('signed in         status, counts and licence panels rendered');
  await shot('03-status.png');

  // The theme is persisted in localStorage, so a prior run may have left it
  // dark. Normalise to light, then verify the switch to dark.
  let theme = await evalValue('document.documentElement.dataset.theme');
  if (theme !== 'light') {
    await clickButton('Light theme');
    await sleep(600);
    theme = await evalValue('document.documentElement.dataset.theme');
    if (theme !== 'light') throw new Error('light theme was not applied: ' + theme);
  }
  await clickButton('Dark theme');
  await sleep(600);
  theme = await evalValue('document.documentElement.dataset.theme');
  if (theme !== 'dark') throw new Error('dark theme was not applied: ' + theme);
  console.log('theme             ', theme);
  await shot('04-status-dark.png');

  await clickButton('Sign out');
  const afterLogout = await waitForText('Sign in');
  if (afterLogout.toLowerCase().includes('router status')) throw new Error('status panel still visible after sign-out');
  console.log('signed out        sign-in form returned');

  await clickButton('Remove');
  await waitForText('Cancel');
  await clickButton('Remove');
  const afterRemove = await waitForText('No routers yet');
  if (afterRemove.includes('Lab router')) throw new Error('router still listed after removal');
  console.log('router removed    empty state returned');

  console.log('UI E2E: all checks passed');
  ws.close();
  process.exit(0);
} catch (err) {
  console.error('UI E2E FAILED:', err.message);
  try {
    await shot('99-failure.png');
  } catch {}
  ws.close();
  process.exit(1);
}
