// Sentio brand geometry. Everything is generated from code so every size and
// colourway stays consistent. Units are SVG user units.
//
// Idea: "I sense". The mark is an S drawn as a waveform that is broken in the
// middle by a core: the signal passes through the sensor. The core is also the
// product's live state light (calm, busy, strained, critical).

const C = {
  void: '#07070D', night: '#0F0F19', dusk: '#191928', haze: '#2A2A40', mist: '#9C9EBA',
  frost: '#F5F5FB', ink: '#0E0E18',
  ice: '#6BE4FF', iris: '#8C7BFF', orchid: '#E07BFF',
  // darker aurora for light backgrounds
  iceD: '#0FA3C9', irisD: '#5B47F0', orchidD: '#B03FE0',
  calm: '#3EE6B0', busy: '#FFD166', strained: '#FF9F43', critical: '#FF4D6D',
};

const STATES = { calm: C.calm, busy: C.busy, strained: C.strained, critical: C.critical };

const f = (n) => +n.toFixed(2);

// ------------------------------------------------------------------ wave geometry

/** Points along a vertical sine S: x = A·sin(πt), y = H·t, rotated by `tilt` degrees. */
function wavePoints(t0, t1, n, A, H, tilt = 0) {
  const r = (tilt * Math.PI) / 180, c = Math.cos(r), s = Math.sin(r);
  const pts = [];
  for (let i = 0; i <= n; i++) {
    const t = t0 + ((t1 - t0) * i) / n;
    const x = A * Math.sin(Math.PI * t), y = H * t;
    pts.push([x * c - y * s, x * s + y * c]);
  }
  return pts;
}

/** Smooth path through points (Catmull-Rom converted to cubic Béziers). */
function smooth(pts, ox = 0, oy = 0) {
  const P = (i) => pts[Math.max(0, Math.min(pts.length - 1, i))];
  let d = `M${f(pts[0][0] + ox)} ${f(pts[0][1] + oy)}`;
  for (let i = 0; i < pts.length - 1; i++) {
    const p0 = P(i - 1), p1 = P(i), p2 = P(i + 1), p3 = P(i + 2);
    const c1 = [p1[0] + (p2[0] - p0[0]) / 6, p1[1] + (p2[1] - p0[1]) / 6];
    const c2 = [p2[0] - (p3[0] - p1[0]) / 6, p2[1] - (p3[1] - p1[1]) / 6];
    d += ` C${f(c1[0] + ox)} ${f(c1[1] + oy)} ${f(c2[0] + ox)} ${f(c2[1] + oy)} ${f(p2[0] + ox)} ${f(p2[1] + oy)}`;
  }
  return d;
}

// Mark proportions, in a 512 box centred at (256, 256). The S is two stacked
// circles of radius R; each is drawn as a hook that stops short of the centre,
// leaving room for the core. The halves are 180° rotations of each other.
const MARK = { R: 104, start: -38, end: 124, stroke: 58, core: 38, tilt: 0 };

const pol = (cx, cy, r, deg) => [cx + r * Math.cos((deg * Math.PI) / 180), cy + r * Math.sin((deg * Math.PI) / 180)];

/** Arc on a circle from angle a0 counter-clockwise (screen) to a1, as path data. */
function hook(cx, cy, r, a0, a1) {
  const [x0, y0] = pol(cx, cy, r, a0);
  const [x1, y1] = pol(cx, cy, r, a1);
  // counter-clockwise on screen = decreasing angle; sweep from a0 down to a1-360
  const sweep = ((a0 - (a1 - 360)) % 360 + 360) % 360;
  return `M${f(x0)} ${f(y0)} A${f(r)} ${f(r)} 0 ${sweep > 180 ? 1 : 0} 0 ${f(x1)} ${f(y1)}`;
}

/** The two halves of the S, as path data centred at (cx, cy) with scale k. */
function markPaths(cx = 256, cy = 256, k = 1, m = MARK) {
  const r = m.R * k;
  const top = hook(cx, cy - r, r, m.start, m.end);
  const bot = hook(cx, cy + r, r, m.start + 180, m.end + 180);
  return [top, bot];
}

function auroraDefs(id, x1, y1, x2, y2, stops) {
  return `<linearGradient id="${id}" gradientUnits="userSpaceOnUse" x1="${x1}" y1="${y1}" x2="${x2}" y2="${y2}">${stops
    .map(([o, c]) => `<stop offset="${o}" stop-color="${c}"/>`)
    .join('')}</linearGradient>`;
}

const AURORA = [[0, C.ice], [0.52, C.iris], [1, C.orchid]];
const AURORA_D = [[0, C.iceD], [0.52, C.irisD], [1, C.orchidD]];

/**
 * The mark. `wave` is a colour or 'aurora' / 'auroraD'; `core` is a colour.
 * `glow` adds a soft light bloom (for dark backgrounds).
 */
function markGroup({ cx = 256, cy = 256, k = 1, wave = 'aurora', core = C.frost, glow = false, id = 'm', stroke } = {}) {
  const [a, b] = markPaths(cx, cy, k);
  const sw = (stroke || MARK.stroke) * k;
  const span = MARK.R * 2 * k;
  let defs = '';
  let paint = wave;
  if (wave === 'aurora' || wave === 'auroraD') {
    defs += auroraDefs(`${id}g`, cx - span * 0.4, cy - span, cx + span * 0.4, cy + span, wave === 'aurora' ? AURORA : AURORA_D);
    paint = `url(#${id}g)`;
  }
  let out = '';
  if (glow) {
    defs += `<filter id="${id}b" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="${f(22 * k)}"/></filter>`;
    out += `<g filter="url(#${id}b)" opacity="0.55"><path d="${a}" fill="none" stroke="${paint}" stroke-width="${f(sw)}" stroke-linecap="round"/><path d="${b}" fill="none" stroke="${paint}" stroke-width="${f(sw)}" stroke-linecap="round"/><circle cx="${cx}" cy="${cy}" r="${f(MARK.core * k * 1.3)}" fill="${core}"/></g>`;
  }
  out += `<path d="${a}" fill="none" stroke="${paint}" stroke-width="${f(sw)}" stroke-linecap="round"/>`;
  out += `<path d="${b}" fill="none" stroke="${paint}" stroke-width="${f(sw)}" stroke-linecap="round"/>`;
  out += `<circle cx="${cx}" cy="${cy}" r="${f(MARK.core * k)}" fill="${core}"/>`;
  return { defs, body: out };
}

const svg = (w, h, inner, extra = '') =>
  `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}"${extra}>${inner}</svg>`;

function markSvg(size, opts) {
  const k = size / 512;
  const g = markGroup({ cx: size / 2, cy: size / 2, k, ...opts });
  return svg(size, size, `<defs>${g.defs}</defs>${g.body}`);
}

// ------------------------------------------------------------------ wordmark
// Monoline lowercase "sentio" on an x-height of 100 (stroke centres), stroke 15.

const WM = { sw: 15, gap: 37 };

function glyphs() {
  // s: the mark's two circles, unbroken
  const r = 25;
  const [sx, sy] = pol(27, 25, r, -38);
  const [ex, ey] = pol(27, 75, r, 142);
  const s = `M${f(sx)} ${f(sy)} A${r} ${r} 0 1 0 27 50 A${r} ${r} 0 1 1 ${f(ex)} ${f(ey)}`;
  return {
    s: { d: [s], x0: 2, x1: 52 },
    e: { d: ['M4 52 H96', 'M96 52 A46 48 0 1 0 84 83'], x0: 4, x1: 96 },
    n: { d: ['M0 0 V100', 'M0 48 C0 18 18 0 44 0 C70 0 88 18 88 48 V100'], x0: 0, x1: 88 },
    t: { d: ['M18 -30 V76 Q18 100 42 100 H50', 'M0 2 H46'], x0: 0, x1: 50 },
    i: { d: ['M0 0 V100'], x0: 0, x1: 0, dot: true },
    o: { d: ['M50 2 A48 49 0 1 1 49.9 2 Z'], x0: 2, x1: 98 },
  };
}

/** Returns {body, width} for the wordmark at scale 1 (x-height 100), origin at top of x-height. */
function wordmark(color, dotColor) {
  const G = glyphs();
  let x = WM.sw / 2;
  let body = '';
  for (const ch of 'sentio') {
    const g = G[ch];
    const ox = x - g.x0;
    for (const d of g.d) body += `<path d="${d}" transform="translate(${f(ox)} 0)" fill="none" stroke="${color}" stroke-width="${WM.sw}" stroke-linecap="round" stroke-linejoin="round"/>`;
    if (g.dot) body += `<circle cx="${f(ox)}" cy="-36" r="${WM.sw * 0.82}" fill="${dotColor}"/>`;
    x = ox + g.x1 + WM.gap;
  }
  return { body, width: x - WM.gap + WM.sw / 2 };
}

function wordmarkSvg(width, color, dotColor) {
  const w = wordmark(color, dotColor);
  const top = -36 - WM.sw, bottom = 100 + WM.sw / 2 + 2; // dot top to baseline
  const vbH = bottom - top;
  const h = Math.round((width * vbH) / w.width);
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${h}" viewBox="0 ${f(top)} ${f(w.width)} ${f(vbH)}">${w.body}</svg>`;
}

/** Mark + wordmark side by side. `dark` picks colours for a dark background. */
function lockupH(width, { text, core, wave, dot }) {
  const w = wordmark(text, dot);
  const markH = 190; // in wordmark units
  const k = markH / 512;
  const g = markGroup({ cx: markH / 2, cy: 50, k, wave, core, id: 'lh' });
  const gap = 54;
  const totalW = markH + gap + w.width;
  const top = -90, H = 230;
  const h = Math.round((width * H) / totalW);
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${h}" viewBox="0 ${top} ${f(totalW)} ${H}"><defs>${g.defs}</defs>${g.body}<g transform="translate(${markH + gap} 0)">${w.body}</g></svg>`;
}

function lockupV(width, { text, core, wave, dot }) {
  const w = wordmark(text, dot);
  const markH = 300;
  const k = markH / 512;
  const W = Math.max(w.width, markH) + 40;
  const g = markGroup({ cx: W / 2, cy: -60 - markH / 2, k, wave, core, id: 'lv' });
  const top = -60 - markH - 20, H = markH + 60 + 20 + 160;
  const h = Math.round((width * H) / W);
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${h}" viewBox="0 ${top} ${f(W)} ${H}"><defs>${g.defs}</defs>${g.body}<g transform="translate(${f((W - w.width) / 2)} 0)">${w.body}</g></svg>`;
}

// ------------------------------------------------------------------ tiles

/** Superellipse (squircle) path in a box. */
function squircle(x, y, w, h, n = 5) {
  const pts = [];
  for (let i = 0; i < 144; i++) {
    const a = (i / 144) * Math.PI * 2;
    const c = Math.cos(a), s = Math.sin(a);
    pts.push([x + w / 2 + (w / 2) * Math.sign(c) * Math.abs(c) ** (2 / n), y + h / 2 + (h / 2) * Math.sign(s) * Math.abs(s) ** (2 / n)]);
  }
  return 'M' + pts.map((p) => `${f(p[0])} ${f(p[1])}`).join(' L') + ' Z';
}

function shapePath(shape, x, y, w, h) {
  if (shape === 'circle') return `M${x + w / 2} ${y} A${w / 2} ${h / 2} 0 1 1 ${x + w / 2 - 0.01} ${y} Z`;
  if (shape === 'round') {
    const r = w * 0.225;
    return `M${x + r} ${y} H${x + w - r} A${r} ${r} 0 0 1 ${x + w} ${y + r} V${y + h - r} A${r} ${r} 0 0 1 ${x + w - r} ${y + h} H${x + r} A${r} ${r} 0 0 1 ${x} ${y + h - r} V${y + r} A${r} ${r} 0 0 1 ${x + r} ${y} Z`;
  }
  return squircle(x, y, w, h);
}

/**
 * App icon tile. kind: 'night' (primary, liquid glass on violet-black),
 * 'frost' (light glass), 'aurora' (gradient tile, ink mark), 'mono' (flat, for constrained places).
 */
function tile(size, kind = 'night', shape = 'squircle', state = null) {
  const S = 1024, p = 40; // inset so drop-shadow room exists
  const d = shapePath(shape, p, p, S - 2 * p, S - 2 * p);
  const k = 0.62;
  let defs = `<clipPath id="tc"><path d="${d}"/></clipPath>`;
  let body = '';
  const core = state ? STATES[state] : null;
  if (kind === 'night' || kind === 'frost') {
    const dark = kind === 'night';
    defs += `<linearGradient id="tb" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="${dark ? '#1E1B3A' : '#FFFFFF'}"/><stop offset="1" stop-color="${dark ? '#08080F' : '#E6E6F4'}"/></linearGradient>`;
    defs += `<radialGradient id="ta" cx="0.28" cy="0.22" r="0.6"><stop offset="0" stop-color="${C.ice}" stop-opacity="${dark ? 0.34 : 0.32}"/><stop offset="1" stop-color="${C.ice}" stop-opacity="0"/></radialGradient>`;
    defs += `<radialGradient id="tb2" cx="0.8" cy="0.86" r="0.62"><stop offset="0" stop-color="${C.orchid}" stop-opacity="${dark ? 0.34 : 0.26}"/><stop offset="1" stop-color="${C.orchid}" stop-opacity="0"/></radialGradient>`;
    defs += `<radialGradient id="tc2" cx="0.55" cy="0.5" r="0.5"><stop offset="0" stop-color="${C.iris}" stop-opacity="${dark ? 0.22 : 0.12}"/><stop offset="1" stop-color="${C.iris}" stop-opacity="0"/></radialGradient>`;
    // specular sheen across the top: the liquid-glass highlight
    defs += `<linearGradient id="ts" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#FFFFFF" stop-opacity="${dark ? 0.22 : 0.9}"/><stop offset="0.42" stop-color="#FFFFFF" stop-opacity="0"/></linearGradient>`;
    defs += `<linearGradient id="tr" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#FFFFFF" stop-opacity="${dark ? 0.55 : 0.9}"/><stop offset="0.5" stop-color="#FFFFFF" stop-opacity="${dark ? 0.06 : 0.2}"/><stop offset="1" stop-color="#FFFFFF" stop-opacity="${dark ? 0.25 : 0.6}"/></linearGradient>`;
    body += `<g clip-path="url(#tc)"><rect width="${S}" height="${S}" fill="url(#tb)"/><rect width="${S}" height="${S}" fill="url(#ta)"/><rect width="${S}" height="${S}" fill="url(#tb2)"/><rect width="${S}" height="${S}" fill="url(#tc2)"/>`;
    const g = markGroup({ cx: S / 2, cy: S / 2, k: (S * k) / 512, wave: dark ? 'aurora' : 'auroraD', core: core || (dark ? C.frost : C.ink), glow: dark, id: 'tm' });
    defs += g.defs;
    body += g.body;
    body += `<path d="${shapePath(shape, p + 18, p + 14, S - 2 * p - 36, (S - 2 * p) * 0.52)}" fill="url(#ts)"/></g>`;
    body += `<path d="${d}" fill="none" stroke="url(#tr)" stroke-width="5"/>`;
  } else if (kind === 'aurora') {
    defs += auroraDefs('tg', 0, 0, S, S, AURORA);
    defs += `<linearGradient id="ts" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#FFFFFF" stop-opacity="0.35"/><stop offset="0.45" stop-color="#FFFFFF" stop-opacity="0"/></linearGradient>`;
    const g = markGroup({ cx: S / 2, cy: S / 2, k: (S * k) / 512, wave: C.ink, core: core || C.frost, id: 'tm' });
    defs += g.defs;
    body += `<g clip-path="url(#tc)"><rect width="${S}" height="${S}" fill="url(#tg)"/>${g.body}<path d="${shapePath(shape, p + 18, p + 14, S - 2 * p - 36, (S - 2 * p) * 0.5)}" fill="url(#ts)"/></g>`;
  } else {
    const g = markGroup({ cx: S / 2, cy: S / 2, k: (S * k) / 512, wave: C.frost, core: core || C.calm, id: 'tm' });
    defs += g.defs;
    body += `<path d="${d}" fill="${C.night}"/>${g.body}`;
  }
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 ${S} ${S}"><defs>${defs}</defs>${body}</svg>`;
}

/** A liquid-glass lens with the mark floating inside: hero art. */
function lens(size) {
  const S = 1024, R = 420;
  let defs = `<radialGradient id="lb" cx="0.5" cy="0.42" r="0.62"><stop offset="0" stop-color="#2A2552"/><stop offset="0.7" stop-color="#0E0D1C"/><stop offset="1" stop-color="#06060B"/></radialGradient>`;
  defs += `<radialGradient id="lr" cx="0.5" cy="0.5" r="0.5"><stop offset="0.82" stop-color="${C.iris}" stop-opacity="0"/><stop offset="0.95" stop-color="${C.ice}" stop-opacity="0.45"/><stop offset="1" stop-color="${C.orchid}" stop-opacity="0.75"/></radialGradient>`;
  defs += `<linearGradient id="lh" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#FFFFFF" stop-opacity="0.55"/><stop offset="1" stop-color="#FFFFFF" stop-opacity="0"/></linearGradient>`;
  defs += `<filter id="lsh" x="-30%" y="-30%" width="160%" height="160%"><feGaussianBlur stdDeviation="30"/></filter>`;
  const g = markGroup({ cx: S / 2, cy: S / 2 + 6, k: 0.98, wave: 'aurora', core: C.frost, glow: true, id: 'lm' });
  defs += g.defs;
  let body = `<ellipse cx="512" cy="960" rx="300" ry="28" fill="${C.iris}" opacity="0.35" filter="url(#lsh)"/>`;
  body += `<circle cx="512" cy="512" r="${R}" fill="url(#lb)"/>${g.body}`;
  body += `<circle cx="512" cy="512" r="${R}" fill="url(#lr)"/>`;
  body += `<ellipse cx="512" cy="250" rx="270" ry="120" fill="url(#lh)" opacity="0.8"/>`;
  body += `<circle cx="512" cy="512" r="${R}" fill="none" stroke="#FFFFFF" stroke-opacity="0.35" stroke-width="3"/>`;
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 ${S} ${S}"><defs>${defs}</defs>${body}</svg>`;
}

// ------------------------------------------------------------------ small sizes

/**
 * Tray icon, drawn on a 32 grid with heavier strokes so it survives 16 px.
 * The core carries the machine state.
 */
function tray(size, fg, state) {
  const [a, b] = markPaths(16, 16, 6.3 / MARK.R);
  const core = STATES[state] || fg;
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 32 32"><path d="${a}" fill="none" stroke="${fg}" stroke-width="4.3" stroke-linecap="round"/><path d="${b}" fill="none" stroke="${fg}" stroke-width="4.3" stroke-linecap="round"/><circle cx="16" cy="16" r="${state ? 4.2 : 3.4}" fill="${core}"/></svg>`;
}

function favicon(size) {
  const d = shapePath('round', 0, 0, 64, 64);
  const [a, b] = markPaths(32, 32, 12.4 / MARK.R);
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 64 64"><defs>${auroraDefs('fg', 20, 6, 44, 58, AURORA)}<linearGradient id="fb" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#1E1B3A"/><stop offset="1" stop-color="#08080F"/></linearGradient></defs><path d="${d}" fill="url(#fb)"/><path d="${a}" fill="none" stroke="url(#fg)" stroke-width="7.6" stroke-linecap="round"/><path d="${b}" fill="none" stroke="url(#fg)" stroke-width="7.6" stroke-linecap="round"/><circle cx="32" cy="32" r="5.4" fill="${C.frost}"/></svg>`;
}

module.exports = { C, STATES, AURORA, AURORA_D, MARK, wavePoints, smooth, markPaths, markGroup, markSvg, wordmark, wordmarkSvg, lockupH, lockupV, tile, lens, tray, favicon, shapePath, auroraDefs };
