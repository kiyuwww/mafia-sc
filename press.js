((kind, on) => {
  const say = (word, detail) => chrome.webview.postMessage([word, detail]);
  const shown = b => b.getClientRects().length > 0;
  const words = { like: [/^like$/i, /^unlike$/i], follow: [/^follow\b/i, /^(following|unfollow)\b/i] }[kind];
  const classic = { like: '.listenEngagement .sc-button-like', follow: '.userInfoBar .sc-button-follow' }[kind];

  const fresh = () => {
    for (const f of document.querySelectorAll('iframe')) {
      try { if (f.contentWindow.location.pathname.startsWith('/n/')) return f.contentDocument; } catch { }
    }
  };
  const heart = b => {
    const d = b.querySelector('path')?.getAttribute('d') || '';
    return kind !== 'like' ? undefined : d.startsWith('M21.25 9.9375C21.25 15.8672') ? false : d.startsWith('M7.88889 3C6.40208 3') ? true : undefined;
  };
  const look = () => {
    const old = document.querySelector(classic);
    if (old && shown(old)) return { button: old, on: old.classList.contains('sc-button-selected'), made: 'old' };
    for (const b of fresh()?.querySelectorAll('main section button') || []) {
      if (b.closest('li') || !shown(b)) continue;
      const label = (b.getAttribute('aria-label') || b.innerText || '').trim();
      const state = words[1].test(label) ? true : words[0].test(label) ? false : heart(b);
      if (state !== undefined) return { button: b, on: state, made: 'new' };
    }
  };

  let ticks = 0, out = 0, presses = 0, since = 0, told = false;
  setInterval(() => {
    ticks++;
    if (document.querySelector('.header .loginButton')) { if (++out === 16) say('signed-out'); return; }
    const now = look();
    if (!now) {
      if (ticks === 100) say('missing', {
        path: location.pathname, title: document.title, framed: !!fresh(),
        buttons: [...(fresh() || document).querySelectorAll('main button, #content button')].slice(0, 30).map(b => b.getAttribute('aria-label') || b.className),
      });
      return;
    }
    if (now.on !== on) {
      since = 0;
      if (presses < 3 && ticks % 10 === 0) { presses++; say('pressed'); now.button.click(); }
      else if (presses === 3 && ticks % 30 === 0 && !told) { told = true; say('refused'); }
      return;
    }
    since ||= ticks;
    if (!presses && ticks - since === 4) say('already');
    if (presses && ticks - since === 16) say('kept', now.made);
  }, 150);
})
