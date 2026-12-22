// Rasterises the masters: PNGs for every use, and multi-size ICOs for Windows.
const fs = require('fs');
const path = require('path');
const sharp = require('sharp');
const _p = require('png-to-ico');
const pngToIco = _p.default || _p;
const L = require('./lib.js');
const { C } = L;

const OUT = path.resolve(__dirname, '..');
for (const d of ['png/app-icon', 'png/logo', 'png/tray', 'png/web', 'ico']) fs.mkdirSync(path.join(OUT, d), { recursive: true });

const buf = (svg, size) => sharp(Buffer.from(svg), { density: 384 }).resize(size, size, { fit: 'contain', background: { r: 0, g: 0, b: 0, alpha: 0 } }).png().toBuffer();
const file = async (svg, size, rel) => fs.writeFileSync(path.join(OUT, rel), await buf(svg, size));
const fileW = async (svg, width, rel) => fs.writeFileSync(path.join(OUT, rel), await sharp(Buffer.from(svg), { density: 384 }).resize({ width }).png().toBuffer());
const ico = async (svgFor, sizes, rel) => fs.writeFileSync(path.join(OUT, rel), await pngToIco(await Promise.all(sizes.map((s) => buf(svgFor(s), s)))));

(async () => {
  const jobs = [];
  for (const kind of ['night', 'frost', 'aurora', 'mono'])
    for (const shape of ['squircle', 'round', 'circle'])
      for (const s of kind === 'night' ? [16, 24, 32, 48, 64, 128, 256, 512, 1024] : [128, 256, 512, 1024])
        jobs.push(file(L.tile(1024, kind, shape), s, `png/app-icon/sentio-${kind}-${shape}-${s}.png`));
  for (const s of [512, 1024, 2048]) jobs.push(file(L.lens(1024), s, `png/app-icon/sentio-lens-${s}.png`));

  const dark = { text: C.frost, core: C.frost, wave: 'aurora', dot: C.iris };
  const light = { text: C.ink, core: C.ink, wave: 'auroraD', dot: C.irisD };
  for (const w of [600, 1200, 2400]) {
    jobs.push(fileW(L.lockupH(1200, dark), w, `png/logo/sentio-lockup-horizontal-on-dark-${w}.png`));
    jobs.push(fileW(L.lockupH(1200, light), w, `png/logo/sentio-lockup-horizontal-on-light-${w}.png`));
    jobs.push(fileW(L.wordmarkSvg(900, C.frost, C.iris), w, `png/logo/sentio-wordmark-on-dark-${w}.png`));
    jobs.push(fileW(L.wordmarkSvg(900, C.ink, C.irisD), w, `png/logo/sentio-wordmark-on-light-${w}.png`));
  }
  for (const s of [256, 512, 1024]) {
    jobs.push(file(L.markSvg(512, { wave: 'aurora', core: C.frost, glow: true }), s, `png/logo/sentio-mark-on-dark-${s}.png`));
    jobs.push(file(L.markSvg(512, { wave: 'auroraD', core: C.ink }), s, `png/logo/sentio-mark-on-light-${s}.png`));
  }
  for (const st of ['idle', 'calm', 'busy', 'strained', 'critical'])
    for (const [tb, fg] of [['dark', '#FFFFFF'], ['light', C.ink]]) {
      const state = st === 'idle' ? null : st;
      for (const s of [16, 20, 24, 32, 48]) jobs.push(file(L.tray(32, fg, state), s, `png/tray/sentio-tray-${st}-${tb}-taskbar-${s}.png`));
      jobs.push(ico(() => L.tray(32, fg, state), [16, 20, 24, 32, 40, 48, 64], `ico/sentio-tray-${st}-${tb}-taskbar.ico`));
    }
  for (const s of [16, 32, 48, 180, 192, 512]) jobs.push(file(s <= 48 ? L.favicon(64) : L.tile(1024, 'night', 'round'), s, `png/web/sentio-web-${s}.png`));
  // App icon: small sizes use the favicon drawing, which is tuned to stay legible.
  jobs.push(ico((s) => (s <= 32 ? L.favicon(64) : L.tile(1024, 'night', 'squircle')), [16, 20, 24, 32, 40, 48, 64, 128, 256], 'ico/sentio-app.ico'));
  jobs.push(ico(() => L.favicon(64), [16, 32, 48], 'ico/favicon.ico'));
  await Promise.all(jobs);
  console.log(`${jobs.length} raster files written`);
})();
