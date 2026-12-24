// Shared by recorder.js and replay.js. Runs in Skiff's own script world, which pages cannot see.
const clean = (s, max = 80) => (s || '').replace(/\s+/g, ' ').trim().slice(0, max);
const INTERACTIVE = 'button,a[href],summary,label,input,textarea,select,[role=button],[role=link],[role=menuitem],[role=tab],[role=option],[role=checkbox],[role=radio],[role=switch]';
const isField = e => e.matches('input:not([type=button],[type=submit],[type=reset],[type=image]),textarea,select') || e.isContentEditable;
/** Text of a field's label, without the choices of a menu inside it. */
const labelOf = e => {
  const copy = e.labels?.[0]?.cloneNode(true);
  copy?.querySelectorAll('select,textarea,button,script,style').forEach(x => x.remove());
  return clean(copy?.textContent);
};
/** The words a person would use for this element. Never the text typed into it. */
const nameOf = e => isField(e)
  ? clean(labelOf(e) || e.getAttribute('aria-label') || e.getAttribute('placeholder') || e.getAttribute('name'))
  : clean(e.getAttribute('aria-label') || e.innerText || e.value || e.title || e.querySelector('img[alt]')?.alt);
const visible = e => { const r = e.getBoundingClientRect(); return r.width > 0 && r.height > 0 && e.checkVisibility({ visibilityProperty: true }) };
/** A styled checkbox is often hidden behind its label. */
const shown = e => visible(e) || (e.labels?.[0] && visible(e.labels[0]));
/** Text of the row or card around an element, `up` levels above it. */
const rowOf = (e, up) => { for (; up > 0 && e; up--) e = e.parentElement; return clean(e?.innerText, 300) };
const valueOf = e => (e.isContentEditable ? e.innerText : e.value).replace(/\s+/g, ' ').trim();
const SECRET = /pass(?!enger|port|ive|age)|pwd|otp(?![a-z])|one.?time|pin(?![a-z])|pin.?code|cvv|cvc|csc|card.?(num|no)|(security|verification|auth\w*|sms|login).?code|\bcc-|2fa|mfa/i;
/** Passwords, card details and codes, as far as the field says so. */
const looksSecret = e => e.type === 'password' || SECRET.test([e.autocomplete, e.name, e.id, e.getAttribute('placeholder'), nameOf(e)].join(' '));
// A hint, not a guarantee.
const RISKY = /\b(buy|pay|order|purchase|checkout|check out|send|submit|post|publish|share|delete|remove|erase|transfer|confirm|cancel|unsubscribe|approve|sign)\b/i;
const submits = e => e.form?.method === 'post' && e.matches('button:not([type=button],[type=reset]),input[type=submit],input[type=image]');
/** A click on it may buy, send or delete something. */
const looksRisky = e => !isField(e) && (RISKY.test(nameOf(e)) || !!submits(e));
const CAPTCHA = /\/recaptcha\/(api2|enterprise)\/|\/\/([\w-]+\.)*(hcaptcha\.com|challenges\.cloudflare\.com|arkoselabs\.com|funcaptcha\.com|geetest\.com)\//;
/** 'open' while a CAPTCHA waits for a person, 'solved' after that. Skiff never answers one itself. */
const captcha = () => {
  const big = e => { const r = e?.getBoundingClientRect(); return !!r && r.width >= 200 && r.height >= 50 && visible(e) };
  const ANSWER = '[name=g-recaptcha-response],[name=h-captcha-response],[name=cf-turnstile-response]';
  const answers = [...document.querySelectorAll(ANSWER)];
  // Each one has its own answer, next to it. A page can have several.
  const answered = f => {
    let box = f.parentElement;
    while (box && !box.querySelector(ANSWER)) box = box.parentElement;
    return !!box && [...box.querySelectorAll(ANSWER)].every(e => e.value);
  };
  const open = [...document.querySelectorAll('iframe')].some(f => CAPTCHA.test(f.src) && !/size=invisible/.test(f.src) && big(f) && !answered(f))
    || answers.some(e => e.name === 'cf-turnstile-response' && !e.value && big(e.parentElement));
  return open ? 'open' : answers.some(e => e.value) ? 'solved' : '';
};
