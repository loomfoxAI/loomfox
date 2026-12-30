// Compare: two of a page's versions side by side on the canvas, moving together. The editor page
// lays out only the two frames; this draws the bar under them: each side's version (a menu of
// the page's other ready versions), its Use button, and Done. What it shows comes from the
// app (`scene.compare`); it only ever tells the app which two to show, to stop, or to use one,
// and the app checks each of those before acting. Text is only ever set as text.
(() => {
  'use strict';

  window.lfCompare = (hooks) => {
    const bar = document.createElement('div');
    bar.id = 'cmp-bar';
    bar.className = 'cmp-bar';
    bar.setAttribute('role', 'toolbar');
    bar.hidden = true;
    hooks.root.append(bar);

    let scene = { key: '', compare: null };
    let openSide = null;

    const send = (message) => hooks.send(Object.assign({ scene: scene.key }, message));

    function choice(id) {
      return scene.compare.choices.find((each) => each.id === id) || null;
    }

    function button(className, text, onClick) {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = className;
      b.textContent = text;
      b.addEventListener('click', (event) => {
        event.stopPropagation();
        onClick(b);
      });
      return b;
    }

    function chevron() {
      const ns = 'http://www.w3.org/2000/svg';
      const svg = document.createElementNS(ns, 'svg');
      svg.setAttribute('viewBox', '0 0 24 24');
      svg.setAttribute('aria-hidden', 'true');
      const path = document.createElementNS(ns, 'path');
      path.setAttribute('d', 'm6 15 6-6 6 6');
      svg.append(path);
      return svg;
    }

    // One side: its version's name (opens the menu of versions to show there) and Use.
    function side(which) {
      const cmp = scene.compare;
      const shown = choice(cmp[which]);
      const group = document.createElement('div');
      group.className = 'cmp-side';
      const pick = button('cmp-pick', '', () => toggleMenu(which));
      pick.setAttribute('aria-haspopup', 'true');
      pick.setAttribute('aria-expanded', String(openSide === which));
      pick.title = cmp.choose;
      const name = document.createElement('b');
      name.textContent = shown ? shown.name : '';
      pick.append(name);
      if (shown && shown.tag) {
        const tag = document.createElement('span');
        tag.className = 'tag ' + shown.tag.tone;
        tag.textContent = shown.tag.text;
        pick.append(tag);
      }
      pick.append(chevron());
      group.append(pick);
      if (openSide === which) group.append(menu(which));
      if (shown && shown.use_label) {
        const use = button('cmp-use', shown.use_label, () => send({ kind: 'compare_use', frame: shown.id }));
        group.append(use);
      }
      return group;
    }

    // The versions this side may show: every ready one but the other side's.
    function menu(which) {
      const cmp = scene.compare;
      const other = which === 'left' ? cmp.right : cmp.left;
      const pop = document.createElement('div');
      pop.className = 'cmp-menu';
      pop.setAttribute('role', 'menu');
      for (const each of cmp.choices) {
        if (each.id === other) continue;
        const item = button(each.id === cmp[which] ? 'on' : '', each.name, () => {
          openSide = null;
          if (each.id === cmp[which]) return draw();
          const next = { left: cmp.left, right: cmp.right };
          next[which] = each.id;
          send({ kind: 'compare_set', left: next.left, right: next.right });
          draw();
        });
        item.setAttribute('role', 'menuitemradio');
        item.setAttribute('aria-checked', String(each.id === cmp[which]));
        pop.append(item);
      }
      return pop;
    }

    function toggleMenu(which) {
      openSide = openSide === which ? null : which;
      draw();
      if (openSide) {
        const first = bar.querySelector('.cmp-menu button.on') || bar.querySelector('.cmp-menu button');
        if (first) first.focus();
      }
    }

    function draw() {
      const cmp = scene.compare;
      bar.textContent = '';
      bar.hidden = !cmp;
      if (!cmp) return;
      bar.append(side('left'));
      const hint = document.createElement('span');
      hint.className = 'cmp-hint';
      hint.textContent = cmp.hint;
      bar.append(hint);
      bar.append(side('right'));
      const dv = document.createElement('span');
      dv.className = 'cmp-dv';
      bar.append(dv);
      bar.append(button('cmp-done', cmp.done, () => leave()));
    }

    function leave() {
      openSide = null;
      send({ kind: 'compare_end' });
    }

    return {
      // The scene as the app gave it; `compare` is null when not comparing.
      apply(next) {
        const was = scene.compare;
        scene = { key: next.key, compare: next.compare || null };
        if (!scene.compare || !was || was.left !== scene.compare.left || was.right !== scene.compare.right) openSide = null;
        draw();
      },
      // The two version ids shown, left first, or null.
      pair() {
        return scene.compare ? [scene.compare.left, scene.compare.right] : null;
      },
      contains(target) {
        return bar.contains(target);
      },
      // Esc: closes the version menu if open, else nothing here (true when it did something).
      escape() {
        if (!openSide) return false;
        openSide = null;
        draw();
        return true;
      },
      leave,
    };
  };
})();
