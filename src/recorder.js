(() => {
  if (self.skiffOn) return;
  self.skiffOn = true;
  if (CAPTCHA.test(location.href)) {
    const solving = ev => { if (ev.isTrusted) skiffRec(JSON.stringify({ action: 'Human' })) };
    for (const type of ['click', 'keydown']) addEventListener(type, solving, true);
    return;
  }
  const embedded = window !== top;
  const SECRET = /pass(?!enger|port|ive|age)|pwd|otp(?![a-z])|one.?time|pin(?![a-z])|pin.?code|cvv|cvc|csc|card.?(num|no)|(security|verification|auth\w*|sms|login).?code|\bcc-|2fa|mfa/i;
  // A hint for the review, not a guarantee.
  const RISKY = /\b(buy|pay|order|purchase|checkout|check out|send|submit|post|publish|share|delete|remove|erase|transfer|confirm|cancel|unsubscribe|approve|sign)\b/i;
  const sent = new WeakMap(), start = new WeakMap(), secrets = new WeakSet(), watched = new WeakSet();

  const path = e => {
    const parts = [];
    for (; e && e.nodeType === 1; e = e.parentElement) {
      const twins = [...(e.parentNode?.children || [])].filter(c => c.localName === e.localName);
      parts.unshift(CSS.escape(e.localName) + (twins.length > 1 ? `:nth-of-type(${twins.indexOf(e) + 1})` : ''));
    }
    return parts.join('>');
  };
  /** Several elements with the same words are told apart by the row or card they are in. */
  const row = (e, risky) => {
    const name = nameOf(e), twins = [...e.getRootNode().querySelectorAll(e.localName)].filter(t => t !== e && shown(t) && nameOf(t) === name);
    let up = 0, box = e;
    if (twins.length) {
      while (box.parentElement && !twins.some(t => box.parentElement.contains(t))) { box = box.parentElement; up++ }
    } else if (risky) {
      const end = e.parentElement?.closest('tr,li,article,[role=row],[role=listitem]');
      for (; end && box !== end; up++) box = box.parentElement;
    }
    return { up, row: up ? rowOf(e, up) : '' };
  };
  const target = (e, risky) => {
    const root = e.getRootNode(), tag = CSS.escape(e.localName), css = [];
    const add = s => { if (root.querySelectorAll(s).length === 1) css.push(s) };
    // Generated ids change between visits.
    if (e.id && !/\d{3}|[0-9a-f]{8}|^[:_]/i.test(e.id)) add('#' + CSS.escape(e.id));
    for (const a of ['data-testid', 'data-test', 'data-qa', 'name', 'aria-label', 'placeholder', 'href']) {
      const v = e.getAttribute(a);
      if (v && v.length < 200) add(`${tag}[${a}="${CSS.escape(v)}"]` + (e.type === 'radio' ? `[value="${CSS.escape(e.value)}"]` : ''));
    }
    const hosts = [];
    for (let r = root; r instanceof ShadowRoot; r = r.host.getRootNode()) hosts.unshift(path(r.host));
    return { css, tag, path: path(e), hosts, text: nameOf(e), ...row(e, risky) };
  };
  /** Where the mouse rested lately. A menu may have opened there, and closes again before the step is replayed. */
  let trail = [];
  const wayTo = e => trail.map(t => t.e).filter(h => h.isConnected && !e.contains(h)).slice(-4).map(h => {
    // Only the place, not what it says: the user did not choose to record this.
    const { css, path, hosts } = target(h, false);
    return { css: css.filter(s => s[0] === '#'), tag: '', path, hosts, text: '', row: '' };
  });
  const send = (action, e, risky = false) => {
    // A sandboxed page has no origin that could be checked again.
    if (embedded && self.origin === 'null') { action = { Unsupported: 'Using sandboxed content' }; e = null }
    skiffRec(JSON.stringify({
      action, risky, origin: embedded ? self.origin : location.origin, target: e ? target(e, risky) : null,
      frame: embedded ? { path: location.pathname, name: window.name, parents: [...location.ancestorOrigins] } : null,
      hover: e && (action === 'Click' || action.Check !== undefined) ? wayTo(e) : [] }));
  };
  const unsupported = why => send({ Unsupported: why });
  const submits = e => e.form?.method === 'post' && e.matches('button:not([type=button],[type=reset]),input[type=submit],input[type=image]');
  /** Once a password field, always one: "show password" turns it into a text field. */
  const secret = e => {
    if (e.type === 'password') secrets.add(e);
    return secrets.has(e) || SECRET.test([e.autocomplete, e.name, e.id, e.getAttribute('placeholder'), nameOf(e)].join(' '));
  };
  const markPasswords = () => document.querySelectorAll('input[type=password]').forEach(e => secrets.add(e));

  /** Records what a field holds now, if it was not recorded yet. */
  const field = e => {
    if (!isField(e) || e.disabled) return;
    if (e.type === 'checkbox' || e.type === 'radio') return send({ Check: e.checked }, e);
    if (e.type === 'file') return; // Skiff's own file dialog records it
    if (secret(e)) {
      if (sent.get(e) !== e.value) { sent.set(e, e.value); unsupported('Typing a password, card detail or code') }
      return;
    }
    if (e.localName === 'select') {
      return e.multiple ? unsupported('Choosing several options') : send({ Choose: [e.value, clean(e.selectedOptions[0]?.text)] }, e);
    }
    const value = e.isContentEditable ? e.innerText : e.value;
    if (value === (sent.get(e) ?? start.get(e) ?? '')) return;
    sent.set(e, value);
    send({ Type: value }, e);
  };

  const on = (type, f) => addEventListener(type, ev => { if (ev.isTrusted) f(ev, ev.composedPath()[0]) }, true);
  const editable = e => e instanceof Element && e.isContentEditable ? (() => { while (e.parentElement?.isContentEditable) e = e.parentElement; return e })() : e;

  on('mouseover', (_, raw) => {
    if (!(raw instanceof Element)) return;
    const words = [...raw.childNodes].some(n => n.nodeType === 3 && n.data.trim());
    const e = raw.closest(INTERACTIVE + ',[aria-haspopup]') || (words ? raw : null), last = trail.at(-1), now = performance.now();
    if (e === last?.e) return;
    if (last && !last.left) { last.left = now; if (now - last.at < 80) trail.pop() } // only passing by
    if (e) trail = [...trail.filter(t => t.e !== e), { e, at: now }].slice(-6);
  });
  on('drop', ev => { if (ev.dataTransfer?.files.length) unsupported('Dropping a file. Use the upload button instead') });
  on('focusin', (_, e) => {
    markPasswords();
    // A change inside a web component is not announced outside it.
    const root = e instanceof Element && e.getRootNode();
    if (root instanceof ShadowRoot && !watched.has(root)) {
      watched.add(root);
      root.addEventListener('change', ev => { if (ev.isTrusted) field(ev.composedPath()[0]) }, true);
    }
    e = editable(e); if (e instanceof Element && isField(e)) { sent.delete(e); start.set(e, e.isContentEditable ? e.innerText : e.value) } });
  on('focusout', (_, e) => { e = editable(e); if (e.isContentEditable) field(e) });
  on('change', (_, e) => field(e));
  let ofLabel = null;
  on('click', (ev, raw) => {
    markPasswords();
    if (!(raw instanceof Element) || raw === document.body || raw === document.documentElement) return;
    let e = editable(raw);
    if (!e.isContentEditable) e = raw.closest(INTERACTIVE) || raw;
    // Enter in a form also "clicks" its submit button. The Enter key itself is recorded.
    if (ev.detail === 0 && e !== e.getRootNode().activeElement) return;
    if (e.localName === 'label' && e.control) {
      if (e.control.type !== 'file') return; // the control gets its own event
      ofLabel = e.control; // often hidden, so the label is what can be clicked
      setTimeout(() => ofLabel = null);
    } else if (e === ofLabel) return;
    if (e.matches('select,option,input[type=checkbox],input[type=radio]')) return;
    if (isField(e) && secret(e)) return;
    send('Click', e, !isField(e) && (RISKY.test(nameOf(e)) || !!submits(e)));
  });
  /** A text box in which Enter was pressed, until it is known whether that sent the text. */
  let pending = null;
  const sentByEnter = () => {
    if (!pending) return;
    const { e, before } = pending;
    pending = null;
    send({ Type: before }, e);
    sent.set(e, e.isContentEditable ? e.innerText : e.value);
    send('Enter', e, true);
  };
  on('keydown', (ev, e) => {
    if (ev.key !== 'Enter' || ev.isComposing) return;
    e = editable(e);
    if (!isField(e) || e.localName === 'select') return;
    if (ev.ctrlKey || ev.metaKey) return unsupported('Pressing Ctrl+Enter');
    if (ev.shiftKey || ev.altKey) return;
    if (e.localName === 'textarea' || e.isContentEditable) {
      // Usually a new line. If the box empties or the page goes away, Enter sent the text.
      const before = e.isContentEditable ? e.innerText : e.value;
      if (!before.trim() || secret(e)) return;
      pending = { e, before };
      setTimeout(() => { if (!valueOf(e)) sentByEnter(); pending = null }, 400);
      return;
    }
    field(e);
    const search = e.type === 'search' || /search|query|^q$/i.test(e.name + ' ' + nameOf(e));
    if (!secret(e)) send('Enter', e, e.form ? e.form.method === 'post' : !search);
  });
  addEventListener('pagehide', sentByEnter, true);
})();
