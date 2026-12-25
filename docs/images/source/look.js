const app = 'http://127.0.0.1:7990';
const enc = o => encodeURIComponent(JSON.stringify(o));
const STATS = ['cpu', 'ram', 'gpu', 'temp', 'read', 'down'];
const popup = (theme, stats = STATS, room = 1000) => `${app}/api/popup/preview?scale=2&room=${room}&ui=${enc({ theme, popup_stats: stats })}`;
const widget = (w, theme = 'night', more = '') => `${app}/api/widget/preview?scale=3&theme=${theme}&widget=${enc({ metrics: ['cpu', 'temp', 'ram', 'gpu', 'down'], size: 34, ...w })}${more}`;
// A picture drawn at `scale` times its size, shown at `k` times its real one.
const pic = (src, scale, k = 1) => `<img src="${src}" onload="this.style.width=this.naturalWidth/${scale}*${k}+'px'">`;
