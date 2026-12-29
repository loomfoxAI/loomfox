// The design editor page. Each version renders in an iframe sandboxed without scripts; this page
// is the only code that runs. It reads the frames' documents directly (same origin, so it may),
// hit-tests clicks itself through a transparent layer over each frame, and draws the selection,
// toolbar, prompt box and Properties card above them. Everything it tells the app goes through
// `window.ipc` as typed JSON, which the app checks before acting on it.
(() => {
  'use strict';

  const BOT = 'Fern';
  const FRAMES = [
    { id: 'original', name: 'Original', who: 'main', src: 'doc/original.html' },
    { id: 'a', name: 'A · Calmer, two columns', who: BOT, src: 'doc/a.html' },
    { id: 'b', name: 'B · Two steps', who: BOT, src: 'doc/b.html' },
  ];
  const SIZES = [11, 12, 13, 14, 15, 16, 18, 20, 24, 28, 32];
  const SWATCHES = ['#1d1b19', '#5b5650', '#ffffff', '#2f7d6d', '#2563eb', '#7c3aed', '#c2410c', '#ff9a4b'];
  const ALIGN_ICONS = { left: 'M4 6h16M4 12h10M4 18h14', center: 'M4 6h16M7 12h10M5 18h14', right: 'M4 6h16M10 12h10M6 18h14' };
  const KIND_WORDS = { button: 'button', heading: 'heading', text: 'text', field: 'field', image: 'image', group: 'group', frame: 'frame' };
  const PAD = 40;
  const GAP = 56;
  const LABEL = 24;

  const $ = (id) => document.getElementById(id);
  const canvas = $('canvas');
  const framesEl = $('frames');
  const selEl = $('sel');
  const box = $('sel-box');
  const toolbar = $('toolbar');
  const ask = $('ask');
  const askIn = $('ask-in');
  const props = $('props');

  const send = (message) => {
    try {
      window.ipc.postMessage(JSON.stringify(message));
    } catch (_) {
      // No app on the other end (a plain browser): nothing to tell.
    }
  };

  // Per frame: { def, wrap, body, iframe, doc, w, h, scale, x, y }
  const frames = [];
  // The selected layer: { frame, el } or null.
  let sel = null;
  let propsOpen = false;
  let commenting = false;
  let composing = false;
  let toastTimer = 0;

  // Frames

  for (const def of FRAMES) {
    const wrap = document.createElement('div');
    wrap.className = 'fr';
    const label = document.createElement('button');
    label.type = 'button';
    label.className = 'fn';
    const strong = document.createElement('b');
    strong.textContent = def.name;
    label.append(strong);
    if (def.who === BOT) {
      const face = document.createElement('span');
      face.className = 'face';
      face.textContent = BOT[0];
      label.append(face);
    }
    label.append(document.createTextNode(def.who === BOT ? BOT : '· ' + def.who));
    const body = document.createElement('div');
    body.className = 'fbody';
    const iframe = document.createElement('iframe');
    // Same origin so this page can read the document; no allow-scripts, so nothing in it runs.
    iframe.setAttribute('sandbox', 'allow-same-origin');
    iframe.setAttribute('tabindex', '-1');
    iframe.setAttribute('title', def.name);
    iframe.src = def.src;
    const hit = document.createElement('div');
    hit.className = 'hit';
    body.append(iframe, hit);
    wrap.append(label, body);
    framesEl.append(wrap);
    const frame = { def, wrap, body, iframe, doc: null, w: 360, h: 640, scale: 1, x: 0, y: 0 };
    frames.push(frame);
    iframe.addEventListener('load', () => loaded(frame));
    hit.addEventListener('mousedown', (event) => event.preventDefault());
    hit.addEventListener('click', (event) => {
      event.stopPropagation();
      pick(frame, event.clientX, event.clientY);
    });
    label.addEventListener('click', (event) => {
      event.stopPropagation();
      const root = frame.doc && frame.doc.querySelector('[data-lf-id]');
      if (root) select(frame, root);
    });
  }

  function loaded(frame) {
    frame.doc = frame.iframe.contentDocument;
    measure(frame);
    layout();
    if (frames.every((f) => f.doc)) {
      send({
        kind: 'ready',
        frames: frames.map((f) => ({
          frame: f.def.id,
          // A script in the document would have marked its root; the sandbox must stop it.
          scripts_ran: !!(f.doc && f.doc.documentElement.hasAttribute('data-ran')),
          width: Math.round(f.w),
          height: Math.round(f.h),
        })),
      });
    }
  }

  function measure(frame) {
    const doc = frame.doc;
    if (!doc) return;
    // The root layer's own box: the iframe's height would pad the document's scroll height.
    const root = doc.querySelector('[data-lf-id]') || doc.body;
    const rect = root.getBoundingClientRect();
    frame.w = Math.max(1, Math.ceil(rect.width));
    frame.h = Math.max(1, Math.ceil(rect.bottom));
    frame.iframe.style.width = frame.w + 'px';
  }

  // Lays the frames out side by side, scaled so all of them fit with room for the prompt box.
  function layout() {
    const width = canvas.clientWidth;
    const height = canvas.clientHeight;
    const total = frames.reduce((sum, f) => sum + f.w, 0);
    const tallest = Math.max(...frames.map((f) => f.h));
    const across = (width - PAD * 2 - GAP * (frames.length - 1)) / total;
    const down = (height - PAD - LABEL - 120) / tallest;
    const scale = Math.max(0.2, Math.min(1, across, down));
    const used = total * scale + GAP * (frames.length - 1);
    let x = Math.max(PAD, (width - used) / 2);
    for (const f of frames) {
      f.scale = scale;
      f.x = x;
      f.y = PAD;
      f.wrap.style.left = x + 'px';
      f.wrap.style.top = PAD + 'px';
      f.body.style.width = f.w * scale + 'px';
      f.body.style.height = f.h * scale + 'px';
      f.iframe.style.height = f.h + 'px';
      f.iframe.style.transform = 'scale(' + scale + ')';
      x += f.w * scale + GAP;
    }
    draw();
  }

  window.addEventListener('resize', layout);

  // Selection

  function pick(frame, clientX, clientY) {
    if (!frame.doc) return;
    closePops();
    const rect = frame.body.getBoundingClientRect();
    const x = (clientX - rect.left) / frame.scale;
    const y = (clientY - rect.top) / frame.scale;
    const hit = frame.doc.elementFromPoint(x, y);
    const layer = hit && hit.closest('[data-lf-id]');
    if (layer) select(frame, layer);
    else deselect();
  }

  function select(frame, el) {
    // A field still being edited commits to the layer it belongs to, before the selection moves.
    if (document.activeElement && props.contains(document.activeElement)) document.activeElement.blur();
    const same = sel && sel.el === el;
    sel = { frame, el };
    if (!same) {
      commenting = false;
      askIn.value = '';
    }
    selEl.hidden = false;
    refresh();
    send({ kind: 'select', frame: frame.def.id, layer: el.getAttribute('data-lf-id') });
  }

  function deselect() {
    if (!sel) return;
    if (propsOpen) setProps(false);
    sel = null;
    selEl.hidden = true;
    closePops();
    send({ kind: 'deselect' });
  }

  function layerId() {
    return sel.el.getAttribute('data-lf-id');
  }

  function locked() {
    return !!sel && sel.el.hasAttribute('data-lf-locked');
  }

  function kindWord() {
    return KIND_WORDS[sel.el.getAttribute('data-lf-kind')] || 'layer';
  }

  function refresh() {
    if (!sel) return;
    syncToolbar();
    if (propsOpen) fillProps();
    fade();
    draw();
  }

  // Positions the outline, toolbar and prompt over the selected layer, in screen pixels.
  function draw() {
    if (!sel) return;
    const f = sel.frame;
    const r = sel.el.getBoundingClientRect();
    const left = f.x + r.left * f.scale;
    const top = f.y + LABEL + r.top * f.scale;
    const w = r.width * f.scale;
    const h = r.height * f.scale;
    Object.assign(box.style, { left: left + 'px', top: top + 'px', width: w + 'px', height: h + 'px' });
    $('sel-size').textContent = Math.round(r.width) + ' × ' + Math.round(r.height);
    const right = canvas.clientWidth - (propsOpen ? 354 : 8);
    const tbWidth = toolbar.offsetWidth;
    const tbLeft = clamp(left - 14, 8, right - tbWidth);
    let tbTop = top - 58;
    if (tbTop < 8) tbTop = top + h + 34;
    toolbar.style.left = tbLeft + 'px';
    toolbar.style.top = tbTop + 'px';
    const askTop = tbTop > top ? tbTop + 48 : top + h + 34;
    ask.style.left = clamp(left, 8, right - ask.offsetWidth) + 'px';
    ask.style.top = Math.min(askTop, canvas.clientHeight - 42) + 'px';
  }

  function clamp(value, lo, hi) {
    return Math.max(lo, Math.min(value, Math.max(lo, hi)));
  }

  function fade() {
    for (const f of frames) f.wrap.classList.toggle('faded', propsOpen && !!sel && f !== sel.frame);
  }

  // Edits

  // Applies one property to the selected layer and tells the app. `value` is a string.
  function edit(property, value) {
    if (!sel || locked()) return;
    apply(sel.el, property, value);
    send({ kind: 'edit', frame: sel.frame.def.id, layer: layerId(), property, value });
    // An edit can grow or shrink the document: fit the frame to it again.
    measure(sel.frame);
    layout();
    refresh();
  }

  function apply(el, property, value) {
    const s = el.style;
    switch (property) {
      case 'width': s.width = value + 'px'; s.boxSizing = 'border-box'; break;
      case 'height': s.height = value + 'px'; s.boxSizing = 'border-box'; break;
      case 'fill': s.background = value; break;
      case 'color': s.color = value; break;
      case 'font_size': s.fontSize = value + 'px'; break;
      case 'font_weight': s.fontWeight = value; break;
      case 'font_style': s.fontStyle = value; break;
      case 'text_decoration': s.textDecoration = value; break;
      case 'text_align': s.textAlign = value; break;
      case 'opacity': s.opacity = value; break;
      case 'radius': s.borderRadius = value + 'px'; break;
      case 'gap': s.gap = value + 'px'; break;
      case 'padding': s.padding = value + 'px'; break;
      case 'link':
        if (value) el.setAttribute('data-lf-link', value);
        else el.removeAttribute('data-lf-link');
        break;
      case 'locked':
        if (value === 'true') el.setAttribute('data-lf-locked', '');
        else el.removeAttribute('data-lf-locked');
        break;
    }
  }

  function style() {
    return sel.frame.doc.defaultView.getComputedStyle(sel.el);
  }

  function hex(color) {
    const m = /rgba?\(([\d.]+),\s*([\d.]+),\s*([\d.]+)(?:,\s*([\d.]+))?\)/.exec(color || '');
    if (!m) return null;
    if (m[4] !== undefined && Number(m[4]) === 0) return null;
    return '#' + [m[1], m[2], m[3]].map((n) => Math.round(Number(n)).toString(16).padStart(2, '0')).join('');
  }

  function px(value) {
    const n = parseFloat(value);
    return Number.isFinite(n) ? String(Math.round(n * 10) / 10) : '0';
  }

  // Toolbar

  function syncToolbar() {
    const cs = style();
    const lock = locked();
    $('tb-size-v').textContent = px(cs.fontSize);
    $('tb-bold').setAttribute('aria-pressed', String(Number(cs.fontWeight) >= 600));
    $('tb-italic').setAttribute('aria-pressed', String(cs.fontStyle === 'italic'));
    $('tb-underline').setAttribute('aria-pressed', String((cs.textDecorationLine || cs.textDecoration).includes('underline')));
    $('tb-color-v').style.background = hex(cs.color) || 'transparent';
    const align = ['center', 'right'].includes(cs.textAlign) ? cs.textAlign : 'left';
    $('tb-align-i').firstElementChild.setAttribute('d', ALIGN_ICONS[align]);
    $('tb-align').title = 'Alignment: ' + align;
    $('tb-link').setAttribute('aria-pressed', String(sel.el.hasAttribute('data-lf-link')));
    $('tb-lock').setAttribute('aria-pressed', String(lock));
    $('tb-lock').title = lock ? 'Unlock' : 'Lock';
    $('lock-shackle').setAttribute('d', lock ? 'M8 11V8a4 4 0 0 1 8 0v3' : 'M8 11V8a4 4 0 0 1 7.5-2');
    for (const id of ['tb-size', 'tb-bold', 'tb-italic', 'tb-underline', 'tb-color', 'tb-align', 'tb-link']) $(id).disabled = lock;
    $('tb-comment').setAttribute('aria-pressed', String(commenting));
    $('tb-props').setAttribute('aria-pressed', String(propsOpen));
    askIn.placeholder = commenting
      ? 'Comment on this ' + kindWord() + ' for ' + BOT
      : 'Ask ' + BOT + ' about this ' + kindWord();
  }

  function closePops() {
    for (const id of ['pop-size', 'pop-color', 'pop-link']) $(id).hidden = true;
    for (const id of ['tb-size', 'tb-color', 'tb-link']) $(id).setAttribute('aria-expanded', 'false');
  }

  function togglePop(button, pop) {
    const open = pop.hidden;
    closePops();
    pop.hidden = !open;
    $(button).setAttribute('aria-expanded', String(open));
    return open;
  }

  for (const size of SIZES) {
    const b = document.createElement('button');
    b.type = 'button';
    b.textContent = String(size);
    b.addEventListener('click', () => {
      closePops();
      edit('font_size', String(size));
    });
    $('pop-size').append(b);
  }
  for (const color of SWATCHES) {
    const b = document.createElement('button');
    b.type = 'button';
    b.title = color;
    b.style.background = color;
    b.addEventListener('click', () => {
      closePops();
      edit('color', color);
    });
    $('pop-color').append(b);
  }

  $('tb-size').addEventListener('click', () => {
    if (!togglePop('tb-size', $('pop-size'))) return;
    const now = px(style().fontSize);
    for (const b of $('pop-size').children) b.classList.toggle('on', b.textContent === now);
  });
  $('tb-color').addEventListener('click', () => togglePop('tb-color', $('pop-color')));
  $('tb-bold').addEventListener('click', () => edit('font_weight', Number(style().fontWeight) >= 600 ? '400' : '700'));
  $('tb-italic').addEventListener('click', () => edit('font_style', style().fontStyle === 'italic' ? 'normal' : 'italic'));
  $('tb-underline').addEventListener('click', () => {
    const on = (style().textDecorationLine || '').includes('underline');
    edit('text_decoration', on ? 'none' : 'underline');
  });
  $('tb-align').addEventListener('click', () => {
    const order = ['left', 'center', 'right'];
    // `start` and `justify` read as left.
    const now = Math.max(0, order.indexOf(style().textAlign));
    edit('text_align', order[(now + 1) % order.length]);
  });
  $('tb-link').addEventListener('click', () => {
    if (!togglePop('tb-link', $('pop-link'))) return;
    $('link-in').value = sel.el.getAttribute('data-lf-link') || '';
    $('link-in').focus();
  });
  $('pop-link').addEventListener('submit', (event) => {
    event.preventDefault();
    const value = $('link-in').value.trim();
    if (value && !/^https?:\/\/\S+$/i.test(value)) {
      toast('A link starts with https://');
      return;
    }
    closePops();
    edit('link', value);
  });
  $('tb-lock').addEventListener('click', () => {
    if (!sel) return;
    const next = locked() ? 'false' : 'true';
    apply(sel.el, 'locked', next);
    send({ kind: 'edit', frame: sel.frame.def.id, layer: layerId(), property: 'locked', value: next });
    refresh();
  });
  $('tb-comment').addEventListener('click', () => {
    commenting = !commenting;
    syncToolbar();
    askIn.focus();
  });
  $('tb-props').addEventListener('click', () => setProps(!propsOpen));
  toolbar.addEventListener('mousedown', (event) => {
    if (event.target !== $('link-in')) event.preventDefault();
  });

  // Prompt

  askIn.addEventListener('compositionstart', () => { composing = true; });
  askIn.addEventListener('compositionend', () => { setTimeout(() => { composing = false; }, 0); });
  askIn.addEventListener('keydown', (event) => {
    if (event.key === 'Enter' && (event.isComposing || event.keyCode === 229)) event.preventDefault();
  });
  ask.addEventListener('submit', (event) => {
    event.preventDefault();
    if (composing || !sel) return;
    const text = askIn.value.trim();
    if (!text) {
      askIn.focus();
      return;
    }
    send({ kind: commenting ? 'comment' : 'prompt', frame: sel.frame.def.id, layer: layerId(), text });
    askIn.value = '';
    toast(commenting ? 'Comment sent to ' + BOT : 'Sent to ' + BOT);
  });

  function toast(text) {
    const t = $('toast');
    t.textContent = text;
    t.hidden = false;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { t.hidden = true; }, 1800);
  }

  // Properties

  function setProps(open) {
    if (open === propsOpen || (open && !sel)) return;
    propsOpen = open;
    props.setAttribute('aria-hidden', String(!open));
    if (open) {
      props.classList.remove('leaving');
      fillProps();
      props.classList.add('open');
    } else {
      props.classList.add('leaving');
      props.classList.remove('open');
      canvas.classList.add('closing');
      setTimeout(() => {
        props.classList.remove('leaving');
        canvas.classList.remove('closing');
      }, 150);
      if (document.activeElement && props.contains(document.activeElement)) document.activeElement.blur();
    }
    send({ kind: 'properties', open });
    if (sel) refresh();
  }

  $('props-close').addEventListener('click', () => setProps(false));

  function fillProps() {
    const el = sel.el;
    const cs = style();
    const r = el.getBoundingClientRect();
    const lock = locked();
    $('props-name').textContent = el.getAttribute('data-lf-name') || layerId();
    // The path from the frame down to the layer; each step selects that layer.
    const path = $('props-path');
    path.textContent = '';
    const frameName = document.createElement('span');
    frameName.textContent = sel.frame.def.name.split(' · ')[0];
    path.append(frameName);
    const chain = [];
    for (let node = el; node; node = node.parentElement) {
      if (node.hasAttribute && node.hasAttribute('data-lf-id')) chain.unshift(node);
    }
    for (const node of chain) {
      const sep = document.createElement('span');
      sep.className = 'sep';
      sep.textContent = '›';
      const step = document.createElement('button');
      step.type = 'button';
      step.textContent = node.getAttribute('data-lf-name') || node.getAttribute('data-lf-id');
      if (node === el) step.className = 'cur';
      step.addEventListener('click', () => select(sel.frame, node));
      path.append(sep, step);
    }
    const set = (id, value) => {
      const input = $(id);
      if (document.activeElement !== input) input.value = value;
      input.disabled = lock;
      input.parentElement.classList.remove('bad');
    };
    set('p-width', String(Math.round(r.width)));
    set('p-height', String(Math.round(r.height)));
    $('p-width-mode').textContent = el.style.width ? 'Fixed' : 'Fill';
    $('p-height-mode').textContent = el.style.height ? 'Fixed' : 'Fit content';
    const display = cs.display;
    $('p-layout').textContent = display.includes('grid') ? 'Grid' : display.includes('flex')
      ? (cs.flexDirection.startsWith('row') ? 'Stack across' : 'Stack down') : 'Block';
    set('p-gap', cs.gap === 'normal' ? '0' : px(cs.gap));
    set('p-padding', px(cs.paddingTop));
    const fill = hex(cs.backgroundColor);
    set('p-fill', fill || 'None');
    $('p-fill-sw').style.background = fill || 'transparent';
    set('p-opacity', String(Math.round(Number(cs.opacity) * 100)));
    set('p-radius', px(cs.borderTopLeftRadius));
    set('p-font-size', px(cs.fontSize));
    const color = hex(cs.color);
    set('p-color', color || 'None');
    $('p-color-sw').style.background = color || 'transparent';
    for (const b of $('p-align').children) {
      b.classList.toggle('on', b.dataset.align === (['center', 'right'].includes(cs.textAlign) ? cs.textAlign : 'left'));
      b.disabled = lock;
    }
  }

  // Each field's text as the value an edit carries, or null when it isn't one.
  const READ = {
    width: (t) => number(t, 1, 4000),
    height: (t) => number(t, 1, 4000),
    gap: (t) => number(t, 0, 999),
    padding: (t) => number(t, 0, 999),
    radius: (t) => number(t, 0, 999),
    font_size: (t) => number(t, 6, 200),
    opacity: (t) => { const n = number(t, 0, 100); return n === null ? null : String(Number(n) / 100); },
    fill: color,
    color,
  };

  function number(text, lo, hi) {
    const t = text.trim();
    if (!/^\d{1,4}(\.\d{1,2})?$/.test(t)) return null;
    const n = Number(t);
    return n >= lo && n <= hi ? String(n) : null;
  }

  function color(text) {
    let t = text.trim().toLowerCase();
    if (/^[0-9a-f]{6}$/.test(t)) t = '#' + t;
    return /^#[0-9a-f]{6}$/.test(t) ? t : null;
  }

  for (const input of props.querySelectorAll('input[data-prop]')) {
    const property = input.dataset.prop;
    const live = property === 'width' || property === 'fill' || property === 'color' || property === 'height';
    // The layer as it was when the field took focus, to put back if the field ends up invalid.
    let before = null;
    input.addEventListener('focus', () => { before = sel ? { el: sel.el, css: sel.el.style.cssText } : null; });
    input.addEventListener('input', () => {
      const value = READ[property](input.value);
      input.parentElement.classList.toggle('bad', value === null);
      // Width, height and colours show as you type; the edit is sent when you're done.
      if (live && value !== null && sel && !locked()) {
        apply(sel.el, property, value);
        draw();
      }
    });
    input.addEventListener('change', () => {
      const value = READ[property](input.value);
      if (value === null) {
        if (before && sel && before.el === sel.el) {
          sel.el.style.cssText = before.css;
          draw();
        }
        fillProps();
        return;
      }
      edit(property, value);
    });
    input.addEventListener('keydown', (event) => {
      if (event.key === 'Enter' && !event.isComposing) input.blur();
    });
  }

  for (const b of $('p-align').children) b.addEventListener('click', () => edit('text_align', b.dataset.align));

  // Keys and clicks outside

  document.addEventListener('keydown', (event) => {
    if (event.key !== 'Escape' || event.isComposing) return;
    const pops = ['pop-size', 'pop-color', 'pop-link'].some((id) => !$(id).hidden);
    if (pops) closePops();
    else if (propsOpen) setProps(false);
    else deselect();
    event.preventDefault();
  });

  canvas.addEventListener('click', (event) => {
    if (toolbar.contains(event.target) || ask.contains(event.target)) return;
    closePops();
    deselect();
  });
})();
