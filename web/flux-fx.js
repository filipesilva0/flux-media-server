/*
 * flux-fx.js - motion and small shared menus for the Flux web UI.
 *
 *  - FluxFx.intro(done)      the Flux logo animation before Who's watching
 *  - FluxFx.wall(posters)    the endless, slowly flowing rows of posters behind it
 *  - FluxFx.cut(href, name)  a clapperboard snaps shut, then the next page opens
 *                            by lifting it away (the "cut" after signing in)
 *  - FluxFx.theme(v)         dark or light, kept for every page
 *  - FluxFx.shortcuts()      the keyboard shortcuts sheet
 *  - the account menu sits right below the avatar, wherever the avatar is
 *  - right-click (or press and hold) a poster for Play, Shuffle, Mark watched,
 *    Media info, Download and Refresh metadata
 *
 * Everything here respects "reduce motion" in the system settings.
 *
 * SPDX-License-Identifier: AGPL-3.0-only
 */
(function () {
  'use strict';
  var D = document, H = D.documentElement;
  var calm = false;
  try { calm = window.matchMedia('(prefers-reduced-motion: reduce)').matches; } catch (e) { }

  // ---------- theme (applied before anything is drawn) ----------
  function getTheme() { try { return localStorage.getItem('flux-theme') === 'light' ? 'light' : 'dark'; } catch (e) { return 'dark'; } }
  function theme(v) {
    if (v) { try { localStorage.setItem('flux-theme', v); } catch (e) { } }
    H.classList.toggle('flight', (v || getTheme()) === 'light');
    return v || getTheme();
  }
  theme();

  function el(tag, cls, html) {
    var e = D.createElement(tag);
    if (cls) e.className = cls;
    if (html != null) e.innerHTML = html;
    return e;
  }
  function esc(s) { return String(s == null ? '' : s).replace(/[&<>"']/g, function (c) { return { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]; }); }
  function onBody(fn) { if (D.body) fn(); else D.addEventListener('DOMContentLoaded', fn); }

  var CSS = [
    // intro
    '.fx-intro{position:fixed;inset:0;z-index:9998;background:#0E0F11;display:flex;align-items:center;justify-content:center;cursor:pointer;transition:opacity .45s ease,transform .45s ease}',
    '.fx-intro.fx-out{opacity:0;transform:scale(1.04);pointer-events:none}',
    '.fx-lock{display:flex;align-items:center}',
    '.fx-stage{position:relative;width:min(34vmin,260px);aspect-ratio:1;flex:none}',
    '.fx-stage>*{position:absolute;box-sizing:border-box}',
    '.fx-ba{background:#F5A524;animation:fxBa 2.6s cubic-bezier(.5,0,.2,1) both}',
    '.fx-bb{background:#8A5A16;animation:fxBb 2.6s cubic-bezier(.5,0,.2,1) both}',
    '.fx-gl{border-radius:8.6%/26.8%;background:rgba(242,242,242,.14);border:1px solid rgba(242,242,242,.32);backdrop-filter:blur(14px);-webkit-backdrop-filter:blur(14px);box-shadow:0 20px 50px rgba(0,0,0,.35);animation:fxGl 2.6s cubic-bezier(.5,0,.2,1) both}',
    '.fx-pl{left:44.5%;top:25.5%;width:15%;height:19%;animation:fxPl 2.6s cubic-bezier(.3,1.6,.5,1) both}',
    '.fx-pl svg{width:100%;height:100%;display:block}',
    '.fx-wd{font:800 min(17vmin,132px)/1 Inter,system-ui,sans-serif;letter-spacing:-.04em;color:#F2F2F2;overflow:hidden;white-space:nowrap;max-width:0;opacity:0;animation:fxWd 2.6s cubic-bezier(.2,.8,.2,1) both}',
    '.fx-tag{position:absolute;left:0;right:0;bottom:12%;text-align:center;font:400 15px Inter,system-ui,sans-serif;color:#9A9DA3;letter-spacing:.02em;opacity:0;animation:fxTag 2.6s ease both}',
    '@keyframes fxBa{0%{left:-60%;top:58%;width:52%;height:52%;border-radius:58% 42% 51% 49%/46% 55% 45% 54%;transform:rotate(-30deg) scale(.4)}' +
      '24%{left:2%;top:30%;width:50%;height:50%;border-radius:42% 58% 63% 37%/55% 38% 62% 45%;transform:rotate(10deg) scale(1)}' +
      '40%{left:6%;top:34%;width:46%;height:46%;border-radius:55% 45% 40% 60%/40% 60% 40% 60%;transform:rotate(-8deg) scale(1)}' +
      '58%,100%{left:20.3%;top:53.9%;width:59.4%;height:11.7%;border-radius:999px;transform:none}}',
    '@keyframes fxBb{0%{left:120%;top:10%;width:40%;height:40%;border-radius:50% 50% 44% 56%/58% 42% 58% 42%;transform:rotate(40deg) scale(.4)}' +
      '24%{left:58%;top:48%;width:38%;height:38%;border-radius:38% 62% 52% 48%/48% 42% 58% 52%;transform:rotate(-12deg) scale(1)}' +
      '40%{left:54%;top:50%;width:40%;height:40%;border-radius:60% 40% 55% 45%/45% 60% 40% 55%;transform:rotate(6deg) scale(1)}' +
      '60%,100%{left:20.3%;top:68.75%;width:59.4%;height:11.7%;border-radius:999px;transform:none}}',
    '@keyframes fxGl{0%{left:30%;top:-50%;width:62%;height:34%;opacity:0;transform:rotate(-24deg)}' +
      '22%{left:16%;top:30%;width:64%;height:36%;opacity:1;transform:rotate(-12deg)}' +
      '40%{left:18%;top:22%;width:62%;height:34%;transform:rotate(-4deg);background:rgba(242,242,242,.14)}' +
      '54%{left:20.3%;top:18.75%;width:59.4%;height:32%;transform:none;background:rgba(242,242,242,.2)}' +
      '64%,100%{left:20.3%;top:18.75%;width:59.4%;height:32%;transform:none;background:#F2F2F2;border-color:#F2F2F2;box-shadow:none}}',
    '@keyframes fxPl{0%,60%{transform:scale(0);opacity:0}70%,100%{transform:scale(1);opacity:1}}',
    '@keyframes fxWd{0%,68%{max-width:0;opacity:0;margin-left:0}84%,100%{max-width:4.2em;opacity:1;margin-left:.18em}}',
    '@keyframes fxTag{0%,78%{opacity:0;transform:translateY(8px)}92%,100%{opacity:1;transform:none}}',
    // poster wall
    '.fx-wallbox{position:fixed;inset:0;z-index:0;overflow:hidden;background:#0E0F11;pointer-events:none}',
    '.fx-wall{position:absolute;left:50%;top:50%;width:200vmax;transform:translate(-50%,-50%) rotate(-12deg);display:flex;flex-direction:column;gap:22px}',
    '.fx-row{display:flex;gap:22px;width:max-content;animation:fxFlow var(--d,80s) linear infinite;will-change:transform}',
    '.fx-row.fx-rev{animation-direction:reverse}',
    '.fx-t{width:176px;height:264px;border-radius:24px;flex:none;background:#1A1C20 center/cover no-repeat;box-shadow:0 10px 30px rgba(0,0,0,.35)}',
    '@keyframes fxFlow{from{transform:translateX(0)}to{transform:translateX(-50%)}}',
    '.fx-shade{position:absolute;inset:0;background:radial-gradient(ellipse 70% 60% at 50% 62%,rgba(14,15,17,.86),rgba(14,15,17,.45) 70%),linear-gradient(180deg,rgba(14,15,17,.35),rgba(14,15,17,0) 30%,rgba(14,15,17,.92) 92%);transition:background .45s}',
    'html.fx-dim .fx-shade{background:rgba(14,15,17,.84)}',
    // clapperboard
    '.fx-clap{position:fixed;inset:0;z-index:9999;pointer-events:all;display:flex;flex-direction:column;transform:translateY(105%);font-family:Inter,system-ui,sans-serif}',
    '.fx-clap.fx-in{transform:none;transition:transform .34s cubic-bezier(.2,.9,.25,1)}',
    '.fx-clap.fx-shut{transform:none}',
    '.fx-clap.fx-lift{transform:translateY(-105%);transition:transform .5s cubic-bezier(.6,0,.3,1)}',
    '.fx-clap.fx-bang{animation:fxBang .22s ease}',
    '@keyframes fxBang{0%{transform:none}30%{transform:translate(0,6px) rotate(.4deg)}60%{transform:translate(0,-3px) rotate(-.2deg)}100%{transform:none}}',
    '.fx-sticks{position:relative;height:22vh;flex:none}',
    '.fx-st{position:absolute;left:0;right:0;height:50%;background:repeating-linear-gradient(115deg,#F2F2F2 0 7vh,#0E0F11 7vh 14vh);border:3px solid #0E0F11;box-sizing:border-box}',
    '.fx-st.fx-up{top:0;transform-origin:0 100%;transform:rotate(-14deg);background:repeating-linear-gradient(65deg,#F5A524 0 7vh,#0E0F11 7vh 14vh)}',
    '.fx-clap.fx-shut .fx-st.fx-up,.fx-clap.fx-closed .fx-st.fx-up{transform:none;transition:transform .16s cubic-bezier(.7,0,1,1)}',
    '.fx-clap.fx-lift .fx-st.fx-up{transform:rotate(-8deg);transition:transform .2s ease-out}',
    '.fx-st.fx-dn{bottom:0}',
    '.fx-board{flex:1;background:#16181B;border:3px solid #0E0F11;border-top:0;display:grid;grid-template-rows:auto 1fr auto;padding:4vh 6vw;gap:3vh;color:#E8E6E1}',
    '.fx-board .fx-b1{display:flex;align-items:center;gap:2vw;font-weight:800;font-size:min(11vh,9vw);letter-spacing:-.03em;line-height:1}',
    '.fx-board .fx-b1 svg{height:.9em;width:.9em}',
    '.fx-board .fx-grid{display:grid;grid-template-columns:repeat(3,1fr);border-top:2px solid #3a3d44;border-bottom:2px solid #3a3d44}',
    '.fx-board .fx-grid div{padding:2.4vh 1.6vw;border-left:2px solid #3a3d44;font-size:min(5.5vh,4vw);font-weight:600}',
    '.fx-board .fx-grid div:first-child{border-left:0}',
    '.fx-board small{display:block;font-size:min(1.9vh,12px);font-weight:600;letter-spacing:.16em;color:#9A9DA3;text-transform:uppercase;margin-bottom:1.2vh}',
    '.fx-board .fx-b3{display:flex;justify-content:space-between;font-size:min(2.2vh,16px);color:#9A9DA3;letter-spacing:.06em}',
    // account menu: right below the avatar, opening out of it
    '.ddm.fxdd{position:fixed;width:280px;padding:6px;border-radius:16px;transform-origin:top right;animation:fxDd .18s cubic-bezier(.2,.8,.2,1) both}',
    '@keyframes fxDd{from{opacity:0;transform:translateY(-6px) scale(.96)}to{opacity:1;transform:none}}',
    '.ddm.fxdd .mi{gap:14px;min-height:44px;border-radius:10px;padding:0 12px;transition:background .1s}',
    '.ddm.fxdd .mi:hover,.ddm.fxdd .mi:focus-visible,.ddm.fxdd .msub.open>.mi{background:var(--lb24272C,#24272C);outline:none}',
    '.ddm.fxdd .mi>svg.mic{width:20px;height:20px;flex:none;fill:none;stroke:var(--lfC9CBD0,#C9CBD0);stroke-width:1.6;stroke-linecap:round;stroke-linejoin:round}',
    '.ddm.fxdd .mi small{font-size:12px}',
    '.ddm.fxdd .mi .chev{width:16px;height:16px;margin-left:auto;fill:none;stroke:var(--lf9A9DA3,#9A9DA3);stroke-width:1.8;stroke-linecap:round;stroke-linejoin:round}',
    '.ddm.fxdd .mi small+.chev{margin-left:6px}',
    '.ddm.fxdd .dds{height:1px;background:var(--ld24272C,#24272C);margin:6px 8px}',
    '.ddm.fxdd .msub{position:relative}',
    '.ddm.fxdd .fly{display:none;position:absolute;right:calc(100% + 6px);top:-6px;width:190px;background:var(--lb1A1C20,#1A1C20);border:1px solid var(--ld242-242-242-p07,rgba(242,242,242,.07));border-radius:14px;padding:6px;box-shadow:0 18px 40px rgba(0,0,0,.45);animation:fxFly .16s ease both}',
    '.ddm.fxdd .msub.open .fly,.ddm.fxdd .msub:hover .fly{display:block}',
    '@keyframes fxFly{from{opacity:0;transform:translateX(6px)}to{opacity:1;transform:none}}',
    '.ddm.fxdd .fly .mi .fx-ok{width:16px;height:16px;margin-left:auto;fill:none;stroke:#F5A524;stroke-width:2.2;stroke-linecap:round;stroke-linejoin:round}',
    '.ddm.fxdd .mi .kb{margin-left:auto;font:600 11px Inter,sans-serif;color:var(--lf9A9DA3,#9A9DA3);border:1px solid var(--ld2C3036,#2C3036);border-radius:6px;padding:2px 6px}',
    // sheets (shortcuts, media info) and the poster menu
    '.fx-veil{position:fixed;inset:0;z-index:9000;background:rgba(14,15,17,.6);backdrop-filter:blur(8px);-webkit-backdrop-filter:blur(8px);display:flex;align-items:center;justify-content:center;animation:fxFade .18s ease both;font-family:Inter,system-ui,sans-serif}',
    '@keyframes fxFade{from{opacity:0}to{opacity:1}}',
    '.fx-sheet{width:min(560px,92vw);max-height:84vh;overflow:auto;background:#1A1C20;color:#F2F2F2;border:1px solid rgba(242,242,242,.07);border-radius:16px;padding:28px;box-shadow:0 30px 70px rgba(0,0,0,.5);animation:fxPop .22s cubic-bezier(.2,.8,.2,1) both}',
    '@keyframes fxPop{from{opacity:0;transform:translateY(8px) scale(.98)}to{opacity:1;transform:none}}',
    '.fx-sheet h2{font-size:20px;font-weight:600;margin:0 0 4px}',
    '.fx-sheet h3{font-size:12px;font-weight:600;letter-spacing:.08em;text-transform:uppercase;color:#9A9DA3;margin:22px 0 6px}',
    '.fx-sheet .fx-kr{display:flex;align-items:center;gap:12px;padding:8px 0;font-size:14px;color:#C9CBD0;border-top:1px solid #24272C}',
    '.fx-sheet .fx-kr span{margin-left:auto;display:flex;gap:6px}',
    '.fx-sheet kbd{font:600 12px Inter,sans-serif;color:#F2F2F2;background:#24272C;border-radius:6px;padding:4px 8px;min-width:26px;text-align:center}',
    '.fx-sheet .fx-x{float:right;width:32px;height:32px;border-radius:50%;border:0;background:#24272C;color:#F2F2F2;font-size:18px;cursor:pointer}',
    '.fx-sheet .fx-sub{font-size:14px;color:#9A9DA3;margin:0;line-height:1.5}',
    '.fx-cm{position:fixed;z-index:9100;width:240px;background:#1A1C20;color:#F2F2F2;border:1px solid rgba(242,242,242,.07);border-radius:14px;padding:6px;box-shadow:0 18px 40px rgba(0,0,0,.5);font-family:Inter,system-ui,sans-serif;transform-origin:top left;animation:fxCm .14s cubic-bezier(.2,.8,.2,1) both}',
    '@keyframes fxCm{from{opacity:0;transform:scale(.96)}to{opacity:1;transform:none}}',
    '.fx-cm .fx-ch{padding:8px 10px 10px;font-size:13px;font-weight:600;color:#9A9DA3;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;border-bottom:1px solid #24272C;margin-bottom:4px}',
    '.fx-cm button,.fx-cm a{display:flex;width:100%;align-items:center;gap:12px;min-height:38px;padding:0 10px;border:0;border-radius:8px;background:transparent;color:#F2F2F2;font:400 14px Inter,system-ui,sans-serif;text-align:left;text-decoration:none;cursor:pointer}',
    '.fx-cm button:hover,.fx-cm a:hover,.fx-cm button:focus-visible,.fx-cm a:focus-visible{background:#24272C;outline:none}',
    '.fx-cm button[disabled]{color:#5C6066;cursor:default;background:transparent}',
    '.fx-cm svg{width:18px;height:18px;flex:none;fill:none;stroke:#C9CBD0;stroke-width:1.7;stroke-linecap:round;stroke-linejoin:round}',
    '.fx-cm .fx-sep{height:1px;background:#24272C;margin:4px 6px}',
    '.fx-cm .fx-wait{padding:10px;font-size:13px;color:#9A9DA3}',
    '.fx-toast{position:fixed;left:50%;bottom:72px;transform:translateX(-50%);z-index:9200;background:#24272C;color:#F2F2F2;font:600 14px Inter,system-ui,sans-serif;padding:12px 18px;border-radius:10px;box-shadow:0 12px 30px rgba(0,0,0,.5);animation:fxPop .2s ease both}',
    '@media (prefers-reduced-motion: reduce){.fx-row{animation:none}.ddm.fxdd,.fx-cm,.fx-sheet,.fx-veil{animation:none}}'
  ].join('\n');
  var style = el('style');
  style.textContent = CSS;
  (D.head || H).appendChild(style);

  var MARK = '<svg viewBox="0 0 256 256" aria-hidden="true"><rect x="52" y="48" width="152" height="82" rx="22" fill="#F2F2F2"/><path d="M116 70Q116 64 121 67L146 85Q150 89 146 93L121 111Q116 114 116 108Z" fill="#0E0F11"/><rect x="52" y="138" width="152" height="30" rx="15" fill="#F5A524"/><rect x="52" y="176" width="152" height="30" rx="15" fill="#8A5A16"/></svg>';

  // ---------- intro ----------
  function intro(done) {
    done = done || function () { };
    var seen = false;
    try { seen = sessionStorage.getItem('flux-intro') === '1'; sessionStorage.setItem('flux-intro', '1'); } catch (e) { }
    if (seen || calm) { done(); return; }
    var o = el('div', 'fx-intro');
    o.setAttribute('role', 'presentation');
    o.innerHTML = '<div class="fx-lock"><div class="fx-stage"><i class="fx-ba"></i><i class="fx-bb"></i><i class="fx-gl"></i>' +
      '<i class="fx-pl"><svg viewBox="0 0 38 48"><path d="M2 6Q2 0 7 3L32 21Q36 25 32 29L7 45Q2 48 2 42Z" fill="#0E0F11"/></svg></i></div>' +
      '<div class="fx-wd">Flux</div></div><div class="fx-tag">Your films and shows, at home</div>';
    var ended = false;
    function end() {
      if (ended) return;
      ended = true;
      o.classList.add('fx-out');
      D.removeEventListener('keydown', end);
      done();
      setTimeout(function () { o.remove(); }, 500);
    }
    o.addEventListener('click', end);
    D.addEventListener('keydown', end);
    onBody(function () { D.body.appendChild(o); });
    setTimeout(end, 3100);
  }

  // ---------- poster wall ----------
  var TINTS = [['#3a2f22', '#14110c'], ['#2b3a3f', '#0f1416'], ['#3a2234', '#150c13'], ['#25323a', '#0d1215'], ['#2f3a24', '#11150d'], ['#3a2a24', '#150f0c']];
  function cssUrl(u) { return 'url("' + String(u).replace(/["\\\n\r]/g, encodeURIComponent) + '")'; }
  function wall(posters) {
    var box = D.querySelector('.fx-wallbox');
    if (!box) {
      box = el('div', 'fx-wallbox');
      box.setAttribute('aria-hidden', 'true');
      onBody(function () { D.body.insertBefore(box, D.body.firstChild); });
    }
    posters = (posters || []).filter(Boolean);
    var rows = 6, per = 14, w = el('div', 'fx-wall');
    for (var r = 0; r < rows; r++) {
      var row = el('div', 'fx-row' + (r % 2 ? ' fx-rev' : ''));
      row.style.setProperty('--d', (70 + (r * 13) % 40) + 's');
      var tiles = [];
      for (var i = 0; i < per; i++) {
        var t = el('i', 'fx-t');
        if (posters.length) t.style.backgroundImage = cssUrl(posters[(r * 5 + i * 3) % posters.length]);
        else { var c = TINTS[(r + i) % TINTS.length]; t.style.background = 'linear-gradient(160deg,' + c[0] + ',' + c[1] + ')'; }
        tiles.push(t);
      }
      // Twice over, so the row can loop without a seam.
      tiles.concat(tiles.map(function (t) { return t.cloneNode(true); })).forEach(function (t) { row.appendChild(t); });
      w.appendChild(row);
    }
    box.innerHTML = '';
    box.appendChild(w);
    box.appendChild(el('div', 'fx-shade'));
  }

  // ---------- clapperboard ----------
  function clapper(name) {
    var c = el('div', 'fx-clap');
    var d = new Date();
    var date = d.toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric' });
    c.innerHTML = '<div class="fx-sticks"><i class="fx-st fx-up"></i><i class="fx-st fx-dn"></i></div>' +
      '<div class="fx-board"><div class="fx-b1">' + MARK + 'Flux</div>' +
      '<div class="fx-grid"><div><small>Profile</small>' + esc(name || 'Guest') + '</div><div><small>Scene</small>1</div><div><small>Take</small>1</div></div>' +
      '<div class="fx-b3"><span>Your films and shows, at home</span><span>' + esc(date) + '</span></div></div>';
    return c;
  }
  function cut(href, name) {
    if (calm) { location.href = href; return; }
    try { sessionStorage.setItem('flux-cut', JSON.stringify({ name: name || '', at: Date.now() })); } catch (e) { }
    var c = clapper(name);
    D.body.appendChild(c);
    c.getBoundingClientRect();
    c.classList.add('fx-in');
    setTimeout(function () { c.classList.add('fx-shut'); }, 380);
    setTimeout(function () { c.classList.add('fx-bang'); }, 560);
    setTimeout(function () { location.href = href; }, 760);
  }
  // The page after a cut opens by lifting the board away.
  (function () {
    var v = null;
    try { v = JSON.parse(sessionStorage.getItem('flux-cut') || 'null'); sessionStorage.removeItem('flux-cut'); } catch (e) { }
    if (!v || calm || Date.now() - v.at > 15000) return;
    var c = clapper(v.name);
    c.classList.add('fx-closed');
    c.style.transform = 'none';
    H.appendChild(c);
    function lift() {
      setTimeout(function () {
        c.style.transform = '';
        c.classList.add('fx-lift');
        setTimeout(function () { c.remove(); }, 620);
      }, 380);
    }
    // Give the page a moment to draw behind the board, then lift it.
    onBody(lift);
  })();

  // ---------- sheets ----------
  function sheet(html) {
    var v = el('div', 'fx-veil');
    v.innerHTML = '<div class="fx-sheet" role="dialog" aria-modal="true"><button class="fx-x" aria-label="Close">&times;</button>' + html + '</div>';
    function close() { v.remove(); D.removeEventListener('keydown', key, true); }
    function key(e) { if (e.key === 'Escape') { e.stopPropagation(); close(); } }
    v.addEventListener('click', function (e) { if (e.target === v || e.target.classList.contains('fx-x')) close(); });
    D.addEventListener('keydown', key, true);
    D.body.appendChild(v);
    var b = v.querySelector('.fx-x'); if (b) b.focus();
    return v;
  }
  var KEYS = [
    ['Anywhere', [['Search or jump anywhere', ['Ctrl', 'K']], ['Settings', ['Ctrl', ',']], ['This list', ['?']], ['Close a menu or window', ['Esc']]]],
    ['Posters', [['Play, Shuffle, Mark watched and more', ['Right-click']]]],
    ['Player', [['Play or pause', ['Space']], ['Back or forward 10 seconds', ['←', '→']], ['Volume', ['↑', '↓']], ['Full screen', ['F']], ['Mute', ['M']], ['Subtitles', ['C']], ['Next episode', ['N']]]]
  ];
  function shortcuts() {
    var mac = /Mac|iPhone|iPad/.test(navigator.platform || '');
    sheet('<h2>Keyboard shortcuts</h2><p class="fx-sub">Work on every page of Flux.</p>' + KEYS.map(function (g) {
      return '<h3>' + g[0] + '</h3>' + g[1].map(function (k) {
        return '<div class="fx-kr">' + esc(k[0]) + '<span>' + k[1].map(function (x) { return '<kbd>' + esc(mac && x === 'Ctrl' ? '⌘' : x) + '</kbd>'; }).join('') + '</span></div>';
      }).join('');
    }).join(''));
  }
  // Ctrl , (Cmd , on a Mac) opens Settings, like most apps.
  D.addEventListener('keydown', function (e) {
    if ((e.ctrlKey || e.metaKey) && e.key === ',' && !/\/(profiles|setup|player)(?:\.html)?$/.test(location.pathname)) { e.preventDefault(); location.href = '/settings'; }
  });
  D.addEventListener('keydown', function (e) {
    if (e.key !== '?' || e.ctrlKey || e.metaKey || e.altKey) return;
    var t = e.target, tag = t && t.tagName;
    if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || (t && t.isContentEditable)) return;
    if (/\/player(?:\.html)?$/.test(location.pathname) || D.querySelector('.fx-veil')) return;
    e.preventDefault();
    shortcuts();
  });

  function toast(t) {
    var o = D.querySelector('.fx-toast');
    if (o) o.remove();
    o = el('div', 'fx-toast'); o.textContent = t;
    D.body.appendChild(o);
    setTimeout(function () { o.remove(); }, 2600);
  }

  // ---------- account menu: right below the avatar ----------
  function placeMenu() {
    var m = D.querySelector('.ddm.fxdd');
    if (!m) return;
    var av = D.querySelector('.top .av') || D.querySelector('.av');
    if (!av) return;
    var scr = m.closest('.scr');
    // The page is drawn zoomed (see flux-ui.js): positions inside it are in its own units.
    var k = scr && scr.offsetWidth ? scr.getBoundingClientRect().width / scr.offsetWidth : 1;
    var r = av.getBoundingClientRect();
    m.style.top = Math.round((r.bottom + 10) / k) + 'px';
    m.style.right = Math.max(8, Math.round((H.clientWidth - r.right) / k)) + 'px';
  }
  onBody(function () {
    new MutationObserver(placeMenu).observe(D.body, { childList: true, subtree: true });
    window.addEventListener('resize', placeMenu);
    window.addEventListener('scroll', placeMenu, { passive: true });
  });

  // ---------- poster menu ----------
  var IC = {
    play: '<path d="M7 4.5v15l12.5-7.5z"/>', shuffle: '<path d="M3 7h3.5c4 0 6 10 10 10H21M18 14l3 3-3 3M3 17h3.5c1.6 0 2.8-1.6 3.9-3.6M13.6 9.6C14.7 8.1 15.8 7 17.5 7H21M18 4l3 3-3 3"/>',
    check: '<circle cx="12" cy="12" r="9"/><path d="M8 12.5l2.6 2.5L16 9.5"/>', undo: '<circle cx="12" cy="12" r="9"/><path d="M9 9l6 6M15 9l-6 6"/>',
    info: '<circle cx="12" cy="12" r="9"/><path d="M12 11v6M12 7.5v.01"/>', down: '<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>',
    refresh: '<path d="M20 11a8 8 0 1 0-2.3 5.7M20 5v6h-6"/>', open: '<path d="M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5"/>'
  };
  function icon(n) { return '<svg viewBox="0 0 24 24" aria-hidden="true">' + IC[n] + '</svg>'; }
  function api(path, opts) {
    opts = opts || {};
    var init = { method: opts.method || 'GET', headers: {} };
    if (opts.body !== undefined) { init.body = JSON.stringify(opts.body); init.headers['content-type'] = 'application/json'; }
    return fetch(path, init).then(function (r) {
      return r.text().then(function (t) {
        var j = null; try { j = t ? JSON.parse(t) : null; } catch (e) { }
        if (!r.ok) throw new Error((j && j.error) || 'The server answered ' + r.status);
        return j;
      });
    });
  }
  function size(b) { if (!b) return ''; var u = ['B', 'KB', 'MB', 'GB', 'TB'], i = 0; while (b >= 1024 && i < 4) { b /= 1024; i++; } return b.toFixed(i > 2 ? 1 : 0) + ' ' + u[i]; }
  function files(t) {
    // The best file of each thing to watch: the film, or each episode in order.
    if (t.kind !== 'show') return t.files && t.files.length ? [{ f: t.files[0], label: t.title }] : [];
    return (t.episodes || []).filter(function (e) { return e.files && e.files.length && e.season > 0; })
      .map(function (e) { return { f: e.files[0], label: 'S' + e.season + ' E' + e.episode + (e.name ? ' · ' + e.name : '') }; });
  }
  var menu = null;
  function closeMenu() { if (menu) { menu.remove(); menu = null; } }
  function openMenu(x, y, id, kind, name) {
    closeMenu();
    var m = el('div', 'fx-cm');
    m.setAttribute('role', 'menu');
    m.innerHTML = '<div class="fx-ch">' + esc(name || (kind === 'show' ? 'Show' : 'Film')) + '</div><div class="fx-wait">Loading…</div>';
    D.body.appendChild(m);
    menu = m;
    function place() {
      var w = m.offsetWidth, h = m.offsetHeight;
      m.style.left = Math.min(x, innerWidth - w - 8) + 'px';
      m.style.top = Math.max(8, Math.min(y, innerHeight - h - 8)) + 'px';
    }
    place();
    Promise.all([api('/api/titles/' + id), api('/api/me').catch(function () { return {}; })]).then(function (v) {
      if (menu !== m) return;
      var t = v[0], admin = !!(v[1] && v[1].me && v[1].me.admin), list = files(t);
      var next = list.find(function (x) { return !x.f.watched; }) || list[0];
      var resume = next && next.f.position > 0 ? next.f.position : null;
      var all = list.length && list.every(function (x) { return x.f.watched; });
      var items = [];
      if (next) items.push(['play', resume ? 'Resume' : t.kind === 'show' && list.indexOf(next) > 0 ? 'Play ' + next.label.split(' · ')[0] : 'Play', function () { location.href = '/player?file=' + next.f.id + (resume ? '&t=' + Math.floor(resume) : ''); }]);
      if (t.kind === 'show' && list.length > 1) items.push(['shuffle', 'Shuffle', function () { var p = list[Math.floor(Math.random() * list.length)]; location.href = '/player?file=' + p.f.id; }]);
      items.push(['open', 'Open details', function () { location.href = (t.kind === 'show' ? '/series' : '/film') + '?id=' + t.id; }]);
      if (list.length) {
        items.push('-');
        items.push([all ? 'undo' : 'check', all ? 'Mark as unwatched' : 'Mark as watched', function () {
          Promise.all(list.map(function (x) { return api('/api/progress/' + x.f.id, { method: 'PUT', body: { position: 0, duration: 0, watched: !all } }); }))
            .then(function () { toast((t.title || 'It') + (all ? ' is unwatched again' : ' is marked as watched')); if (window.FluxPage && window.FluxPage.refresh) window.FluxPage.refresh(); })
            .catch(function (e) { toast(e.message); });
        }]);
        items.push(['info', 'Media info', function () { info(t, list); }]);
        if (t.kind !== 'show') items.push(['down', 'Download file', function () { var a = el('a'); a.href = '/api/play/' + list[0].f.id + '/direct'; a.download = list[0].f.name || ''; D.body.appendChild(a); a.click(); a.remove(); }]);
      }
      if (admin) {
        items.push('-');
        items.push(['refresh', 'Refresh metadata', function () {
          api('/api/titles/' + t.id + '/rematch', { method: 'POST' }).then(function () { toast('Flux is looking up ' + (t.title || 'it') + ' again'); }).catch(function (e) { toast(e.message); });
        }]);
      }
      m.innerHTML = '<div class="fx-ch">' + esc(t.title || name) + '</div>';
      items.forEach(function (it) {
        if (it === '-') { m.appendChild(el('div', 'fx-sep')); return; }
        var b = el('button', '', icon(it[0]) + esc(it[1]));
        b.setAttribute('role', 'menuitem');
        b.addEventListener('click', function () { closeMenu(); it[2](); });
        m.appendChild(b);
      });
      place();
      var f = m.querySelector('button'); if (f) f.focus();
    }).catch(function (e) {
      if (menu === m) m.querySelector('.fx-wait').textContent = e.message;
    });
  }
  function info(t, list) {
    var rows = list.slice(0, 40).map(function (x) {
      var f = x.f, r = f.release || {};
      var bits = [f.resolution || r.resolution, r.source, r.codec, size(f.size)].filter(Boolean).join(' · ');
      return '<div class="fx-kr" style="display:block"><div style="color:#F2F2F2;font-weight:600">' + esc(x.label) + '</div>' +
        '<div style="margin-top:4px;color:#9A9DA3;word-break:break-all">' + esc(f.name) + '</div>' + (bits ? '<div style="margin-top:4px">' + esc(bits) + '</div>' : '') + '</div>';
    }).join('');
    sheet('<h2>Media info</h2><p class="fx-sub">' + esc(t.title) + (t.year ? ' (' + t.year + ')' : '') + ' · ' + list.length + (list.length === 1 ? ' file' : ' files') + '</p><h3>Files</h3>' + rows +
      (list.length > 40 ? '<p class="fx-sub" style="margin-top:10px">and ' + (list.length - 40) + ' more</p>' : ''));
  }
  function target(e) {
    var a = e.target && e.target.closest && e.target.closest('a[href]');
    if (!a) return null;
    var u; try { u = new URL(a.getAttribute('href'), location.href); } catch (x) { return null; }
    if (u.origin !== location.origin) return null;
    var m = /\/(film|series)(?:\.html)?$/.exec(u.pathname), id = Number(u.searchParams.get('id'));
    if (!m || !id) return null;
    var name = (a.getAttribute('aria-label') || a.getAttribute('title') || a.textContent || '').trim().split('\n')[0];
    return { id: id, kind: m[1] === 'series' ? 'show' : 'movie', name: name };
  }
  D.addEventListener('contextmenu', function (e) {
    var t = target(e);
    if (!t) return;
    e.preventDefault();
    openMenu(e.clientX, e.clientY, t.id, t.kind, t.name);
  });
  // Touch: press and hold a poster.
  var hold = null;
  D.addEventListener('touchstart', function (e) {
    var t = target(e);
    if (!t || e.touches.length !== 1) return;
    var p = e.touches[0];
    hold = setTimeout(function () { hold = 'fired'; openMenu(p.clientX, p.clientY, t.id, t.kind, t.name); }, 550);
  }, { passive: true });
  ['touchend', 'touchmove', 'touchcancel'].forEach(function (n) {
    D.addEventListener(n, function (e) { if (hold === 'fired' && n === 'touchend') e.preventDefault(); if (hold && hold !== 'fired') clearTimeout(hold); hold = null; }, { passive: false });
  });
  D.addEventListener('mousedown', function (e) { if (menu && !menu.contains(e.target)) closeMenu(); }, true);
  D.addEventListener('keydown', function (e) { if (menu && e.key === 'Escape') closeMenu(); });
  window.addEventListener('scroll', closeMenu, { passive: true });
  window.addEventListener('blur', closeMenu);

  window.FluxFx = { intro: intro, wall: wall, cut: cut, theme: theme, getTheme: getTheme, shortcuts: shortcuts, toast: toast, placeMenu: placeMenu };
})();
