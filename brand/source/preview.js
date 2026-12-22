// Renders a contact sheet of the main assets to ../preview.png for a quick look.
const sharp = require('sharp');
const L = require('./lib.js');
const { C } = L;

const embed = (svgStr, x, y, w, h) =>
  `<image x="${x}" y="${y}" width="${w}" height="${h}" href="data:image/svg+xml;base64,${Buffer.from(svgStr).toString('base64')}"/>`;

const W = 1800, H = 1250;
let s = `<svg xmlns="http://www.w3.org/2000/svg" width="${W}" height="${H}"><rect width="${W}" height="${H}" fill="${C.void}"/><rect x="0" y="620" width="${W}" height="630" fill="${C.frost}"/>`;
s += embed(L.tile(1024, 'night', 'squircle'), 30, 30, 300, 300);
s += embed(L.tile(1024, 'aurora', 'squircle'), 350, 30, 300, 300);
s += embed(L.lens(1024), 670, 30, 300, 300);
s += embed(L.markSvg(512, { wave: 'aurora', core: C.frost, glow: true }), 990, 30, 300, 300);
s += embed(L.lockupH(780, { text: C.frost, core: C.frost, wave: 'aurora', dot: C.iris }), 30, 380, 780, 220);
const st = ['calm', 'busy', 'strained', 'critical'];
st.forEach((k, i) => {
  s += embed(L.tray(32, '#FFFFFF', k), 1330 + i * 110, 60, 64, 64);
  s += embed(L.tray(16, '#FFFFFF', k), 1350 + i * 110, 150, 16, 16);
  s += embed(L.tray(24, '#FFFFFF', k), 1346 + i * 110, 190, 24, 24);
});
s += embed(L.favicon(64), 1330, 260, 64, 64);
s += embed(L.favicon(16), 1420, 280, 16, 16);
s += embed(L.wordmarkSvg(700, C.frost, C.iris), 900, 440, 700, 180);

s += embed(L.tile(1024, 'frost', 'squircle'), 30, 650, 300, 300);
s += embed(L.markSvg(512, { wave: 'auroraD', core: C.ink }), 350, 650, 300, 300);
s += embed(L.lockupH(780, { text: C.ink, core: C.ink, wave: 'auroraD', dot: C.irisD }), 700, 680, 780, 220);
s += embed(L.lockupV(300, { text: C.ink, core: C.ink, wave: 'auroraD', dot: C.irisD }), 1480, 650, 300, 300);
st.forEach((k, i) => {
  s += embed(L.tray(32, C.ink, k), 40 + i * 110, 1010, 64, 64);
  s += embed(L.tray(16, C.ink, k), 60 + i * 110, 1100, 16, 16);
});
s += embed(L.wordmarkSvg(600, C.ink, C.irisD), 600, 1000, 600, 160);
s += `</svg>`;
sharp(Buffer.from(s), { density: 96 }).png().toFile(require('path').resolve(__dirname, '../preview.png')).then(() => console.log('ok'));
