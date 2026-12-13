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
    season: null, ep: 0
  };
  function set(p) { for (var k in p) S[k] = p[k]; redraw(); }

  function api(path, opts) {
    opts = opts || {};
    var init = { method: opts.method || 'GET', headers: {} };
    if (opts.body !== undefined) { init.body = JSON.stringify(opts.body); init.headers['content-type'] = 'application/json'; }
    return fetch(path, init).then(function (r) {
      return r.text().then(function (t) {
        var j = null; try { j = t ? JSON.parse(t) : null; } catch (e) { j = null; }
        if (!r.ok) throw new Error((j && j.error) || ('The server answered ' + r.status));
        return j;
      });
    });
  }

  var page = (location.pathname.split('/').pop() || 'index.html').replace(/\.html$/, '') || 'index';
  var qid = Number(new URLSearchParams(location.search).get('id')) || 0;

  // ---------- formatting ----------
  var PALETTE = [['#2b3a4a', '#11161c'], ['#4a2b2b', '#1a1010'], ['#2f4a3a', '#101a14'], ['#4a3f2b', '#1a160f'],
    ['#3a2f4a', '#14101a'], ['#2b4a4a', '#0f1a1a'], ['#4a2b3f', '#1a0f16'], ['#3f3f3f', '#141414']];
  function hash(s) { var h = 0; for (var i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0; return Math.abs(h); }
  function cssUrl(u) { return 'url("' + String(u).replace(/["\\\n\r]/g, encodeURIComponent) + '")'; }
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
  function href(t) { return (t.kind === 'show' ? 'series.html' : 'film.html') + '?id=' + t.id; }
  function metaLine(t) {
    if (t.kind === 'show') return [t.year, t.seasons ? plural(t.seasons, 'season', 'seasons') : '', plural(t.episodes, 'episode', 'episodes')].filter(Boolean).join(' · ');
    return [t.year, t.runtime ? runtime(t.runtime) : ''].filter(Boolean).join(' · ');
  }
  function card(t) {
    return {
      id: t.id, title: t.title, href: href(t), bg: art(t.poster, t.title), noart: !t.poster,
      meta: metaLine(t), year: t.year || '', rating: t.rating ? t.rating.toFixed(1) : ''
    };
  }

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
      if (!st.setup_done && page !== 'setup' && SETUP_GUARD[page]) { location.replace('setup.html'); return; }
      var next = st.work.phase === 'idle' ? 20000 : 2500;
      timer = setTimeout(poll, next);
      if (changed) return loadData().then(redraw);
      redraw();
    }).catch(function () { timer = setTimeout(poll, 10000); });
  }

  function loadData() {
    var jobs = [];
    if (page !== 'film' && page !== 'series') {
      jobs.push(api('/api/titles').then(function (t) { S.titles = t; window.FluxPal = palette(t); }));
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
  var SETUP_GUARD = { index: 1, library: 1, explore: 1, wishlist: 1, server: 1, film: 1, series: 1 };

  PAGES.index = function () {
    var st = S.status, titles = S.titles || [];
    var libs = st ? st.libraries : [];
    var d = { work: workText() };
    var withArt = titles.filter(function (t) { return t.backdrop; });
    d.full = titles.length > 0;
    d.empty = !d.full && !!st;
    if (d.empty) {
      var scanning = libs.length > 0;
      d.kick = scanning ? 'Your library is on its way' : 'Flux is installed and running';
      d.headline = scanning ? 'Reading your folders.' : 'Nothing to watch yet.';
      d.lead = scanning
        ? (workText() || 'Flux looked in ' + libs.map(function (l) { return l.path; }).join(', ') + ' and found no videos yet. Add another folder or check the path.')
        : 'Show Flux where your films and shows live. It reads them where they are, finds posters and details, and keeps an eye out for new files. Nothing gets copied or moved.';
      d.addLabel = scanning ? 'Add another folder' : 'Add a media folder';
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
      bg: art(h.backdrop || h.poster, h.title) + (h.backdrop ? '' : ';filter:blur(28px) brightness(.55);transform:scale(1.15)'),
      title: h.title, href: href(h),
      kick: h.kind === 'show' ? 'Series in your library' : 'Film in your library',
      meta: [h.year, (h.genres || []).slice(0, 3).join(' · '), h.rating ? '★ ' + h.rating.toFixed(1) : ''].filter(Boolean).join('  ·  '),
      desc: h.overview || ''
    };
    d.heroMove = function () { S.heroHover = Date.now(); };
    d.work = workText();
    var recent = titles.slice().sort(function (a, b) { return (b.added || 0) - (a.added || 0); }).slice(0, 18);
    var films = titles.filter(function (t) { return t.kind === 'movie'; });
    var shows = titles.filter(function (t) { return t.kind === 'show'; });
    var rows = [{ wm: 'New', title: 'Recently added', sub: 'The latest files Flux found in your folders', items: recent }];
    if (films.length) rows.push({ wm: 'Films', title: 'Films', sub: plural(films.length, 'film', 'films') + ' on this server', items: films.slice(0, 30) });
    if (shows.length) rows.push({ wm: 'Shows', title: 'TV shows', sub: plural(shows.length, 'show', 'shows') + ' on this server', items: shows.slice(0, 30) });
    d.rows = rows.map(function (r) {
      function scroll(dir) { return function (e) { var c = e.currentTarget.closest('.wsec').querySelector('.cards'); c.scrollBy({ left: dir * 980, behavior: 'smooth' }); }; }
      return { wm: r.wm, title: r.title, sub: r.sub, items: r.items.map(card), left: scroll(-1), right: scroll(1) };
    });
    return d;
  };

  PAGES.library = function () {
    var st = S.status, titles = S.titles || [];
    var libs = st ? st.libraries : [];
    var d = { work: workText(), path: S.path, err: S.err, br: browseVals() };
    d.showAdd = !!st && (libs.length === 0 || S.adding);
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
        : emptyWhy(libs, st.work.reports || {});

    // TMDB tip card: films without posters and no key yet.
    var filmsNoArt = titles.filter(function (t) { return t.kind === 'movie' && !t.poster; }).length;
    var skipped = false; try { skipped = localStorage.getItem('flux-tmdb-tip') === 'skip'; } catch (e) { }
    d.tip = !st.tmdb && !skipped && filmsNoArt > 0 && phase === 'idle';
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
    var WM = ['Welcome', 'Media', 'Posters', 'Ready'];
    d.wm = WM[step];
    d.stepLabel = step === 0 ? 'Setup' : 'Step ' + step + ' of 3';
    d.s1 = step > 1 ? 'done' : step === 1 ? 'cur' : '';
    d.s2 = step > 2 ? 'done' : step === 2 ? 'cur' : '';
    d.s3 = step === 3 ? 'cur' : '';
    for (var i = 0; i < 4; i++) d['st' + i] = step === i;
    d.version = st ? st.version : '';
    d.hostNote = st ? (st.libraries.length ? plural(st.libraries.length, 'folder', 'folders') + ' already added' : 'No folders added yet') : '';
    d.showBack = step > 0; d.noBack = step === 0;
    d.showSkip = step === 2;
    d.hint = step === 1 ? 'You can add or remove folders any time in the Library' : '';
    function go(n) { set({ step: n, err: '' }); }
    d.back = function () { go(step - 1); };
    d.skip = function () { go(step + 1); };

    // Step 1: folders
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

    // Step 2: TMDB key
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

    // Step 3: summary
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
    d.nextLabel = step === 0 ? 'Get started' : step === 3 ? 'Go to Home' : S.busy ? 'Adding…' : 'Continue';
    d.next = function () {
      if (S.busy) return;
      if (step === 1) {
        var todo = (S.suggest || []).filter(function (f) { return !have[f.path] && !f.added && !(S.untick && S.untick[f.path]); });
        set({ busy: true, err: '' });
        todo.reduce(function (p, f) { return p.then(function () { return addFolder(f.path, f.kind); }); }, Promise.resolve())
          .then(function () { set({ busy: false, step: 2 }); })
          .catch(function (e) { set({ busy: false, err: e.message }); });
        return;
      }
      if (step === 3) {
        api('/api/setup/done', { method: 'POST' }).then(function () { location.href = 'index.html'; });
        return;
      }
      go(step + 1);
    };
    return d;
  };

  PAGES.explore = function () { return { work: workText() }; };

  PAGES.server = function () {
    var st = S.status, d = {};
    var libs = st ? st.libraries : [];
    var w = st ? st.work : { phase: 'idle' };
    d.noFolders = !!st && !libs.length;
    d.needsCount = d.noFolders ? '2 things to finish setting up' : '1 thing to finish setting up';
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

  function detail() {
    var t = S.title;
    if (!t) return { loading: true };
    if (t.missing) return { missing: true, error: t.error };
    var d = { ok: true, title: t.title, show: t.kind === 'show' };
    d.heroBg = art(t.backdrop || t.poster, t.title) + (t.backdrop ? '' : ';filter:blur(30px) brightness(.5);transform:scale(1.2)');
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
      return { name: p.name, role: p.role || '', bg: art(p.photo, p.name), initial: p.photo ? '' : (p.name || '?').charAt(0) };
    });
    d.hasPeople = d.people.length > 0;
    d.castLeft = function (e) { e.currentTarget.closest('.main2').querySelector('.clip2').scrollBy({ left: -700, behavior: 'smooth' }); };
    d.castRight = function (e) { e.currentTarget.closest('.main2').querySelector('.clip2').scrollBy({ left: 700, behavior: 'smooth' }); };
    d.source = t.source === 'tmdb' ? 'Details from TMDB' : t.source === 'tvmaze' ? 'Details from TVmaze' : t.source === 'wikidata' ? 'Details from Wikidata and Wikipedia' : 'Not matched yet';
    d.rematch = function () { api('/api/titles/' + t.id + '/rematch', { method: 'POST' }).then(function () { setTimeout(function () { loadData().then(redraw); }, 4000); }); };

    function fileRows(list) {
      if (!list.length) return [{ k: 'File', v: 'Not on this server', x: '' }];
      var f = list[0], dir = f.path.slice(0, f.path.length - f.name.length - 1);
      var rows = [{ k: 'File', v: f.name, x: size(f.size) }];
      var q = [f.resolution, f.source].filter(Boolean).join(' · ');
      if (q) rows.push({ k: 'Quality', v: q, x: '' });
      if (list.length > 1) rows.push({ k: 'Versions', v: plural(list.length, 'copy', 'copies') + ' on this server', x: list.slice(1).map(function (o) { return size(o.size); }).join(', ') });
      rows.push({ k: 'Added', v: day(f.added), x: '' });
      rows.push({ k: 'Location', v: dir, x: '' });
      return rows;
    }

    if (!d.show) { d.copy = fileRows(files); return d; }

    // Episodes, one season at a time.
    var seasons = {};
    eps.forEach(function (e) { (seasons[e.season] = seasons[e.season] || []).push(e); });
    var nums = Object.keys(seasons).map(Number).sort(function (a, b) { return (a === 0) - (b === 0) || a - b; });
    var withFiles = nums.filter(function (n) { return seasonsOwned[n]; });
    var cur = S.season !== null && seasons[S.season] ? S.season : (withFiles[0] !== undefined ? withFiles[0] : nums[0]);
    var list = seasons[cur] || [];
    var at = Math.min(S.ep, Math.max(0, list.length - 1));
    function sname(n) { return n === 0 ? 'Specials' : 'Season ' + n; }
    d.seasonName = sname(cur);
    d.seasonNote = plural((seasonsOwned[cur] || 0), 'episode', 'episodes') + ' of ' + list.length + ' here';
    d.seasonOpen = S.open === 'season';
    d.seasonToggle = function () { set({ open: S.open === 'season' ? '' : 'season' }); };
    d.seasons = nums.map(function (n) {
      return { label: sname(n), note: (seasonsOwned[n] || 0) + ' of ' + seasons[n].length, cls: n === cur ? 'on' : '', go: function () { set({ season: n, ep: 0, open: '' }); } };
    });
    d.eps = list.map(function (e, i) {
      var here = e.files.length > 0;
      return {
        cls: (i === at ? 'cur' : '') + (here ? '' : ' dim'),
        bg: art(e.still, (e.name || '') + e.episode),
        pick: function () { set({ ep: i }); },
        num: 'Episode ' + e.episode + (e.runtime ? ' · ' + e.runtime + ' min' : ''),
        name: e.name || 'Episode ' + e.episode,
        desc: e.overview || '',
        state: here ? (e.files[0].resolution || 'On this server') : (e.airdate && new Date(e.airdate) > new Date() ? 'Airs ' + airday(e.airdate) : 'Not on this server'),
        here: here
      };
    });
    d.prev = function () { set({ ep: Math.max(0, at - 1) }); };
    d.next = function () { set({ ep: Math.min(list.length - 1, at + 1) }); };
    // Keep the picked episode near the left, like the approved design.
    d.shift = list.length > 3 ? -Math.max(0, Math.min(at - 1, list.length - 3)) * 396 : 0;
    var e = list[at];
    d.epTag = e ? 'S' + e.season + ' · E' + e.episode + (e.name ? ' ' + e.name : '') : '';
    d.copy = e ? fileRows(e.files) : [];
    d.hasEps = list.length > 0;
    return d;
  }
  PAGES.film = detail;
  PAGES.series = detail;

  // ---------- hooks for flux-ui.js ----------
  window.FluxPage = {
    mount: function (r) {
      redraw = r;
      loadData().then(redraw).catch(function () { });
      poll();
      if (page === 'index' || page === 'setup') loadSuggest();
      if (page === 'index') setInterval(function () {
        if (Date.now() - S.heroHover < 1500) return;
        S.heroAt++; redraw();
      }, 9000);
      document.addEventListener('click', function (e) {
        if (S.open && !e.target.closest('.dmenu') && !e.target.closest('[data-dd]')) set({ open: '' });
      });
    },
    vals: function () {
      var f = PAGES[page];
      return f ? f() : {};
    }
  };
})();
