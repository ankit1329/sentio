# Sentio brand

"Sentio" is Latin for *I sense*. The mark is an S drawn as two stacked circles, each opened
into a hook that stops short of the centre; the core in the middle is the product's live
state light.

## Colours

| Role | Name | Hex |
|---|---|---|
| Ground | Void · Night · Dusk · Haze | `#07070D` `#0F0F19` `#191928` `#2A2A40` |
| Text | Mist (secondary) · Frost (on dark) · Ink (on light) | `#9C9EBA` `#F5F5FB` `#0E0E18` |
| Aurora (brand light) | Ice · Iris · Orchid | `#6BE4FF` `#8C7BFF` `#E07BFF` |
| Aurora on light | deep Ice · Iris · Orchid | `#0FA3C9` `#5B47F0` `#B03FE0` |
| States (core only) | Calm · Busy · Strained · Critical | `#3EE6B0` `#FFD166` `#FF9F43` `#FF4D6D` |

Aurora never means good or bad; only the four state colours do. Type: Inter for the interface,
JetBrains Mono for numbers and code.

## Files

- `svg/`: masters. `mark-*`, `wordmark-*`, `lockup-*` (horizontal, stacked, mono), `icon-*`
  (night, frost, aurora, flat tiles in squircle, round and circle; night tiles per state),
  `icon-lens` (hero art), `tray-*` (idle and four states, dark and light taskbar), `favicon`.
- `png/`: `app-icon/`, `logo/`, `tray/` (16–48 px), `web/` (favicons, 180/192/512 touch icons).
- `ico/`: `sentio-app.ico` (16–256, small sizes use the favicon drawing), `favicon.ico`, and
  `sentio-tray-<state>-<dark|light>-taskbar.ico` (16–64) for the tray.
- `canvas/project/`: the brand canvas source.

## Regenerate

Everything is generated from `source/lib.js`:

```powershell
cd source
npm install          # sharp, png-to-ico
npm run all          # SVG masters, then PNG and ICO
npm run preview      # ../preview.png contact sheet
```

## Motion

Breathe (calm core, 4.8 s), Sense (highlight runs along both hooks per sample, 2.4 s, only
while the panel is open), Ripple (two rings in the finding's colour, three times), Heartbeat
(critical, double pulse every 1.1 s). Ease "glass" `cubic-bezier(.2,.8,.2,1)`; quick 160 ms,
settle 320 ms, glide 600 ms. All of it stops under Reduce Motion.
