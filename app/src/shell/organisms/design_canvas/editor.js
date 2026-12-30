// The design editor page. Each version renders in an iframe sandboxed without scripts; this page
// is the only code that runs. It reads the frames' documents directly (same origin, so it may),
// hit-tests clicks itself through a transparent layer over each frame, and draws frame names,
// the selection, toolbar, prompt box, comment pins and threads and the Properties card above
// them. The app sends what to show with `lf.scene`; everything this page tells the app goes
// through `window.ipc` as typed JSON, which the app checks before acting on it. Nothing here
// changes a version: the Properties card only reads it.
(() => {
  'use strict';

  const PAD = 40;
  const GAP = 64;
  const LABEL = 26;
  // Room under a frame for the selection's size before its Use button.
  const UNDER = 36;
  const MIN_ZOOM = 0.1;
  const MAX_ZOOM = 8;
  // A frame's width when its document doesn't say (`<meta name="viewport" content="width=…">`),
  // and the size of a frame with no document yet.
  const WIDE = 1280;
  const BLANK = { w: 360, h: 480 };

  const $ = (id) => document.getElementById(id);
  const canvas = $('canvas');
  const framesEl = $('frames');
  const labelsEl = $('labels');
  const pinsEl = $('pins');
  const workingEl = $('working');
  const selEl = $('sel');
  const box = $('sel-box');
  const toolbar = $('toolbar');
  const ask = $('ask');
  const askIn = $('ask-in');
  const threadEl = $('thread');
  const props = $('props');

  // The load shown (a design's page); the app refuses messages from any other.
  let gen = -1;
  let words = {};
  const send = (message) => {
    if (message.kind !== 'hello') message.gen = gen;
    try {
      window.ipc.postMessage(JSON.stringify(message));
    } catch (_) {
      // No app on the other end: nothing to tell.
    }
  };
  const say = (name, fill) => {
    let text = words[name] || '';
    for (const key in fill || {}) text = text.split('{' + key + '}').join(fill[key]);
    return text;
  };
  const el = (tag, cls, text) => {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined) node.textContent = text;
    return node;
  };

  // Frames, by version id, in the order shown. Each: { def, wrap, body, iframe, label, under,
  // doc, w, h, x }, x its place on the board in design pixels.
  const frames = new Map();
  let order = [];
  // The board is drawn at `view`: screen = board * zoom + (x, y).
  const view = { x: 0, y: 0, zoom: 1 };
  // Whether this load's view has been set (kept, or fitted once its frames loaded).
  let viewed = false;
  let tool = 'select';
  let spaceDown = false;
  let drag = null;
  let suppressClick = false;
  let pointer = null;
  let saveTimer = 0;
  // The selection: { frame, el } with el the layer, or null for the frame itself.
  let sel = null;
  let commenting = false;
  let composing = false;
  let propsOpen = false;
  // While Properties is open the view also covers the panel beside the canvas: the canvas's
  // own size, as it was before.
  let area = null;
  let pins = [];
  let working = [];
  let thread = null;
  let threadOpen = null;
  let commentAnswers = '';
  let lastNotice = -1;
  let toastTimer = 0;
  let draftTimer = 0;
  // The thread the app last said was open, so one it closes (from the Comments panel) closes here.
  let appThread = null;
  // Whether a view change is the person's own, kept for this page (not the first fit).
  let saving = true;

  const availW = () => (area ? area.w : canvas.clientWidth);
  const availH = () => (area ? area.h : canvas.clientHeight);

  // The scene from the app

  window.lf = {
    scene(scene, kept) {
      if (scene.gen !== gen) {
        reset();
        gen = scene.gen;
        if (kept) {
          setView(kept.x, kept.y, kept.zoom);
          viewed = true;
        }
      }
      words = scene.words || {};
      staticWords();
      syncFrames(scene.frames || []);
      pins = scene.pins || [];
      working = scene.working || [];
      thread = scene.thread || null;
      // A thread opened from the Comments panel opens here too; one whose pin went (resolved)
      // closes.
      if (thread) threadOpen = thread.id;
      else if (appThread !== null) threadOpen = null;
      appThread = thread ? thread.id : null;
      if (threadOpen && !pins.some((pin) => pin.id === threadOpen)) threadOpen = null;
      commentAnswers = scene.comment_answers || '';
      if (scene.notice && scene.notice[0] !== lastNotice) {
        lastNotice = scene.notice[0];
        toast(scene.notice[1]);
      }
      layout();
      maybeFit();
    },
  };

  function reset() {
    if (propsOpen) closeProps(true);
    sel = null;
    selEl.hidden = true;
    threadOpen = null;
    thread = null;
    threadEl.hidden = true;
    for (const f of frames.values()) {
      f.wrap.remove();
      f.label.remove();
      f.under.remove();
    }
    frames.clear();
    order = [];
    viewed = false;
    askIn.value = '';
    commenting = false;
  }

  function staticWords() {
    $('tb-comment').title = say('comment');
    $('tb-props').title = say('properties');
    $('ask-send').title = say('send');
    $('ask-send').setAttribute('aria-label', say('send'));
    $('z-out').title = say('zoom_out');
    $('z-in').title = say('zoom_in');
    $('z-val').title = say('zoom');
    $('z-fit-t').textContent = say('zoom_fit');
    $('z-sel-t').textContent = say('zoom_selection');
    $('props-close').title = say('close');
    $('th-resolve').textContent = say('resolve');
    $('th-in').placeholder = say('reply_placeholder');
  }

  function syncFrames(defs) {
    const ids = defs.map((def) => def.id);
    for (const [id, f] of frames) {
      if (ids.includes(id)) continue;
      if (sel && sel.frame === f) deselect();
      f.wrap.remove();
      f.label.remove();
      f.under.remove();
      frames.delete(id);
    }
    for (const def of defs) {
      const f = frames.get(def.id);
      if (!f) frames.set(def.id, makeFrame(def));
      else updateFrame(f, def);
    }
    order = ids;
  }

  function makeFrame(def) {
    const wrap = el('div', 'fr');
    const body = el('div', 'fbody');
    wrap.append(body);
    framesEl.append(wrap);
    const label = el('button', 'fn');
    label.type = 'button';
    labelsEl.append(label);
    const under = el('div', 'under');
    labelsEl.append(under);
    const f = { def: null, wrap, body, iframe: null, label, under, doc: null, w: BLANK.w, h: BLANK.h, x: 0 };
    label.addEventListener('click', (event) => {
      event.stopPropagation();
      if (f.doc) selectFrame(f);
    });
    updateFrame(f, def);
    return f;
  }

  function updateFrame(f, def) {
    const old = f.def;
    f.def = def;
    // Name, who drew it and its tag; every word is the design's own text, so only text.
    f.label.textContent = '';
    f.label.append(el('b', '', def.name));
    if (def.who) {
      const who = el('span', 'who', def.who);
      if (def.unverified) who.title = say('unverified');
      f.label.append(who);
    }
    if (def.tag) f.label.append(el('span', 'tag tone-' + def.tag.tone, def.tag.text));
    f.label.disabled = def.state !== 'ready';
    f.under.textContent = '';
    if (def.action) {
      const button = el('button', def.action.kind === 'task' ? 'task' : '', def.action.text);
      button.type = 'button';
      button.addEventListener('click', (event) => {
        event.stopPropagation();
        send({ kind: def.action.kind === 'task' ? 'open_task' : 'use', frame: def.id });
      });
      f.under.append(button);
    }
    f.body.classList.toggle('picked', !!def.picked);
    if (old && old.state === def.state && old.doc === def.doc && old.note === def.note) return;
    // What the frame shows changed: its document (a new save), or its state.
    if (sel && sel.frame === f) deselect();
    f.body.textContent = '';
    f.doc = null;
    f.iframe = null;
    if (def.state === 'ready' && def.doc) {
      const iframe = el('iframe');
      // Same origin so this page can read the document; no allow-scripts, so nothing in it runs.
      iframe.setAttribute('sandbox', 'allow-same-origin');
      iframe.setAttribute('tabindex', '-1');
      iframe.setAttribute('title', def.name);
      iframe.style.width = WIDE + 'px';
      iframe.style.height = '1px';
      iframe.addEventListener('load', () => loaded(f, iframe));
      iframe.src = def.doc;
      const hit = el('div', 'hit');
      hit.addEventListener('mousedown', (event) => event.preventDefault());
      hit.addEventListener('click', (event) => {
        event.stopPropagation();
        pick(f, event.clientX, event.clientY);
      });
      f.body.append(iframe, hit);
      f.iframe = iframe;
      if (!old || !old.doc) {
        f.w = BLANK.w;
        f.h = BLANK.h;
      }
    } else if (def.state === 'drawing' || def.state === 'waiting') {
      const skel = el('div', 'skel');
      skel.append(el('i'), el('i'), el('i'), el('i', 'big'), el('i'));
      const bar = el('div', 'bar');
      if (def.state === 'drawing') bar.append(el('b'));
      skel.append(bar);
      f.body.append(skel);
      f.w = BLANK.w;
      f.h = BLANK.h;
    } else {
      f.body.append(el('div', 'sheet', def.note || ''));
      f.w = BLANK.w;
      f.h = BLANK.h;
    }
  }

  function loaded(f, iframe) {
    if (f.iframe !== iframe) return;
    f.doc = iframe.contentDocument;
    measure(f);
    layout();
    send({
      kind: 'loaded',
      frame: f.def.id,
      // A script in a frame would mean the sandbox and the cleaning both failed.
      scripts_ran: !!(f.doc && f.doc.querySelector('script')),
      width: Math.round(f.w),
      height: Math.round(f.h),
    });
    maybeFit();
  }

  // A frame's size: the width its document says, else what its content takes up to WIDE; then
  // the height its content takes at that width.
  function measure(f) {
    const doc = f.doc;
    if (!doc || !doc.documentElement) return;
    const meta = doc.querySelector('meta[name="viewport" i]');
    const said = meta && /(?:^|[\s,])width\s*=\s*(\d{3,4})/i.exec(meta.getAttribute('content') || '');
    let w = said ? Math.min(2560, Math.max(200, Number(said[1]))) : 0;
    f.iframe.style.height = '1px';
    if (!w) {
      f.iframe.style.width = WIDE + 'px';
      let left = WIDE;
      let right = 0;
      for (const child of (doc.body ? doc.body.children : [])) {
        const r = child.getBoundingClientRect();
        if (!r.width) continue;
        left = Math.min(left, r.left);
        right = Math.max(right, r.right);
      }
      const span = right - left;
      // Content that fills the page is a wide page; anything narrower is drawn at its own width.
      w = right <= 0 ? WIDE : span >= WIDE - 2 * Math.max(0, left) - 2 ? WIDE : Math.ceil(span + 2 * Math.max(0, Math.min(left, 24)));
      w = Math.min(WIDE, Math.max(200, w));
    }
    f.iframe.style.width = w + 'px';
    const root = doc.documentElement;
    const h = Math.max(root.scrollHeight, doc.body ? doc.body.scrollHeight : 0);
    f.w = w;
    f.h = Math.min(20000, Math.max(120, Math.ceil(h)));
    f.iframe.style.height = f.h + 'px';
  }

  // Lays the frames out side by side on the board, at their own size.
  function layout() {
    let x = 0;
    for (const id of order) {
      const f = frames.get(id);
      f.x = x;
      f.wrap.style.left = x + 'px';
      f.wrap.style.top = '0px';
      f.body.style.width = f.w + 'px';
      f.body.style.height = f.h + 'px';
      x += f.w + GAP;
    }
    applyView(false);
  }

  // Fits the frames until the view is set: by the person, or by a fit that had a version loaded
  // to fit around. The fit itself isn't kept as the page's view; only the person's moves are.
  function maybeFit() {
    if (viewed) return;
    const ready = order.map((id) => frames.get(id)).filter((f) => f.def.state === 'ready');
    if (ready.some((f) => !f.doc)) return;
    saving = false;
    fit();
    saving = true;
    if (ready.length) viewed = true;
  }

  // View: pan and zoom

  const clampZoom = (zoom) => Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, zoom));

  function setView(x, y, zoom) {
    view.zoom = clampZoom(zoom);
    view.x = x;
    view.y = y;
    applyView(true);
  }

  // Zooms to `zoom`, keeping the board point under (sx, sy) where it is on the screen.
  function zoomAt(zoom, sx, sy) {
    const next = clampZoom(zoom);
    const bx = (sx - view.x) / view.zoom;
    const by = (sy - view.y) / view.zoom;
    setView(sx - bx * next, sy - by * next, next);
  }

  function zoomBy(factor) {
    const at = pointer || { x: availW() / 2, y: availH() / 2 };
    zoomAt(view.zoom * factor, at.x, at.y);
  }

  const zoomTo = (zoom) => zoomAt(zoom, availW() / 2, availH() / 2);
  const pan = (dx, dy) => setView(view.x + dx, view.y + dy, view.zoom);

  // Fits the board rectangle (x, y, w, h) into the canvas, leaving `top` above and `bottom` below.
  function frameRect(x, y, w, h, top, bottom, side) {
    const width = availW() - side * 2;
    const height = availH() - top - bottom;
    if (width <= 0 || height <= 0) return;
    const zoom = clampZoom(Math.min(width / w, height / h, 2));
    setView(side + (width - w * zoom) / 2 - x * zoom, top + (height - h * zoom) / 2 - y * zoom, zoom);
  }

  function fit() {
    const all = order.map((id) => frames.get(id));
    if (!all.length) return;
    const last = all[all.length - 1];
    frameRect(0, 0, last.x + last.w, Math.max(...all.map((f) => f.h)), PAD + LABEL, PAD + 48, PAD);
  }

  function zoomToSelection() {
    if (!sel) return;
    const r = selRect();
    frameRect(sel.frame.x + r.left, r.top, Math.max(r.width, 1), Math.max(r.height, 1), 120, 140, 120);
  }

  function applyView(moved) {
    framesEl.style.transform = 'translate(' + view.x + 'px,' + view.y + 'px) scale(' + view.zoom + ')';
    canvas.style.backgroundPosition = view.x + 'px ' + view.y + 'px';
    for (const id of order) {
      const f = frames.get(id);
      const left = view.x + f.x * view.zoom;
      f.label.style.left = left + 'px';
      f.label.style.top = view.y - LABEL + 'px';
      f.label.style.maxWidth = Math.max(0, f.w * view.zoom) + 'px';
      f.under.style.left = left + 'px';
      f.under.style.top = view.y + f.h * view.zoom + UNDER + 'px';
    }
    $('z-val').textContent = Math.round(view.zoom * 100) + '%';
    drawPins();
    drawWorking();
    draw();
    if (!moved || gen < 0 || !saving) return;
    viewed = true;
    clearTimeout(saveTimer);
    saveTimer = setTimeout(() => {
      send({ kind: 'view', x: Math.round(view.x * 100) / 100, y: Math.round(view.y * 100) / 100, zoom: Math.round(view.zoom * 10000) / 10000 });
    }, 400);
  }

  // The zoom control stays at the canvas's own corner while the view also covers the panel.
  function placeZoom() {
    $('zoom').style.right = area ? Math.max(12, window.innerWidth - area.w + 12) + 'px' : '';
  }

  window.addEventListener('resize', () => {
    if (propsOpen && !props.classList.contains('open')) props.classList.add('open');
    placeZoom();
    applyView(false);
  });

  // Where things are: a layer's box in its frame's design pixels, and on the screen.

  function layerRect(f, node) {
    if (!node) return { left: 0, top: 0, width: f.w, height: f.h };
    const r = node.getBoundingClientRect();
    return { left: r.left, top: r.top, width: r.width, height: r.height };
  }

  function toScreen(f, r) {
    return {
      left: view.x + (f.x + r.left) * view.zoom,
      top: view.y + r.top * view.zoom,
      width: r.width * view.zoom,
      height: r.height * view.zoom,
    };
  }

  const selRect = () => layerRect(sel.frame, sel.el);

  function findLayer(f, id) {
    if (!f || !f.doc || !id) return null;
    for (const node of f.doc.querySelectorAll('[data-lf-id]')) {
      if (node.getAttribute('data-lf-id') === id) return node;
    }
    return null;
  }

  // Selection

  function pick(f, clientX, clientY) {
    if (!f.doc) return;
    closeMenus();
    const rect = f.body.getBoundingClientRect();
    const scale = rect.width / f.w;
    const hit = f.doc.elementFromPoint((clientX - rect.left) / scale, (clientY - rect.top) / scale);
    const layer = hit && hit.closest('[data-lf-id]');
    if (layer) select(f, layer);
    else deselect();
  }

  function select(f, node) {
    const same = sel && sel.frame === f && sel.el === node;
    sel = { frame: f, el: node };
    if (!same) {
      commenting = false;
      askIn.value = '';
    }
    selEl.hidden = false;
    closeThread();
    refresh();
    send({ kind: 'select', frame: f.def.id, layer: node ? node.getAttribute('data-lf-id') : null });
  }

  const selectFrame = (f) => select(f, null);

  function deselect() {
    if (!sel) return;
    if (propsOpen) closeProps(false);
    sel = null;
    selEl.hidden = true;
    send({ kind: 'deselect' });
  }

  // What a layer is, in a word: button, heading, text, field, image, link or layer.
  function kind(node) {
    if (!node) return '';
    const tag = node.tagName.toLowerCase();
    if (tag === 'button' || node.getAttribute('role') === 'button') return say('kind_button');
    if (/^h[1-6]$/.test(tag)) return say('kind_heading');
    if (['input', 'textarea', 'select'].includes(tag)) return say('kind_field');
    if (['img', 'svg', 'picture', 'video'].includes(tag)) return say('kind_image');
    if (tag === 'a') return say('kind_link');
    if (['p', 'span', 'label', 'li', 'strong', 'em', 'small', 'b', 'i'].includes(tag)) return say('kind_text');
    return say('kind_layer');
  }

  // A layer's name: its own words when short, else what it is.
  function nameOf(node) {
    const text = (node.getAttribute('alt') || node.getAttribute('placeholder') || ownText(node)).replace(/\s+/g, ' ').trim();
    if (text) return text.length > 32 ? text.slice(0, 31) + '…' : text;
    const word = kind(node);
    return word.charAt(0).toUpperCase() + word.slice(1);
  }

  function ownText(node) {
    let text = '';
    for (const child of node.childNodes) if (child.nodeType === 3) text += child.textContent;
    return text.trim() ? text : node.textContent || '';
  }

  function refresh() {
    if (!sel) return;
    $('tb-comment').setAttribute('aria-pressed', String(commenting));
    $('tb-props').setAttribute('aria-pressed', String(propsOpen));
    const bot = sel.frame.def.bot;
    if (sel.el) askIn.placeholder = commenting ? say('comment_layer', { kind: kind(sel.el) }) : say('ask_layer', { bot, kind: kind(sel.el) });
    else askIn.placeholder = commenting ? say('comment_frame') : say('ask_frame', { bot });
    $('ask-who').hidden = !commenting;
    $('ask-who').textContent = commentAnswers;
    if (propsOpen) fillProps();
    fade();
    draw();
  }

  // Places the outline, toolbar and prompt over the selection, in screen pixels.
  function draw() {
    if (!sel) return;
    const s = toScreen(sel.frame, selRect());
    const away = s.left > availW() || s.top > availH() || s.left + s.width < 0 || s.top + s.height < 0;
    selEl.style.visibility = away ? 'hidden' : '';
    Object.assign(box.style, { left: s.left + 'px', top: s.top + 'px', width: s.width + 'px', height: s.height + 'px' });
    const r = selRect();
    $('sel-size').textContent = Math.round(r.width) + ' × ' + Math.round(r.height);
    const right = availW() - 8;
    // Above the frame's name when the frame itself is selected.
    let tbTop = s.top - 56 - (sel.el ? 0 : LABEL);
    if (tbTop < 8) tbTop = s.top + s.height + 34;
    toolbar.style.left = clamp(s.left, 8, right - toolbar.offsetWidth) + 'px';
    toolbar.style.top = tbTop + 'px';
    let askTop = tbTop > s.top ? tbTop + 48 : s.top + s.height + 34;
    // Never over the frame's own Use button below it.
    const under = sel.frame.under.getBoundingClientRect();
    if (under.height && askTop < under.bottom + 8 && askTop + 44 > under.top) askTop = under.bottom + 8;
    ask.style.left = clamp(s.left, 8, right - ask.offsetWidth) + 'px';
    ask.style.top = Math.min(askTop, availH() - 44 - ($('ask-who').hidden ? 0 : 22)) + 'px';
    $('ask-who').textContent = commentAnswers;
  }

  const clamp = (value, lo, hi) => Math.max(lo, Math.min(value, Math.max(lo, hi)));

  function fade() {
    for (const id of order) {
      const f = frames.get(id);
      const faded = propsOpen && !!sel && f !== sel.frame;
      f.wrap.classList.toggle('faded', faded);
      f.label.classList.toggle('faded', faded);
      f.under.classList.toggle('faded', faded);
    }
    for (const node of [...pinsEl.children, ...workingEl.children]) {
      node.classList.toggle('faded', propsOpen && !!sel && node.dataset.frame !== sel.frame.def.id);
    }
  }

  // Toolbar and prompt

  $('tb-comment').addEventListener('click', () => {
    commenting = !commenting;
    refresh();
    if (commenting) draft(null, askIn.value);
    askIn.focus();
  });
  $('tb-props').addEventListener('click', () => (propsOpen ? closeProps(false) : openProps()));
  toolbar.addEventListener('mousedown', (event) => event.preventDefault());

  function guardIme(input) {
    input.addEventListener('compositionstart', () => { composing = true; });
    input.addEventListener('compositionend', () => { setTimeout(() => { composing = false; }, 0); });
    input.addEventListener('keydown', (event) => {
      if (event.key === 'Enter' && (event.isComposing || event.keyCode === 229)) event.preventDefault();
    });
  }
  guardIme(askIn);
  guardIme($('th-in'));

  // What a comment box says goes to the app, which says who will answer it.
  function draft(comment, text) {
    clearTimeout(draftTimer);
    draftTimer = setTimeout(() => send({ kind: 'draft', comment, text: text.slice(0, 8000) }), 120);
  }

  askIn.addEventListener('input', () => {
    if (commenting) draft(null, askIn.value);
  });
  ask.addEventListener('submit', (event) => {
    event.preventDefault();
    if (composing || !sel) return;
    const text = askIn.value.trim();
    if (!text) {
      askIn.focus();
      return;
    }
    const layer = sel.el ? sel.el.getAttribute('data-lf-id') : null;
    send({ kind: commenting ? 'comment' : 'prompt', frame: sel.frame.def.id, layer, text });
    toast(commenting ? say('comment_posted') : say('sent', { bot: sel.frame.def.bot }));
    askIn.value = '';
    if (commenting) draft(null, '');
  });

  function toast(text) {
    const t = $('toast');
    t.textContent = text;
    t.hidden = !text;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { t.hidden = true; }, 2600);
  }

  // Asks drawing, and comment pins

  function drawWorking() {
    workingEl.textContent = '';
    for (const w of working) {
      const f = frames.get(w.frame);
      if (!f) continue;
      const node = findLayer(f, w.layer);
      const s = toScreen(f, layerRect(f, w.layer ? node : null));
      const mark = el('div', 'work');
      mark.dataset.frame = w.frame;
      Object.assign(mark.style, { left: s.left + 'px', top: s.top + 'px', width: s.width + 'px', height: s.height + 'px' });
      mark.style.pointerEvents = 'none';
      mark.append(el('span', '', w.text));
      workingEl.append(mark);
    }
  }

  function pinPlace(pin) {
    const f = frames.get(pin.frame);
    if (!f) return null;
    if (pin.layer) {
      const node = findLayer(f, pin.layer);
      const r = node && node.getBoundingClientRect();
      // A layer that is gone, or has no size: the pin goes on the frame's corner.
      if (r && (r.width || r.height)) return { f, x: f.x + r.left + r.width, y: r.top };
      return { f, x: f.x + f.w, y: 0 };
    }
    if (pin.x !== null && pin.y !== null) return { f, x: f.x + Math.min(pin.x, f.w), y: Math.min(pin.y, f.h) };
    return { f, x: f.x + f.w, y: 0 };
  }

  function drawPins() {
    pinsEl.textContent = '';
    for (const pin of pins) {
      const at = pinPlace(pin);
      if (!at || !at.f.doc) continue;
      const button = el('button', 'pin' + (threadOpen === pin.id ? ' open' : ''), String(pin.n));
      button.type = 'button';
      button.dataset.frame = pin.frame;
      button.style.left = view.x + at.x * view.zoom + 'px';
      button.style.top = view.y + at.y * view.zoom + 'px';
      button.addEventListener('mousedown', (event) => event.stopPropagation());
      button.addEventListener('click', (event) => {
        event.stopPropagation();
        openThread(pin.id);
      });
      pinsEl.append(button);
    }
    drawThread();
  }

  function openThread(id) {
    if (threadOpen === id) return;
    threadOpen = id;
    $('th-in').value = '';
    send({ kind: 'thread', comment: id });
    drawPins();
  }

  function closeThread() {
    if (threadOpen === null) return;
    threadOpen = null;
    threadEl.hidden = true;
    send({ kind: 'thread', comment: null });
    drawPins();
  }

  // The open thread, beside its pin: filled from what the app sent for it.
  function drawThread() {
    const pin = pins.find((each) => each.id === threadOpen);
    const at = pin && pinPlace(pin);
    if (!pin || !at || !thread || thread.id !== pin.id) {
      threadEl.hidden = true;
      return;
    }
    if (threadEl.dataset.shown !== JSON.stringify(thread)) {
      threadEl.dataset.shown = JSON.stringify(thread);
      $('th-place').textContent = thread.place;
      const list = $('th-entries');
      list.textContent = '';
      for (const entry of thread.entries) {
        const msg = el('div', 'msg');
        const head = el('span', 'h', entry.who);
        head.append(el('small', '', entry.when));
        msg.append(head, el('span', 't', entry.text));
        for (const [note, bad] of entry.notes) msg.append(el('span', 'n' + (bad ? ' bad' : ''), note));
        list.append(msg);
      }
      list.scrollTop = list.scrollHeight;
    }
    $('th-who').textContent = thread.answers;
    threadEl.hidden = false;
    const left = view.x + at.x * view.zoom + 30;
    const top = view.y + at.y * view.zoom - 26;
    threadEl.style.left = clamp(left, 8, availW() - threadEl.offsetWidth - 8) + 'px';
    threadEl.style.top = clamp(top, 8, availH() - threadEl.offsetHeight - 8) + 'px';
  }

  $('th-in').addEventListener('input', () => draft(threadOpen, $('th-in').value));
  $('th-form').addEventListener('submit', (event) => {
    event.preventDefault();
    if (composing || !threadOpen) return;
    const text = $('th-in').value.trim();
    if (!text) return;
    send({ kind: 'reply', comment: threadOpen, text });
    $('th-in').value = '';
    draft(threadOpen, '');
  });
  $('th-resolve').addEventListener('click', () => {
    if (!threadOpen) return;
    send({ kind: 'resolve', comment: threadOpen });
    threadOpen = null;
    threadEl.hidden = true;
    drawPins();
  });
  threadEl.addEventListener('mousedown', (event) => event.stopPropagation());
  threadEl.addEventListener('click', (event) => event.stopPropagation());

  // Properties: values read from the version, nothing to edit.

  function openProps() {
    if (propsOpen || !sel) return;
    propsOpen = true;
    area = { w: canvas.clientWidth, h: canvas.clientHeight };
    document.documentElement.style.setProperty('--area-w', area.w + 'px');
    placeZoom();
    props.setAttribute('aria-hidden', 'false');
    props.classList.remove('leaving');
    fillProps();
    send({ kind: 'properties', open: true });
    // The card slides in once the view has grown over the panel beside it (a resize).
    setTimeout(() => { if (propsOpen) props.classList.add('open'); }, 120);
    refresh();
  }

  function closeProps(now) {
    if (!propsOpen) return;
    propsOpen = false;
    props.setAttribute('aria-hidden', 'true');
    props.classList.add('leaving');
    props.classList.remove('open');
    canvas.classList.add('closing');
    const done = () => {
      props.classList.remove('leaving');
      canvas.classList.remove('closing');
      area = null;
      placeZoom();
      send({ kind: 'properties', open: false });
      applyView(false);
    };
    if (now) done();
    else setTimeout(done, 150);
    if (sel) refresh();
    else fade();
  }

  $('props-close').addEventListener('click', () => closeProps(false));

  function hex(color) {
    const m = /rgba?\(([\d.]+),\s*([\d.]+),\s*([\d.]+)(?:,\s*([\d.]+))?\)/.exec(color || '');
    if (!m) return null;
    if (m[4] !== undefined && Number(m[4]) === 0) return null;
    return '#' + [m[1], m[2], m[3]].map((n) => Math.round(Number(n)).toString(16).padStart(2, '0')).join('').toUpperCase();
  }

  function px(value) {
    const n = parseFloat(value);
    return Number.isFinite(n) ? String(Math.round(n * 10) / 10) : '0';
  }

  function row(label, value, unit, swatch) {
    const line = el('div', 'row');
    line.append(el('span', '', label));
    const val = el('span', 'val');
    if (swatch !== undefined) {
      const sw = el('span', 'sw');
      sw.style.background = swatch || 'transparent';
      val.append(sw);
    }
    val.append(document.createTextNode(value));
    if (unit) val.append(el('u', '', unit));
    line.append(val);
    return line;
  }

  function section(title, rows) {
    const sec = el('section', 'sec');
    sec.append(el('h2', 'sh', title), ...rows);
    return sec;
  }

  function fillProps() {
    if (!sel || !sel.frame.doc) return;
    const f = sel.frame;
    const node = sel.el || f.doc.body;
    const cs = f.doc.defaultView.getComputedStyle(node);
    const r = layerRect(f, sel.el);
    $('props-name').textContent = sel.el ? nameOf(sel.el) : f.def.name;
    // The path from the frame down to the layer; each step selects that layer.
    const path = $('props-path');
    path.textContent = '';
    const top = el('button', sel.el ? '' : 'cur', f.def.name.split(' · ')[0]);
    top.type = 'button';
    top.addEventListener('click', () => selectFrame(f));
    path.append(top);
    const chain = [];
    for (let up = sel.el; up; up = up.parentElement) if (up.hasAttribute('data-lf-id')) chain.unshift(up);
    for (const step of chain) {
      path.append(el('span', 'sep', '›'));
      const b = el('button', step === sel.el ? 'cur' : '', nameOf(step));
      b.type = 'button';
      b.addEventListener('click', () => select(f, step));
      path.append(b);
    }
    const body = $('props-body');
    body.textContent = '';
    body.append(el('div', 'ro-note', say('read_only', { bot: f.def.bot })));
    if (sel.el && ownText(sel.el).trim()) {
      const align = { left: say('left'), start: say('left'), center: say('center'), right: say('right'), end: say('right'), justify: say('justify') };
      const color = hex(cs.color);
      body.append(section(say('text'), [
        row(say('font'), (cs.fontFamily.split(',')[0] || '').replace(/["']/g, '').trim()),
        row(say('weight'), cs.fontWeight),
        row(say('text_size'), px(cs.fontSize), 'px'),
        row(say('line'), cs.lineHeight === 'normal' ? say('auto') : px(cs.lineHeight), cs.lineHeight === 'normal' ? '' : 'px'),
        row(say('colour'), color || say('none'), '', color),
        row(say('align'), align[cs.textAlign] || cs.textAlign),
      ]));
    }
    body.append(section(say('size'), [
      row(say('width'), String(Math.round(r.width)), 'px'),
      row(say('height'), String(Math.round(r.height)), 'px'),
    ]));
    const display = cs.display;
    const layoutWord = display.includes('grid') ? say('grid') : display.includes('flex')
      ? (cs.flexDirection.startsWith('row') ? say('across') : say('down')) : say('block');
    const pads = [cs.paddingTop, cs.paddingRight, cs.paddingBottom, cs.paddingLeft].map(px);
    const padding = pads.every((p) => p === pads[0]) ? pads[0] : pads[0] === pads[2] && pads[1] === pads[3] ? pads[0] + ' · ' + pads[1] : pads.join(' · ');
    body.append(section(say('layout'), [
      row(say('layout'), layoutWord),
      row(say('gap'), cs.gap === 'normal' ? '0' : px(cs.rowGap || cs.gap), 'px'),
      row(say('padding'), padding, 'px'),
    ]));
    const fill = hex(cs.backgroundColor);
    const border = parseFloat(cs.borderTopWidth) > 0 && cs.borderTopStyle !== 'none'
      ? px(cs.borderTopWidth) + ' px ' + (hex(cs.borderTopColor) || '') : say('none');
    body.append(section(say('appearance'), [
      row(say('fill'), fill || say('none'), '', fill),
      row(say('opacity'), String(Math.round(Number(cs.opacity) * 100)), '%'),
      row(say('corners'), px(cs.borderTopLeftRadius), 'px'),
      row(say('border'), border),
    ]));
  }

  // Keys and clicks

  // Pan: two-finger scroll, space or middle-button drag, or a drag with the hand tool (H).
  // Zoom: pinch, ⌘/Ctrl+scroll, ⌘+ ⌘− ⌘0, ⇧1 to fit, ⇧2 to the selection.
  canvas.addEventListener('wheel', (event) => {
    if (threadEl.contains(event.target)) return;
    event.preventDefault();
    const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? availH() : 1;
    const rect = canvas.getBoundingClientRect();
    if (event.ctrlKey || event.metaKey) {
      zoomAt(view.zoom * Math.exp(-event.deltaY * unit * 0.01), event.clientX - rect.left, event.clientY - rect.top);
    } else {
      pan(-event.deltaX * unit, -event.deltaY * unit);
    }
  }, { passive: false });

  // WebKit reports a trackpad pinch as gesture events.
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
    return toolbar.contains(target) || ask.contains(target) || $('zoom').contains(target) || threadEl.contains(target)
      || pinsEl.contains(target) || labelsEl.contains(target);
  }

  canvas.addEventListener('mousedown', (event) => {
    if (chrome(event.target) && !(event.button === 1 || spaceDown)) return;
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
  // A drag that panned, or any click with the hand tool, selects nothing.
  canvas.addEventListener('click', (event) => {
    if (chrome(event.target) && !suppressClick) return;
    if (suppressClick || tool === 'hand' || spaceDown) {
      event.stopPropagation();
      suppressClick = false;
    }
  }, true);
  canvas.addEventListener('auxclick', (event) => event.preventDefault());

  function setTool(next) {
    tool = next;
    canvas.classList.toggle('hand', tool === 'hand');
  }

  const typing = (target) => target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement;

  document.addEventListener('keydown', (event) => {
    if (event.isComposing) return;
    const command = event.metaKey || event.ctrlKey;
    if (command && (event.key === '=' || event.key === '+')) zoomBy(2);
    else if (command && (event.key === '-' || event.key === '_')) zoomBy(0.5);
    else if (command && event.key === '0') zoomTo(1);
    else if (typing(event.target) || command || event.altKey) return;
    else if (event.shiftKey && event.code === 'Digit1') fit();
    else if (event.shiftKey && event.code === 'Digit2') zoomToSelection();
    else if (event.key === 'h' || event.key === 'H') setTool('hand');
    else if (event.key === 'v' || event.key === 'V') setTool('select');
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

  // The zoom control: −, the percentage (a menu), +.
  function closeMenus() {
    $('z-menu').hidden = true;
    $('z-val').setAttribute('aria-expanded', 'false');
  }
  $('z-out').addEventListener('click', () => zoomTo(view.zoom / 2));
  $('z-in').addEventListener('click', () => zoomTo(view.zoom * 2));
  $('z-val').addEventListener('click', () => {
    const menu = $('z-menu');
    menu.hidden = !menu.hidden;
    $('z-val').setAttribute('aria-expanded', String(!menu.hidden));
    $('z-sel').disabled = !sel;
  });
  for (const item of $('z-menu').querySelectorAll('button')) {
    item.addEventListener('click', () => {
      closeMenus();
      const to = item.dataset.zoom;
      if (to === 'fit') fit();
      else if (to === 'selection') zoomToSelection();
      else zoomTo(Number(to));
    });
  }

  document.addEventListener('keydown', (event) => {
    if (event.key !== 'Escape' || event.isComposing) return;
    if (!$('z-menu').hidden) closeMenus();
    else if (threadOpen) closeThread();
    else if (propsOpen) closeProps(false);
    else if (commenting && typing(event.target)) {
      commenting = false;
      refresh();
    } else deselect();
    event.preventDefault();
  });

  canvas.addEventListener('click', (event) => {
    if (chrome(event.target)) return;
    closeMenus();
    if (threadOpen) closeThread();
    else deselect();
  });

  document.addEventListener('DOMContentLoaded', () => send({ kind: 'hello' }));
  if (document.readyState !== 'loading') send({ kind: 'hello' });
})();
