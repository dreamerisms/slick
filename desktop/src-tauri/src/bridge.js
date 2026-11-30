/* The desktop side of window.SlickNative: same methods the Android shell exposes, so the scene pages run unchanged.
   Calls into Rust are async, so audio is polled into a local peak-hold and read() stays synchronous like on the phone. */
(() => {
  if (window.SlickNative) return;
  const inv = (c, a) => window.__TAURI_INTERNALS__.invoke(c, a || {});
  let pk = [0, 0, 0], seq = 0, fresh = false, lastN = -1, hz = 0, route = 'off';
  let media = '{"access":false}', devs = { list: [], out: '', in: '' };

  /* audio: pull the engine's peaks as fast as the bridge allows and keep the loudest until the page reads */
  async function poll() {
    try {
      const r = String(await inv('audio_read')).split(',');
      const n = +r[0];
      if (n !== lastN) { lastN = n; for (let i = 0; i < 3; i++) pk[i] = Math.max(pk[i], +r[i + 1] || 0); fresh = true; }
      hz = +r[4] || 0; route = r[5] || 'off';
    } catch (e) {}
    setTimeout(poll, 3);
  }
  async function pollMedia() { try { media = String(await inv('media_json')); } catch (e) {} setTimeout(pollMedia, 1000); }
  async function pollDevs() { try { devs = JSON.parse(await inv('audio_devices')); } catch (e) {} setTimeout(pollDevs, 4000); }
  const boot = () => { poll(); pollMedia(); pollDevs(); };
  if (window.__TAURI_INTERNALS__) boot(); else addEventListener('DOMContentLoaded', boot);

  const status = (r, state, msg) => { try { window.__slickStatus && window.__slickStatus(r, state, msg); } catch (e) {} };
  window.SlickNative = {
    desktop: true,
    read() {
      if (fresh) { seq++; fresh = false; }
      const s = seq + ',' + pk[0] + ',' + pk[1] + ',' + pk[2] + ',' + hz + ',' + route;
      pk = [0, 0, 0];
      return s;
    },
    /* 'vis' = everything playing on the default output, 'cap' = default input, 'dev:out:<name>' / 'dev:in:<name>' = a chosen device */
    start(target) {
      const isIn = target === 'cap' || String(target).startsWith('dev:in:');
      const r = isIn ? 'cap' : 'vis';
      inv('audio_start', { target: String(target) })
        .then(msg => { route = isIn ? 'capture' : 'phone'; status(r, 'running', String(msg)); inv('audio_devices').then(d => { try { devs = JSON.parse(d); } catch (e) {} }); })
        .catch(e => status(r, 'error', String(e)));
    },
    stop() { inv('audio_stop').catch(() => {}); route = 'off'; },
    devices() { return JSON.stringify(devs.list || []); },
    device(kind) { return (kind === 'in' ? devs.in : devs.out) || ''; },
    media() { return media; },
    mediaCmd(c) { inv('media_cmd', { cmd: String(c) }).catch(() => {}); },
    openMediaAccess() {},
    startSignals() {}, stopSignals() {}, readSignals() { return '[]'; },
  };

  /* no gyro on a desktop: scenes start in Beat mode until the user picks otherwise */
  try {
    for (const k of ['slick01', 'hyper01', 'signal01', 'glyph01', 'trace01', 'vector01', 'velvet01'])
      if (!localStorage.getItem(k)) localStorage.setItem(k, JSON.stringify({ mdrive: 'beat' }));
  } catch (e) {}

  /* keyboard: F11 or F fullscreen, Esc leaves it, H hides the HUD, arrows step through scenes, double-click toggles fullscreen */
  const fs = on => inv('toggle_fullscreen', on === undefined ? {} : { on }).catch(() => {});
  addEventListener('keydown', e => {
    const t = e.target, typing = t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA');
    if (typing) return;
    const k = e.key.toLowerCase();
    if (e.key === 'F11' || k === 'f') { e.preventDefault(); fs(); }
    else if (e.key === 'Escape') fs(false);
    else if (k === 'h') { const h = document.getElementById('hud'); if (h) h.hidden = !h.hidden; }
    else if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
      const b = [...document.querySelectorAll('#scn button[data-scn]')], i = b.findIndex(x => x.getAttribute('aria-current') === 'true');
      if (b.length && i >= 0) b[(i + (e.key === 'ArrowRight' ? 1 : b.length - 1)) % b.length].click();
    }
  });
  addEventListener('dblclick', e => { if (e.target && e.target.tagName === 'CANVAS') fs(); });
})();
