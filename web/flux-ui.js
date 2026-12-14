/*
 * flux-ui.js - a tiny runtime for the Flux web UI pages.
 *
 * Each page holds its markup inside <x-dc>, optional <helmet> content for <head>,
 * and one <script type="text/x-dc"> that defines `class Component extends DCLogic`.
 * Templates use {{path}} bindings, <sc-if value> and <sc-for list as>, and
 * onClick / onChange / onDoubleClick / onMouseMove handlers.
 *
 * SPDX-License-Identifier: AGPL-3.0-only
 */
(function () {
  'use strict';
  // Who's watching is asked every time the web UI is opened: each new tab or
  // window starts at the profile picker (profiles.html), which marks the tab.
  var file = location.pathname.split('/').pop() || 'index.html';
  if (!/^(profiles|setup)\.html$/.test(file)) {
    try {
      if (!sessionStorage.getItem('flux-who')) {
        location.replace('profiles.html?next=' + encodeURIComponent(location.pathname.replace(/^\//, '') + location.search + location.hash));
        return;
      }
    } catch (e) { }
  }
  var hide = document.createElement('style');
  hide.textContent = 'x-dc{display:none!important}' +
    // Website sizing (see fit() below): content keeps a readable width and is
    // centred, while banners and bars still run edge to edge.
    'html[data-fit] .scr{overflow-x:visible!important;overflow-y:clip!important}' +
    'html[data-fit] .scr .hero{left:calc(-1*var(--gut,0px))!important;right:calc(-1*var(--gut,0px))!important}' +
    'html[data-fit] .scr .top{padding-left:calc(var(--gut,0px) + 64px)!important;padding-right:calc(var(--gut,0px) + 64px)!important}' +
    'html[data-fit] .scr .tool{padding-left:var(--gut,0px)!important;padding-right:var(--gut,0px)!important}';
  document.head.appendChild(hide);

  var EVENTS = { onclick: 'click', onchange: 'input', ondoubleclick: 'dblclick', onmousemove: 'mousemove', onkeydown: 'keydown', onscroll: 'scroll' };
  var ONE = /^\{\{\s*([^}]*?)\s*\}\}$/;
  var ANY = /\{\{\s*([^}]*?)\s*\}\}/g;

  function lookup(expr, scope) {
    if (expr === 'true') return true;
    if (expr === 'false') return false;
    if (expr === 'null') return null;
    if (/^-?\d+(\.\d+)?$/.test(expr)) return Number(expr);
    if (/^(['"]).*\1$/.test(expr)) return expr.slice(1, -1);
    var parts = expr.split('.'), v = scope;
    for (var i = 0; i < parts.length; i++) {
      if (v == null) return undefined;
      v = v[parts[i]];
    }
    return v;
  }
  function interp(text, scope) {
    var m = ONE.exec(text);
    if (m) return lookup(m[1], scope);
    return text.replace(ANY, function (_, e) { var v = lookup(e, scope); return v == null || v === false ? '' : String(v); });
  }

  function DCLogic() { this.state = {}; }
  DCLogic.prototype.setState = function (patch) {
    var p = typeof patch === 'function' ? patch(this.state || {}) : patch;
    this.state = Object.assign({}, this.state || {}, p);
    if (this.__schedule) this.__schedule();
  };
  window.DCLogic = DCLogic;

  // Build a fresh DOM fragment from the template for the current scope.
  function build(src, scope, out) {
    for (var n = src.firstChild; n; n = n.nextSibling) {
      if (n.nodeType === 3) {
        // A value that isn't there yet shows as nothing, never as "undefined".
        var tx = n.data.indexOf('{{') < 0 ? n.data : interp(n.data, scope);
        out.appendChild(document.createTextNode(tx == null || tx === false ? '' : String(tx)));
        continue;
      }
      if (n.nodeType !== 1) continue;
      var tag = n.localName;
      if (tag === 'sc-if') {
        if (interp(n.getAttribute('value') || '', scope)) build(n, scope, out);
        continue;
      }
      if (tag === 'sc-for') {
        var list = interp(n.getAttribute('list') || '', scope) || [], as = n.getAttribute('as') || 'item';
        for (var i = 0; i < list.length; i++) {
          var s = Object.create(scope); s[as] = list[i]; s.$index = i;
          build(n, s, out);
        }
        continue;
      }
      if (tag === 'script' && n.type === 'text/x-dc') continue;
      var el = n.namespaceURI === 'http://www.w3.org/1999/xhtml'
        ? document.createElement(tag) : document.createElementNS(n.namespaceURI, n.tagName);
      el.__h = {};
      for (var a = 0; a < n.attributes.length; a++) {
        var at = n.attributes[a], name = at.name, val = at.value;
        if (name.indexOf('hint-') === 0) continue;
        var ev = EVENTS[name.toLowerCase()];
        if (ev) { var fn = interp(val, scope); if (typeof fn === 'function') el.__h[ev] = fn; continue; }
        var v = val.indexOf('{{') < 0 ? val : interp(val, scope);
        if (v === false || v == null) continue;
        if (name === 'value' && (tag === 'input' || tag === 'textarea')) { el.__value = String(v); }
        if (at.namespaceURI) el.setAttributeNS(at.namespaceURI, name, v === true ? '' : String(v));
        else el.setAttribute(name, v === true ? '' : String(v));
      }
      build(tag === 'template' ? n.content : n, scope, el);
      out.appendChild(el);
    }
    return out;
  }

  function dispatch(e) {
    var h = e.currentTarget.__h && e.currentTarget.__h[e.type];
    if (h) h(e);
  }
  function bind(el, h) {
    el.__h = h;
    el.__bound = el.__bound || {};
    for (var t in h) if (!el.__bound[t]) { el.addEventListener(t, dispatch); el.__bound[t] = true; }
  }

  // Patch `live` so it matches `next`, keeping nodes (and focus/scroll) where possible.
  function morph(live, next) {
    var a = live.firstChild, b = next.firstChild;
    while (b) {
      var nb = b.nextSibling;
      if (!a) { live.appendChild(b); hydrate(b); b = nb; continue; }
      if (a.nodeType !== b.nodeType || a.nodeName !== b.nodeName) {
        live.insertBefore(b, a); hydrate(b); b = nb; continue;
      }
      if (a.nodeType === 3) { if (a.data !== b.data) a.data = b.data; }
      else if (a.nodeType === 1) {
        var i, at;
        for (i = a.attributes.length - 1; i >= 0; i--) {
          at = a.attributes[i];
          if (!b.hasAttribute(at.name)) a.removeAttribute(at.name);
        }
        for (i = 0; i < b.attributes.length; i++) {
          at = b.attributes[i];
          if (a.getAttribute(at.name) !== at.value) a.setAttribute(at.name, at.value);
        }
        bind(a, b.__h || {});
        if (b.__value !== undefined && a.value !== b.__value && document.activeElement !== a) a.value = b.__value;
        morph(a, b);
      }
      a = a.nextSibling; b = nb;
    }
    while (a) { var na = a.nextSibling; live.removeChild(a); a = na; }
  }
  function hydrate(el) {
    if (el.nodeType !== 1) return;
    if (el.__h) bind(el, el.__h);
    if (el.__value !== undefined) el.value = el.__value;
    for (var c = el.firstChild; c; c = c.nextSibling) hydrate(c);
  }

  function start() {
    var host = document.querySelector('x-dc');
    if (!host) return;
    var helmet = host.querySelector('helmet');
    if (helmet) { while (helmet.firstChild) document.head.appendChild(helmet.firstChild); helmet.remove(); }
    var code = document.querySelector('script[type="text/x-dc"]');
    var Comp = DCLogic;
    if (code) {
      Comp = new Function('DCLogic', code.textContent + '\n;return Component;')(DCLogic);
      code.remove();
    }
    var tpl = document.createElement('template');
    tpl.innerHTML = host.innerHTML;
    host.remove();
    var root = document.createElement('div');
    root.id = 'flux-root';
    document.body.appendChild(root);

    var inst = new Comp();
    if (!inst.state) inst.state = {};
    var queued = false, mounted = false;
    // Website sizing: the pages are drawn on a 1600px design board. Show them at
    // a fixed 80% so browser zoom (Ctrl +/-) works like on any website, let the
    // layout widen with the window between MIN_WIDTH and MAX_WIDTH design px,
    // and centre it beyond that. Pages that must fill the window both ways (the
    // player) opt out with <html data-fit="window">.
    var SCALE = 0.8, MIN_WIDTH = 1400, MAX_WIDTH = 2000;
    var html = document.documentElement;
    if (!html.hasAttribute('data-fit')) html.setAttribute('data-fit', 'site');
    function fit() {
      if (html.getAttribute('data-fit') === 'window') return;
      var el = root.querySelector('.scr');
      if (!el) return;
      var full = html.clientWidth / SCALE;
      var width = Math.max(MIN_WIDTH, Math.min(full, MAX_WIDTH));
      var gut = Math.max(0, (full - width) / 2);
      el.style.zoom = SCALE;
      el.style.width = width + 'px';
      el.style.margin = '0 0 0 ' + gut + 'px';
      el.style.setProperty('--gut', gut + 'px');
    }
    function render() {
      queued = false;
      var vals = inst.renderVals ? inst.renderVals() : {};
      // Live data from the server (see flux-data.js) is exposed to templates as {{d.*}}.
      if (window.FluxPage) vals.d = window.FluxPage.vals();
      var frag = build(tpl.content, vals, document.createDocumentFragment());
      morph(root, frag);
      fit();
    }
    window.addEventListener('resize', fit);
    inst.__schedule = function () {
      if (!mounted || queued) return;
      queued = true;
      requestAnimationFrame(render);
    };
    if (window.FluxPage) window.FluxPage.mount(inst.__schedule);
    render();
    mounted = true;
    if (inst.componentDidMount) inst.componentDidMount();
    window.addEventListener('pagehide', function () { if (inst.componentWillUnmount) inst.componentWillUnmount(); });
  }
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start);
  else start();
})();
