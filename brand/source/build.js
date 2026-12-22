// Writes the SVG masters to ../svg.
const fs = require('fs');
const path = require('path');
const L = require('./lib.js');
const { C } = L;

const OUT = path.resolve(__dirname, '../svg');
fs.mkdirSync(OUT, { recursive: true });

const dark = { text: C.frost, core: C.frost, wave: 'aurora', dot: C.iris };
const light = { text: C.ink, core: C.ink, wave: 'auroraD', dot: C.irisD };
const monoD = { text: C.frost, core: C.frost, wave: C.frost, dot: C.frost };
const monoL = { text: C.ink, core: C.ink, wave: C.ink, dot: C.ink };

const files = {
  'mark-aurora-on-dark.svg': L.markSvg(512, { wave: 'aurora', core: C.frost, glow: true }),
  'mark-aurora-on-light.svg': L.markSvg(512, { wave: 'auroraD', core: C.ink }),
  'mark-mono-frost.svg': L.markSvg(512, { wave: C.frost, core: C.frost }),
  'mark-mono-ink.svg': L.markSvg(512, { wave: C.ink, core: C.ink }),
  'wordmark-on-dark.svg': L.wordmarkSvg(900, C.frost, C.iris),
  'wordmark-on-light.svg': L.wordmarkSvg(900, C.ink, C.irisD),
  'wordmark-mono-ink.svg': L.wordmarkSvg(900, C.ink, C.ink),
  'lockup-horizontal-on-dark.svg': L.lockupH(1200, dark),
  'lockup-horizontal-on-light.svg': L.lockupH(1200, light),
  'lockup-horizontal-mono-frost.svg': L.lockupH(1200, monoD),
  'lockup-horizontal-mono-ink.svg': L.lockupH(1200, monoL),
  'lockup-stacked-on-dark.svg': L.lockupV(800, dark),
  'lockup-stacked-on-light.svg': L.lockupV(800, light),
  'icon-lens.svg': L.lens(1024),
  'favicon.svg': L.favicon(64),
};
for (const kind of ['night', 'frost', 'aurora', 'mono'])
  for (const shape of ['squircle', 'round', 'circle']) files[`icon-${kind}-${shape}.svg`] = L.tile(1024, kind, shape);
for (const st of ['calm', 'busy', 'strained', 'critical']) {
  files[`tray-${st}-dark-taskbar.svg`] = L.tray(32, '#FFFFFF', st);
  files[`tray-${st}-light-taskbar.svg`] = L.tray(32, C.ink, st);
  files[`icon-night-squircle-${st}.svg`] = L.tile(1024, 'night', 'squircle', st);
}
files['tray-idle-dark-taskbar.svg'] = L.tray(32, '#FFFFFF', null);
files['tray-idle-light-taskbar.svg'] = L.tray(32, C.ink, null);

for (const [n, s] of Object.entries(files)) fs.writeFileSync(path.join(OUT, n), s);
fs.copyFileSync(path.join(OUT, 'favicon.svg'), path.resolve(__dirname, '../favicon.svg'));
console.log(`${Object.keys(files).length} SVG masters written`);
