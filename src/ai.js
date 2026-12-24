// Called with (what, number, value). 'read' gives the page as text and numbers what can be used.
// The others prepare one of these elements and answer { error } when that is not possible.
(what, number, value) => {
  const g = globalThis;
  g.skiffIds ??= new WeakMap(); g.skiffById ??= new Map(); g.skiffSecrets ??= new WeakSet();
  // Another start for every page, so that a number of the page before never means something else here.
  g.skiffNext ??= 100 * (1000 + Math.floor(Math.random() * 90000));
  document.querySelectorAll('input[type=password]').forEach(e => g.skiffSecrets.add(e));
  const words = e => [e.getAttribute('aria-label'), e.innerText, e.value, e.title].join(' ');
  const button = e => RISKY.test(words(e)) || !!submits(e) || (e.getAttribute('formmethod') ?? '').toLowerCase() === 'post';
  const searches = (...all) => all.some(x => x.type === 'search' || /search|query|^q$/i.test(x.name + ' ' + nameOf(x)));
  /** Sending this form may do more than show another page. Forms without an address are sent by the page's script. */
  const sends = f => {
    const method = (f.getAttribute('method') ?? '').toLowerCase(), all = [...f.elements];
    const main = all.find(x => x.matches('button:not([type=button],[type=reset]),input[type=submit],input[type=image]'));
    return method === 'post' || (main && button(main)) || !(method || f.hasAttribute('action') || searches(...all.filter(isField)));
  };
  const secret = e => g.skiffSecrets.has(e) || looksSecret(e);
  if (CAPTCHA.test(location.href)) return { error: 'captcha', text: '' };

  if (what === 'read') {
    const out = [];
    let line = '';
    const end = () => { if (/[^#|\s]/.test(line)) out.push(line.replace(/\s+/g, ' ').trim()); line = '' };
    const quote = s => JSON.stringify(clean(s, 200));
    const mark = e => {
      let id = g.skiffIds.get(e);
      if (!id) { id = g.skiffNext++; g.skiffIds.set(e, id); g.skiffById.set(id, new WeakRef(e)) }
      return `[${number}-${id}]`;
    };
    const describe = e => {
      const type = e.localName === 'input' ? e.type : '', role = e.getAttribute('role');
      const kind = role || (e.localName === 'a' ? 'link' : e.localName === 'select' ? 'menu' : isField(e) ? (/^(checkbox|radio|file)$/.test(type) ? type : 'field') : 'button');
      let s = `${mark(e)} ${kind} ${quote(nameOf(e))}`;
      if (/^(checkbox|radio)$/.test(type)) s += e.checked ? ' (on)' : ' (off)';
      else if (e.localName === 'select') s += ` = ${quote(e.selectedOptions[0]?.text)}, options: ${[...e.options].slice(0, 40).map(o => quote(o.text)).join(', ')}`;
      else if (isField(e) && type !== 'file') s += secret(e) ? ((e.value || e.textContent) ? ' (secret, filled in)' : ' (secret, empty)') : ` = ${quote(valueOf(e))}`;
      for (const a of ['checked', 'expanded', 'selected']) if (e.getAttribute('aria-' + a)) s += ` (${a}: ${e.getAttribute('aria-' + a)})`;
      if (e.matches(':disabled') || e.getAttribute('aria-disabled') === 'true') s += ' (disabled)';
      return s;
    };
    const walk = n => {
      if (n.nodeType === 3) { line += n.data; return }
      if (n.nodeType !== 1 || /^(script|style|noscript|template|head|svg)$/.test(n.localName)) return;
      const use = n.matches(INTERACTIVE) && n.localName !== 'label' || (n.isContentEditable && !n.parentElement?.isContentEditable);
      const display = getComputedStyle(n).display;
      // Such an element has no box of its own, and counts as invisible although its content shows.
      if (display !== 'contents' && !(use && isField(n) ? shown(n) : n.checkVisibility({ visibilityProperty: use || n.childElementCount === 0 }))) return;
      const inline = display === 'contents' || display.startsWith('inline') || n.localName === 'td' || n.localName === 'th';
      if (use) { end(); out.push(describe(n)); return }
      if (!inline || n.localName === 'br') end();
      if (/^h[1-6]$/.test(n.localName)) line += '#'.repeat(+n.localName[1]) + ' ';
      if (n.localName === 'td' || n.localName === 'th') line += ' | ';
      if (n.localName === 'img' && n.alt) line += ` (picture: ${clean(n.alt)}) `;
      if (n.matches('iframe') && visible(n)) line += ' (embedded page) ';
      // Other elements that react to a click.
      if (n.matches('[onclick],[tabindex]:not([tabindex="-1"])') && nameOf(n) && visible(n)) line += mark(n) + ' ';
      for (const c of n.shadowRoot?.childNodes ?? (n.localName === 'slot' && n.assignedNodes().length ? n.assignedNodes() : n.childNodes)) walk(c);
      if (!inline) end();
    };
    if (document.body) walk(document.body);
    end();
    return { text: out.join('\n') };
  }

  const e = g.skiffById.get(number)?.deref();
  if (!e?.isConnected) return { error: 'gone' };
  if (e.matches(':disabled') || e.getAttribute('aria-disabled') === 'true') return { error: 'disabled' };
  const name = nameOf(e), risky = !isField(e) && (button(e) || (e.form && e.matches('button:not([type=button],[type=reset]),input[type=submit],input[type=image]') && sends(e.form)));
  const deep = () => { let a = document.activeElement; while (a?.shadowRoot?.activeElement) a = a.shadowRoot.activeElement; return a };

  if (what === 'click') {
    if (e.type === 'file') return { error: 'file' };
    const at = visible(e) ? e : e.labels?.[0];
    if (!at || !visible(at)) return { error: 'hidden' };
    at.scrollIntoView({ block: 'center', inline: 'nearest', behavior: 'instant' });
    const r = at.getClientRects()[0], x = r.x + r.width / 2, y = r.y + r.height / 2;
    const hit = e.getRootNode().elementFromPoint(x, y), inner = hit?.closest(INTERACTIVE);
    const right = hit && !hit.matches('iframe,frame,object,embed') && at.contains(hit) && (!inner || inner === e || inner.contains(at) || !at.contains(inner));
    return right ? { x, y, name, risky } : { error: 'covered' };
  }
  if (what === 'choose' || what === 'chosen') {
    if (e.localName !== 'select') return { error: 'menu' };
    if (secret(e)) return { error: 'secret' };
    const o = [...e.options].filter(o => clean(o.text, 200) === clean(value, 200));
    if (o.length !== 1 || o[0].matches(':disabled')) return { error: 'option' };
    if (what === 'choose') return { name, risky: RISKY.test(o[0].text) };
    o[0].selected = true;
    for (const n of ['input', 'change']) e.dispatchEvent(new Event(n, { bubbles: true }));
    return { name };
  }
  if (!isField(e) || /^(checkbox|radio|file)$/.test(e.type) || e.localName === 'select') return { error: 'field' };
  if (secret(e)) return { error: 'secret' };
  if (/captcha/i.test([e.name, e.id, e.autocomplete, e.getAttribute('placeholder'), name].join(' '))) return { error: 'captcha' };
  if (e.readOnly) return { error: 'disabled' };
  if (what === 'typed') return { ok: valueOf(e) === value.replace(/\s+/g, ' ').trim(), name };
  e.focus();
  if (deep() !== e) return { error: 'covered' };
  if (what === 'enter') {
    return { name, risky: e.form ? !!sends(e.form) : !searches(e) };
  }
  if (!value || /^(date|time|month|week|datetime-local|range|color)$/.test(e.type)) {
    if (e.isContentEditable) e.textContent = ''; else e.value = value;
    for (const n of ['input', 'change']) e.dispatchEvent(new Event(n, { bubbles: true }));
    return { name, set: true };
  }
  if (e.isContentEditable) getSelection().selectAllChildren(e); else e.select();
  return { name };
}
