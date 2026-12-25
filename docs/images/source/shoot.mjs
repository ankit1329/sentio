// Takes the pictures in docs/images. Needs Node 22+, Edge, and the sample machine running:
//   cargo test showcase -- --ignored        (see src/showcase.rs)
//   node docs/images/source/shoot.mjs [name ...]
import { spawn } from 'node:child_process';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, dirname } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const page = name => pathToFileURL(join(here, name)).href;
const app = 'http://127.0.0.1:7990';
// name: [address, width, height, scale]
const shots = {
  dashboard: [`${app}/`, 1360, 900, 1.5],
  settings: [`${app}/settings`, 1360, 900, 1.5],
  hero: [page('hero.html'), 1600, 960, 1.25],
  widgets: [page('widgets.html'), 1400, 640, 1.5],
  themes: [page('themes.html'), 1600, 700, 1.25],
  social: [page('social.html'), 1280, 640, 1],
};
const wanted = process.argv.slice(2);
const edge = process.env.EDGE ?? 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe';
const profile = mkdtempSync(join(tmpdir(), 'shoot-'));
const browser = spawn(edge, ['--headless=new', '--remote-debugging-port=9333', `--user-data-dir=${profile}`, '--no-first-run', '--allow-file-access-from-files', 'about:blank'], { stdio: 'ignore' });
const sleep = ms => new Promise(r => setTimeout(r, ms));
let target;
for (let i = 0; i < 80 && !target; i++) {
  await sleep(250);
  target = await fetch('http://127.0.0.1:9333/json').then(r => r.json()).then(l => l.find(t => t.type === 'page')).catch(() => null);
}
const ws = new WebSocket(target.webSocketDebuggerUrl);
await new Promise(r => (ws.onopen = r));
let id = 0;
const waiting = new Map();
ws.onmessage = m => { const d = JSON.parse(m.data); waiting.get(d.id)?.(d.result ?? d.error); waiting.delete(d.id); };
const send = (method, params = {}) => new Promise(r => { waiting.set(++id, r); ws.send(JSON.stringify({ id, method, params })); });
await send('Page.enable');
for (const [name, [url, width, height, deviceScaleFactor]] of Object.entries(shots)) {
  if (wanted.length && !wanted.includes(name)) continue;
  await send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor, mobile: false });
  await send('Page.navigate', { url });
  await send('Emulation.setScrollbarsHidden', { hidden: true });
  // the live pages connect and collect a little history first
  await sleep(url.startsWith(app) ? 40000 : 1500);
  await send('Runtime.evaluate', { awaitPromise: true, expression: 'Promise.all([document.fonts.ready, ...[...document.images].map(i => i.decode().catch(() => 0))])' });
  const { data } = await send('Page.captureScreenshot', { format: 'png' });
  writeFileSync(join(here, '..', `${name}.png`), Buffer.from(data, 'base64'));
  console.log(name, Math.round(data.length * 0.75 / 1024), 'KB');
}
await send('Browser.close');
await sleep(800);
if (browser.exitCode === null) browser.kill();
try { rmSync(profile, { recursive: true, force: true }); } catch {}
process.exit(0);
