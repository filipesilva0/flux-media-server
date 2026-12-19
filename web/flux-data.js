/*
 * flux-data.js - live data for the Flux web UI.
 *
 * Each page's template reads values from {{d.*}}. This file fetches them from
 * the server's /api, keeps them fresh while a scan runs, and hands the
 * templates plain values and click handlers. flux-ui.js calls
 * FluxPage.mount(redraw) once and FluxPage.vals() on every render.
 *
 * SPDX-License-Identifier: AGPL-3.0-only
 */
(function () {
  'use strict';

  var redraw = function () {};
  var S = {
    status: null, titles: null, title: null, suggest: null, loaded: false,
    // forms
    path: '', kind: 'mixed', err: '', busy: false, adding: false,
    br: null, other: '', otherErr: '', added: {},
    key: '', keyErr: '', keyBusy: false,
    // library view
    tab: 0, sort: 'added', genre: '', list: false, open: '',
    // home
    heroAt: 0, heroHover: 0,
    // series
    season: null, ep: 0, epAuto: true,
    // continue watching (home)
    cont: []
  };
  function set(p) { for (var k in p) S[k] = p[k]; redraw(); }

  function api(path, opts) {
    opts = opts || {};
    var init = { method: opts.method || 'GET', headers: {} };
    if (opts.body !== undefined) { init.body = JSON.stringify(opts.body); init.headers['content-type'] = 'application/json'; }
    return fetch(path, init).then(function (r) {
      return r.text().then(function (t) {
        var j = null; try { j = t ? JSON.parse(t) : null; } catch (e) { j = null; }
        // Signed out (or the session ran out): back to Who's watching.
        if (r.status === 401 && j && j.signin && page !== 'setup') toPicker();
        if (!r.ok) throw new Error((j && j.error) || ('The server answered ' + r.status));
        return j;
      });
    });
  }

  var page = (location.pathname.split('/').pop() || 'index').replace(/\.html$/, '') || 'index';

  // ---------- profiles ----------
  // Profile colours: [tile, letter]. The same list is in /profiles.
  var PCOLS = [['#3a2f22', '#F5A524'], ['#2b3a3f', '#7fd0e0'], ['#3a2234', '#f09ad8'], ['#25323a', '#9cc0ff'], ['#2f3a24', '#b8e07a'], ['#3a2a24', '#ff9a7a']];
  function pcol(c) { return PCOLS[(c || 0) % PCOLS.length]; }
  function toPicker() {
    if (S.leaving) return;
    S.leaving = true;
    try { sessionStorage.removeItem('flux-who'); } catch (e) { }
    location.replace('/profiles?next=' + encodeURIComponent(location.pathname.replace(/^\//, '') + location.search + location.hash));
  }
  function loadMe() {
    return api('/api/me').then(function (v) {
      S.me = v.me; S.meReqs = v.requests || 0; S.nProfiles = v.profiles;
      if (page === 'setup') {
        if (v.profiles > 0 && !(v.me && v.me.admin)) location.replace('/profiles?next=/setup');
        return;
      }
      if (!v.me) { toPicker(); return; }
      // Settings and Server change the server: the admin's pages only.
      if (!v.me.admin && (page === 'settings' || page === 'server')) location.replace('/');
    });
  }
  function curTheme() { return window.FluxFx ? window.FluxFx.getTheme() : 'dark'; }
  function setTheme(v) {
    if (window.FluxFx) window.FluxFx.theme(v);
    else { try { localStorage.setItem('flux-theme', v); } catch (e) { } document.documentElement.classList.toggle('flight', v === 'light'); }
    redraw();
  }
  function isAdmin() { return !!(S.me && S.me.admin); }
  function meVals() {
    var m = S.me, c = pcol(m ? m.color : 0);
    return {
      initial: m ? m.name.charAt(0).toUpperCase() : '', name: m ? m.name : '', admin: isAdmin(),
      role: m ? (m.admin ? 'Admin · this server' : 'Profile on this server') : '',
      style: 'background:' + c[0] + ';color:' + c[1],
      count: S.nProfiles ? plural(S.nProfiles, 'profile', 'profiles') : '',
      reqs: isAdmin() && S.meReqs ? S.meReqs : 0,
      // Theme lives in the account menu (and in Settings › Playback).
      themeCls: S.themeOpen ? 'open' : '',
      themeName: curTheme() === 'light' ? 'Light' : 'Dark',
      themeToggle: function (e) { if (e) e.stopPropagation(); set({ themeOpen: !S.themeOpen }); },
      themes: [['dark', 'Dark'], ['light', 'Light']].map(function (x) {
        var on = curTheme() === x[0];
        return { name: x[1], on: on, cls: on ? 'on' : '', aria: on ? 'true' : 'false', go: function (e) { if (e) e.stopPropagation(); setTheme(x[0]); } };
      }),
      keys: function () { if (window.FluxFx) window.FluxFx.shortcuts(); },
      signOut: function () {
        api('/api/logout', { method: 'POST' }).catch(function () { }).then(function () {
          try { sessionStorage.removeItem('flux-who'); } catch (e) { }
          location.href = '/profiles';
        });
      }
    };
  }
  var qid = Number(new URLSearchParams(location.search).get('id')) || 0;
  // Library links from Home's "See all": /library?tab=films|tv&sort=added
  if (page === 'library') {
    var lq = new URLSearchParams(location.search);
    S.tab = { films: 1, tv: 2 }[lq.get('tab')] || 0;
    if (/^(added|title|year|rating)$/.test(lq.get('sort') || '')) S.sort = lq.get('sort');
  }

  // ---------- formatting ----------
  var PALETTE = [['#2b3a4a', '#11161c'], ['#4a2b2b', '#1a1010'], ['#2f4a3a', '#101a14'], ['#4a3f2b', '#1a160f'],
    ['#3a2f4a', '#14101a'], ['#2b4a4a', '#0f1a1a'], ['#4a2b3f', '#1a0f16'], ['#3f3f3f', '#141414']];
  function hash(s) { var h = 0; for (var i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0; return Math.abs(h); }
  function cssUrl(u) { return 'url("' + String(u).replace(/["\\\n\r]/g, encodeURIComponent) + '")'; }
  // The largest copy of an image, for banners and big posters.
  function big(url) {
    if (!url) return url;
    return String(url)
      .replace(/(image\.tmdb\.org\/t\/p\/)w\d+\//, '$1original/')
      .replace(/(assets\.fanart\.tv\/)preview\//, '$1fanart/')
      .replace(/(static\.tvmaze\.com\/uploads\/images\/)medium_portrait\//, '$1original_untouched/');
  }
  function art(url, seed) {
    if (url) return 'background:#1A1C20 ' + cssUrl(url) + ' center/cover no-repeat';
    var p = PALETTE[hash(seed || '') % PALETTE.length];
    return 'background:linear-gradient(160deg,' + p[0] + ',' + p[1] + ')';
  }
  // Why a library scan found no videos, in plain words, one sentence per folder.
  function emptyWhy(libs, reports) {
    if (!libs.length) return 'Add a folder under Folders to fill your library.';
    var lines = libs.map(function (l) {
      var r = reports[l.id];
      if (!r) return l.path + ' hasn\'t been read yet.';
      if (r.missing) return 'Flux can\'t see ' + l.path + ' right now. If it\'s on a USB or external drive, check that the drive is connected.';
      if (r.broken_link_count && !r.files) return l.path + ' has ' + plural(r.broken_link_count, 'shortcut', 'shortcuts') + ' pointing to a place Flux can\'t reach (' + r.broken_links[0] + '). Add that drive or folder to the Flux app\'s volumes in ZimaOS, using the same path.';
      if (r.unreadable_count) return 'Flux wasn\'t allowed to open ' + plural(r.unreadable_count, 'item', 'items') + ' in ' + l.path + ' (' + r.unreadable[0] + ').';
      if (r.other_files) return l.path + ' has ' + plural(r.other_files, 'file', 'files') + ' in ' + plural(r.folders, 'folder', 'folders') + ', but none are videos Flux knows (' +
        r.other_exts.map(function (e) { return '.' + e[0]; }).join(', ') + ').';
      if (r.files) return '';
      return 'Flux sees ' + l.path + ' as empty (' + plural(r.folders, 'folder', 'folders') + ', no files). The drive may not be shared with the Flux app.';
    }).filter(Boolean);
    return lines.length ? lines.join(' ') : 'No videos found yet.';
  }

  function plural(n, one, many) { return n + ' ' + (n === 1 ? one : many); }
  function size(b) {
    if (!b) return '';
    var u = ['B', 'KB', 'MB', 'GB', 'TB'], i = 0;
    while (b >= 1024 && i < u.length - 1) { b /= 1024; i++; }
    return (i >= 3 ? b.toFixed(1) : Math.round(b)) + ' ' + u[i];
  }
  function runtime(m) { if (!m) return ''; var h = Math.floor(m / 60), r = m % 60; return h ? h + ' h ' + (r < 10 ? '0' : '') + r + ' min' : r + ' min'; }
  function nice(n) { return Number(n).toLocaleString('en'); }
  function day(ts) { return ts ? new Date(ts * 1000).toLocaleDateString('en-GB', { day: 'numeric', month: 'short', year: 'numeric' }) : ''; }
  function airday(s) { return s ? new Date(s + 'T00:00:00').toLocaleDateString('en-GB', { day: 'numeric', month: 'short', year: 'numeric' }) : ''; }
  // Long titles get a smaller headline instead of being cut off.
  function tsize(title) { var n = (title || '').length; return n > 40 ? 'txl' : n > 24 ? 'tl' : ''; }
  function href(t) { return (t.kind === 'show' ? '/series' : '/film') + '?id=' + t.id; }
  function metaLine(t) {
    if (t.kind === 'show') return [t.year, t.seasons ? plural(t.seasons, 'season', 'seasons') : '', plural(t.episodes, 'episode', 'episodes')].filter(Boolean).join(' · ');
    return [t.year, t.runtime ? runtime(t.runtime) : ''].filter(Boolean).join(' · ');
  }
  function playHref(fileId, from) { return '/player?file=' + fileId + (from != null ? '&t=' + from : ''); }
  function clock(s) {
    s = Math.max(0, Math.floor(s || 0));
    var h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60, x = s % 60;
    return (h ? h + ':' + String(m).padStart(2, '0') : m) + ':' + String(x).padStart(2, '0');
  }
  // The hero Play button: resume when a file was left partway.
  function playButton(d, f, prefix) {
    d.canPlay = !!f;
    if (!f) return;
    var resume = !f.watched && f.position > 30;
    d.playHref = playHref(f.id);
    d.playLabel = (resume ? 'Resume' : 'Play') + (prefix ? ' ' + prefix : '');
    d.playNote = resume && f.duration ? Math.max(1, Math.round((f.duration - f.position) / 60)) + ' min left' : '';
    d.restart = resume;
    d.restartHref = playHref(f.id, 0);
  }
  function card(t) {
    return {
      id: t.id, title: t.title, href: href(t), bg: art(t.poster, t.title), noart: !t.poster,
      meta: metaLine(t), year: t.year || '', rating: t.rating ? t.rating.toFixed(1) : ''
    };
  }

  // A row of cards scrolls one full page of whole cards per arrow click. Flux
  // works out the exact card to land on, so the row never stops halfway.
  function rowStops(c) {
    var kids = c.children, base = kids.length ? kids[0].offsetLeft : 0;
    var stops = [];
    for (var i = 0; i < kids.length; i++) stops.push(kids[i].offsetLeft - base);
    var cs = getComputedStyle(c), gap = parseFloat(cs.columnGap) || 0;
    var pad = (parseFloat(cs.paddingLeft) || 0) + (parseFloat(cs.paddingRight) || 0);
    var w = kids.length ? kids[0].offsetWidth + gap : 1;
    var per = Math.max(1, Math.round((c.clientWidth - pad + gap) / w));
    var max = Math.max(0, c.scrollWidth - c.clientWidth);
    return { stops: stops, per: per, max: max };
  }
  function nearest(r, x) {
    var at = 0;
    for (var i = 0; i < r.stops.length; i++) if (Math.abs(r.stops[i] - x) < Math.abs(r.stops[at] - x)) at = i;
    return at;
  }
  function rowTo(c, i) {
    var r = rowStops(c);
    i = Math.max(0, Math.min(i, Math.max(0, r.stops.length - r.per)));
    var x = Math.min(r.max, r.stops[i] || 0);
    if (Math.abs(x - c.scrollLeft) < 1) return;
    c.__going = true;
    c.scrollTo({ left: x, behavior: 'smooth' });
  }
  function pageRow(dir) {
    return function (e) {
      var c = e.currentTarget.closest('[data-row]').querySelector('.rowx');
      var r = rowStops(c);
      rowTo(c, nearest(r, c.scrollLeft) + dir * r.per);
    };
  }
  // After a swipe or a scroll-wheel move, settle on the nearest whole card.
  document.addEventListener('scrollend', function (e) {
    var c = e.target;
    if (!c || !c.classList || !c.classList.contains('rowx')) return;
    if (c.__going) { c.__going = false; return; }
    var r = rowStops(c), i = nearest(r, c.scrollLeft);
    if (Math.abs(r.stops[i] - c.scrollLeft) > 1 && c.scrollLeft < r.max - 1) rowTo(c, i);
  }, true);

  // ---------- loading ----------
  var timer = null;
  function poll() {
    clearTimeout(timer);
    return api('/api/status').then(function (st) {
      var was = S.status && S.status.work.phase;
      var changed = !S.status || st.files !== S.status.files || st.movies !== S.status.movies || st.shows !== S.status.shows ||
        st.waiting !== S.status.waiting || (was !== 'idle' && st.work.phase === 'idle') ||
        (st.work.phase === 'matching' && S.status && st.work.matched !== S.status.work.matched && st.work.matched % 5 === 0);
      S.status = st;
      if (!st.setup_done && page !== 'setup' && SETUP_GUARD[page]) { location.replace('/setup'); return; }
      var next = st.work.phase === 'idle' ? 20000 : 2500;
      timer = setTimeout(poll, next);
      if (changed) return loadData().then(redraw);
      if (page === 'settings' && was !== st.work.phase) return loadSettings();
      redraw();
    }).catch(function () { timer = setTimeout(poll, 10000); });
  }

  function loadData() {
    var jobs = [];
    if (page === 'settings') {
      jobs.push(loadSettings());
      jobs.push(api('/api/titles').then(function (t) { window.FluxPal = palette(t); }));
    } else if (page !== 'film' && page !== 'series') {
      jobs.push(api('/api/titles').then(function (t) { S.titles = t; window.FluxPal = palette(t); }));
      if (page === 'index') jobs.push(api('/api/continue').then(function (c) { S.cont = c || []; }).catch(function () { S.cont = []; }));
    } else {
      jobs.push(api('/api/titles/' + qid).then(function (t) { S.title = t; document.title = 'Flux · ' + t.title; })
        .catch(function (e) { S.title = { missing: true, error: e.message }; }));
      jobs.push(api('/api/titles').then(function (t) { S.titles = t; window.FluxPal = palette(t); }));
    }
    return Promise.all(jobs).then(function () { S.loaded = true; });
  }
  function palette(list) {
    return (list || []).map(function (t) {
      return { kind: t.kind === 'show' ? 'Show' : 'Film', name: t.title, href: href(t), note: metaLine(t) };
    });
  }
  function loadSettings() {
    return Promise.all([api('/api/settings'), api('/api/indexers').catch(function () { return { catalog: [] }; })])
      .then(function (r) { r[0].catalog = r[1].catalog || []; S.cfg = r[0]; redraw(); });
  }
  function loadSuggest() {
    api('/api/folders/suggest').then(function (f) { set({ suggest: f }); }).catch(function () { set({ suggest: [] }); });
  }

  // ---------- shared actions ----------
  function addFolder(path, kind) {
    return api('/api/libraries', { method: 'POST', body: { path: path, kind: kind || 'mixed' } }).then(function () {
      return poll();
    });
  }
  function workText() {
    var st = S.status; if (!st) return '';
    var w = st.work;
    if (w.phase === 'scanning') return 'Scanning ' + (w.folder || '') + (w.files_seen ? ' · ' + nice(w.files_seen) + ' files' : '');
    if (w.phase === 'matching') return 'Finding posters and details · ' + nice(w.matched) + ' of ' + nice(w.to_match);
    if (w.problem) return w.problem;
    return '';
  }
  function browseVals() {
    var b = S.br;
    if (!b) return { open: false };
    return {
      open: true, path: b.path, parent: !!b.parent, empty: !b.dirs.length,
      dirs: b.dirs.map(function (x) { return { name: x.name, open: function () { browse(x.path); } }; }),
      up: function () { browse(b.parent); },
      pick: function () { set({ path: b.path, br: null, err: '' }); }
    };
  }
  function browse(path) {
    api('/api/folders' + (path ? '?path=' + encodeURIComponent(path) : '')).then(function (r) { set({ br: r }); })
      .catch(function (e) { set({ err: e.message, br: null }); });
  }

  // ---------- pages ----------
  var PAGES = {};
  // Pages that send a brand new server to the first-time setup.
  var SETUP_GUARD = { index: 1, library: 1, explore: 1, wishlist: 1, server: 1, film: 1, series: 1, settings: 1 };

  PAGES.index = function () {
    var st = S.status, titles = S.titles || [];
    var libs = st ? st.libraries : [];
    var d = { work: workText() };
    var withArt = titles.filter(function (t) { return t.backdrop; });
    d.full = titles.length > 0;
    d.empty = !d.full && !!st;
    if (d.empty) {
      var scanning = libs.length > 0;
      d.canAdd = isAdmin();
      d.kick = scanning ? 'Your library is on its way' : 'Flux is installed and running';
      d.headline = scanning ? 'Reading your folders.' : 'Nothing to watch yet.';
      d.lead = scanning
        ? (workText() || 'Flux looked in ' + libs.map(function (l) { return l.path; }).join(', ') + ' and found no videos yet. Add another folder or check the path.')
        : 'Show Flux where your films and shows live. It reads them where they are, finds posters and details, and keeps an eye out for new files. Nothing gets copied or moved.';
      d.addLabel = scanning ? 'Add another folder' : 'Add a media folder';
      if (!d.canAdd) {
        d.kick = 'Nothing here yet';
        d.lead = scanning ? (workText() || 'Flux is reading the folders the admin added.') : 'The admin hasn\'t added any films or shows yet. Once they do, everything shows up here.';
      }
      var found = S.suggest || [];
      d.found = found.map(function (f) {
        var done = f.added || S.added[f.path];
        return {
          path: f.path,
          note: nice(f.videos) + (f.videos >= 2000 ? '+' : '') + ' video files · looks like ' + (f.kind === 'tv' ? 'TV' : 'films'),
          cls: done ? 'done' : '', label: done ? 'Added' : 'Add',
          add: function () {
            addFolder(f.path, f.kind).then(function () { S.added[f.path] = true; redraw(); })
              .catch(function (e) { set({ otherErr: e.message }); });
          }
        };
      });
      d.noFound = S.suggest !== null && !found.length;
      d.looking = S.suggest === null;
      d.other = S.other;
      d.otherErr = S.otherErr;
      d.typeOther = function (e) { S.other = e.target.value; };
      d.addOther = function () {
        addFolder(S.other.trim(), 'mixed').then(function () { set({ other: '', otherErr: '' }); })
          .catch(function (e) { set({ otherErr: e.message }); });
      };
      return d;
    }
    // Banner: rotate through titles that have a backdrop.
    var pool = withArt.length ? withArt : titles;
    var h = pool[S.heroAt % pool.length] || {};
    d.hero = {
      bg: h.backdrop ? art(big(h.backdrop), h.title) : '', pz: h.backdrop ? '' : 'pz',
      post: !h.backdrop && h.poster ? art(big(h.poster), h.title) : '',
      title: h.title, tcls: tsize(h.title), href: href(h),
      kick: h.kind === 'show' ? 'Series in your library' : 'Film in your library',
      meta: [h.year, (h.genres || []).slice(0, 3).join(' · '), h.rating ? '★ ' + h.rating.toFixed(1) : ''].filter(Boolean).join('  ·  '),
      desc: h.overview || ''
    };
    d.heroMove = function () { S.heroHover = Date.now(); };
    d.work = workText();
    var recent = titles.slice().sort(function (a, b) { return (b.added || 0) - (a.added || 0); }).slice(0, 18);
    var films = titles.filter(function (t) { return t.kind === 'movie'; });
    var shows = titles.filter(function (t) { return t.kind === 'show'; });
    var rows = [];
    if (S.cont.length) {
      rows.push({
        wm: 'Resume', title: 'Continue watching', sub: 'Pick up where you left off', cards: S.cont.map(function (c) {
          var ep = c.season != null ? 'S' + c.season + ' · E' + c.episode : '';
          var left = c.duration && c.position ? Math.max(1, Math.round((c.duration - c.position) / 60)) : 0;
          return {
            id: c.title_id, title: c.title, href: playHref(c.file_id), bg: art(c.poster, c.title), noart: !c.poster, rating: '',
            meta: c.up_next ? (ep ? 'Next · ' + ep : 'Up next') : [ep, left ? left + ' min left' : ''].filter(Boolean).join(' · '),
            pct: !c.up_next && c.duration ? Math.min(100, Math.round(100 * c.position / c.duration)) + '%' : ''
          };
        })
      });
    }
    rows.push({ wm: 'New', title: 'Recently added', sub: 'The latest files Flux found in your folders', items: recent, all: '/library?sort=added' });
    if (films.length) rows.push({ wm: 'Films', title: 'Films', sub: plural(films.length, 'film', 'films') + ' on this server', items: films.slice(0, 30), all: '/library?tab=films' });
    if (shows.length) rows.push({ wm: 'Shows', title: 'TV shows', sub: plural(shows.length, 'show', 'shows') + ' on this server', items: shows.slice(0, 30), all: '/library?tab=tv' });
    d.rows = rows.map(function (r) {
      return { wm: r.wm, title: r.title, sub: r.sub, all: r.all || '', items: r.cards || r.items.map(function (t) { var c = card(t); c.meta = t.kind === 'show' ? (t.seasons ? plural(t.seasons, 'season', 'seasons') : '') : (t.year || ''); return c; }), left: pageRow(-1), right: pageRow(1) };
    });
    return d;
  };

  PAGES.library = function () {
    var st = S.status, titles = S.titles || [];
    var libs = st ? st.libraries : [];
    var d = { work: workText(), path: S.path, err: S.err, br: browseVals() };
    d.showAdd = !!st && isAdmin() && (libs.length === 0 || S.adding);
    d.showGrid = !!st && libs.length > 0 && !S.adding;
    d.addTitle = libs.length ? 'Add another folder.' : 'Your library is empty.';
    d.addText = 'Add the folders where your films and shows are. Flux matches each file to its poster and details, and adds new files on its own.';
    d.addLabel = S.busy ? 'Adding…' : 'Add folder';
    d.canCancel = libs.length > 0;
    d.typePath = function (e) { S.path = e.target.value; };
    d.browse = function () { if (S.br) set({ br: null }); else browse(S.path.trim() || ''); };
    d.k = { movies: S.kind === 'movies' ? 'on' : '', tv: S.kind === 'tv' ? 'on' : '', mixed: S.kind === 'mixed' ? 'on' : '' };
    d.kMovies = function () { set({ kind: 'movies' }); };
    d.kTv = function () { set({ kind: 'tv' }); };
    d.kMixed = function () { set({ kind: 'mixed' }); };
    d.add = function () {
      if (S.busy) return;
      set({ busy: true, err: '' });
      addFolder(S.path.trim(), S.kind).then(function () { set({ busy: false, adding: false, path: '', br: null }); })
        .catch(function (e) { set({ busy: false, err: e.message }); });
    };
    d.cancelAdd = function () { set({ adding: false, err: '', br: null }); };
    if (!d.showGrid) return d;

    // Toolbar
    var tabs = ['All', 'Films', 'TV'];
    d.tabs = tabs.map(function (n, i) { return { name: n, cls: S.tab === i ? 'on' : '', go: function () { set({ tab: i }); } }; });
    var genres = {};
    titles.forEach(function (t) { (t.genres || []).forEach(function (g) { genres[g] = (genres[g] || 0) + 1; }); });
    var glist = Object.keys(genres).sort();
    function toggle(name) { return function () { set({ open: S.open === name ? '' : name }); }; }
    d.genreLabel = S.genre || 'Genre';
    d.genreCls = S.genre ? 'on' : '';
    d.genreOpen = S.open === 'genre';
    d.genreToggle = toggle('genre');
    d.genres = [{ label: 'Any genre', cls: S.genre ? '' : 'on', note: '', go: function () { set({ genre: '', open: '' }); } }].concat(
      glist.map(function (g) { return { label: g, note: String(genres[g]), cls: S.genre === g ? 'on' : '', go: function () { set({ genre: g, open: '' }); } }; }));
    var SORTS = [['added', 'Recently added'], ['title', 'Title'], ['year', 'Release date'], ['rating', 'Rating']];
    d.sortLabel = SORTS.filter(function (x) { return x[0] === S.sort; })[0][1];
    d.sortOpen = S.open === 'sort';
    d.sortToggle = toggle('sort');
    d.sorts = SORTS.map(function (x) { return { label: x[1], cls: S.sort === x[0] ? 'on' : '', go: function () { set({ sort: x[0], open: '' }); } }; });
    d.foldOpen = S.open === 'folders';
    d.foldToggle = toggle('folders');
    d.folders = libs.map(function (l) {
      return {
        path: l.path,
        note: plural(l.titles, 'title', 'titles') + ' · ' + plural(l.files, 'file', 'files'),
        removeLabel: S.confirm === l.id ? 'Remove? Click again' : 'Remove',
        removeCls: S.confirm === l.id ? 'rm on' : 'rm',
        remove: function () {
          // Asks in place (no pop-up): the first click arms it, the second removes.
          if (S.confirm !== l.id) { set({ confirm: l.id }); return; }
          api('/api/libraries/' + l.id, { method: 'DELETE' }).then(function () { set({ open: '', confirm: null }); return poll(); });
        }
      };
    });
    d.scanNow = function () { set({ open: '' }); api('/api/scan', { method: 'POST' }).then(poll); };
    d.addMore = function () { set({ open: '', adding: true }); };
    d.listCls = S.list ? 'on' : '';
    d.gridCls = S.list ? '' : 'on';
    d.listOn = S.list ? 'on' : '';
    d.gridView = function () { set({ list: false }); };
    d.listView = function () { set({ list: true }); };

    var items = titles.filter(function (t) {
      if (S.tab === 1 && t.kind !== 'movie') return false;
      if (S.tab === 2 && t.kind !== 'show') return false;
      if (S.genre && (t.genres || []).indexOf(S.genre) < 0) return false;
      return true;
    });
    var by = {
      added: function (a, b) { return (b.added || 0) - (a.added || 0); },
      title: function (a, b) { return a.sort < b.sort ? -1 : a.sort > b.sort ? 1 : 0; },
      year: function (a, b) { return (b.year || 0) - (a.year || 0); },
      rating: function (a, b) { return (b.rating || 0) - (a.rating || 0); }
    }[S.sort];
    items.sort(by);
    d.items = items.map(card);
    d.count = plural(items.length, 'title', 'titles');
    d.none = !items.length;
    var phase = st.work.phase;
    d.noneText = titles.length ? 'Nothing matches these filters.'
      : phase !== 'idle' ? 'Flux is reading your folders. Titles appear here as they are found.'
        : !isAdmin() && !libs.length ? 'The admin hasn\'t added any films or shows yet.'
        : emptyWhy(libs, st.work.reports || {});

    // TMDB tip card: films without posters and no key yet.
    var filmsNoArt = titles.filter(function (t) { return t.kind === 'movie' && !t.poster; }).length;
    var skipped = false; try { skipped = localStorage.getItem('flux-tmdb-tip') === 'skip'; } catch (e) { }
    d.tip = !st.tmdb && !skipped && filmsNoArt > 0 && phase === 'idle' && isAdmin();
    d.tipText = plural(filmsNoArt, 'film has', 'films have') + ' no poster yet. Shows get artwork from TVmaze, and films get what Wikipedia has. A free TMDB key fills in the rest: posters, backdrops and cast.';
    d.key = S.key;
    d.keyErr = S.keyErr;
    d.keyLabel = S.keyBusy ? 'Checking…' : 'Test and save';
    d.typeKey = function (e) { S.key = e.target.value; };
    d.saveKey = function () {
      if (S.keyBusy) return;
      set({ keyBusy: true, keyErr: '' });
      api('/api/settings/tmdb', { method: 'PUT', body: { key: S.key } }).then(function () { set({ keyBusy: false, key: '' }); return poll(); })
        .catch(function (e) { set({ keyBusy: false, keyErr: e.message }); });
    };
    d.skipTip = function () { try { localStorage.setItem('flux-tmdb-tip', 'skip'); } catch (e) { } redraw(); };
    return d;
  };


  PAGES.setup = function () {
    var st = S.status, d = {};
    var step = S.step || 0;
    var WM = ['Welcome', 'Admin', 'Media', 'Posters', 'Ready'];
    d.wm = WM[step];
    d.stepLabel = step === 0 ? 'Setup' : 'Step ' + step + ' of 4';
    for (var k = 1; k <= 4; k++) d['s' + k] = step > k ? 'done' : step === k ? 'cur' : '';
    d.s4 = step === 4 ? 'cur' : '';
    for (var i = 0; i < 5; i++) d['st' + i] = step === i;
    d.version = st ? st.version : '';
    d.hostNote = st ? (st.libraries.length ? plural(st.libraries.length, 'folder', 'folders') + ' already added' : 'No folders added yet') : '';
    d.showBack = step > 0; d.noBack = step === 0;
    d.showSkip = step === 3;
    d.hint = step === 2 ? 'You can add or remove folders any time in the Library' : step === 1 ? 'Only the admin can download and change the server' : '';

    // Step 1: the admin profile (the first profile on this server).
    var me = S.me, done = !!(me && me.admin);
    d.adminForm = !done; d.adminDone = done;
    d.adminTitle = done ? 'You\'re the admin' : 'Who runs this server?';
    d.adminSub = done ? 'This browser is signed in as the admin. Carry on.' : 'Make the admin profile. It is the only one that can download, add folders and change settings, so it has a password.';
    S.aColor = S.aColor || 0;
    d.aName = S.aName || ''; d.aPass = S.aPass || ''; d.aPass2 = S.aPass2 || '';
    d.typeAName = function (e) { S.aName = e.target.value; };
    d.typeAPass = function (e) { S.aPass = e.target.value; };
    d.typeAPass2 = function (e) { S.aPass2 = e.target.value; };
    d.swatches = PCOLS.map(function (c, i) {
      return { bg: c[1], label: ['Amber', 'Teal', 'Pink', 'Blue', 'Green', 'Coral'][i], cls: i === S.aColor ? 'on' : '', pick: function () { set({ aColor: i }); } };
    });
    if (done) { var pc = pcol(me.color); d.aStyle = 'background:' + pc[0] + ';color:' + pc[1]; d.aInitial = me.name.charAt(0).toUpperCase(); d.aDoneName = me.name; }
    function makeAdmin() {
      var name = (S.aName || '').trim();
      if (!name) return set({ err: 'Type your name.' });
      if ((S.aPass || '').length < 6) return set({ err: 'The password needs at least 6 characters.' });
      if (S.aPass !== S.aPass2) return set({ err: 'The two passwords are different.' });
      set({ busy: true, err: '' });
      api('/api/profiles', { method: 'POST', body: { name: name, secret: S.aPass, color: S.aColor } }).then(function (v) {
        try { sessionStorage.setItem('flux-who', String(v.profile.id)); } catch (e) { }
        S.me = v.profile; S.nProfiles = 1; S.aPass = S.aPass2 = '';
        loadSuggest();
        set({ busy: false, step: 2 });
      }).catch(function (e) { set({ busy: false, err: e.message }); });
    }
    function go(n) { set({ step: n, err: '' }); }
    d.back = function () { go(step - 1); };
    d.skip = function () { go(step + 1); };

    // Step 2: folders
    var libs = st ? st.libraries : [];
    var have = {};
    libs.forEach(function (l) { have[l.path] = l; });
    var rows = libs.map(function (l) {
      return { path: l.path, kind: l.kind === 'movies' ? 'Films' : l.kind === 'tv' ? 'TV' : 'Both', note: 'Already added · ' + plural(l.files, 'file', 'files'), cls: 'on', toggle: function () { } };
    });
    (S.suggest || []).forEach(function (f) {
      if (have[f.path] || f.added) return;
      var off = S.untick && S.untick[f.path];
      rows.push({
        path: f.path, kind: f.kind === 'tv' ? 'TV' : 'Films',
        note: nice(f.videos) + (f.videos >= 2000 ? '+' : '') + ' video files',
        cls: off ? '' : 'on',
        toggle: function () { S.untick = S.untick || {}; S.untick[f.path] = !off; redraw(); }
      });
    });
    d.folders = rows;
    d.noFolders = S.suggest !== null && !rows.length;
    d.mediaSub = S.suggest === null ? 'Looking through /DATA…' : rows.length ? 'Flux looked through /DATA and found these. Untick anything that isn\'t films or TV.' : 'Tell Flux where your films and shows are.';
    d.other = S.other; d.err = S.err;
    d.typeOther = function (e) { S.other = e.target.value; };
    d.addOther = function () {
      addFolder(S.other.trim(), 'mixed').then(function () { set({ other: '', err: '' }); })
        .catch(function (e) { set({ err: e.message }); });
    };

    // Step 3: TMDB key
    d.key = S.key;
    d.typeKey = function (e) { S.key = e.target.value; };
    d.testLabel = S.keyBusy ? 'Testing…' : 'Test';
    d.keyOk = !!(st && st.tmdb) && !S.keyErr;
    d.resCls = d.keyOk ? 'good' : '';
    d.resText = S.keyErr || (d.keyOk ? 'Key works. Films will get posters from TMDB.' : '');
    d.testKey = function () {
      if (S.keyBusy) return;
      set({ keyBusy: true, keyErr: '' });
      api('/api/settings/tmdb', { method: 'PUT', body: { key: S.key } }).then(function () { set({ keyBusy: false, key: '' }); return poll(); })
        .catch(function (e) { set({ keyBusy: false, keyErr: e.message }); });
    };

    // Step 4: summary
    var films = st ? st.movies : 0, shows = st ? st.shows : 0;
    d.libSummary = plural(libs.length, 'folder', 'folders') + ' · ' + plural(films, 'film', 'films') + ' and ' + plural(shows, 'show', 'shows') + ' so far';
    d.libSub = 'Flux only reads these folders. It never renames or moves your files.';
    d.metaSummary = 'Posters and details from ' + (st && st.tmdb ? 'TMDB, TVmaze and Wikipedia' : 'TVmaze, Wikidata and Wikipedia');
    d.metaSub = st && st.tmdb ? 'Using your TMDB key for films' : 'Add a TMDB key any time from the tip in the Library';
    var w = st ? st.work : { phase: 'idle' };
    if (w.phase === 'scanning') { d.scanTitle = 'Scanning your folders'; d.scanNote = nice(w.files_seen) + ' files so far'; d.scanPct = '30%'; }
    else if (w.phase === 'matching') { d.scanTitle = 'Finding posters and details'; d.scanNote = nice(w.matched) + ' of ' + nice(w.to_match); d.scanPct = Math.round(100 * w.matched / Math.max(1, w.to_match)) + '%'; }
    else { d.scanTitle = libs.length ? 'Library is up to date' : 'No folders yet'; d.scanNote = st ? plural(st.files, 'file', 'files') : ''; d.scanPct = libs.length ? '100%' : '0%'; }

    d.nextCls = S.busy ? 'off' : '';
    d.nextLabel = step === 0 ? 'Get started' : step === 4 ? 'Go to Home' : S.busy ? (step === 1 ? 'Saving…' : 'Adding…') : step === 1 && !done ? 'Create admin' : 'Continue';
    d.profSummary = me ? 'Signed in as ' + me.name + ', the admin' : 'Admin profile';
    d.next = function () {
      if (S.busy) return;
      if (step === 1) {
        if (S.me && S.me.admin) go(2); else makeAdmin();
        return;
      }
      if (step === 2) {
        var todo = (S.suggest || []).filter(function (f) { return !have[f.path] && !f.added && !(S.untick && S.untick[f.path]); });
        set({ busy: true, err: '' });
        todo.reduce(function (p, f) { return p.then(function () { return addFolder(f.path, f.kind); }); }, Promise.resolve())
          .then(function () { set({ busy: false, step: 3 }); })
          .catch(function (e) { set({ busy: false, err: e.message }); });
        return;
      }
      if (step === 4) {
        api('/api/setup/done', { method: 'POST' }).then(function () { location.href = '/'; });
        return;
      }
      go(step + 1);
    };
    return d;
  };

  // One release in a search answer: Download sends it to Flux's own download
  // engine; Copy gives the magnet link to another app. ctx says what it is for.
  S.dlBusy = {}; S.dlDone = {}; S.dlErr = {};
  function hitRow(h, key, ctx) {
    var torrent = h.kind === 'torrent' && (h.magnet || h.link);
    var id = (h.magnet || h.link || key);
    return {
      title: h.title, res: h.resolution || '', seeds: h.kind === 'torrent' ? nice(h.seeders) : '·',
      meta: [h.source, h.size ? size(h.size) : '', h.added ? ago(h.added) : '', h.kind === 'usenet' ? 'Usenet' : h.kind === 'stream' ? 'Stream' : ''].filter(Boolean).join(' · '),
      magnet: h.magnet || '', link: !torrent && h.link ? h.link : '',
      canDl: !!torrent && !S.dlDone[id], dlDone: !!S.dlDone[id], err: S.dlErr[id] || '',
      // Only the admin downloads; everyone else asks the admin.
      dlLabel: S.dlBusy[id] ? (isAdmin() ? 'Adding…' : 'Asking…') : isAdmin() ? 'Download' : 'Ask to download',
      doneLabel: S.dlDone[id] === 'asked' ? 'Asked the admin ›' : 'On its way ›',
      doneHref: S.dlDone[id] === 'asked' ? '/wishlist#requests' : '/wishlist',
      dl: function () {
        if (S.dlBusy[id]) return;
        S.dlBusy[id] = true; S.dlErr[id] = ''; redraw();
        var body = { magnet: h.magnet || null, link: h.magnet ? null : h.link, name: h.title, size: h.size || null };
        if (ctx) { body.kind = ctx.kind; body.title = ctx.title; body.year = ctx.year || null; body.poster = ctx.poster || null; body.wish_id = ctx.wish_id || null; }
        api('/api/downloads', { method: 'POST', body: body })
          .then(function (v) { S.dlBusy[id] = false; S.dlDone[id] = v && v.requested ? 'asked' : true; redraw(); if (page === 'wishlist') { loadDls(); loadReqs(); loadWish(); } })
          .catch(function (e) { S.dlBusy[id] = false; S.dlErr[id] = e.message; redraw(); });
      },
      copyLabel: S.copied === key ? 'Copied' : 'Copy',
      copy: function () {
        var done = function () { set({ copied: key }); setTimeout(function () { if (S.copied === key) set({ copied: null }); }, 2000); };
        if (navigator.clipboard && window.isSecureContext) navigator.clipboard.writeText(h.magnet).then(done);
        else { var t = document.createElement('textarea'); t.value = h.magnet; document.body.appendChild(t); t.select(); try { document.execCommand('copy'); } catch (er) { } t.remove(); done(); }
      }
    };
  }

  // ---------- downloads (Wishlist › On its way) ----------
  var dlTimer = null;
  function loadDls() {
    clearTimeout(dlTimer);
    return api('/api/downloads').then(function (v) {
      S.dls = v; S.dlActErr = '';
      var busy = v.items.some(function (x) { return x.state !== 'done' && x.state !== 'failed'; });
      dlTimer = setTimeout(function () { if (document.hidden) { dlTimer = setTimeout(loadDls, 5000); } else loadDls(); }, busy ? 2000 : 15000);
      redraw();
    }).catch(function () { dlTimer = setTimeout(loadDls, 10000); });
  }
  function rate(bps) { return bps >= 1048576 ? (bps / 1048576).toFixed(1) + ' MB/s' : Math.round((bps || 0) / 1024) + ' KB/s'; }
  function left(sec) {
    if (sec < 90) return 'under 2 min left';
    var m = Math.round(sec / 60);
    if (m < 90) return 'about ' + m + ' min left';
    var h = Math.round(m / 60);
    return h < 48 ? 'about ' + plural(h, 'hour', 'hours') + ' left' : 'about ' + plural(Math.round(h / 24), 'day', 'days') + ' left';
  }
  function dlAct(x, what) {
    var req = what === 'remove' ? api('/api/downloads/' + x.id, { method: 'DELETE' }) : api('/api/downloads/' + x.id + '/' + what, { method: 'POST' });
    return req.then(loadDls).catch(function (e) { set({ dlActErr: e.message }); });
  }
  function dlRow(x) {
    var pct = x.total ? Math.min(100, Math.floor(100 * x.done / x.total)) : 0;
    var o = {
      title: x.title ? x.title + (x.year && x.kind === 'movie' ? ' (' + x.year + ')' : '') : x.name,
      name: x.name, bg: art(x.poster, x.title || x.name),
      meta: [x.title ? x.name : '', x.kind === 'show' ? 'Show' : x.kind === 'movie' ? 'Film' : '', x.total ? size(x.total) : ''].filter(Boolean).join(' · '),
      pct: (x.state === 'done' ? 100 : pct) + '%', ssCls: '', barCls: '', note: '',
      canPause: x.state === 'downloading' || x.state === 'starting', canResume: x.state === 'paused' || x.state === 'failed',
      resumeLabel: x.state === 'failed' ? 'Try again' : 'Resume',
      pause: function () { dlAct(x, 'pause'); }, resume: function () { dlAct(x, 'resume'); }
    };
    var rmKey = 'dl' + x.id;
    var done = x.state === 'done';
    o.rmLabel = S.confirm === rmKey ? (done ? 'Clear' : 'Delete it? Click again') : done ? 'Clear' : 'Remove';
    o.rmCls = 'rm' + (S.confirm === rmKey ? ' on' : '');
    o.remove = done ? function () { dlAct(x, 'remove'); } : confirmClick(rmKey, function () { dlAct(x, 'remove'); });
    if (x.state === 'starting') { o.status = 'Getting ready'; o.note = x.problem || 'Asking other people for the file list'; o.barCls = 'dim'; }
    else if (x.state === 'downloading') {
      o.status = 'Downloading';
      o.note = x.speed ? rate(x.speed) + (x.eta != null ? ' · ' + left(x.eta) : '') + (x.peers ? ' · ' + plural(x.peers, 'person', 'people') : '')
        : x.peers ? 'Connected to ' + plural(x.peers, 'person', 'people') + ', waiting for data' : 'Looking for people sharing it';
    }
    else if (x.state === 'paused') { o.status = 'Paused'; o.note = x.total ? size(x.done) + ' of ' + size(x.total) : ''; o.barCls = 'dim'; }
    else if (x.state === 'organizing') { o.status = 'Organizing'; o.note = 'Renaming and moving it into your library'; o.barCls = 'dim'; }
    else if (done) {
      o.status = 'In your library'; o.ssCls = 'ok'; o.barCls = 'ok';
      var to = (x.filed_to || [])[0] || '';
      o.note = to ? to.replace(/\/[^/]*$/, '') : 'Finished ' + ago(x.finished_at);
    }
    else { o.status = 'Problem'; o.ssCls = 'warn'; o.barCls = 'warn'; o.note = x.problem || 'Something went wrong.'; }
    return o;
  }

  // ---------- Explore and wishlist ----------
  function loadExplore() {
    return api('/api/explore').then(function (v) { set({ explore: v, exploreErr: '' }); })
      .catch(function (e) { set({ exploreErr: e.message }); });
  }
  function loadWish() {
    // The admin also finds releases for what the other profiles asked for.
    if (isAdmin()) api('/api/wishlist/others').then(function (v) { set({ others: v }); }).catch(function () { });
    return api('/api/wishlist').then(function (v) { set({ wish: v }); }).catch(function () { });
  }
  // "See all" (/explore?list=trending): one whole list, the next page loads as you near the end.
  var LIST = page === 'explore' ? new URLSearchParams(location.search).get('list') || '' : '';
  var XL = { items: [], keys: {}, page: 0, more: true, busy: false, err: '', title: '', sub: '' };
  function loadList() {
    if (!LIST || XL.busy || !XL.more) return;
    XL.busy = true; XL.err = ''; redraw();
    api('/api/explore/' + encodeURIComponent(LIST) + '?page=' + (XL.page + 1)).then(function (v) {
      XL.busy = false; XL.page = v.page || XL.page + 1;
      XL.title = v.title || XL.title; XL.sub = v.sub || XL.sub;
      var fresh = (v.items || []).filter(function (t) { if (XL.keys[t.key]) return false; XL.keys[t.key] = 1; return true; });
      XL.items = XL.items.concat(fresh);
      XL.more = !!v.more && (v.items || []).length > 0;
      redraw();
      setTimeout(nearEnd, 60);
    }).catch(function (e) { XL.busy = false; XL.err = e.message; redraw(); });
  }
  function nearEnd() {
    var se = document.scrollingElement || document.documentElement;
    if (window.innerHeight + (window.scrollY || se.scrollTop || 0) > se.scrollHeight - 1400) loadList();
  }
  // After a wishlist change, update the marks on the cards already loaded.
  function remarkList() {
    return api('/api/wishlist').then(function (ws) {
      var by = {};
      (ws || []).forEach(function (w) { by[w.key] = { id: w.id, state: w.state }; });
      XL.items.forEach(function (t) { if (by[t.key]) t.wish = by[t.key]; else delete t.wish; });
      redraw();
    }).catch(function () { });
  }
  function wishAct(t, state) {
    S.open = '';
    var done = function () { return LIST ? remarkList() : page === 'explore' ? loadExplore() : loadWish(); };
    if (state === 'remove') return api('/api/wishlist/' + t.wish.id, { method: 'DELETE' }).then(done);
    if (t.wish) return api('/api/wishlist/' + t.wish.id, { method: 'PATCH', body: { state: state } }).then(done);
    return api('/api/wishlist', { method: 'POST', body: { item: t, state: state } }).then(done);
  }
  function shortDay(s) { return s ? new Date(s + 'T00:00:00').toLocaleDateString('en-GB', { day: 'numeric', month: 'short' }) : ''; }
  var RIB = { add: 'M12 6v12M6 12h12', on: 'M6.5 12.5l4 4 7-8.5', saved: 'M8 5h8v14l-4-3-4 3z' };
  function exploreCard(t, row) {
    var key = 'ex:' + row + ':' + t.key;
    var inLib = t.library_id != null;
    var state = t.wish ? t.wish.state : '';
    var future = t.date && new Date(t.date) > new Date();
    var meta = [row === 'soon' || future ? shortDay(t.date) : t.year, t.episode || '', t.kind === 'show' ? 'Show' : 'Film'].filter(Boolean).join(' · ');
    var opts = state ? [
      state === 'get' ? { label: 'Save for later instead', note: isAdmin() ? 'Flux stops looking for it' : 'The admin stops looking for it', go: function () { wishAct(t, 'saved'); } }
        : { label: 'Get it', note: isAdmin() ? 'Flux looks for a release' : 'The admin gets it for you', go: function () { wishAct(t, 'get'); } },
      { label: 'Remove from wishlist', note: '', go: function () { wishAct(t, 'remove'); } }
    ] : [
      { label: 'Get it', note: !isAdmin() ? 'The admin gets it for you' : future ? 'Flux looks for it once it\'s out' : 'Flux looks for a release', go: function () { wishAct(t, 'get'); } },
      { label: 'Save for later', note: 'On your wishlist, nothing downloads', go: function () { wishAct(t, 'saved'); } }
    ];
    return {
      title: t.title, bg: art(t.poster, t.title), noart: !t.poster, rating: t.rating ? Number(t.rating).toFixed(1) : '', meta: meta,
      href: inLib ? href({ kind: t.kind, id: t.library_id }) : t.link || '#', target: inLib ? '_self' : '_blank',
      inLib: inLib, canWish: !inLib,
      ribCls: state === 'get' ? 'on' : state, ribPath: state === 'get' ? RIB.on : state === 'saved' ? RIB.saved : RIB.add,
      ribAria: state === 'get' ? 'On your wishlist' : state === 'saved' ? 'Saved for later' : 'Add to wishlist',
      ribGo: function () { set({ open: S.open === key ? '' : key }); },
      menu: S.open === key, opts: opts
    };
  }
  PAGES.wishlist = function () {
    var d = { work: workText() };
    var list = S.wish || [];
    S.finds = S.finds || {};
    function row(w) {
      var f = S.finds[w.id];
      var by = w.by ? w.by.name + ' wants this' : '';
      var rmKey = 'wish' + w.id;
      var o = {
        title: w.title, bg: art(w.poster, w.title),
        meta: [by, w.year, w.kind === 'show' ? 'Show' : 'Film', w.library_id != null ? 'Already in your library' : ''].filter(Boolean).join(' · '),
        rmLabel: S.confirm === rmKey ? 'Remove? Click again' : 'Remove', rmCls: 'rm' + (S.confirm === rmKey ? ' on' : ''),
        remove: confirmClick(rmKey, function () { wishAct(w, 'remove'); }),
        get: function () { wishAct(w, 'get'); }, later: function () { wishAct(w, 'saved'); }
      };
      o.note = !f ? 'Added ' + ago(w.added_at) : f.busy ? 'Searching your indexers…' : f.err ? f.err
        : (f.res.hits.length ? plural(f.res.hits.length, 'release', 'releases') + ' found' : 'No releases found yet') +
          (f.res.sources.length ? ' · ' + f.res.sources.map(function (x) { return x.name + ': ' + (x.problem || x.found); }).join(' · ') : ' · no indexers are on');
      o.noteCls = f && f.err ? 'warn' : '';
      o.open = !!(f && f.open && f.res);
      var ctx = { kind: w.kind, title: w.title, year: w.year, poster: w.poster, wish_id: w.id };
      o.hits = o.open ? f.res.hits.slice(0, 25).map(function (h, i) { return hitRow(h, 'w' + w.id + ':' + i, ctx); }) : [];
      o.findLabel = f && f.busy ? 'Searching…' : o.open ? 'Hide releases' : 'Find releases';
      o.find = function () {
        if (f && f.busy) return;
        if (f && f.res) { f.open = !f.open; redraw(); return; }
        var q = w.title + (w.kind === 'movie' && w.year ? ' ' + w.year : '');
        var url = '/api/search?q=' + encodeURIComponent(q) + '&kind=' + w.kind + (w.ids && w.ids.imdb ? '&imdb=' + w.ids.imdb : '');
        S.finds[w.id] = { busy: true }; redraw();
        api(url).then(function (r) { S.finds[w.id] = { res: r, open: true }; redraw(); })
          .catch(function (e) { S.finds[w.id] = { err: e.message }; redraw(); });
      };
      return o;
    }
    var dls = S.dls ? S.dls.items : [];
    d.dls = dls.map(dlRow);
    d.anyDl = dls.length > 0; d.noDl = !!S.dls && !dls.length;
    var active = dls.filter(function (x) { return x.state === 'downloading'; });
    var speed = active.reduce(function (a, x) { return a + (x.speed || 0); }, 0);
    d.dlSub = S.dlActErr ? S.dlActErr : active.length ? plural(active.length, 'download', 'downloads') + ' running' + (speed ? ' · ' + rate(speed) : '') : 'Downloads and where they were filed';
    reqVals(d);
    d.get = list.filter(function (w) { return w.state === 'get'; }).map(row);
    d.others = isAdmin() ? (S.others || []).map(row) : [];
    d.anyOthers = d.others.length > 0;
    d.getSub = isAdmin() ? 'You pressed Get it. Find releases for these on your indexers.' : 'You pressed Get it. The admin finds a release and downloads it for you.';
    d.noDlText = isAdmin() ? 'Nothing downloading. Press Find releases on anything you\'re looking for, then Download.' : 'Nothing downloading right now.';
    d.saved = list.filter(function (w) { return w.state === 'saved'; }).map(row);
    d.anyGet = d.get.length > 0; d.noGet = !!S.wish && !d.anyGet;
    d.anySaved = d.saved.length > 0; d.noSaved = !!S.wish && !d.anySaved;
    return d;
  };

  // ---------- download requests (Wishlist › Requests) ----------
  function loadReqs() {
    return api('/api/requests').then(function (v) { S.reqs = v; S.meReqs = v.filter(function (r) { return r.state === 'waiting'; }).length; redraw(); }).catch(function () { });
  }
  S.reqBusy = {};
  function reqAct(r, what) {
    if (S.reqBusy[r.id]) return;
    S.reqBusy[r.id] = what; S.reqErr = ''; redraw();
    var req = what === 'cancel' ? api('/api/requests/' + r.id, { method: 'DELETE' }) : api('/api/requests/' + r.id + '/' + what, { method: 'POST' });
    req.then(function () { S.reqBusy[r.id] = ''; if (what === 'approve') loadDls(); return loadReqs(); })
      .catch(function (e) { S.reqBusy[r.id] = ''; set({ reqErr: e.message }); });
  }
  function reqVals(d) {
    var list = S.reqs || [], admin = isAdmin();
    d.reqs = list.map(function (r) {
      var rmKey = 'req' + r.id, waiting = r.state === 'waiting';
      var who = admin ? r.by.name + ' asked ' + ago(r.at) : 'You asked ' + ago(r.at);
      var o = {
        title: r.title ? r.title + (r.year && r.kind === 'movie' ? ' (' + r.year + ')' : '') : r.name, name: r.name,
        bg: art(r.poster, r.title || r.name),
        meta: [who, r.title ? r.name : '', r.size ? size(r.size) : ''].filter(Boolean).join(' · '),
        canDecide: admin && waiting, canCancel: !admin || !waiting,
        approveLabel: S.reqBusy[r.id] === 'approve' ? 'Starting…' : 'Approve',
        approve: function () { reqAct(r, 'approve'); }, decline: function () { reqAct(r, 'decline'); },
        rmLabel: S.confirm === rmKey ? (waiting ? 'Take it back? Click again' : 'Clear? Click again') : waiting ? 'Take back' : 'Clear',
        rmCls: 'rm' + (S.confirm === rmKey ? ' on' : ''),
        cancel: confirmClick(rmKey, function () { reqAct(r, 'cancel'); })
      };
      o.note = waiting ? (admin ? 'Nothing downloads until you approve it' : 'Waiting for the admin') : r.state === 'approved' ? 'Approved · on its way' : 'Declined';
      o.noteCls = r.state === 'approved' ? 'ok' : r.state === 'declined' ? 'warn' : '';
      return o;
    });
    d.anyReq = d.reqs.length > 0;
    var wait = list.filter(function (r) { return r.state === 'waiting'; }).length;
    d.reqSub = S.reqErr ? S.reqErr : admin ? (wait ? plural(wait, 'download', 'downloads') + ' waiting for you. Approve to start, or decline.' : 'What profiles asked for lately')
      : 'Downloads you asked for. The admin approves them.';
  }

  PAGES.explore = function () {
    var d = { work: workText() };
    var v = S.explore;
    d.tip = !!v && v.source !== 'tmdb' && isAdmin();
    d.msgTitle = S.exploreErr ? 'Explore can\'t load right now' : 'Loading what\'s new…';
    d.msg = S.exploreErr ? S.exploreErr : !v ? 'This takes a few seconds the first time.' : '';
    if (v && !v.sections.some(function (x) { return x.items.length; })) { d.msgTitle = 'Nothing to show yet'; d.msg = 'The lists came back empty. Flux asks again in a few hours.'; }
    d.rows = v ? v.sections.filter(function (x) { return x.items.length; }).map(function (sec) {
      return { title: sec.title, sub: sec.sub, all: '/explore?list=' + encodeURIComponent(sec.id), left: pageRow(-1), right: pageRow(1), items: sec.items.map(function (t) { return exploreCard(t, sec.id); }) };
    }) : [];
    d.listMode = !!LIST; d.rowsMode = !LIST;
    if (LIST) {
      d.gridTitle = XL.title || 'Loading…';
      d.gridSub = XL.sub;
      d.grid = XL.items.map(function (t) { return exploreCard(t, LIST); });
      d.gridNote = XL.err ? XL.err : XL.busy ? 'Loading more…' : XL.more ? '' : XL.items.length ? 'That\'s the whole list.' : 'This list is empty right now.';
      d.gridNoteCls = XL.err ? 'warn' : '';
    }
    return d;
  };

  PAGES.server = function () {
    var st = S.status, d = {};
    var libs = st ? st.libraries : [];
    var w = st ? st.work : { phase: 'idle' };
    var sy = S.sys;
    d.noFolders = !!st && !libs.length;
    d.reqWaiting = S.meReqs ? plural(S.meReqs, 'download request', 'download requests') + ' waiting' : '';
    var needs = (d.noFolders ? 1 : 0) + (sy && !sy.sources ? 1 : 0) + (S.meReqs ? 1 : 0);
    d.needsCount = needs ? (needs === 1 ? '1 thing needs you' : needs + ' things need you') : 'All set';
    d.allSet = !!sy && !needs;
    d.sys = sysVals(sy, st);
    d.metaNote = 'TVmaze, Wikidata' + (st && st.tmdb ? ', TMDB (your key)' : '');
    if (!st) { d.jobTitle = 'Library'; d.jobText = 'Checking…'; }
    else if (!libs.length) { d.jobTitle = 'First library scan'; d.jobText = 'Waiting for a media folder.'; d.jobBtn = true; }
    else if (w.phase !== 'idle') { d.jobTitle = w.phase === 'scanning' ? 'Library scan' : 'Matching titles'; d.jobText = workText(); }
    else {
      d.jobTitle = 'Library is up to date';
      d.jobText = plural(st.movies, 'film', 'films') + ', ' + plural(st.shows, 'show', 'shows') + ' in ' + plural(st.files, 'file', 'files') +
        (w.last_scan ? ' · last scan ' + new Date(w.last_scan * 1000).toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' }) : '') +
        (w.problem ? ' · ' + w.problem : '');
      d.jobScan = true;
    }
    d.scanNow = function () { api('/api/scan', { method: 'POST' }).then(poll); };
    return d;
  };

  // ---------- server page: live machine details ----------
  var HIST = { cpu: [], mem: [], rx: [], tx: [] };
  function loadSys() {
    return api('/api/system').then(function (v) {
      var l = v.live;
      function push(k, x) { HIST[k].push(x || 0); if (HIST[k].length > 13) HIST[k].shift(); }
      push('cpu', l.cpu.percent);
      push('mem', l.memory.total ? 100 * l.memory.used / l.memory.total : 0);
      push('rx', l.net.rx_bits); push('tx', l.net.tx_bits);
      set({ sys: v });
    }).catch(function () { });
  }
  function spark(list, max) {
    if (!list.length) return { line: '', area: '' };
    var m = max || Math.max.apply(null, list.concat([1]));
    var pts = list.length === 1 ? [list[0], list[0]] : list;
    var step = 400 / (pts.length - 1);
    var line = pts.map(function (x, i) { return (i ? 'L' : 'M') + (i * step).toFixed(1) + ' ' + (66 - 56 * Math.min(1, x / m)).toFixed(1); }).join(' ');
    return { line: line, area: line + ' L400 72 L0 72 Z' };
  }
  function gb(b) { return b ? (b / 1073741824).toFixed(1) : '0'; }
  function mbit(b) { var m = (b || 0) / 1e6; return m >= 10 ? Math.round(m) : m.toFixed(1); }
  function since(sec) {
    var m = Math.floor(sec / 60), h = Math.floor(m / 60), dd = Math.floor(h / 24);
    return dd ? plural(dd, 'day', 'days') : h ? plural(h, 'hour', 'hours') : m ? plural(m, 'minute', 'minutes') : 'less than a minute';
  }
  function sysVals(v, st) {
    if (!v) return { liveSub: 'Reading…', cpu: '–', mem: '–', rx: '–', tx: '–', gpu: '–', diskSub: 'Reading…', disks: [], svcs: [], logs: [] };
    var l = v.live, o = {};
    o.noSources = !v.sources;
    o.liveSub = 'Live, last minute';
    o.cpuLab = 'CPU' + (l.cpu.name ? ' · ' + l.cpu.name : '');
    o.cpu = Math.round(l.cpu.percent);
    o.cpuNote = plural(l.cpu.cores, 'core', 'cores') + (l.cpu.temp ? ' · ' + Math.round(l.cpu.temp) + ' °C' : '');
    var c = spark(HIST.cpu, 100); o.cpuLine = c.line; o.cpuArea = c.area;
    o.mem = gb(l.memory.used); o.memOf = 'of ' + Math.round((l.memory.total || 0) / 1073741824) + ' GB';
    o.memNote = l.memory.flux ? 'Flux uses ' + size(l.memory.flux) : '';
    var m = spark(HIST.mem, 100); o.memLine = m.line; o.memArea = m.area;
    o.gpu = l.gpu ? 'Shared with Flux' : 'Not shared';
    o.gpuNote = l.gpu ? 'Flux converts video on the CPU for now. Using this GPU comes in a later update.' : 'Flux converts video on the CPU when a browser can\'t play a file.';
    o.rx = mbit(l.net.rx_bits); o.tx = mbit(l.net.tx_bits);
    var top = Math.max.apply(null, HIST.rx.concat(HIST.tx, [1]));
    var r = spark(HIST.rx, top), t = spark(HIST.tx, top);
    o.rxLine = r.line; o.rxArea = r.area; o.txLine = t.line;

    var disks = v.disks || [];
    var free = disks.reduce(function (a, k) { return a + k.free; }, 0);
    var media = disks.reduce(function (a, k) { return a + k.media; }, 0);
    o.diskSub = disks.length ? plural(disks.length, 'drive', 'drives') + ' Flux can see, ' + size(free) + ' free' + (media ? ' · ' + size(media) + ' of films and TV' : '') : 'Reading…';
    o.hasDisks = disks.length > 0;
    o.noDisks = disks.length ? '' : 'Flux can\'t read the size of its drives.';
    o.disks = disks.map(function (k) {
      var used = Math.max(0, k.total - k.free);
      var mp = k.total ? 100 * Math.min(k.media, used) / k.total : 0;
      var op = k.total ? Math.max(0, 100 * used / k.total - mp) : 0;
      var what = k.libraries.length ? k.libraries.join(', ') : '';
      if (k.flux_data) what = what ? what + ' · Flux settings' : 'Flux settings and database';
      return { name: k.mount, note: what, media: mp.toFixed(2), other: op.toFixed(2), free: size(k.free) || '0 B', total: size(k.total) };
    });

    var tmdb = st && st.tmdb;
    o.svcs = [
      { name: 'Flux server', note: 'Version ' + (st ? st.version : '') + ' · up ' + since(v.uptime), dot: 'ok' },
      { name: 'Database', note: 'SQLite · ' + size(v.db_size), dot: 'ok' },
      { name: 'Library scanner', note: st && st.work.phase !== 'idle' ? workText() : (st && st.libraries.length ? 'Watching ' + plural(st.libraries.length, 'folder', 'folders') : 'No folders yet'), dot: st && st.libraries.length ? 'ok' : 'warn' },
      { name: 'Metadata', note: 'TVmaze, Wikidata' + (tmdb ? ', TMDB (your key)' : ''), dot: st && st.work.problem ? 'warn' : 'ok' },
      { name: 'Download sources', note: v.sources ? v.sources_on + ' of ' + plural(v.sources, 'source', 'sources') + ' on' : 'None added yet', dot: v.sources_on ? 'ok' : 'warn' },
      { name: 'Downloads', note: 'Coming in a later update', dot: 'off' },
      { name: 'Playback', note: 'Plays files as they are, or converts them with ffmpeg when a browser can\'t', dot: 'ok' },
      { name: 'Subtitles', note: 'Coming in a later update', dot: 'off' }
    ];
    var logs = (v.logs || []).slice(-60).reverse();
    o.noLogs = !logs.length;
    o.logs = logs.map(function (x) {
      return { at: new Date(x.at * 1000).toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit', second: '2-digit' }), area: x.area, text: x.text, cls: x.warn ? 'warn' : '' };
    });
    return o;
  }

  function detail() {
    var t = S.title;
    if (!t) return { loading: true };
    if (t.missing) return { missing: true, error: t.error };
    var d = { ok: true, title: t.title, tcls: tsize(t.title), show: t.kind === 'show' };
    d.heroBg = t.backdrop ? art(big(t.backdrop), t.title) : '';
    d.heroPz = t.backdrop ? '' : 'pz';
    d.heroPost = !t.backdrop && t.poster ? art(big(t.poster), t.title) : '';
    d.poster = art(t.poster, t.title);
    d.noart = !t.poster;
    var files = t.files || [];
    var eps = t.episodes || [];
    var owned = eps.filter(function (e) { return e.files.length; });
    var seasonsOwned = {};
    owned.forEach(function (e) { seasonsOwned[e.season] = (seasonsOwned[e.season] || 0) + 1; });
    var res = {};
    files.concat.apply(files, eps.map(function (e) { return e.files; })).forEach(function (f) { if (f.resolution) res[f.resolution] = 1; });
    var meta = [];
    if (t.year) meta.push(String(t.year));
    if (d.show) meta.push(plural(Object.keys(seasonsOwned).length, 'season', 'seasons'));
    else if (t.runtime) meta.push(runtime(t.runtime));
    (t.genres || []).slice(0, 3).forEach(function (g) { meta.push(g); });
    d.meta = meta.map(function (m) { return { text: m }; });
    if (d.show && t.status) meta.push(t.status === 'Running' ? 'Still running' : t.status);
    d.meta = meta.map(function (m) { return { text: m }; });
    d.tags = Object.keys(res).map(function (r) { return { text: r }; });
    d.rating = t.rating ? t.rating.toFixed(1) : '';
    d.ratingSrc = t.source === 'tmdb' ? 'TMDB' : t.source === 'tvmaze' ? 'TVmaze' : 'Rating';
    d.desc = t.overview || (t.matched ? '' : 'Flux hasn\'t found details for this title yet.');
    d.tagline = t.tagline || '';
    var dirs = (t.people || []).filter(function (p) { return p.role === 'Director'; }).map(function (p) { return p.name; });
    d.cred = dirs.length ? (dirs.length > 1 ? 'Directors' : 'Director') : '';
    d.credNames = dirs.join(', ');
    d.people = (t.people || []).filter(function (p) { return p.role !== 'Director' || !d.show; }).map(function (p) {
      // TVmaze has a picture of the character for many roles: show it first and the actor on hover.
      var ch = p.character_photo && p.photo && p.character_photo !== p.photo ? art(p.character_photo, p.role) : '';
      return { name: p.name, role: p.role || '', bg: art(p.photo || p.character_photo, p.name), char: ch, cls: ch ? 'dual' : '', initial: (p.photo || p.character_photo) ? '' : (p.name || '?').charAt(0) };
    });
    d.hasPeople = d.people.length > 0;
    d.castLeft = pageRow(-1);
    d.castRight = pageRow(1);
    d.source = t.source === 'tmdb' ? 'Details from TMDB' : t.source === 'tvmaze' ? 'Details from TVmaze' : t.source === 'wikidata' ? 'Details from Wikidata and Wikipedia' : 'Not matched yet';
    d.rematch = function () { api('/api/titles/' + t.id + '/rematch', { method: 'POST' }).then(function () { setTimeout(function () { loadData().then(redraw); }, 4000); }); };

    function bitrate(bytes, minutes) {
      if (!bytes || !minutes) return '';
      var mbps = bytes * 8 / (minutes * 60) / 1e6;
      return 'about ' + (mbps >= 10 ? Math.round(mbps) : mbps.toFixed(1)) + ' Mb/s';
    }
    function copyCard(list, minutes, missing) {
      if (!list.length) return { none: missing || 'Not on this server.' };
      var f = list[0], r = f.release || {};
      var dir = f.path.slice(0, f.path.length - f.name.length - 1);
      var facts = [];
      function add(k, v, x) { if (v) facts.push({ k: k, v: v, x: x || '' }); }
      add('Quality', f.resolution || 'Unknown', [f.source || r.disc, r.container].filter(Boolean).join(' · '));
      add('Video', [r.codec, r.bits].filter(Boolean).join(' · ') || '', r.hdr || '');
      add('Audio', [(r.audio || []).join(' + '), r.channels].filter(Boolean).join(' ') || r.languages || '', (r.audio || []).length || r.channels ? (r.languages || '') : '');
      add('Subtitles', r.subtitles || '');
      add('Size', size(f.size), bitrate(f.size, minutes));
      add('Runtime', minutes ? runtime(minutes) : '');
      add('Release group', r.group || '');
      add('Added', day(f.added));
      return {
        ok: true, name: f.name, size: size(f.size), dir: dir, facts: facts,
        more: list.slice(1).map(function (o) { return { name: o.name, note: [o.resolution, size(o.size)].filter(Boolean).join(' · ') }; })
      };
    }

    if (!d.show) { d.cp = copyCard(files, t.runtime); playButton(d, files[0], ''); return d; }

    // Episodes, one season at a time.
    var seasons = {};
    eps.forEach(function (e) { (seasons[e.season] = seasons[e.season] || []).push(e); });
    var nums = Object.keys(seasons).map(Number).sort(function (a, b) { return (a === 0) - (b === 0) || a - b; });
    var withFiles = nums.filter(function (n) { return seasonsOwned[n]; });
    // Until the person picks, start on the episode to watch next.
    if (S.epAuto) {
      var order = [];
      nums.filter(function (n) { return n !== 0; }).concat(nums.indexOf(0) >= 0 ? [0] : []).forEach(function (n) { seasons[n].forEach(function (e) { if (e.files.length) order.push(e); }); });
      var last = -1;
      order.forEach(function (e, i) { var f = e.files[0]; if (f.watched || f.position) last = i; });
      var nx = last < 0 ? order[0] : (!order[last].files[0].watched ? order[last] : order[last + 1] || order[last]);
      if (nx) { S.season = nx.season; S.ep = seasons[nx.season].indexOf(nx); }
      S.epAuto = false;
      setTimeout(function () { var r = document.querySelector('.erow2'), c = r && r.querySelector('.ec.cur'); if (c && r.firstElementChild) r.scrollLeft = c.offsetLeft - r.firstElementChild.offsetLeft; }, 60);
    }
    var cur = S.season !== null && seasons[S.season] ? S.season : (withFiles[0] !== undefined ? withFiles[0] : nums[0]);
    var list = seasons[cur] || [];
    var at = Math.min(S.ep, Math.max(0, list.length - 1));
    function sname(n) { return n === 0 ? 'Specials' : 'Season ' + n; }
    d.seasonName = sname(cur);
    d.seasonNote = plural((seasonsOwned[cur] || 0), 'episode', 'episodes') + ' of ' + list.length + ' here';
    d.seasonOpen = S.open === 'season';
    d.seasonToggle = function () { set({ open: S.open === 'season' ? '' : 'season' }); };
    d.seasons = nums.map(function (n) {
      return { label: sname(n), note: (seasonsOwned[n] || 0) + ' of ' + seasons[n].length, cls: n === cur ? 'on' : '', go: function () { set({ season: n, ep: 0, open: '' }); setTimeout(function () { var r = document.querySelector('.erow2'); if (r) r.scrollLeft = 0; }, 0); } };
    });
    d.eps = list.map(function (e, i) {
      var here = e.files.length > 0, f = e.files[0] || {};
      var pct = f.watched ? 100 : f.position && f.duration ? Math.round(100 * f.position / f.duration) : 0;
      return {
        pct: pct ? pct + '%' : '',
        cls: (i === at ? 'cur' : '') + (here ? '' : ' dim'),
        bg: art(e.still, (e.name || '') + e.episode),
        pick: function () { set({ ep: i }); },
        num: 'Episode ' + e.episode + (e.runtime ? ' · ' + e.runtime + ' min' : ''),
        name: e.name || 'Episode ' + e.episode,
        desc: e.overview || '',
        state: here ? (f.watched ? 'Watched' : pct ? Math.max(1, Math.round((f.duration - f.position) / 60)) + ' min left' : (f.resolution || 'On this server')) : (e.airdate && new Date(e.airdate) > new Date() ? 'Airs ' + airday(e.airdate) : 'Not on this server'),
        here: here
      };
    });
    d.prev = pageRow(-1);
    d.next = pageRow(1);
    var e = list[at];
    d.epTag = e ? 'S' + e.season + ' · E' + e.episode + (e.name ? ' ' + e.name : '') : '';
    playButton(d, e && e.files[0], e ? 'S' + e.season + ' · E' + e.episode : '');
    d.cp = e ? copyCard(e.files, e.runtime || t.runtime, e.airdate && new Date(e.airdate) > new Date() ? 'This episode airs ' + airday(e.airdate) + '.' : 'This episode isn\'t on this server.') : { none: 'Pick an episode above.' };
    d.hasEps = list.length > 0;
    return d;
  }
  // ---------- settings ----------
  var STABS = [['media', 'Media'], ['downloads', 'Downloads'], ['metadata', 'Metadata'], ['playback', 'Playback'], ['about', 'About']];
  var LANGS = [['original', 'Original language'], ['en', 'English'], ['pt', 'Portuguese'], ['es', 'Spanish'], ['fr', 'French'], ['de', 'German'],
    ['it', 'Italian'], ['nl', 'Dutch'], ['pl', 'Polish'], ['sv', 'Swedish'], ['tr', 'Turkish'], ['ja', 'Japanese'], ['ko', 'Korean'], ['zh', 'Chinese'], ['hi', 'Hindi'], ['ar', 'Arabic']];
  var KINDS = { movies: 'Films', tv: 'TV', mixed: 'Films and TV' };
  function ago(ts) {
    if (!ts) return '';
    var m = Math.round((Date.now() / 1000 - ts) / 60);
    if (m < 1) return 'just now';
    if (m < 60) return plural(m, 'minute', 'minutes') + ' ago';
    var h = Math.round(m / 60);
    return h < 24 ? plural(h, 'hour', 'hours') + ' ago' : day(ts);
  }
  function savePref(k, v) {
    var body = {}; body[k] = v;
    S.cfg.prefs[k] = v; redraw();
    api('/api/settings/prefs', { method: 'PUT', body: body }).then(function (p) { S.cfg.prefs = p; redraw(); })
      .catch(function (e) { set({ toastErr: e.message }); loadSettings(); });
  }
  function seg(list, cur, pick) {
    return list.map(function (x) { return { name: x[1], cls: cur === x[0] ? 'on' : '', go: function () { pick(x[0]); } }; });
  }
  function confirmClick(key, run) {
    return function () {
      if (S.confirm !== key) { set({ confirm: key }); setTimeout(function () { if (S.confirm === key) set({ confirm: null }); }, 4000); return; }
      set({ confirm: null }); run();
    };
  }
  window.addEventListener('hashchange', function () { if (page === 'settings') redraw(); });

  // How-to cards for the person's own keys (Settings › Metadata).
  // steps: [text before the link, link text, link, text after]
  var KEYINFO = {
    tmdb: {
      cost: 'free · about 2 minutes', title: 'Posters, backdrops and Explore',
      why: 'Sharp posters and backdrops for films and shows, cast photos, and the trending and upcoming lists on Explore.',
      on: 'Films get details from TMDB, missing backdrops are filled in, and Explore shows what is trending.',
      steps: [['Make a free account at ', 'themoviedb.org', 'https://www.themoviedb.org/signup'], ['Open ', 'Settings › API', 'https://www.themoviedb.org/settings/api', ', ask for a key and pick Personal'], ['Copy the API Key and paste it here']]
    },
    fanart: {
      cost: 'free · about 2 minutes', title: 'Big, sharp backdrops',
      why: 'High resolution backdrops and posters made by fans, for the shows and films the other sites have none for.',
      on: 'Missing backdrops and posters are filled in from Fanart.tv.',
      steps: [['Make a free account at ', 'fanart.tv', 'https://fanart.tv/'], ['Open ', 'Get an API key', 'https://fanart.tv/get-an-api-key/', ' and copy your personal API key'], ['Paste it here']]
    },
    opensubtitles: {
      cost: 'free · about 3 minutes', title: 'Subtitles in any language',
      why: 'Finds subtitles that match your exact file, in the language you picked under Playback.',
      on: 'Subtitles will be fetched from OpenSubtitles.', later: 'Saved now. The player already uses subtitles inside and beside your files; fetching from OpenSubtitles comes later.',
      steps: [['Make a free account at ', 'opensubtitles.com', 'https://www.opensubtitles.com/'], ['Open ', 'API consumers', 'https://www.opensubtitles.com/consumers', ' and create a new consumer'], ['Copy its API key and paste it here']]
    },
    trakt: {
      cost: 'free · about 3 minutes', title: 'Your watch history everywhere',
      why: 'Keeps what you watched and your ratings in sync with Trakt, and brings your Trakt history in.',
      on: 'Watched episodes and ratings will sync with Trakt.', later: 'Saved now, used once watch history arrives.', what: 'Client ID',
      steps: [['Sign in at ', 'trakt.tv', 'https://trakt.tv/'], ['Open ', 'New application', 'https://trakt.tv/oauth/applications/new', ', give it any name and use urn:ietf:wg:oauth:2.0:oob as the redirect address'], ['Copy the Client ID and paste it here']]
    },
    realdebrid: {
      cost: 'paid, your own account', title: 'Instant downloads',
      why: 'If you already pay for Real-Debrid, Flux can fetch releases it has cached at full speed instead of from other people.',
      on: 'Releases cached on Real-Debrid can download instantly.', later: 'Saved now, used once downloading arrives.', what: 'API token',
      steps: [['Sign in at ', 'real-debrid.com', 'https://real-debrid.com/'], ['Open ', 'your API token', 'https://real-debrid.com/apitoken'], ['Copy the private token and paste it here']]
    }
  };

  PAGES.settings = function () {
    var cfg = S.cfg, st = S.status;
    var tab = (location.hash || '').slice(1);
    if (!STABS.some(function (x) { return x[0] === tab; })) tab = 'media';
    var d = { t: {} };
    d.t[tab] = !!cfg;
    d.tabs = STABS.map(function (x) {
      return { name: x[1], cls: tab === x[0] ? 'on' : '', go: function () { history.replaceState(null, '', '#' + x[0]); set({ open: '', confirm: null }); } };
    });
    if (!cfg) return d;
    var p = cfg.prefs;
    var reports = (st && st.work.reports) || {};
    var busy = st && st.work.phase !== 'idle';
    d.scanLabel = busy ? 'Scanning…' : 'Scan now';
    d.scanNow = function () { if (!busy) api('/api/scan', { method: 'POST' }).then(poll); };

    // Media
    var libs = (st && st.libraries) || cfg.libraries;
    d.noFolders = !libs.length;
    d.folders = libs.map(function (l) {
      var r = reports[l.id];
      var empty = r && !r.files;
      return {
        path: l.path, kind: KINDS[l.kind] || 'Films and TV',
        note: empty ? emptyWhy([l], reports) : plural(l.titles, 'title', 'titles') + ' · ' + plural(l.files, 'file', 'files') + (l.scanned_at ? ' · read ' + ago(l.scanned_at) : ''),
        noteCls: empty ? 'warn' : '',
        removeLabel: S.confirm === 'lib' + l.id ? 'Remove? Click again' : 'Remove',
        removeCls: 'rm' + (S.confirm === 'lib' + l.id ? ' on' : ''),
        remove: confirmClick('lib' + l.id, function () {
          api('/api/libraries/' + l.id, { method: 'DELETE' }).then(poll).then(loadSettings);
        })
      };
    });
    d.path = S.path; d.err = S.err; d.br = browseVals();
    d.typePath = function (e) { S.path = e.target.value; };
    d.browse = function () { if (S.br) set({ br: null }); else browse(S.path.trim() || ''); };
    d.kinds = seg([['movies', 'Films'], ['tv', 'TV'], ['mixed', 'Both']], S.kind, function (k) { set({ kind: k }); });
    d.addLabel = S.busy ? 'Adding…' : 'Add folder';
    d.add = function () {
      if (S.busy) return;
      set({ busy: true, err: '' });
      addFolder(S.path.trim(), S.kind).then(loadSettings).then(function () { set({ busy: false, path: '', br: null }); })
        .catch(function (e) { set({ busy: false, err: e.message }); });
    };

    // Downloads
    var byId = {};
    cfg.sources.forEach(function (src) { byId[src.id] = src; });
    S.ixBusy = S.ixBusy || {}; S.ixErr = S.ixErr || {};
    d.ix = (cfg.catalog || []).map(function (x) {
      var src = x.source_id != null ? byId[x.source_id] : null;
      var on = !!x.enabled, busy = !!S.ixBusy[x.id], e = S.ixErr[x.id];
      var note = busy ? 'Checking it answers…' : e ? e : on && src && src.problem ? src.problem : on ? 'On · Flux searches it' : x.needs_imdb ? 'Off · finds shows by their IMDb id' : 'Off';
      return {
        name: x.name, good: x.good_for, about: x.about, site: x.site, note: note,
        noteCls: e || (on && src && src.problem) ? 'warn' : on ? 'ok' : '',
        cls: on ? 'on' : '', onCls: on || busy ? 'on' : '', aria: (on ? 'Turn off ' : 'Turn on ') + x.name,
        toggle: function () {
          if (S.ixBusy[x.id]) return;
          S.ixErr[x.id] = '';
          if (on) { api('/api/sources/' + x.source_id, { method: 'PATCH', body: { enabled: false } }).then(loadSettings); x.enabled = false; redraw(); return; }
          S.ixBusy[x.id] = true; redraw();
          api('/api/indexers/' + x.id, { method: 'POST' }).then(loadSettings)
            .then(function () { S.ixBusy[x.id] = false; redraw(); })
            .catch(function (er) { S.ixBusy[x.id] = false; S.ixErr[x.id] = er.message; redraw(); });
        }
      };
    });
    var ds = cfg.downloads || {};
    d.dlDefault = ds.default_dir || '';
    d.dlDir = S.dlDir != null ? S.dlDir : ds.dir || '';
    d.typeDlDir = function (e) { S.dlDir = e.target.value; };
    d.dlDirErr = S.dlDirErr || '';
    d.dlDirNote = S.dlDirSaved ? 'Saved. New downloads go here.' : '';
    d.dlDirLabel = S.dlDirBusy ? 'Saving…' : 'Save';
    d.saveDlDir = function () {
      if (S.dlDirBusy) return;
      set({ dlDirBusy: true, dlDirErr: '', dlDirSaved: false });
      api('/api/settings/downloads', { method: 'PUT', body: { dir: d.dlDir.trim() } })
        .then(function (v) { cfg.downloads = v; set({ dlDirBusy: false, dlDir: null, dlDirSaved: true }); })
        .catch(function (e) { set({ dlDirBusy: false, dlDirErr: e.message }); });
    };
    var org = p.organize !== false;
    d.orgCls = org ? 'on' : '';
    d.orgText = org ? 'Renamed like Films/Heat (1995)/Heat (1995).mkv and TV/Severance/Season 01/Severance - S01E01.mkv, then added to your library.'
      : 'Off: finished downloads stay in the download folder as they are.';
    d.orgToggle = function () { savePref('organize', !org); };
    d.dlPort = ds.port || 6881;
    d.targets = [['films', 'Films go to', 'movies'], ['shows', 'Shows go to', 'tv']].map(function (t) {
      var cur = ds[t[0]];
      var pick = function (lib) {
        S.open = '';
        api('/api/settings/downloads', { method: 'PUT', body: { target: t[0], library: lib } }).then(function (v) { cfg.downloads = v; redraw(); })
          .catch(function (e) { set({ dlDirErr: e.message }); });
      };
      var fit = libs.filter(function (l) { return l.kind === t[2] || l.kind === 'mixed'; });
      return {
        name: t[1], path: cur ? cur.path : 'No ' + (t[0] === 'films' ? 'films' : 'TV') + ' folder yet. Add one under Media.',
        noteCls: cur ? '' : 'warn', label: cur ? (libs.filter(function (l) { return l.id === cur.library; })[0] || { path: '' }).path.split('/').pop() || 'Folder' : 'None',
        open: S.open === 'dl' + t[0], toggle: function () { set({ open: S.open === 'dl' + t[0] ? '' : 'dl' + t[0] }); },
        opts: [{ label: 'Automatic', note: 'The first ' + (t[0] === 'films' ? 'films' : 'TV') + ' folder', cls: '', go: function () { pick(null); } }].concat(fit.map(function (l) {
          return { label: l.path, note: KINDS[l.kind] || '', cls: cur && cur.library === l.id ? 'on' : '', go: function () { pick(l.id); } };
        }))
      };
    });
    d.sq = S.sq || ''; d.sqErr = S.sqErr || '';
    d.sqLabel = S.sqBusy ? 'Searching…' : 'Search';
    d.typeSq = function (e) { S.sq = e.target.value; };
    d.runSearch = function () {
      var q = (S.sq || '').trim();
      if (S.sqBusy || !q) return;
      set({ sqBusy: true, sqErr: '' });
      api('/api/search?q=' + encodeURIComponent(q)).then(function (r) { set({ sqBusy: false, sqRes: r }); })
        .catch(function (e) { set({ sqBusy: false, sqErr: e.message, sqRes: null }); });
    };
    d.sqKey = function (e) { if (e.key === 'Enter') { S.sq = e.target.value; d.runSearch(); } };
    var res = S.sqRes;
    d.sqNote = !res ? (cfg.sources.some(function (x) { return x.enabled; }) ? '' : 'Turn on an indexer or add a source first.')
      : (res.hits.length ? plural(res.hits.length, 'release', 'releases') : 'Nothing found') + ' · ' + res.sources.map(function (x) { return x.name + ': ' + (x.problem ? x.problem : x.found); }).join(' · ');
    d.hits = res ? res.hits.slice(0, 60).map(function (h, i) { return hitRow(h, 'hit' + i); }) : [];
    d.sources = cfg.sources.filter(function (src) { return src.kind !== 'builtin'; }).map(function (src) {
      var testing = S.testing === src.id;
      return {
        name: src.name, kind: src.kind === 'addon' ? 'Add-on' : 'Torznab / Newznab feed', shown: src.shown,
        dot: !src.enabled ? 'off' : src.problem ? 'warn' : 'ok',
        note: !src.enabled ? 'Turned off. Flux won\'t search it.' : src.problem ? src.problem : 'Working · checked ' + ago(src.checked_at),
        noteCls: src.enabled && src.problem ? 'warn' : '',
        testLabel: testing ? 'Testing…' : 'Test',
        test: function () {
          if (testing) return;
          set({ testing: src.id });
          api('/api/sources/' + src.id + '/test', { method: 'POST' }).then(loadSettings).then(function () { set({ testing: null }); }, function () { set({ testing: null }); });
        },
        onCls: src.enabled ? 'on' : '',
        toggle: function () {
          src.enabled = !src.enabled; redraw();
          api('/api/sources/' + src.id, { method: 'PATCH', body: { enabled: src.enabled } }).then(loadSettings);
        },
        removeLabel: S.confirm === 'src' + src.id ? 'Remove? Click again' : 'Remove',
        removeCls: 'rm' + (S.confirm === 'src' + src.id ? ' on' : ''),
        remove: confirmClick('src' + src.id, function () { api('/api/sources/' + src.id, { method: 'DELETE' }).then(loadSettings); })
      };
    });
    d.srcUrl = S.srcUrl || '';
    d.srcErr = S.srcErr || '';
    d.srcLabel = S.srcBusy ? 'Testing…' : 'Test and add';
    d.typeSrc = function (e) { S.srcUrl = e.target.value; };
    d.addSrc = function () {
      if (S.srcBusy) return;
      set({ srcBusy: true, srcErr: '' });
      api('/api/sources', { method: 'POST', body: { url: (S.srcUrl || '').trim() } }).then(loadSettings)
        .then(function () { set({ srcBusy: false, srcUrl: '' }); })
        .catch(function (e) { set({ srcBusy: false, srcErr: e.message }); });
    };
    var Q = [
      ['small', 'Small', 'Good on phones and laptops. Saves space.', '720p to 1080p · about 2 GB a film'],
      ['balanced', 'Balanced', 'Sharp on a TV without filling your disks.', '1080p · about 6 GB a film'],
      ['best', 'Best', 'The cleanest 1080p copy Flux can find.', '1080p, high bitrate · 10 to 30 GB'],
      ['4k', '4K', '4K with HDR when there is one, 1080p if not.', '2160p · 20 to 60 GB a film']
    ];
    d.quality = Q.map(function (q) { return { name: q[1], text: q[2], size: q[3], cls: p.quality === q[0] ? 'on' : '', go: function () { savePref('quality', q[0]); } }; });
    d.upgrade = seg([[0, 'Never'], [7, '7 days'], [14, '14 days'], [30, '30 days']], p.upgrade_days, function (v) { savePref('upgrade_days', v); });

    // Metadata
    var counts = st ? st : { movies: 0, shows: 0, waiting: 0 };
    d.matchTitle = busy && st.work.phase === 'matching' ? 'Finding details · ' + nice(st.work.matched) + ' of ' + nice(st.work.to_match)
      : counts.waiting ? plural(counts.waiting, 'title is', 'titles are') + ' still waiting for details' : 'Every title has been looked up';
    d.matchText = st && st.work.problem ? st.work.problem : 'New files are looked up as soon as Flux finds them. Scan now checks your folders again.';
    var keys = cfg.keys || [];
    S.keyIn = S.keyIn || {}; S.keyErrs = S.keyErrs || {}; S.keyBusyOn = S.keyBusyOn || {};
    d.keysOn = keys.filter(function (k) { return k.set; }).map(function (k) {
      var info = KEYINFO[k.name] || {};
      return {
        label: k.label, text: k.in_use ? info.on : info.on + ' ' + info.later,
        rmLabel: S.confirm === 'key' + k.name ? 'Remove? Click again' : 'Remove key',
        rmCls: 'rm' + (S.confirm === 'key' + k.name ? ' on' : ''),
        remove: confirmClick('key' + k.name, function () { api('/api/keys/' + k.name, { method: 'DELETE' }).then(loadSettings).then(poll); })
      };
    });
    d.anyKeysOn = d.keysOn.length > 0;
    d.keyTips = keys.filter(function (k) { return !k.set; }).map(function (k) {
      var info = KEYINFO[k.name] || { steps: [] };
      var busy = !!S.keyBusyOn[k.name];
      return {
        kicker: k.label + ' · ' + info.cost, title: info.title, why: info.why, later: k.in_use ? '' : info.later,
        steps: info.steps.map(function (st) { return { pre: st[0], link: st[1], href: st[2], post: st[3] || '' }; }),
        ph: 'Paste your ' + k.label + ' ' + (info.what || 'key'), value: S.keyIn[k.name] || '', err: S.keyErrs[k.name] || '',
        label: busy ? 'Checking…' : 'Test and save',
        type: function (e) { S.keyIn[k.name] = e.target.value; },
        save: function () {
          if (S.keyBusyOn[k.name]) return;
          S.keyBusyOn[k.name] = true; S.keyErrs[k.name] = ''; redraw();
          api('/api/keys/' + k.name, { method: 'PUT', body: { key: S.keyIn[k.name] || '' } }).then(loadSettings)
            .then(function () { S.keyBusyOn[k.name] = false; S.keyIn[k.name] = ''; redraw(); return poll(); })
            .catch(function (e) { S.keyBusyOn[k.name] = false; S.keyErrs[k.name] = e.message; redraw(); });
        }
      };
    });

    // Playback
    function langLabel(code) { var m = LANGS.filter(function (x) { return x[0] === code; })[0]; return m ? m[1] : code; }
    function menu(name) { return function () { set({ open: S.open === name ? '' : name }); }; }
    d.audioLabel = langLabel(p.audio_lang);
    d.audioOpen = S.open === 'audio'; d.audioToggle = menu('audio');
    d.audioLangs = LANGS.map(function (x) { return { label: x[1], cls: p.audio_lang === x[0] ? 'on' : '', go: function () { S.open = ''; savePref('audio_lang', x[0]); } }; });
    d.subLabel = langLabel(p.sub_lang);
    d.subOpen = S.open === 'sub'; d.subToggle = menu('sub');
    d.subLangs = LANGS.slice(1).map(function (x) { return { label: x[1], cls: p.sub_lang === x[0] ? 'on' : '', go: function () { S.open = ''; savePref('sub_lang', x[0]); } }; });
    d.subs = seg([['off', 'Off'], ['foreign', 'Other languages'], ['always', 'Always']], p.subs, function (v) { savePref('subs', v); });
    d.subsText = { off: 'Never turned on by themselves', foreign: 'On when the audio isn\'t in your subtitle language', always: 'On for everything' }[p.subs];
    d.sizes = seg([[4, 'Small'], [5, 'Medium'], [6, 'Large'], [8, 'Extra large']], p.sub_size, function (v) { savePref('sub_size', v); });
    d.toggles = [
      ['skip_intros', 'Skip intros', 'Jumps past an opening once Flux has spotted it in a show'],
      ['autoplay_next', 'Play the next episode', 'Starts after the rating card, which you can skip'],
      ['rate_prompt', 'Ask for a rating at the end', 'A quick star rating when a film or episode finishes']
    ].map(function (x) { return { name: x[1], text: x[2], cls: p[x[0]] ? 'on' : '', go: function () { savePref(x[0], !p[x[0]]); } }; });
    var light = false; try { light = localStorage.getItem('flux-theme') === 'light'; } catch (e) { }
    d.themes = seg([['dark', 'Dark'], ['light', 'Light']], light ? 'light' : 'dark', function (v) {
      try { localStorage.setItem('flux-theme', v); } catch (e) { }
      document.documentElement.classList.toggle('flight', v === 'light');
      redraw();
    });

    // About
    d.version = cfg.version;
    d.configDir = cfg.config_dir;
    d.roots = (cfg.roots || []).join(', ');
    return d;
  };

  PAGES.film = detail;
  PAGES.series = detail;

  // ---------- top-bar search (every page) ----------
  var JUMP = [
    ['Page', 'Home', '/', 'Ctrl 1'], ['Page', 'Library', '/library', 'Ctrl 2'], ['Page', 'Explore', '/explore', 'Ctrl 3'],
    ['Page', 'Wishlist', '/wishlist', 'Ctrl 4'], ['Page', 'Server', '/server', 'Ctrl 5'], ['Page', 'Settings', '/settings', ''],
    ['Action', 'Switch profile', '/profiles', ''], ['Action', 'Run first-time setup', '/setup', '']
  ].map(function (x) { return { kind: x[0], name: x[1], href: x[2], note: x[3] }; });
  function searchList() {
    var q = (S.q || '').trim().toLowerCase();
    var titles = (window.FluxPal || []);
    if (!q) return JUMP.concat(titles.slice(0, 4));
    var words = q.split(/\s+/);
    function hit(r) { var t = (r.name + ' ' + r.kind + ' ' + (r.note || '')).toLowerCase(); return words.every(function (w) { return t.indexOf(w) >= 0; }); }
    function starts(r) { return r.name.toLowerCase().indexOf(q) === 0 ? 0 : 1; }
    return titles.filter(hit).sort(function (a, b) { return starts(a) - starts(b); }).concat(JUMP.filter(hit)).slice(0, 10);
  }
  function searchVals() {
    var on = S.open === 'search';
    var list = on ? searchList() : [];
    var at = Math.min(S.qAt || 0, Math.max(0, list.length - 1));
    return {
      text: S.q || '', on: on, none: on && !list.length,
      res: list.map(function (r, i) { return { kind: r.kind, name: r.name, note: r.note || '', href: r.href, cls: i === at ? 'on' : '' }; }),
      show: function () { if (!on) set({ open: 'search', qAt: 0 }); },
      type: function (e) { S.q = e.target.value; set({ open: 'search', qAt: 0 }); },
      key: function (e) {
        if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
          e.preventDefault();
          var n = searchList().length;
          if (n) set({ open: 'search', qAt: ((S.qAt || 0) + (e.key === 'ArrowDown' ? 1 : n - 1)) % n });
        } else if (e.key === 'Enter') {
          var r = searchList()[at];
          if (r) location.href = r.href;
        } else if (e.key === 'Escape') {
          e.target.blur(); set({ open: '', q: '', qAt: 0 });
        }
      }
    };
  }
  function focusSearch(e) {
    var box = document.querySelector('.search .sq');
    if (!box) return;
    if (e) e.preventDefault();
    box.focus(); box.select();
    set({ open: 'search', qAt: 0 });
  }

  // ---------- hooks for flux-ui.js ----------
  window.FluxPage = {
    // Something changed outside the page (e.g. Mark as watched from a poster's menu).
    refresh: function () { loadData().then(redraw).catch(function () { }); },
    mount: function (r) {
      redraw = r;
      loadMe().then(redraw).catch(function () { });
      loadData().then(redraw).catch(function () { });
      // Coming back from the player: show the new progress.
      window.addEventListener('pageshow', function (e) { if (e.persisted) loadData().then(redraw).catch(function () { }); });
      poll();
      if (page === 'index' || page === 'setup') S.meReady = loadMe().then(function () { if (isAdmin()) loadSuggest(); else set({ suggest: [] }); }).catch(function () { });
      if (page === 'explore' && LIST) {
        loadList();
        window.addEventListener('scroll', nearEnd, { passive: true });
        window.addEventListener('resize', nearEnd);
      } else if (page === 'explore') loadExplore();
      if (page === 'wishlist') { loadWish(); loadMe().then(function () { if (isAdmin()) loadWish(); }).catch(function () { }); loadDls(); loadReqs(); setInterval(function () { if (!document.hidden) loadReqs(); }, 20000); }
      if (page === 'server') { loadSys(); setInterval(function () { if (!document.hidden) loadSys(); }, 5000); }
      // Banner: a new title every 20 s, never while the pointer rests on it or the tab is hidden.
      if (page === 'index') {
        var heroSince = Date.now();
        document.addEventListener('mousemove', function (e) { S.heroIn = e.clientY < window.innerHeight * 0.75 && window.scrollY < 300; });
        document.addEventListener('mouseleave', function () { S.heroIn = false; });
        setInterval(function () {
          if (document.hidden || S.heroIn || Date.now() - S.heroHover < 3000) { heroSince = Date.now(); return; }
          if (Date.now() - heroSince < 20000) return;
          heroSince = Date.now(); S.heroAt++; redraw();
        }, 1000);
      }
      document.addEventListener('click', function (e) {
        if (S.open && !e.target.closest('.dmenu') && !e.target.closest('[data-dd]')) set({ open: '' });
      });
      document.addEventListener('keydown', function (e) {
        var typing = /^(INPUT|TEXTAREA|SELECT)$/.test((e.target && e.target.tagName) || '');
        if ((e.ctrlKey || e.metaKey) && (e.key === 'k' || e.key === 'K')) focusSearch(e);
        else if (e.key === '/' && !typing) focusSearch(e);
      });
    },
    vals: function () {
      var f = PAGES[page];
      var d = f ? f() : {};
      d.q = searchVals();
      d.me = meVals();
      return d;
    }
  };
})();
