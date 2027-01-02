// The design editor page: one page of a design, its versions side by side. Each version
// renders in an iframe sandboxed without scripts; this page is the only code that runs. It reads
// the frames' documents directly (same origin, so it may), hit-tests clicks itself through a
// transparent layer over each frame, and draws the selection, toolbars, prompt box and
// Properties card above them. What it shows comes from the app (`lf.scene`); everything it
// tells the app goes through `window.ipc` as typed JSON, which the app checks before acting.
// Text from a design (names, titles, notes) is only ever set as text, never as markup.
(() => {
  'use strict';

  const GAP = 56;
  const LABEL = 26;
  const PAD = 40;
  const MIN_ZOOM = 0.1;
  const MAX_ZOOM = 8;
  // Fitting every version never shrinks them past this: a page stays readable.
  const FIT_LEAST = 0.5;
  const SIZES = [10, 11, 12, 13, 14, 15, 16, 18, 20, 24, 28, 32, 40, 48, 64];
  const RADII = [0, 2, 4, 6, 8, 12, 16, 24];
  const SWATCHES = ['#1d1b19', '#5b5650', '#ffffff', '#fbf8f3', '#2f7d6d', '#2563eb', '#7c3aed', '#c2410c', '#ff9a4b', '#f2c94c'];
  const ALIGN_ICONS = { left: 'M4 6h16M4 12h10M4 18h14', center: 'M4 6h16M7 12h10M5 18h14', right: 'M4 6h16M10 12h10M6 18h14' };
  const DIR_ICONS = { column: 'M12 5v14M6 13l6 6 6-6', row: 'M5 12h14M13 6l6 6-6 6' };
  const WEIGHTS = ['100', '200', '300', '400', '500', '600', '700', '800', '900'];
  const PROPS_WIDTH = 354;

  const $ = (id) => document.getElementById(id);
  const canvas = $('canvas');
  const framesEl = $('frames');
  const labelsEl = $('labels');
  const selEl = $('sel');
  const box = $('sel-box');
  const layerBar = $('toolbar');
  const frameBar = $('frame-tb');
  const ask = $('ask');
  const askIn = $('ask-in');
  const props = $('props');
  const toolsEl = $('tools');
  const hintEl = $('hint');
  const ghost = $('ghost');
  const ghostLine = $('ghost-line');
  const textNew = $('text-new');
  // Drawn layers: the text a placed layer starts at, the most points a line keeps, and how far
  // apart its points must be (in the document's pixels).
  const TEXT_SIZE = 16;
  const TEXT_LINE = 22;
  const POINTS_MOST = 400;
  const POINT_STEP = 2;

  const send = (message) => {
    try {
      window.ipc.postMessage(JSON.stringify(message));
    } catch (_) {
      // No app on the other end (a plain browser): nothing to tell.
    }
  };

  // What the app gave: { key, frames, copy, fonts, shadows, view }.
  let scene = { key: '', frames: [], bots: [], copy: {}, fonts: [], shadows: [] };
  // Per frame id: { def, wrap, label, body, iframe, doc, w, h, x }; `order` as the scene lists them.
  const frames = new Map();
  let order = [];
  const view = { x: 0, y: 0, zoom: 1 };
  let viewed = false;
  let tool = 'select';
  let spaceDown = false;
  let drag = null;
  let suppressClick = false;
  let pointer = null;
  let saveTimer = 0;
  let lastView = '';
  // The selection: { frame, el, root } (root: the frame's own top layer) or null.
  let sel = null;
  let propsOpen = false;
  let propsTimer = 0;
  // Comment mode: words in the prompt become a comment. It stays on as you pick other layers.
  let commenting = false;
  // Who the prompt asks: the frame's bot until you choose another.
  let askBot = null;
  // The new version to select once it shows, and the asks already followed.
  let pending = null;
  const followed = new Set();
  let composing = false;
  let toastTimer = 0;
  // Compare (compare.js): the two versions shown side by side, as "left\nright", or ''; the
  // view before it began, put back when it ends; the frames laid out (all, or the two).
  const compare = window.lfCompare({ root: canvas, send });
  let pair = '';
  let beforeCompare = null;
  let laid = [];
  // A frame or line being dragged out: { frame, kind, from: {x, y}, to, points }; a text being
  // typed: { frame, x, y }; a drawn layer waiting for its version to come back: { frame, id }.
  let making = null;
  let placing = null;
  let drawnLayer = null;
  let textComposing = false;

  // Copy

  function t(key, vars) {
    let text = (scene.copy && scene.copy[key]) || key;
    for (const name in vars || {}) text = text.split('%{' + name + '}').join(vars[name]);
    return text;
  }

  function translate() {
    for (const el of document.querySelectorAll('[data-t]')) el.textContent = t(el.dataset.t);
    for (const el of document.querySelectorAll('[data-tt]')) {
      el.title = t(el.dataset.tt);
      el.setAttribute('aria-label', t(el.dataset.tt));
    }
    $('link-in').placeholder = 'https://';
    fillOptions();
  }

  // Frames

  function makeFrame(def) {
    const wrap = document.createElement('div');
    wrap.className = 'fr';
    const label = document.createElement('button');
    label.type = 'button';
    label.className = 'fn';
    labelsEl.append(label);
    const body = document.createElement('div');
    body.className = 'fbody';
    wrap.append(body);
    framesEl.append(wrap);
    const frame = { def, wrap, label, body, iframe: null, doc: null, w: 360, h: 480, x: 0, src: null };
    label.addEventListener('click', (event) => {
      event.stopPropagation();
      const root = rootLayer(frame);
      if (root) select(frame, root);
    });
    return frame;
  }

  // How wide a version's letter is with the ellipsis after it, in the label's own font.
  const measureCtx = document.createElement('canvas').getContext('2d');
  function letterWidth(letter) {
    measureCtx.font = '600 12px Inter, sans-serif';
    return Math.ceil(measureCtx.measureText(letter + '\u2026').width) + 2;
  }

  function fillLabel(frame) {
    const def = frame.def;
    const label = frame.label;
    label.textContent = '';
    const name = document.createElement('b');
    name.textContent = def.name;
    // The name gives way first, but never past its letter ("A…").
    name.style.minWidth = 'min(100%, ' + letterWidth(def.short || def.name.slice(0, 1)) + 'px)';
    label.append(name);
    if (def.face) {
      const face = document.createElement('img');
      face.className = 'av';
      face.alt = '';
      face.src = def.face;
      label.append(face);
    }
    const who = [def.who, def.tag && def.tag.text].filter(Boolean);
    if (def.who) {
      const span = document.createElement('span');
      span.className = 'who';
      span.textContent = def.face ? def.who : '· ' + def.who;
      label.append(span);
    }
    if (def.tag) {
      const tag = document.createElement('span');
      tag.className = 'tag ' + def.tag.tone;
      tag.textContent = '· ' + def.tag.text;
      label.append(tag);
    }
    // Either may be cut short with an ellipsis, so the hover says both in full.
    label.title = [[def.name].concat(who).join(' · '), def.who_tip].filter(Boolean).join('\n');
    label.setAttribute('aria-label', [def.name].concat(who).join(', '));
  }

  // A frame's body: the document when it is ready, else a sheet saying how it stands.
  function fillBody(frame) {
    const def = frame.def;
    if (def.state === 'ready' && def.src) {
      if (frame.iframe && frame.src === def.src) return;
      if (!frame.iframe) {
        frame.body.textContent = '';
        const iframe = document.createElement('iframe');
        // Same origin so this page can read the document; no allow-scripts, so nothing in it runs.
        iframe.setAttribute('sandbox', 'allow-same-origin');
        iframe.setAttribute('tabindex', '-1');
        iframe.setAttribute('aria-hidden', 'true');
        iframe.style.width = frame.w + 'px';
        const hit = document.createElement('div');
        hit.className = 'hit';
        frame.body.append(iframe, hit);
        frame.iframe = iframe;
        iframe.addEventListener('load', () => loaded(frame));
        hit.addEventListener('mousedown', (event) => event.preventDefault());
        hit.addEventListener('click', (event) => {
          event.stopPropagation();
          pick(frame, event.clientX, event.clientY);
        });
      }
      frame.src = def.src;
      frame.doc = null;
      frame.iframe.src = def.src;
      return;
    }
    frame.iframe = null;
    frame.doc = null;
    frame.src = null;
    frame.body.textContent = '';
    const sheet = document.createElement('div');
    if (def.state === 'drawing' || def.state === 'waiting') {
      sheet.className = 'sheet wait';
      for (const kind of ['big', '', '', 'block', 'cta']) {
        const bar = document.createElement('div');
        bar.className = 'bar ' + kind;
        if (!kind) bar.style.width = '70%';
        sheet.append(bar);
      }
      if (def.state === 'drawing') {
        const progress = document.createElement('div');
        progress.className = 'progress';
        progress.append(document.createElement('i'));
        sheet.append(progress);
      }
    } else {
      sheet.className = def.state === 'empty' ? 'sheet empty' : 'sheet note';
      sheet.textContent = def.note || '';
    }
    frame.body.append(sheet);
    frame.w = 360;
    frame.h = 480;
  }

  function loaded(frame) {
    if (!frame.iframe) return;
    frame.doc = frame.iframe.contentDocument;
    measure(frame);
    layout();
    if (drawnLayer && drawnLayer.frame === frame.def.id && frame.doc) {
      const drawn = findLayer(frame.doc, drawnLayer.id);
      if (drawn) {
        drawnLayer = null;
        hideGhost();
        select(frame, drawn);
        settleView();
        return;
      }
    }
    if (sel && sel.frame === frame) {
      // The document came again (an edit saved, a bot's change): keep the same layer selected.
      const again = frame.doc && findLayer(frame.doc, sel.id);
      if (again) {
        sel.el = again;
        refresh();
      } else {
        deselect();
      }
    }
    followNew();
    settleView();
    pickWanted();
  }

  // Selects the version an ask about a layer brought, once its document is in: the same layer
  // when it kept it, else the version itself. Once per ask.
  function followNew() {
    if (!pending) return;
    const frame = frames.get(pending.version);
    // A version Compare hides is selected once Compare ends.
    if (!frame || !frame.doc || (pair && !laid.includes(frame))) return;
    const layer = findLayer(frame.doc, pending.layer) || rootLayer(frame);
    followed.add(pending.ask);
    pending = null;
    if (layer) select(frame, layer);
  }

  function settleView() {
    if (viewed) return;
    const ready = order.filter((f) => f.def.state === 'ready');
    if (ready.some((f) => !f.doc)) return;
    const saved = pair ? null : scene.view;
    if (saved) setView(saved.x, saved.y, saved.zoom);
    else fit();
    viewed = true;
  }

  function measure(frame) {
    const doc = frame.doc;
    if (!doc || !doc.body) return;
    // The content's own box, never the iframe's: a body stretched to the iframe would keep a
    // frame as tall as it was.
    let right = 0;
    let bottom = 0;
    for (const child of doc.body.children) {
      const rect = child.getBoundingClientRect();
      right = Math.max(right, rect.right);
      bottom = Math.max(bottom, rect.bottom);
    }
    const body = doc.defaultView.getComputedStyle(doc.body);
    frame.w = Math.max(40, Math.ceil(right + (parseFloat(body.marginRight) || 0)));
    frame.h = Math.max(40, Math.ceil(bottom + (parseFloat(body.marginBottom) || 0)));
    frame.iframe.style.width = frame.w + 'px';
  }

  function rootLayer(frame) {
    return frame.doc && frame.doc.body ? frame.doc.body.querySelector('[data-lf-id]') : null;
  }

  // The layer with id `id`, compared as text (never put into a selector).
  function findLayer(doc, id) {
    for (const el of doc.querySelectorAll('[data-lf-id]')) if (el.getAttribute('data-lf-id') === id) return el;
    return null;
  }

  function layout() {
    // A sheet for a version still to come is as tall as the drawn ones beside it.
    const drawn = Math.max(0, ...order.filter((f) => f.iframe).map((f) => f.h));
    for (const f of order) {
      if (!f.iframe && drawn > 0) f.h = Math.max(220, drawn);
      const sheet = f.iframe ? null : f.body.firstElementChild;
      if (sheet) sheet.style.height = f.h + 'px';
    }
    const two = compare.pair();
    laid = two ? two.map((id) => frames.get(id)).filter(Boolean) : order;
    for (const f of order) {
      const off = !laid.includes(f);
      f.wrap.classList.toggle('cmp-off', off);
      f.label.classList.toggle('cmp-off', off);
    }
    let x = 0;
    for (const f of laid) {
      f.x = x;
      f.wrap.style.left = x + 'px';
      f.wrap.style.top = '0px';
      f.body.style.width = f.w + 'px';
      f.body.style.height = f.h + 'px';
      if (f.iframe) f.iframe.style.height = f.h + 'px';
      x += f.w + GAP;
    }
    applyView();
  }

  function applyScene(next) {
    const fresh = next.key !== scene.key;
    if (fresh) wanted = null;
    const copyChanged = JSON.stringify(next.copy) !== JSON.stringify(scene.copy);
    scene = next;
    if (copyChanged) translate();
    compare.apply(next);
    const nextPair = next.compare ? next.compare.left + '\n' + next.compare.right : '';
    const comparing = nextPair && nextPair !== pair;
    const stopped = !nextPair && pair && !fresh;
    if (!pair && nextPair) beforeCompare = !fresh && viewed ? { x: view.x, y: view.y, zoom: view.zoom } : null;
    pair = nextPair;
    if (fresh) {
      if (propsOpen) setProps(false, true);
      sel = null;
      selEl.hidden = true;
      setCommenting(false);
      askIn.value = '';
      cancelMaking();
      if (placing) closeText();
      drawnLayer = null;
      hideGhost();
      for (const f of frames.values()) {
        f.wrap.remove();
        f.label.remove();
      }
      frames.clear();
      viewed = false;
    }
    const seen = new Set();
    order = [];
    for (const def of next.frames) {
      seen.add(def.id);
      let frame = frames.get(def.id);
      if (!frame) {
        frame = makeFrame(def);
        frames.set(def.id, frame);
      }
      // A frame whose state changed (drawn now, failed) starts its body again.
      if (frame.def.state !== def.state) {
        frame.iframe = null;
        frame.src = null;
      }
      frame.def = def;
      fillLabel(frame);
      fillBody(frame);
      order.push(frame);
    }
    for (const [id, f] of frames) {
      if (seen.has(id)) continue;
      f.wrap.remove();
      f.label.remove();
      frames.delete(id);
      if (sel && sel.frame === f) deselect();
    }
    // Keep the names in the frames' order.
    for (const f of order) labelsEl.append(f.label);
    layout();
    if (sel && (!frames.has(sel.frame.def.id) || (comparing && !laid.includes(sel.frame)))) deselect();
    else if (sel) refresh();
    if (comparing && viewed) {
      if (propsOpen) setProps(false);
      fit();
    } else if (stopped) {
      const back = beforeCompare;
      beforeCompare = null;
      if (back) setView(back.x, back.y, back.zoom);
      else fit();
    }
    if (next.select && !followed.has(next.select.ask)) pending = next.select;
    followNew();
    settleView();
  }

  // View: pan and zoom

  function clampZoom(zoom) {
    return Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, zoom));
  }

  function setView(x, y, zoom) {
    view.zoom = clampZoom(zoom);
    view.x = x;
    view.y = y;
    applyView();
  }

  function zoomAt(zoom, sx, sy) {
    const next = clampZoom(zoom);
    const bx = (sx - view.x) / view.zoom;
    const by = (sy - view.y) / view.zoom;
    setView(sx - bx * next, sy - by * next, next);
  }

  function zoomBy(factor) {
    const at = pointer || { x: canvas.clientWidth / 2, y: canvas.clientHeight / 2 };
    zoomAt(view.zoom * factor, at.x, at.y);
  }

  function zoomTo(zoom) {
    zoomAt(zoom, canvas.clientWidth / 2, canvas.clientHeight / 2);
  }

  function pan(dx, dy) {
    setView(view.x + dx, view.y + dy, view.zoom);
  }

  function frameRect(x, y, w, h, top, bottom, side, least) {
    const right = propsOpen ? PROPS_WIDTH : 0;
    const width = Math.max(1, canvas.clientWidth - right - side * 2);
    const height = Math.max(1, canvas.clientHeight - top - bottom);
    // Never blow a small page up past its own size when fitting, nor shrink it past reading.
    const zoom = clampZoom(Math.max(Math.min(width / w, height / h, 1), least || MIN_ZOOM));
    // What doesn't fit starts at the left, the rest a pan away.
    const left = w * zoom > width ? side : side + (width - w * zoom) / 2;
    const down = h * zoom > height ? top : top + (height - h * zoom) / 2;
    setView(left - x * zoom, down - y * zoom, zoom);
  }

  function fit() {
    if (!laid.length) return;
    const last = laid[laid.length - 1];
    // Compare fits both at any size: they are read side by side.
    frameRect(0, 0, last.x + last.w, Math.max(...laid.map((f) => f.h)), PAD + LABEL, 120, PAD, pair ? MIN_ZOOM : FIT_LEAST);
  }

  function zoomToSelection() {
    if (!sel) return;
    const r = sel.el.getBoundingClientRect();
    frameRect(sel.frame.x + r.left, r.top, Math.max(r.width, 1), Math.max(r.height, 1), 120, 160, 120);
  }

  // `frame` whole in view, as Fit would show it alone.
  function showFrame(frame) {
    frameRect(frame.x, 0, frame.w, frame.h, PAD + LABEL, 120, PAD, FIT_LEAST);
  }

  // The selected layer in view: panned to the middle at the same zoom, only when some of it
  // is off screen.
  function showSelection() {
    if (!sel) return;
    if (sel.root) return showFrame(sel.frame);
    const r = sel.el.getBoundingClientRect();
    const right = propsOpen ? PROPS_WIDTH : 0;
    const width = canvas.clientWidth - right;
    const left = view.x + (sel.frame.x + r.left) * view.zoom;
    const top = view.y + r.top * view.zoom;
    const w = r.width * view.zoom;
    const h = r.height * view.zoom;
    if (left >= 0 && top >= LABEL && left + w <= width && top + h <= canvas.clientHeight) return;
    const cx = sel.frame.x + r.left + r.width / 2;
    const cy = r.top + r.height / 2;
    setView(width / 2 - cx * view.zoom, canvas.clientHeight / 2 - cy * view.zoom, view.zoom);
  }

  // A layer the app asked for (the Layers list), once its frame's document is there.
  let wanted = null;

  function pickWanted() {
    if (!wanted) return;
    // Asked for on a page since replaced: version and layer ids repeat across pages.
    if (wanted.scene !== scene.key) {
      wanted = null;
      return;
    }
    const f = frames.get(wanted.frame);
    if (!f) {
      wanted = null;
      return;
    }
    if (!f.doc) return;
    const el = findLayer(f.doc, wanted.layer);
    const lock = wanted.lock;
    wanted = null;
    if (!el) return;
    select(f, el);
    showSelection();
    if (lock) toggleLock();
  }

  function applyView() {
    framesEl.style.transform = 'translate(' + view.x + 'px,' + view.y + 'px) scale(' + view.zoom + ')';
    canvas.style.backgroundPosition = view.x + 'px ' + view.y + 'px';
    for (const f of order) {
      f.label.style.left = view.x + f.x * view.zoom + 'px';
      f.label.style.top = view.y - LABEL + 'px';
      f.label.style.maxWidth = Math.max(0, f.w * view.zoom) + 'px';
    }
    draw();
    placeText();
    clearTimeout(saveTimer);
    // Compare's view is its own: the page's saved view stays as it was.
    if (!scene.key || !viewed || pair) return;
    saveTimer = setTimeout(() => {
      const told = { kind: 'view', scene: scene.key, x: Math.round(view.x * 100) / 100, y: Math.round(view.y * 100) / 100, zoom: Math.round(view.zoom * 10000) / 10000 };
      const key = JSON.stringify(told);
      if (key === lastView) return;
      lastView = key;
      send(told);
    }, 400);
  }

  window.addEventListener('resize', applyView);

  // Selection

  function pick(frame, clientX, clientY) {
    if (!frame.doc) return;
    closePops();
    const rect = frame.body.getBoundingClientRect();
    const scale = rect.width / frame.w;
    const hit = frame.doc.elementFromPoint((clientX - rect.left) / scale, (clientY - rect.top) / scale);
    const layer = (hit && hit.closest('[data-lf-id]')) || rootLayer(frame);
    if (layer) select(frame, layer);
    else deselect();
    if (layer && commenting) askIn.focus();
  }

  function select(frame, el) {
    // A field still being edited commits to its own layer before the selection moves.
    if (document.activeElement && props.contains(document.activeElement)) document.activeElement.blur();
    const id = el.getAttribute('data-lf-id');
    const same = sel && sel.frame === frame && sel.id === id;
    sel = { frame, el, id, root: el === rootLayer(frame) };
    if (!same) {
      askIn.value = '';
      askBot = botFor(frame);
    }
    selEl.hidden = false;
    refresh();
    send({ kind: 'select', scene: scene.key, frame: frame.def.id, layer: id });
  }

  // Who a layer's words go to: the bot named for its version, else the first who can be asked.
  function botFor(frame) {
    const bots = scene.bots || [];
    if (bots.some((bot) => bot.id === frame.def.bot)) return frame.def.bot;
    return bots.length ? bots[0].id : null;
  }

  function deselect() {
    if (!sel) return;
    setCommenting(false);
    if (propsOpen) setProps(false);
    sel = null;
    selEl.hidden = true;
    closePops();
    for (const f of order) f.label.classList.remove('on');
    send({ kind: 'deselect', scene: scene.key });
  }

  function setCommenting(on) {
    commenting = on;
    $('chint').hidden = !on;
    // The palette's Comment tool is this mode.
    if (on && tool !== 'comment') showTool('comment');
    else if (!on && tool === 'comment') showTool('select');
    if (sel) syncBars();
  }

  function layerLocked() {
    if (!sel) return false;
    for (let node = sel.el; node && node.nodeType === 1; node = node.parentElement) {
      if (node.hasAttribute('data-lf-locked')) return true;
    }
    return false;
  }

  function ownLock() {
    return !!sel && sel.el.hasAttribute('data-lf-locked');
  }

  // Why the selected frame can't be changed by hand, if it can't.
  function frameRefusal() {
    return sel ? sel.frame.def.refusal || null : null;
  }

  function kindWord() {
    const tag = sel.el.tagName.toLowerCase();
    if (tag === 'button' || (tag === 'a' && sel.el.closest('[role=button], button, a'))) return t('kind_button');
    if (['input', 'textarea', 'select'].includes(tag)) return t('kind_field');
    if (/^h[1-6]$/.test(tag)) return t('kind_heading');
    if (['img', 'svg', 'picture'].includes(tag)) return t('kind_image');
    if (['p', 'span', 'label', 'li', 'strong', 'em', 'small', 'b', 'i', 'blockquote', 'figcaption'].includes(tag)) return t('kind_text');
    return t('kind_group');
  }

  function refresh() {
    if (!sel) return;
    for (const f of order) f.label.classList.toggle('on', f === sel.frame && sel.root);
    layerBar.hidden = sel.root;
    frameBar.hidden = !sel.root;
    syncBars();
    if (propsOpen) fillProps();
    fade();
    draw();
  }

  // Places the outline, toolbar and prompt over the selected layer, in screen pixels.
  function draw() {
    if (!sel) return;
    const f = sel.frame;
    if (!sel.el.isConnected) return;
    const r = sel.el.getBoundingClientRect();
    const body = f.body.getBoundingClientRect();
    const scale = body.width / f.w;
    const left = body.left + r.left * scale;
    const top = body.top + r.top * scale;
    const w = r.width * scale;
    const h = r.height * scale;
    const away = left > canvas.clientWidth || top > canvas.clientHeight || left + w < 0 || top + h < 0;
    selEl.style.visibility = away ? 'hidden' : '';
    Object.assign(box.style, { left: left + 'px', top: top + 'px', width: w + 'px', height: h + 'px' });
    $('sel-size').textContent = Math.round(r.width) + ' × ' + Math.round(r.height);
    const right = canvas.clientWidth - (propsOpen ? PROPS_WIDTH : 8);
    const bar = sel.root ? frameBar : layerBar;
    const barLeft = clamp(left - (sel.root ? 0 : 14), 8, right - bar.offsetWidth);
    let barTop;
    let askTop;
    if (sel.root) {
      // A frame's toolbar sits under it, the prompt under that.
      // Clear of the tools at the bottom.
      barTop = Math.min(top + h + 36, canvas.clientHeight - 150);
      askTop = barTop + 50;
    } else {
      barTop = top - 58;
      askTop = top + h + 34;
      if (barTop < 8) {
        barTop = top + h + 34;
        askTop = barTop + 50;
      }
    }
    bar.style.left = barLeft + 'px';
    bar.style.top = barTop + 'px';
    ask.style.left = clamp(left, 8, right - ask.offsetWidth) + 'px';
    ask.style.top = Math.min(askTop, canvas.clientHeight - 100) + 'px';
  }

  function clamp(value, lo, hi) {
    return Math.max(lo, Math.min(value, Math.max(lo, hi)));
  }

  function fade() {
    for (const f of order) {
      const faded = propsOpen && !!sel && f !== sel.frame;
      f.wrap.classList.toggle('faded', faded);
      f.label.classList.toggle('faded', faded);
    }
  }

  // Edits

  // Sets CSS properties (`set` as [property, value] pairs; '' takes one off) on the selected
  // layer, shows them, and tells the app, which writes them to the version.
  function restyle(set) {
    if (!sel) return false;
    const why = frameRefusal() || (layerLocked() ? t('locked_layer') : null);
    if (why) {
      toast(why);
      return false;
    }
    for (const [property, value] of set) {
      if (value === '') sel.el.style.removeProperty(property);
      else sel.el.style.setProperty(property, value);
    }
    send({ kind: 'edit', scene: scene.key, frame: sel.frame.def.id, layer: sel.id, change: { style: set } });
    settle();
    return true;
  }

  // After an edit: the document may have grown or shrunk, so its frame fits it again.
  function settle() {
    measure(sel.frame);
    layout();
    refresh();
  }

  function setLink(link) {
    if (!sel) return;
    const why = frameRefusal() || (layerLocked() ? t('locked_layer') : null);
    if (why) return toast(why);
    if (link) sel.el.setAttribute('data-lf-link', link);
    else sel.el.removeAttribute('data-lf-link');
    send({ kind: 'edit', scene: scene.key, frame: sel.frame.def.id, layer: sel.id, change: { link: link || null } });
    refresh();
  }

  function toggleLock() {
    if (!sel) return;
    const why = frameRefusal();
    if (why) return toast(why);
    if (!ownLock() && layerLocked()) return toast(t('locked_parent'));
    const next = !ownLock();
    if (next) sel.el.setAttribute('data-lf-locked', '');
    else sel.el.removeAttribute('data-lf-locked');
    send({ kind: 'edit', scene: scene.key, frame: sel.frame.def.id, layer: sel.id, change: { locked: next } });
    toast(next ? t('locked_now') : t('unlocked_now'));
    refresh();
  }

  function cs() {
    return sel.frame.doc.defaultView.getComputedStyle(sel.el);
  }

  function hex(color) {
    const m = /rgba?\(([\d.]+),\s*([\d.]+),\s*([\d.]+)(?:,\s*([\d.]+))?\)/.exec(color || '');
    if (!m) return null;
    if (m[4] !== undefined && Number(m[4]) === 0) return null;
    return '#' + [m[1], m[2], m[3]].map((n) => Math.round(Number(n)).toString(16).padStart(2, '0')).join('');
  }

  // The design's own name for a colour ("Green 600" for --green-600), when it is opaque and the
  // selected version names it.
  function tokenOf(color) {
    const m = /rgba?\(([\d.]+),\s*([\d.]+),\s*([\d.]+)(?:,\s*([\d.]+))?\)/.exec(color || '');
    if (!m || (m[4] !== undefined && Number(m[4]) !== 1)) return null;
    const value = hex(color);
    return ((sel && sel.frame.def.tokens) || []).find((token) => token.hex === value) || null;
  }

  // A colour as Properties and the toolbars name it: its token, else its hex.
  function colourName(color) {
    const token = tokenOf(color);
    return token ? token.name : hex(color);
  }

  // What a colour field's text means: a token's name, else a hex colour.
  function typedColour(text) {
    const want = text.trim().toLowerCase();
    const token = ((sel && sel.frame.def.tokens) || []).find((each) => each.name.toLowerCase() === want);
    return token ? token.hex : colorValue(text);
  }

  function num(value) {
    const n = parseFloat(value);
    return Number.isFinite(n) ? Math.round(n * 10) / 10 : 0;
  }

  function fontName(family) {
    const first = (family || '').split(',')[0].replace(/["']/g, '').trim().toLowerCase();
    if (['system-ui', '-apple-system', 'blinkmacsystemfont'].includes(first)) {
      const system = (scene.fonts || [])[1];
      if (system) return system.name;
    }
    const known = (scene.fonts || []).find((font) => font.value.split(',')[0].replace(/["']/g, '').trim().toLowerCase() === first);
    if (known) return known.name;
    return (family || '').split(',')[0].replace(/["']/g, '').trim() || 'Inter';
  }

  // Toolbars

  function syncBars() {
    const style = cs();
    const refused = !!frameRefusal();
    const locked = layerLocked();
    const off = refused || locked;
    $('tb-font-v').textContent = fontName(style.fontFamily);
    $('tb-size-v').textContent = String(num(style.fontSize));
    $('tb-bold').setAttribute('aria-pressed', String(Number(style.fontWeight) >= 600));
    $('tb-italic').setAttribute('aria-pressed', String(style.fontStyle === 'italic'));
    $('tb-underline').setAttribute('aria-pressed', String((style.textDecorationLine || '').includes('underline')));
    $('tb-color-v').style.background = hex(style.color) || 'transparent';
    const align = ['center', 'right'].includes(style.textAlign) ? style.textAlign : 'left';
    $('tb-align-i').setAttribute('d', ALIGN_ICONS[align]);
    $('tb-link').setAttribute('aria-pressed', String(sel.el.hasAttribute('data-lf-link')));
    for (const id of ['tb-size', 'tb-bold', 'tb-italic', 'tb-underline', 'tb-color', 'tb-align', 'tb-link', 'ft-fill', 'ft-dir', 'ft-align', 'ft-radius']) {
      $(id).disabled = off;
      $(id).title = off ? frameRefusal() || t('locked_layer') : t($(id).dataset.tt);
    }
    // The colour swatches say the design's name for their colour.
    if (!off) {
      $('tb-color').title = t('colour') + ': ' + (colourName(style.color) || t('none'));
      $('ft-fill').title = t('fill') + ': ' + (colourName(style.backgroundColor) || t('none'));
    }
    for (const id of ['tb-color', 'ft-fill']) $(id).setAttribute('aria-label', $(id).title);
    for (const b of document.querySelectorAll('.pop.swatches button')) {
      const token = tokenOf(b.style.backgroundColor);
      b.title = token ? token.name : b.dataset.hex;
      b.setAttribute('aria-label', b.title);
    }
    // The frame's own look.
    $('ft-fill-v').style.background = hex(style.backgroundColor) || 'transparent';
    const column = !style.display.includes('flex') || style.flexDirection.startsWith('column');
    $('ft-dir-i').setAttribute('d', column ? DIR_ICONS.column : DIR_ICONS.row);
    $('ft-radius-v').textContent = String(num(style.borderTopLeftRadius));
    for (const lock of document.querySelectorAll('.tb .lock')) {
      const own = ownLock();
      lock.setAttribute('aria-pressed', String(own));
      lock.title = own ? t('unlock') : t('lock');
      lock.setAttribute('aria-label', lock.title);
      lock.disabled = refused;
    }
    for (const b of document.querySelectorAll('.tb .comment')) b.setAttribute('aria-pressed', String(commenting));
    for (const b of document.querySelectorAll('.tb .props')) b.setAttribute('aria-pressed', String(propsOpen));
    const chosen = (scene.bots || []).find((b) => b.id === askBot);
    const bot = chosen ? chosen.name : null;
    const face = chosen ? chosen.face : null;
    $('ask-face').hidden = !face || commenting;
    if (face) $('ask-face').src = face;
    $('ask-initial').hidden = !!face || !bot || commenting;
    $('ask-initial').textContent = bot ? bot.slice(0, 1).toUpperCase() : '';
    $('ask-name').textContent = bot || '';
    // A comment goes to who it names, not to one bot: nothing to choose then.
    $('ask-who').hidden = commenting || !bot;
    $('ask-who').disabled = (scene.bots || []).length < 2;
    if (commenting) askIn.placeholder = sel.root ? t('comment_version') : t('comment_layer', { kind: kindWord() });
    else if (!bot) askIn.placeholder = t('ask_no_bot');
    else askIn.placeholder = sel.root ? t('ask_version', { bot }) : t('ask_layer', { bot, kind: kindWord() });
  }

  function closePops() {
    for (const pop of document.querySelectorAll('.tb .pop, .ask .pop')) pop.hidden = true;
    for (const b of document.querySelectorAll('.tb [aria-haspopup], .ask [aria-haspopup]')) b.setAttribute('aria-expanded', 'false');
  }

  function togglePop(button, pop) {
    const open = pop.hidden;
    closePops();
    pop.hidden = !open;
    button.setAttribute('aria-expanded', String(open));
    if (open) {
      const first = pop.querySelector('button.on') || pop.querySelector('button, input');
      if (first) first.focus();
    }
    return open;
  }

  function menuButton(text, onPick) {
    const b = document.createElement('button');
    b.type = 'button';
    b.textContent = text;
    b.addEventListener('click', () => {
      closePops();
      onPick();
    });
    return b;
  }

  function swatches(pop, property) {
    for (const color of SWATCHES) {
      const b = menuButton('', () => restyle([[property, color]]));
      b.title = color;
      b.dataset.hex = color;
      b.setAttribute('aria-label', color);
      b.style.background = color;
      pop.append(b);
    }
  }

  for (const size of SIZES) $('pop-sizes').append(menuButton(String(size), () => restyle([['font-size', size + 'px']])));
  swatches($('pop-color'), 'color');
  swatches($('pop-fill'), 'background-color');
  for (const r of RADII) {
    $('pop-radius').append(menuButton(String(r), () => restyle(['top-left', 'top-right', 'bottom-right', 'bottom-left'].map((c) => ['border-' + c + '-radius', r + 'px']))));
  }

  function fillFonts() {
    const pop = $('pop-fonts');
    pop.textContent = '';
    for (const font of scene.fonts || []) pop.append(menuButton(font.name, () => restyle([['font-family', font.value]])));
  }

  $('tb-size').addEventListener('click', (event) => {
    if (!togglePop(event.currentTarget, $('pop-size'))) return;
    const size = String(num(cs().fontSize));
    for (const b of $('pop-sizes').children) b.classList.toggle('on', b.textContent === size);
    const font = fontName(cs().fontFamily);
    for (const b of $('pop-fonts').children) b.classList.toggle('on', b.textContent === font);
  });
  $('tb-color').addEventListener('click', (event) => togglePop(event.currentTarget, $('pop-color')));
  $('tb-bold').addEventListener('click', () => restyle([['font-weight', Number(cs().fontWeight) >= 600 ? '400' : '700']]));
  $('tb-italic').addEventListener('click', () => restyle([['font-style', cs().fontStyle === 'italic' ? 'normal' : 'italic']]));
  $('tb-underline').addEventListener('click', () => {
    const on = (cs().textDecorationLine || '').includes('underline');
    restyle([['text-decoration-line', on ? 'none' : 'underline']]);
  });
  $('tb-align').addEventListener('click', (event) => togglePop(event.currentTarget, $('pop-talign')));
  for (const b of $('pop-talign').children) {
    b.addEventListener('click', () => {
      closePops();
      restyle([['text-align', b.dataset.talign]]);
    });
  }
  $('tb-link').addEventListener('click', (event) => {
    if (!togglePop(event.currentTarget, $('pop-link'))) return;
    $('link-in').value = sel.el.getAttribute('data-lf-link') || '';
    $('link-in').focus();
  });
  $('pop-link').addEventListener('submit', (event) => {
    event.preventDefault();
    const value = $('link-in').value.trim();
    if (value && !/^https?:\/\/[^\s/]+\S*$/i.test(value)) {
      toast(t('link_bad'));
      return;
    }
    closePops();
    setLink(value);
  });
  $('ft-fill').addEventListener('click', (event) => togglePop(event.currentTarget, $('pop-fill')));
  $('ft-dir').addEventListener('click', (event) => togglePop(event.currentTarget, $('pop-dir')));
  for (const b of $('pop-dir').children) {
    b.addEventListener('click', () => {
      closePops();
      restyle([['display', 'flex'], ['flex-direction', b.dataset.dir]]);
    });
  }
  $('ft-align').addEventListener('click', (event) => togglePop(event.currentTarget, $('pop-align')));
  for (const b of $('pop-align').children) {
    b.addEventListener('click', () => {
      closePops();
      const style = cs();
      const set = [['align-items', b.dataset.align]];
      if (!style.display.includes('flex')) set.unshift(['display', 'flex'], ['flex-direction', 'column']);
      restyle(set);
    });
  }
  $('ft-radius').addEventListener('click', (event) => togglePop(event.currentTarget, $('pop-radius')));
  for (const b of document.querySelectorAll('.tb .lock')) b.addEventListener('click', toggleLock);
  for (const b of document.querySelectorAll('.tb .comment')) {
    b.addEventListener('click', () => {
      setCommenting(!commenting);
      askIn.focus();
    });
  }
  for (const b of document.querySelectorAll('.tb .props')) b.addEventListener('click', () => setProps(!propsOpen));
  for (const bar of [layerBar, frameBar]) {
    bar.addEventListener('mousedown', (event) => {
      if (!(event.target instanceof HTMLInputElement)) event.preventDefault();
    });
  }
  // Arrow keys move along a menu's items.
  for (const pop of document.querySelectorAll('.tb .pop, .ask .pop')) {
    pop.addEventListener('keydown', (event) => {
      if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
      const items = [...pop.querySelectorAll('button')];
      const at = items.indexOf(document.activeElement);
      if (at < 0) return;
      event.preventDefault();
      items[(at + (event.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length].focus();
    });
  }

  // Prompt

  // A bot's row in a menu: its picture (or initial) and name.
  function botButton(bot, on, onPick) {
    const b = menuButton('', onPick);
    b.setAttribute('role', 'menuitem');
    if (on) b.classList.add('on');
    const face = document.createElement(bot.face ? 'img' : 'span');
    face.className = bot.face ? 'face' : 'face initial';
    if (bot.face) {
      face.src = bot.face;
      face.alt = '';
    } else face.textContent = bot.name.slice(0, 1).toUpperCase();
    const name = document.createElement('span');
    name.textContent = bot.name;
    b.append(face, name);
    return b;
  }

  $('ask-who').addEventListener('click', (event) => {
    const pop = $('pop-bots');
    pop.textContent = '';
    delete pop.dataset.mention;
    for (const bot of scene.bots || []) {
      pop.append(botButton(bot, bot.id === askBot, () => {
        askBot = bot.id;
        refresh();
        askIn.focus();
      }));
    }
    togglePop(event.currentTarget, pop);
  });

  // @ in the box: the bots it may name, with their pictures, as you type; ↑↓ move, ↵ or Tab
  // take one (a prompt then goes to that bot). The box keeps the keys.
  let mentionPick = 0;
  function mentionWord() {
    const caret = askIn.selectionStart == null ? askIn.value.length : askIn.selectionStart;
    const head = askIn.value.slice(0, caret);
    const found = /(^|[^\p{L}\p{N}.])@([\p{L}\p{N}_-]*)$/u.exec(head);
    return found ? { at: caret - found[2].length - 1, caret, word: found[2].toLowerCase() } : null;
  }
  function mentionChoices() {
    const word = mentionWord();
    if (!word) return [];
    return (scene.bots || []).filter((bot) => bot.id.toLowerCase().startsWith(word.word) || bot.name.toLowerCase().startsWith(word.word)).slice(0, 6);
  }
  function showMentions() {
    const pop = $('pop-bots');
    const list = mentionChoices();
    if (!list.length) {
      if (pop.dataset.mention) {
        pop.hidden = true;
        delete pop.dataset.mention;
      }
      return;
    }
    mentionPick = Math.min(mentionPick, list.length - 1);
    pop.textContent = '';
    list.forEach((bot, ix) => pop.append(botButton(bot, ix === mentionPick, () => takeMention(bot))));
    pop.dataset.mention = '1';
    pop.hidden = false;
  }
  function takeMention(bot) {
    const word = mentionWord();
    const pop = $('pop-bots');
    pop.hidden = true;
    delete pop.dataset.mention;
    if (!word) return;
    const name = /^[\p{L}\p{N}_-]+$/u.test(bot.name) ? bot.name : bot.id;
    const value = askIn.value;
    askIn.value = value.slice(0, word.at) + '@' + name + ' ' + value.slice(word.caret);
    const at = word.at + name.length + 2;
    askIn.setSelectionRange(at, at);
    if (!commenting) {
      askBot = bot.id;
      refresh();
    }
    askIn.focus();
  }
  askIn.addEventListener('input', () => {
    mentionPick = 0;
    showMentions();
  });

  askIn.addEventListener('compositionstart', () => { composing = true; });
  askIn.addEventListener('compositionend', () => { setTimeout(() => { composing = false; }, 0); });
  askIn.addEventListener('keydown', (event) => {
    // The Enter that ends a Korean or Japanese composition only confirms the text.
    if (event.key === 'Enter' && (event.isComposing || event.keyCode === 229 || composing)) {
      event.preventDefault();
      return;
    }
    const open = $('pop-bots').dataset.mention && !$('pop-bots').hidden;
    if (!open || event.metaKey || event.ctrlKey || event.altKey) return;
    const list = mentionChoices();
    if (!list.length) return;
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      mentionPick = (mentionPick + (event.key === 'ArrowDown' ? 1 : list.length - 1)) % list.length;
      showMentions();
    } else if (event.key === 'Enter' || event.key === 'Tab') {
      event.preventDefault();
      takeMention(list[Math.min(mentionPick, list.length - 1)]);
    }
  });
  ask.addEventListener('submit', (event) => {
    event.preventDefault();
    if (composing || !sel) return;
    const text = askIn.value.trim();
    if (!text) {
      askIn.focus();
      return;
    }
    if (commenting) send({ kind: 'comment', scene: scene.key, frame: sel.frame.def.id, layer: sel.id, text });
    else if (!askBot) {
      toast(t('ask_no_bot'));
      return;
    } else send({ kind: 'prompt', scene: scene.key, frame: sel.frame.def.id, layer: sel.id, text, bot: askBot });
    askIn.value = '';
    if (tool === 'comment') setTool('select');
  });

  function toast(text) {
    const el = $('toast');
    el.textContent = text;
    el.hidden = false;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { el.hidden = true; }, 2600);
  }

  // Properties

  function setProps(open, quiet) {
    if (open === propsOpen || (open && !sel)) return;
    propsOpen = open;
    clearTimeout(propsTimer);
    canvas.classList.toggle('props-open', open);
    props.setAttribute('aria-hidden', String(!open));
    if (open) {
      props.classList.remove('leaving');
      fillProps();
      props.classList.add('open');
      if (!quiet) send({ kind: 'properties', open: true });
    } else {
      props.classList.add('leaving');
      props.classList.remove('open');
      canvas.classList.add('closing');
      if (document.activeElement && props.contains(document.activeElement)) document.activeElement.blur();
      // The app gives the room back once the card has slid out.
      propsTimer = setTimeout(() => {
        props.classList.remove('leaving');
        canvas.classList.remove('closing');
        if (!quiet) send({ kind: 'properties', open: false });
      }, 150);
    }
    if (sel) refresh();
  }

  $('props-close').addEventListener('click', () => setProps(false));

  function option(select, value, text) {
    const o = document.createElement('option');
    o.value = value;
    o.textContent = text;
    select.append(o);
  }

  function fillOptions() {
    const lists = {
      'p-width-mode': [['fixed', t('fixed')], ['fill', t('fill_parent')], ['fit', t('fit_content')]],
      'p-height-mode': [['fixed', t('fixed')], ['fill', t('fill_parent')], ['fit', t('fit_content')]],
      'p-position': [['static', t('in_flow')], ['absolute', t('absolute')]],
      'p-layout': [['block', t('block')], ['flex', t('stack')], ['grid', t('grid')]],
      'p-shadow': [['none', t('none')]].concat((scene.shadows || []).map((s, n) => [s, t(['small', 'medium', 'large'][n] || 'large')])),
      'p-font': (scene.fonts || []).map((f) => [f.value, f.name]),
      'p-weight': WEIGHTS.map((w) => [w, t('weight_' + w)]),
    };
    for (const id in lists) {
      const select = $(id);
      select.textContent = '';
      for (const [value, text] of lists[id]) option(select, value, text);
    }
    fillFonts();
  }

  // Reads four sides as one field's text: "8", "0 · 16" or "1 · 2 · 3 · 4".
  function sidesText(values) {
    const [top, right, bottom, left] = values.map(num);
    if (top === right && right === bottom && bottom === left) return String(top);
    if (top === bottom && left === right) return top + ' · ' + right;
    return [top, right, bottom, left].join(' · ');
  }

  // A field's text as numbers for four sides, or null when it isn't one.
  function sidesValue(text, lo, hi) {
    const parts = text.trim().split(/[\s·,]+/).filter(Boolean);
    if (![1, 2, 4].includes(parts.length)) return null;
    const nums = parts.map((p) => number(p, lo, hi));
    if (nums.some((n) => n === null)) return null;
    if (nums.length === 1) return [nums[0], nums[0], nums[0], nums[0]];
    if (nums.length === 2) return [nums[0], nums[1], nums[0], nums[1]];
    return nums;
  }

  function number(text, lo, hi) {
    const tx = String(text).trim();
    if (!/^-?\d{1,5}(\.\d{1,2})?$/.test(tx)) return null;
    const n = Number(tx);
    return n >= lo && n <= hi ? n : null;
  }

  function colorValue(text) {
    let tx = text.trim().toLowerCase();
    if (/^[0-9a-f]{6}$/.test(tx)) tx = '#' + tx;
    if (/^#[0-9a-f]{3}$/.test(tx)) tx = '#' + tx[1] + tx[1] + tx[2] + tx[2] + tx[3] + tx[3];
    return /^#[0-9a-f]{6}$/.test(tx) ? tx : null;
  }

  const SIDES = ['top', 'right', 'bottom', 'left'];
  const CORNERS = ['top-left', 'top-right', 'bottom-right', 'bottom-left'];
  const px = (n) => (n === 0 ? '0' : n + 'px');

  // Each field: what it shows for the selected layer, and the edit its text makes (null: not one).
  const FIELDS = {
    width: { read: (s, r) => String(Math.round(r.width)), write: (tx) => { const n = number(tx, 1, 10000); return n === null ? null : [['width', n + 'px']]; }, live: true },
    height: { read: (s, r) => String(Math.round(r.height)), write: (tx) => { const n = number(tx, 1, 10000); return n === null ? null : [['height', n + 'px']]; }, live: true },
    min_width: { read: (s) => limit(s.minWidth), write: (tx) => limitEdit('min-width', tx, '') },
    max_width: { read: (s) => limit(s.maxWidth), write: (tx) => limitEdit('max-width', tx, '') },
    min_height: { read: (s) => limit(s.minHeight), write: (tx) => limitEdit('min-height', tx, '') },
    max_height: { read: (s) => limit(s.maxHeight), write: (tx) => limitEdit('max-height', tx, '') },
    grow: { read: (s) => String(num(s.flexGrow)), write: (tx) => { const n = number(tx, 0, 99); return n === null ? null : [['flex-grow', String(n)]]; } },
    gap: { read: (s) => (s.columnGap === 'normal' ? '0' : String(num(s.columnGap))), write: (tx) => { const n = number(tx, 0, 2000); return n === null ? null : [['gap', px(n)]]; } },
    padding: { read: (s) => sidesText(SIDES.map((d) => s['padding' + cap(d)])), write: (tx) => { const v = sidesValue(tx, 0, 2000); return v && SIDES.map((d, n) => ['padding-' + d, px(v[n])]); } },
    margin: { read: (s) => sidesText(SIDES.map((d) => s['margin' + cap(d)])), write: (tx) => { const v = sidesValue(tx, -2000, 2000); return v && SIDES.map((d, n) => ['margin-' + d, px(v[n])]); } },
    fill: { read: (s) => colourName(s.backgroundColor) || t('none'), write: (tx) => (tx.trim().toLowerCase() === t('none').toLowerCase() || !tx.trim() ? [['background-color', 'transparent']] : (typedColour(tx) ? [['background-color', typedColour(tx)]] : null)), live: true },
    opacity: { read: (s) => String(Math.round(Number(s.opacity) * 100)), write: (tx) => { const n = number(tx, 0, 100); return n === null ? null : [['opacity', String(Math.round(n) / 100)]]; } },
    radius: { read: (s) => String(num(s.borderTopLeftRadius)), write: (tx) => { const n = number(tx, 0, 2000); return n === null ? null : CORNERS.map((c) => ['border-' + c + '-radius', px(n)]); } },
    font_size: { read: (s) => String(num(s.fontSize)), write: (tx) => { const n = number(tx, 1, 400); return n === null ? null : [['font-size', n + 'px']]; } },
    line: { read: (s) => (s.lineHeight === 'normal' ? '' : String(num(s.lineHeight))), write: (tx) => { if (!tx.trim()) return [['line-height', 'normal']]; const n = number(tx, 1, 1000); return n === null ? null : [['line-height', n + 'px']]; } },
    tracking: { read: (s, r, el) => tracking(s), write: (tx) => { const n = number(tx, -100, 200); return n === null ? null : [['letter-spacing', n === 0 ? '0' : Math.round(n * 10) / 1000 + 'em']]; } },
    color: { read: (s) => colourName(s.color) || t('none'), write: (tx) => (typedColour(tx) ? [['color', typedColour(tx)]] : null), live: true },
  };
  for (const [n, d] of SIDES.entries()) {
    FIELDS['padding_' + d] = { read: (s) => String(num(s['padding' + cap(d)])), write: (tx) => { const v = number(tx, 0, 2000); return v === null ? null : [['padding-' + d, px(v)]]; } };
    FIELDS['margin_' + d] = { read: (s) => String(num(s['margin' + cap(d)])), write: (tx) => { const v = number(tx, -2000, 2000); return v === null ? null : [['margin-' + d, px(v)]]; } };
    const corner = CORNERS[n];
    const short = ['tl', 'tr', 'br', 'bl'][n];
    FIELDS['radius_' + short] = { read: (s) => String(num(s['border' + corner.split('-').map(cap).join('') + 'Radius'])), write: (tx) => { const v = number(tx, 0, 2000); return v === null ? null : [['border-' + corner + '-radius', px(v)]]; } };
  }

  function cap(word) {
    return word.slice(0, 1).toUpperCase() + word.slice(1);
  }

  function limit(value) {
    return value === 'none' || value === 'auto' || value === '0px' ? '' : String(num(value));
  }

  function limitEdit(property, text) {
    if (!text.trim()) return [[property, '']];
    const n = number(text, property.startsWith('max') ? 1 : 0, 10000);
    return n === null ? null : [[property, n + 'px']];
  }

  function tracking(s) {
    if (s.letterSpacing === 'normal') return '0';
    const size = parseFloat(s.fontSize) || 16;
    return String(Math.round((parseFloat(s.letterSpacing) / size) * 1000) / 10);
  }

  function widthMode(el, s, axis) {
    const own = el.style[axis];
    if (/px$/.test(own)) return 'fixed';
    if (own === '100%') return 'fill';
    if (own === 'fit-content' || own === 'auto') return 'fit';
    if (axis === 'height') return 'fit';
    return s.display.startsWith('inline') ? 'fit' : 'fill';
  }

  function fillProps() {
    if (!sel) return;
    const el = sel.el;
    const s = cs();
    const r = el.getBoundingClientRect();
    const off = !!frameRefusal() || layerLocked();
    // The title is the path's last step: the layer, or for a whole version its letter.
    $('props-name').textContent = sel.root ? sel.frame.def.short : el.getAttribute('aria-label') || layerName(el);
    // The path from the design down to the layer; each step selects that layer.
    const path = $('props-path');
    path.textContent = '';
    const chevron = () => {
      const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
      svg.setAttribute('viewBox', '0 0 24 24');
      const p = document.createElementNS('http://www.w3.org/2000/svg', 'path');
      p.setAttribute('d', 'm9 6 6 6-6 6');
      svg.append(p);
      return svg;
    };
    const design = document.createElement('span');
    design.textContent = scene.design || '';
    if (scene.design) path.append(design, chevron());
    const chain = [];
    for (let node = el; node && node.nodeType === 1; node = node.parentElement) {
      if (node.hasAttribute('data-lf-id')) chain.unshift(node);
    }
    chain.forEach((node, n) => {
      const step = document.createElement('button');
      step.type = 'button';
      step.textContent = n === 0 ? sel.frame.def.short : layerName(node);
      if (node === el) step.className = 'cur';
      step.addEventListener('click', () => select(sel.frame, node));
      if (n > 0) path.append(chevron());
      path.append(step);
    });
    for (const input of props.querySelectorAll('input[data-field]')) {
      const field = FIELDS[input.dataset.field];
      if (!field) continue;
      if (document.activeElement !== input) input.value = field.read(s, r, el);
      input.disabled = off;
      input.parentElement.classList.remove('bad');
    }
    $('p-fill-sw').style.background = hex(s.backgroundColor) || 'transparent';
    $('p-color-sw').style.background = hex(s.color) || 'transparent';
    $('p-opacity-range').value = String(Math.round(Number(s.opacity) * 100));
    rangeFill();
    $('p-opacity-range').disabled = off;
    $('p-width-mode').value = widthMode(el, s, 'width');
    $('p-height-mode').value = widthMode(el, s, 'height');
    $('p-position').value = s.position === 'absolute' ? 'absolute' : 'static';
    const display = s.display.includes('grid') ? 'grid' : s.display.includes('flex') ? 'flex' : 'block';
    $('p-layout').value = display;
    $('p-shadow').value = (scene.shadows || []).find((shadow) => sameShadow(el.style.boxShadow, shadow)) || 'none';
    const font = (scene.fonts || []).find((f) => fontName(f.value) === fontName(s.fontFamily));
    if (font) $('p-font').value = font.value;
    else $('p-font').selectedIndex = -1;
    $('p-weight').value = String(Math.round(Number(s.fontWeight) / 100) * 100);
    for (const select of props.querySelectorAll('select')) select.disabled = off;
    const flex = display === 'flex';
    const row = flex && s.flexDirection.startsWith('row');
    segment($('p-dir'), 'dir', flex ? (row ? 'row' : 'column') : null, off);
    $('p-wrap').setAttribute('aria-pressed', String(flex && s.flexWrap === 'wrap'));
    $('p-wrap').disabled = off || !flex;
    const main = normal(s.justifyContent);
    const cross = normal(s.alignItems);
    segment($('p-align-x'), 'a', flex ? (row ? main : cross) : null, off || !flex);
    segment($('p-align-y'), 'a', flex ? (row ? cross : main) : null, off || !flex);
    $('p-spread').setAttribute('aria-pressed', String(flex && s.justifyContent === 'space-between'));
    $('p-spread').disabled = off || !flex;
    $('p-gap').disabled = off || display === 'block';
    segment($('p-border'), 'border', s.borderTopStyle === 'dashed' ? 'dashed' : s.borderTopStyle === 'solid' && parseFloat(s.borderTopWidth) > 0 ? 'solid' : 'none', off);
    segment($('p-text-align'), 'align', ['center', 'right'].includes(s.textAlign) ? s.textAlign : 'left', off);
    // Placing the layer in its parent: only when it is in one.
    const parent = parentLayout();
    for (const b of $('p-place').children) {
      const horizontal = ['left', 'center', 'right'].includes(b.dataset.place);
      b.disabled = off || !parent || (!horizontal && parent === 'block');
    }
  }

  function layerName(node) {
    const tag = node.tagName.toLowerCase();
    const text = (node.getAttribute('aria-label') || node.getAttribute('alt') || node.textContent || '').trim().replace(/\s+/g, ' ');
    if (text && text.length <= 24) return text;
    if (text) return text.slice(0, 22) + '…';
    return tag;
  }

  function normal(value) {
    if (value === 'center') return 'center';
    if (value === 'flex-end' || value === 'end' || value === 'right') return 'flex-end';
    if (value === 'stretch' || value === 'space-between') return null;
    return 'flex-start';
  }

  function sameShadow(own, shadow) {
    return own.replace(/\s+/g, '').replace(/\.0+/g, '') === shadow.replace(/\s+/g, '').replace(/\.0+/g, '') || (own && shadow.replace(/\s/g, '').includes(own.replace(/\s/g, '').slice(-14)));
  }

  function segment(group, key, value, disabled) {
    for (const b of group.children) {
      b.classList.toggle('on', b.dataset[key] === value);
      b.disabled = disabled;
    }
  }

  // How the selected layer's parent lays it out: 'row', 'column', 'block', or null (no parent layer).
  function parentLayout() {
    if (!sel || sel.root) return null;
    const parent = sel.el.parentElement && sel.el.parentElement.closest('[data-lf-id]');
    if (!parent) return null;
    const ps = sel.frame.doc.defaultView.getComputedStyle(parent);
    if (!ps.display.includes('flex')) return 'block';
    return ps.flexDirection.startsWith('row') ? 'row' : 'column';
  }

  for (const input of props.querySelectorAll('input[data-field]')) {
    const field = FIELDS[input.dataset.field];
    if (!field) continue;
    // The layer as it was when the field took focus, to put back if the field ends invalid.
    let before = null;
    input.addEventListener('focus', () => { before = sel ? { el: sel.el, css: sel.el.style.cssText } : null; });
    input.addEventListener('input', () => {
      const set = field.write(input.value);
      input.parentElement.classList.toggle('bad', set === null);
      // Sizes and colours show as you type; the edit is sent when you're done.
      if (field.live && set && sel && !frameRefusal() && !layerLocked()) {
        for (const [property, value] of set) sel.el.style.setProperty(property, value);
        if (input.dataset.field === 'fill') $('p-fill-sw').style.background = set[0][1];
        if (input.dataset.field === 'color') $('p-color-sw').style.background = set[0][1];
        draw();
      }
    });
    input.addEventListener('change', () => {
      const set = field.write(input.value);
      if (set === null) {
        if (before && sel && before.el === sel.el) {
          sel.el.style.cssText = before.css;
          draw();
        }
        fillProps();
        return;
      }
      restyle(set);
    });
    input.addEventListener('keydown', (event) => {
      if (event.key === 'Enter' && !event.isComposing && event.keyCode !== 229) input.blur();
    });
  }

  $('p-opacity-range').addEventListener('input', () => {
    if (!sel || frameRefusal() || layerLocked()) return;
    sel.el.style.setProperty('opacity', String(Number($('p-opacity-range').value) / 100));
    $('p-opacity').value = $('p-opacity-range').value;
    rangeFill();
  });

  // The slider's track is filled up to its thumb.
  function rangeFill() {
    $('p-opacity-range').style.setProperty('--fill', String(Number($('p-opacity-range').value) / 100));
  }
  $('p-opacity-range').addEventListener('change', () => restyle([['opacity', String(Number($('p-opacity-range').value) / 100)]]));

  $('p-width-mode').addEventListener('change', (event) => {
    const mode = event.target.value;
    const r = sel.el.getBoundingClientRect();
    restyle([['width', mode === 'fixed' ? Math.max(1, Math.round(r.width)) + 'px' : mode === 'fill' ? '100%' : 'fit-content']]);
  });
  $('p-height-mode').addEventListener('change', (event) => {
    const mode = event.target.value;
    const r = sel.el.getBoundingClientRect();
    restyle([['height', mode === 'fixed' ? Math.max(1, Math.round(r.height)) + 'px' : mode === 'fill' ? '100%' : 'auto']]);
  });
  $('p-position').addEventListener('change', (event) => restyle([['position', event.target.value]]));
  $('p-layout').addEventListener('change', (event) => restyle([['display', event.target.value]]));
  $('p-shadow').addEventListener('change', (event) => restyle([['box-shadow', event.target.value]]));
  $('p-font').addEventListener('change', (event) => restyle([['font-family', event.target.value]]));
  $('p-weight').addEventListener('change', (event) => restyle([['font-weight', event.target.value]]));
  $('p-limits').addEventListener('click', (event) => {
    const rows = $('p-limit-rows');
    rows.hidden = !rows.hidden;
    event.currentTarget.setAttribute('aria-pressed', String(!rows.hidden));
  });
  for (const b of $('p-dir').children) b.addEventListener('click', () => restyle([['display', 'flex'], ['flex-direction', b.dataset.dir]]));
  $('p-wrap').addEventListener('click', () => restyle([['flex-wrap', cs().flexWrap === 'wrap' ? 'nowrap' : 'wrap']]));
  for (const [id, horizontal] of [['p-align-x', true], ['p-align-y', false]]) {
    for (const b of $(id).children) {
      b.addEventListener('click', () => {
        const row = cs().flexDirection.startsWith('row');
        // Across a row the horizontal choice is the main axis; down a column it is the cross axis.
        const mainAxis = horizontal === row;
        restyle([[mainAxis ? 'justify-content' : 'align-items', b.dataset.a]]);
      });
    }
  }
  $('p-spread').addEventListener('click', () => restyle([['justify-content', cs().justifyContent === 'space-between' ? 'normal' : 'space-between']]));
  for (const b of $('p-border').children) {
    b.addEventListener('click', () => {
      const set = [['border-style', b.dataset.border]];
      if (b.dataset.border !== 'none' && !(parseFloat(cs().borderTopWidth) > 0)) set.push(['border-width', '1px']);
      restyle(set);
    });
  }
  for (const b of $('p-text-align').children) b.addEventListener('click', () => restyle([['text-align', b.dataset.align]]));
  for (const b of props.querySelectorAll('.sides')) {
    b.addEventListener('click', () => {
      const rows = $(b.dataset.sides + '-sides');
      rows.hidden = !rows.hidden;
      b.setAttribute('aria-pressed', String(!rows.hidden));
    });
  }
  for (const b of $('p-place').children) {
    b.addEventListener('click', () => {
      const parent = parentLayout();
      const place = b.dataset.place;
      const horizontal = ['left', 'center', 'right'].includes(place);
      const self = { left: 'flex-start', top: 'flex-start', center: 'center', middle: 'center', right: 'flex-end', bottom: 'flex-end' }[place];
      // Along the parent's own direction a layer moves with auto margins; across it, with align-self.
      const along = (parent === 'row' && horizontal) || (parent === 'column' && !horizontal) || parent === 'block';
      if (!along) return restyle([['align-self', self]]);
      const [a, b2] = horizontal ? ['margin-left', 'margin-right'] : ['margin-top', 'margin-bottom'];
      const first = self === 'flex-start' ? '0' : 'auto';
      const second = self === 'flex-end' ? '0' : 'auto';
      restyle([[a, first], [b2, second]]);
    });
  }


  // Drawing: Frame, Text and Draw. The page shows what is being drawn over the canvas; on
  // release it tells the app the numbers (and the text) and the app writes the layer, last in
  // the version's page, then shows the version again with it, selected.

  // The ready version under a point on the screen.
  function frameAt(clientX, clientY) {
    for (const f of order) {
      if (!f.doc || f.def.state !== 'ready') continue;
      const r = f.body.getBoundingClientRect();
      if (clientX >= r.left && clientX <= r.right && clientY >= r.top && clientY <= r.bottom) return f;
    }
    return null;
  }

  // Why nothing may be drawn on `frame`, if it may not.
  function drawRefusal(frame) {
    if (frame.def.refusal) return frame.def.refusal;
    const root = rootLayer(frame);
    if (!root) return t('drawing_wait');
    if (root.hasAttribute('data-lf-locked')) return t('locked_layer');
    return null;
  }

  // A point on the screen in `frame`'s document pixels, where a layer put last in its body
  // would be placed (a positioned body moves the corner).
  function docPoint(frame, clientX, clientY) {
    if (!frame.doc) return null;
    const r = frame.body.getBoundingClientRect();
    const scale = r.width / frame.w;
    let x = (clientX - r.left) / scale;
    let y = (clientY - r.top) / scale;
    const doc = frame.doc;
    const win = doc.defaultView;
    for (const el of [doc.body, doc.documentElement]) {
      const style = win.getComputedStyle(el);
      if (style.position !== 'static' || style.transform !== 'none') {
        const box = el.getBoundingClientRect();
        x -= box.left + el.clientLeft;
        y -= box.top + el.clientTop;
        break;
      }
    }
    return { x: Math.round(Math.max(0, x) * 10) / 10, y: Math.round(Math.max(0, y) * 10) / 10 };
  }

  // A point in `frame`'s document back on the screen.
  function screenPoint(frame, point) {
    if (!frame.doc) return null;
    const r = frame.body.getBoundingClientRect();
    const c = canvas.getBoundingClientRect();
    const scale = r.width / frame.w;
    const doc = frame.doc;
    let ox = 0;
    let oy = 0;
    for (const el of [doc.body, doc.documentElement]) {
      const style = doc.defaultView.getComputedStyle(el);
      if (style.position !== 'static' || style.transform !== 'none') {
        const box = el.getBoundingClientRect();
        ox = box.left + el.clientLeft;
        oy = box.top + el.clientTop;
        break;
      }
    }
    return { x: r.left - c.left + (point.x + ox) * scale, y: r.top - c.top + (point.y + oy) * scale, scale };
  }

  function newId() {
    const bytes = new Uint8Array(5);
    crypto.getRandomValues(bytes);
    return 'n' + [...bytes].map((b) => b.toString(16).padStart(2, '0')).join('');
  }

  function hideGhost() {
    ghost.hidden = true;
    // An <svg> has no `hidden` property: the attribute itself.
    ghostLine.toggleAttribute('hidden', true);
    $('ghost-path').setAttribute('d', '');
  }

  function cancelMaking() {
    if (!making) return;
    making = null;
    if (!drawnLayer) hideGhost();
  }

  function showFrameGhost(m) {
    const a = screenPoint(m.frame, m.from);
    const b = screenPoint(m.frame, m.to);
    if (!a || !b) return;
    Object.assign(ghost.style, { left: Math.min(a.x, b.x) + 'px', top: Math.min(a.y, b.y) + 'px', width: Math.abs(b.x - a.x) + 'px', height: Math.abs(b.y - a.y) + 'px' });
    ghost.hidden = false;
  }

  function showLineGhost() {
    if (!making.frame.doc) return;
    const d = making.points.map((p, n) => {
      const s = screenPoint(making.frame, p);
      return (n ? 'L' : 'M') + s.x.toFixed(1) + ' ' + s.y.toFixed(1);
    }).join(' ');
    $('ghost-path').setAttribute('d', d);
    ghostLine.toggleAttribute('hidden', false);
  }

  // Fewer points for a long line: every other one until it fits, keeping both ends.
  function thin(points) {
    let out = points;
    while (out.length > POINTS_MOST) out = out.filter((_, n) => n % 2 === 0 || n === out.length - 1);
    return out;
  }

  function sendAdd(frame, shape) {
    const root = rootLayer(frame);
    if (!root) return;
    const id = newId();
    drawnLayer = { frame: frame.def.id, id };
    send({ kind: 'edit', scene: scene.key, frame: frame.def.id, layer: root.getAttribute('data-lf-id'), change: { add: { id, shape } } });
  }

  function startMaking(event) {
    const frame = frameAt(event.clientX, event.clientY);
    if (!frame) {
      toast(t('draw_on_version'));
      return;
    }
    const why = drawRefusal(frame);
    if (why) {
      toast(why);
      return;
    }
    closePops();
    const from = docPoint(frame, event.clientX, event.clientY);
    if (tool === 'text') {
      // A click away from a box with words in it puts them in; an empty box moves.
      if (placing && textNew.value.trim()) return commitText();
      openText(frame, from);
      return;
    }
    drawnLayer = null;
    making = { frame, kind: tool, from, to: from, points: [from] };
  }

  window.addEventListener('mousemove', (event) => {
    if (!making) return;
    const to = docPoint(making.frame, event.clientX, event.clientY);
    // The version came again under the pointer (a bot changed it): this drag is over.
    if (!to) return cancelMaking();
    making.to = to;
    if (making.kind === 'frame') showFrameGhost(making);
    else {
      const last = making.points[making.points.length - 1];
      if (Math.hypot(to.x - last.x, to.y - last.y) >= POINT_STEP) making.points.push(to);
      showLineGhost();
    }
  });

  window.addEventListener('mouseup', () => {
    if (!making) return;
    const done = making;
    making = null;
    if (!done.frame.doc) return hideGhost();
    if (done.kind === 'frame') {
      const x = Math.min(done.from.x, done.to.x);
      const y = Math.min(done.from.y, done.to.y);
      let width = Math.abs(done.to.x - done.from.x);
      let height = Math.abs(done.to.y - done.from.y);
      // A click without a drag draws a frame of a set size.
      if (width < 4 && height < 4) {
        width = 120;
        height = 80;
        showFrameGhost({ frame: done.frame, from: { x, y }, to: { x: x + width, y: y + height } });
      }
      sendAdd(done.frame, { frame: { x, y, width: Math.max(1, width), height: Math.max(1, height) } });
    } else {
      const points = thin(done.points);
      if (points.length < 2) {
        hideGhost();
        return;
      }
      sendAdd(done.frame, { path: { points: points.map((p) => [p.x, p.y]) } });
    }
    setTool('select');
  });

  // Text: a box over the version where it was clicked, in the layer's own look; Enter (not
  // while composing) or a click elsewhere puts it in the version, an empty one is dropped.
  function openText(frame, at) {
    placing = { frame, x: at.x, y: at.y };
    textNew.value = '';
    textNew.placeholder = t('text_new');
    textNew.hidden = false;
    placeText();
    textNew.focus();
  }

  function placeText() {
    if (!placing) return;
    const s = screenPoint(placing.frame, placing);
    if (!s) return;
    const lines = textNew.value.split('\n').length;
    Object.assign(textNew.style, {
      left: s.x + 'px',
      top: s.y + 'px',
      fontSize: TEXT_SIZE * s.scale + 'px',
      lineHeight: TEXT_LINE * s.scale + 'px',
      height: lines * TEXT_LINE * s.scale + 'px',
      width: '1px',
    });
    // As wide as what is typed (or the placeholder), whatever the script.
    textNew.style.width = Math.max(40, textNew.scrollWidth + 4 * s.scale) + 'px';
  }

  function closeText() {
    placing = null;
    textNew.hidden = true;
    textNew.value = '';
    textNew.blur();
  }

  function commitText() {
    if (!placing) return;
    const at = placing;
    const text = textNew.value.replace(/\r\n?/g, '\n').replace(/\t/g, '    ').replace(/[\u0000-\u0008\u000b-\u001f\u007f]/g, '');
    closeText();
    if (!text.trim()) return;
    sendAdd(at.frame, { text: { x: at.x, y: at.y, text } });
    setTool('select');
  }

  textNew.addEventListener('compositionstart', () => { textComposing = true; });
  textNew.addEventListener('compositionend', () => { setTimeout(() => { textComposing = false; }, 0); });
  textNew.addEventListener('input', placeText);
  textNew.addEventListener('keydown', (event) => {
    if (event.isComposing || event.keyCode === 229 || textComposing) return;
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      commitText();
    }
  });
  textNew.addEventListener('blur', () => {
    // Clicking another tool or the canvas puts the text in (after a composition ends, so its
    // last syllable is kept); a closed box stays closed.
    if (placing) setTimeout(() => { textComposing = false; commitText(); }, 0);
  });

  canvas.addEventListener('mousedown', (event) => {
    if (chrome(event.target)) return;
    // A press that never became a click (released off the canvas) holds no click back.
    suppressClick = false;
    if (event.button !== 0 || spaceDown) return;
    if (tool !== 'frame' && tool !== 'text' && tool !== 'draw') return;
    event.preventDefault();
    event.stopPropagation();
    suppressClick = true;
    startMaking(event);
  }, true);

  // Keys and clicks

  canvas.addEventListener('wheel', (event) => {
    if (layerBar.contains(event.target) || frameBar.contains(event.target)) return;
    event.preventDefault();
    const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? canvas.clientHeight : 1;
    const rect = canvas.getBoundingClientRect();
    if (event.ctrlKey || event.metaKey) {
      zoomAt(view.zoom * Math.exp(-event.deltaY * unit * 0.01), event.clientX - rect.left, event.clientY - rect.top);
    } else {
      pan(-event.deltaX * unit, -event.deltaY * unit);
    }
  }, { passive: false });

  let pinchFrom = 1;
  canvas.addEventListener('gesturestart', (event) => {
    event.preventDefault();
    pinchFrom = view.zoom;
  });
  canvas.addEventListener('gesturechange', (event) => {
    event.preventDefault();
    const rect = canvas.getBoundingClientRect();
    zoomAt(pinchFrom * event.scale, event.clientX - rect.left, event.clientY - rect.top);
  });

  canvas.addEventListener('mousemove', (event) => {
    const rect = canvas.getBoundingClientRect();
    pointer = { x: event.clientX - rect.left, y: event.clientY - rect.top };
  });
  canvas.addEventListener('mouseleave', () => { pointer = null; });

  function chrome(target) {
    return layerBar.contains(target) || frameBar.contains(target) || ask.contains(target) || labelsEl.contains(target) || compare.contains(target) || toolsEl.contains(target) || target === textNew;
  }

  canvas.addEventListener('mousedown', (event) => {
    if (chrome(event.target)) return;
    if (!(event.button === 1 || (event.button === 0 && (spaceDown || tool === 'hand')))) return;
    event.preventDefault();
    event.stopPropagation();
    drag = { x: event.clientX, y: event.clientY, moved: false };
    canvas.classList.add('panning');
  }, true);
  window.addEventListener('mousemove', (event) => {
    if (!drag) return;
    const dx = event.clientX - drag.x;
    const dy = event.clientY - drag.y;
    if (Math.abs(dx) + Math.abs(dy) > 2) drag.moved = true;
    drag.x = event.clientX;
    drag.y = event.clientY;
    pan(dx, dy);
  });
  window.addEventListener('mouseup', () => {
    if (!drag) return;
    suppressClick = drag.moved;
    drag = null;
    canvas.classList.remove('panning');
  });
  canvas.addEventListener('click', (event) => {
    if (chrome(event.target)) return;
    if (suppressClick || tool === 'hand' || spaceDown) {
      event.stopPropagation();
      suppressClick = false;
    }
  }, true);
  canvas.addEventListener('auxclick', (event) => event.preventDefault());

  // Shows `next` as the tool in use: the palette, the cursor and the hint.
  function showTool(next) {
    tool = next;
    canvas.classList.toggle('hand', tool === 'hand');
    canvas.classList.toggle('drawing', tool === 'frame' || tool === 'draw');
    canvas.classList.toggle('typing-tool', tool === 'text');
    canvas.classList.toggle('commenting-tool', tool === 'comment');
    for (const b of toolsEl.children) b.setAttribute('aria-pressed', String(b.dataset.tool === tool));
    // Comment mode has its own hint.
    const hint = { frame: 'hint_frame', text: 'hint_text', draw: 'hint_draw' }[tool];
    hintEl.hidden = !hint;
    if (hint) hintEl.textContent = t(hint);
  }

  function setTool(next) {
    if (placing && next !== 'text') commitText();
    cancelMaking();
    const leaving = tool === 'comment' && next !== 'comment';
    showTool(next);
    if (leaving && commenting) {
      // A comment not posted isn't sent on as a prompt.
      askIn.value = '';
      if (document.activeElement === askIn) askIn.blur();
    }
    if (commenting !== (next === 'comment')) setCommenting(next === 'comment');
  }

  for (const b of toolsEl.children) {
    b.addEventListener('mousedown', (event) => event.preventDefault());
    b.addEventListener('click', () => {
      setTool(b.dataset.tool);
      if (tool === 'comment' && sel) askIn.focus();
    });
  }

  function typing(target) {
    return target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement || target instanceof HTMLSelectElement;
  }

  // Tools are ⇧⌘ and a letter, never a bare letter, so typing is only ever typing. By the key's
  // place, so a Korean keyboard picks the same tools. Frame is A: ⇧⌘F is the app's Search Files.
  const SHORTCUTS = { KeyH: 'hand', KeyV: 'select', KeyA: 'frame', KeyT: 'text', KeyP: 'draw', KeyC: 'comment' };

  function shortcut(event) {
    const command = event.metaKey || event.ctrlKey;
    if (!command || !event.shiftKey || event.altKey || typing(event.target)) return null;
    return SHORTCUTS[event.code] || null;
  }

  document.addEventListener('keydown', (event) => {
    if (event.isComposing || event.keyCode === 229) return;
    const command = event.metaKey || event.ctrlKey;
    if (event.key === 'Escape') {
      escape(event);
      return;
    }
    if (command && (event.key === '=' || event.key === '+')) zoomBy(2);
    else if (command && (event.key === '-' || event.key === '_')) zoomBy(0.5);
    else if (command && event.key === '0') zoomTo(1);
    else if (shortcut(event)) setTool(shortcut(event));
    // A focused button takes its own Enter and Space (a menu item, a toolbar button).
    else if (typing(event.target) || command || event.altKey) return;
    else if ((event.key === 'Enter' || event.key === ' ') && event.target instanceof HTMLButtonElement) return;
    else if (event.shiftKey && event.code === 'Digit1') fit();
    else if (event.shiftKey && event.code === 'Digit2') zoomToSelection();
    else if (event.key === 'Enter' && sel) askIn.focus();
    else if (event.key === ' ') {
      spaceDown = true;
      canvas.classList.add('hand');
    } else return;
    event.preventDefault();
  });
  document.addEventListener('keyup', (event) => {
    if (event.key !== ' ' || !spaceDown) return;
    spaceDown = false;
    canvas.classList.toggle('hand', tool === 'hand');
  });

  // Esc closes the innermost thing open: a menu, a field being typed in, Properties, comment
  // mode, the selection, then Compare.
  function escape(event) {
    event.preventDefault();
    const pops = [...document.querySelectorAll('.tb .pop, .ask .pop')].some((pop) => !pop.hidden);
    if (pops) {
      closePops();
      return;
    }
    if (making) {
      cancelMaking();
      return;
    }
    if (placing) {
      commitText();
      setTool('select');
      return;
    }
    if (tool !== 'select' && tool !== 'hand') {
      setTool('select');
      return;
    }
    if (compare.escape()) return;
    if (typing(event.target)) {
      if (props.contains(event.target)) {
        fillProps();
        event.target.blur();
        return;
      }
      event.target.blur();
      if (event.target === askIn && askIn.value) return;
    }
    if (propsOpen) setProps(false);
    else if (commenting) setCommenting(false);
    else if (sel || !pair) deselect();
    // Last of all, Esc ends Compare.
    else compare.leave();
  }

  canvas.addEventListener('click', (event) => {
    if (chrome(event.target)) return;
    closePops();
    deselect();
  });

  window.lf = {
    // The app's view of the page: its frames, the words to use, and where it was last viewed.
    scene: (next) => applyScene(next),
    // An edit was saved: the frame's document is now this address, already showing it.
    saved: (frame, src) => {
      const f = frames.get(frame);
      if (f && f.def.state === 'ready') {
        f.def.src = src;
        f.src = src;
      }
    },
    // An edit wasn't saved: say why and show the version as it is.
    refused: (frame, why) => {
      toast(why);
      if (drawnLayer && drawnLayer.frame === frame) {
        drawnLayer = null;
        hideGhost();
      }
      const f = frames.get(frame);
      if (f && f.iframe) {
        f.doc = null;
        f.iframe.src = f.src;
      }
    },
    toast: (text) => toast(text),
    // Select a layer the app names, as a click on it would, and bring it into view.
    pick: (key, frame, layer) => {
      wanted = { scene: key, frame, layer, lock: false };
      pickWanted();
    },
    // Lock or unlock a layer the app names, as its Lock button would.
    lock: (key, frame, layer) => {
      wanted = { scene: key, frame, layer, lock: true };
      pickWanted();
    },
    // Bring a version into view.
    reveal: (key, frame) => {
      if (key !== scene.key) return;
      const f = frames.get(frame);
      if (f) showFrame(f);
    },
  };

  send({ kind: 'hello' });
})();
