// Called with (step, acted, hovered). `acted` is true once the step's input was sent, `hovered` counts the
// menus that were tried. Returns {s: status, ...}.
(step, acted, hovered) => {
  const wait = why => ({ s: 'wait', why, login: [...document.querySelectorAll('input[type=password]')].some(visible) });
  if (!document.body) return wait('missing');
  if (CAPTCHA.test(location.href)) return wait('missing');
  const here = window === top ? location.origin : self.origin;
  if (here !== step.origin) return { ...wait('origin'), at: location.host };
  if ([...location.ancestorOrigins].join() !== (step.frame?.parents ?? []).join()) return { ...wait('origin'), at: 'a page inside another site' };

  // Stable marks first, then the words, then the place on the page. The words must always match,
  // except where the mouse only passes over it.
  const find = (t, loose) => {
    let root = document, renamed = false, several = false, moved = false, place = null;
    for (const h of t.hosts) { root = root.querySelector(h)?.shadowRoot; if (!root) return wait('missing') }
    for (const css of [...t.css, t.text && t.tag, t.path]) {
      if (!css) continue;
      const found = [...root.querySelectorAll(css)].filter(shown), same = found.filter(x => nameOf(x) === t.text);
      if (css !== t.tag && found.length === 1) place ??= found[0];
      if (css !== t.tag && found.length === 1 && !same.length) renamed = nameOf(found[0]) || true;
      // A recorded row means that the words alone did not tell which one was meant.
      const right = t.row ? same.filter(x => rowOf(x, t.up) === t.row) : same;
      if (same.length && !right.length) moved = true;
      if (right.length > 1) several = true;
      if (right.length === 1) return { e: right[0], root };
    }
    if (loose && place) return { e: place, root };
    return { ...wait(renamed ? 'renamed' : several ? 'several' : moved ? 'row' : 'missing'), now: renamed === true ? '' : renamed };
  };
  const middle = e => {
    e.scrollIntoView({ block: 'center', inline: 'nearest', behavior: 'instant' });
    const r = e.getClientRects()[0];
    return { x: r.x + r.width / 2, y: r.y + r.height / 2 };
  };
  /** The element may be in a menu that opens under the mouse, so go where the mouse was. */
  const orHover = failed => {
    for (let i = 0; i < step.hover.length; i++) {
      const at = (hovered + i) % step.hover.length, { e } = find(step.hover[at], true);
      if (e && visible(e)) return { ...failed, s: 'hover', ...middle(e), next: at + 1 };
    }
    return failed;
  };
  const found = find(step.target), { e, root } = found;
  if (!e) return orHover(found);
  if (e.matches(':disabled') || e.getAttribute('aria-disabled') === 'true') return wait('disabled');

  const [kind, value] = typeof step.action === 'string' ? [step.action] : Object.entries(step.action)[0];
  const changed = () => { for (const n of ['input', 'change']) e.dispatchEvent(new Event(n, { bubbles: true })) };
  const focus = () => { e.focus(); let a = document.activeElement; while (a?.shadowRoot?.activeElement) a = a.shadowRoot.activeElement; return a === e };

  if (kind === 'Choose') {
    const o = [...e.options].filter(o => clean(o.text) === value[1]);
    if (o.length !== 1 || o[0].matches(':disabled')) return wait('option');
    if (!o[0].selected) { o[0].selected = true; changed() }
    return { s: 'done' };
  }
  if (kind === 'Type') {
    const flat = s => s.replace(/\s+/g, ' ').trim();
    if (valueOf(e) === flat(value)) return { s: 'done' };
    if (acted) return wait('typing');
    if (e.readOnly) return wait('disabled');
    if (!value || /^(date|time|month|week|datetime-local|range|color)$/.test(e.type)) {
      if (e.isContentEditable) e.textContent = ''; else e.value = value;
      changed();
      return valueOf(e) === flat(value) ? { s: 'done' } : wait('typing');
    }
    if (!focus()) return wait('covered');
    if (e.isContentEditable) getSelection().selectAllChildren(e); else e.select();
    return { s: 'type' };
  }
  if (kind === 'Enter') return focus() ? { s: 'enter' } : wait('covered');
  if (kind === 'Check' && e.checked === value) return { s: 'done' };
  if (kind === 'Check' && acted) return wait('typing');

  const at = visible(e) ? e : e.labels[0];
  const { x, y } = middle(at);
  const hit = root.elementFromPoint(x, y);
  // Another button or link inside the element must not get the click.
  const inner = hit?.closest(INTERACTIVE);
  // Neither must an embedded page, which could be a CAPTCHA or an advertisement.
  return hit && !hit.matches('iframe,frame,object,embed') && at.contains(hit) && (!inner || inner === e || inner.contains(at)) ? { s: 'click', x, y } : orHover(wait('covered'));
}
