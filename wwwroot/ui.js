// Small building blocks of the interface: 5-language i18n, elements, icons, menus and windows.
import { LANGS, LANG_INDEX, TEXT } from './text.js';

export const $ = (id) => document.getElementById(id);
export const store = {
  get(k, d) { try { return JSON.parse(localStorage.getItem(k)) ?? d; } catch { return d; } },
  set(k, v) { localStorage.setItem(k, JSON.stringify(v)); },
};
const initialLang = store.get('lang', 'id');
export let lang = LANG_INDEX[initialLang] !== undefined ? initialLang : 'id';
export const setLang = (v) => { lang = LANG_INDEX[v] !== undefined ? v : 'id'; store.set('lang', lang); };
export const langMeta = () => LANGS.find((l) => l.code === lang) || LANGS[0];
export const t = (k) => {
  const row = TEXT[k];
  if (!row) return k;
  return row[LANG_INDEX[lang] ?? 0] ?? row[1] ?? row[0];
};
export { LANGS };

export function h(tag, props = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (v === undefined || v === false) continue;
    if (k.startsWith('on')) e[k] = v; else if (k === 'html') e.innerHTML = v; else if (k === 'value') e.value = v; else e.setAttribute(k, v === true ? '' : v);
  }
  e.append(...kids.filter((k) => k !== null && k !== undefined));
  return e;
}

const ICONS = {
  select: '<path d="M6 3.500 18.500 12l-5.800 1.200L9.500 19z"/>',
  hand: '<path d="M8 12V6.500a1.500 1.500 0 0 1 3 0V11m0-5.500v-1a1.500 1.500 0 0 1 3 0V11m0-4.500a1.500 1.500 0 0 1 3 0V12m0-3a1.500 1.500 0 0 1 3 0v5a7 7 0 0 1-7 7c-2.800 0-4.300-1.100-5.700-3.200L4.600 14a1.500 1.500 0 0 1 2.500-1.700L8 13.500"/>',
  pen: '<path d="m4 20 1.200-4.800L16 4.400a1.900 1.900 0 0 1 2.700 0l.9.9a1.900 1.900 0 0 1 0 2.700L8.800 18.800z"/><path d="m14 6.500 3.500 3.500"/>',
  shape: '<path d="M4 8.500h6V4h10v16H4z"/>',
  text: '<path d="M5 7V4.500h14V7M12 4.500v15M9 19.500h6"/>',
  node: '<path d="M6 17C6 10 10 6 17 6"/><rect x="3.500" y="16" width="5" height="5" rx="1"/><rect x="15.500" y="3.500" width="5" height="5" rx="1"/><path d="M4 8h5M6.500 5.500v5"/>',
  union: '<path d="M4 4h11v5h5v11H9v-5H4z"/>',
  subtract: '<path d="M4 4h11v5H9v6H4z"/><path d="M15 9h5v11H9v-5" stroke-dasharray="2 2.500"/>',
  intersect: '<path d="M9 9h6v6H9z" fill="currentColor"/><path d="M9 15H4V4h11v5M15 9h5v11H9v-5" stroke-dasharray="2 2.500"/>',
  exclude: '<path d="M4 4h11v5H9v6H4zM20 20H9v-5h6V9h5z"/>',
  undo: '<path d="M8.500 4.500 4 9l4.500 4.500M4 9h10a5.500 5.500 0 0 1 0 11h-3"/>',
  redo: '<path d="M15.500 4.500 20 9l-4.500 4.500M20 9H10a5.500 5.500 0 0 0 0 11h3"/>',
  down: '<path d="m7 10 5 5 5-5"/>',
  compare: '<path d="M12 3v18M9 5H4v14h5M15 5h5v14h-5" /><path d="m8 10-2 2 2 2M16 10l2 2-2 2"/>',
  full: '<path d="M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5"/>',
  home: '<path d="M4 11.500 12 4l8 7.500V20h-5.500v-5.500h-5V20H4z"/>',
  open: '<path d="M3.500 19V5.500h6l2 2.500h7v3M3.500 19l3-8h14.500l-3 8z"/>',
  save: '<path d="M5 3.500h9.500L19 8v12.500H5z"/><path d="M14 3.500V8.500h5M8.500 12.500h7M8.500 16h7"/>',
  export: '<path d="M12 15V4M8 7.500 12 3.500l4 4M4 14v6h16v-6"/>',
  batch: '<path d="M8 8h12v12H8z"/><path d="M16 8V4H4v12h4"/>',
  ai: '<path d="M12 3l1.9 5.3L19.2 10l-5.3 1.9L12 17.2l-1.9-5.3L4.8 10l5.3-1.7z"/><path d="M19 15l.8 2.2L22 18l-2.2.8L19 21l-.8-2.2L16 18l2.2-.8z"/>',
  settings: '<circle cx="12" cy="12" r="3"/><path d="M10.300 3.500h3.400l.5 2.500 1.700 1 2.400-.9 1.700 3-1.900 1.600v2l1.900 1.600-1.700 3-2.400-.9-1.700 1-.5 2.500h-3.400l-.5-2.500-1.700-1-2.400.9-1.700-3 1.900-1.600v-2L4 9.100l1.700-3 2.400.9 1.700-1z"/>',
  about: '<circle cx="12" cy="12" r="8.500"/><path d="M12 11v5.500M12 7.500v.1"/>',
  sun: '<circle cx="12" cy="12" r="3.800"/><path d="M12 3v2M12 19v2M3 12h2M19 12h2M5.600 5.600 7 7M17 17l1.400 1.400M18.400 5.600 17 7M7 17l-1.400 1.400"/>',
  moon: '<path d="M19.500 14.500A8 8 0 0 1 9.500 4.500a8 8 0 1 0 10 10z"/>',
  trace: '<path d="M4 17h3v-3h3v-3h3V8h3V5h4"/><path d="M5 21C13 21 21 15 21 9"/>',
  transform: '<path d="M4 8V4h4M16 4h4v4M20 16v4h-4M8 20H4v-4"/><rect x="8.500" y="8.500" width="7" height="7"/>',
  look: '<path d="M12 3.500a8.500 8.500 0 1 0 0 17c1.500 0 2-1 1.700-2-.5-1.500.3-2.800 2-2.800h1.800c1.900 0 3-1.300 3-3.200 0-5-3.800-9-8.500-9z"/><path d="M8 12v.1M10 8v.1M14.500 8v.1"/>',
  layers: '<path d="m12 3.500 9 4.500-9 4.500L3 8zM3 12l9 4.500 9-4.500M3 16l9 4.500 9-4.500"/>',
  link: '<path d="m9.500 14.500 5-5M11 7l2-2a4 4 0 0 1 5.700 5.700l-2.200 2.100M13 17l-2 2a4 4 0 0 1-5.700-5.700l2.200-2.100"/>',
  turn: '<path d="M19 8.500A8 8 0 1 0 20 13M19.500 4v5h-5"/>',
  left: '<path d="M5 8.500A8 8 0 1 1 4 13M4.500 4v5h5"/>',
  flipX: '<path d="M12 3v18M9 7v10H3.500zM15 7v10h5.500z"/>',
  flipY: '<path d="M3 12h18M7 9h10V3.500zM7 15h10v5.500z"/>',
  center: '<circle cx="12" cy="12" r="4"/><path d="M12 3v5M12 16v5M3 12h5M16 12h5"/>',
  front: '<path d="M12 20V9M7.500 13 12 8.500l4.500 4.500M5 4h14"/>',
  up: '<path d="M12 19V6M7 11l5-5 5 5"/>',
  lower: '<path d="M12 5v13M7 13l5 5 5-5"/>',
  back: '<path d="M12 4v11M7.500 11l4.500 4.500 4.500-4.500M5 20h14"/>',
  copy: '<path d="M8 8h12v12H8z"/><path d="M16 8V4H4v12h4"/>',
  trash: '<path d="M4.500 6.500h15M9 6.500V4h6v2.500M6.500 6.500l1 13.500h9l1-13.500M10 10.500v6M14 10.500v6"/>',
  eye: '<path d="M2.500 12C5 7.500 8.300 5.500 12 5.500s7 2 9.500 6.500c-2.500 4.500-5.800 6.500-9.500 6.500s-7-2-9.500-6.500z"/><circle cx="12" cy="12" r="2.800"/>',
  hidden: '<path d="M4 4l16 16M9.500 6A9 9 0 0 1 12 5.500c3.700 0 7 2 9.500 6.500a15 15 0 0 1-3 3.700M6 7.800A15 15 0 0 0 2.500 12c2.500 4.500 5.800 6.500 9.500 6.500 1.400 0 2.700-.3 4-.9"/>',
  lock: '<rect x="5" y="10.500" width="14" height="10" rx="2"/><path d="M8 10.500V8a4 4 0 0 1 8 0v2.500"/>',
  unlock: '<rect x="5" y="10.500" width="14" height="10" rx="2"/><path d="M8 10.500V8a4 4 0 0 1 7.700-1.500"/>',
  none: '<path d="M5 19 19 5" stroke="#ff5a4d"/><rect x="4" y="4" width="16" height="16" rx="3"/>',
  same: '<circle cx="7.500" cy="7.500" r="4" fill="currentColor"/><circle cx="16.500" cy="16.500" r="4" fill="currentColor"/><path d="M14 6h6M17 3v6M4 17h6"/>',
  grid: '<rect x="4" y="4" width="16" height="16" rx="1.500"/><path d="M12 4v16M4 12h16"/>',
  paste: '<path d="M8.500 5H5.500v15.500h13V5h-3"/><rect x="8.500" y="3" width="7" height="4" rx="1"/>',
  rect: '<rect x="4" y="6" width="16" height="12"/>', ellipse: '<ellipse cx="12" cy="12" rx="8.500" ry="7"/>',
  triangle: '<path d="M12 4.500 20.500 19h-17z"/>', star: '<path d="m12 3.500 2.600 5.700 6.200.7-4.600 4.200 1.300 6.100-5.500-3.100-5.500 3.100 1.300-6.100L3.200 9.900l6.200-.7z"/>',
  check: '<path d="m5 12.500 4.500 4.500L19 7.500"/>', fit: '<path d="M4 9V4h16v16H4v-5"/><path d="M4 20 11 13M6.500 13H11v4.500"/>', plus: '<path d="M12 5v14M5 12h14"/>', minus: '<path d="M5 12h14"/>',
  close: '<path d="M6 6l12 12M18 6 6 18"/>',
  keyboard: '<rect x="3" y="6" width="18" height="12" rx="2"/><path d="M7 10h.01M10.5 10h.01M14 10h.01M17 10h.01M8 14h8"/>',
  refresh: '<path d="M20 12a8 8 0 1 1-2.3-5.6L20 9M20 4v5h-5"/>',
};
export const icon = (name) => h('span', { class: 'i', 'aria-hidden': 'true', html: `<svg viewBox="0 0 24 24">${ICONS[name] || ''}</svg>` });

export const button = (key, label, onclick, extra = {}) => h('button', { type: 'button', 'data-k': key, onclick, ...extra }, ...[label].flat());
export const iconButton = (key, name, tip, onclick, extra = {}) => button(key, icon(name), onclick, { class: 'ib', title: t(tip), 'aria-label': t(tip), ...extra });
export const seg = (key, options, value, pick) => h('div', { class: 'seg', role: 'group' },
  ...options.map(([v, label]) => button(`${key}:${v}`, t(label), () => pick(v), { 'aria-pressed': String(v === value) })));
export const check = (label, value, set, key = label) => h('label', { class: 'check' }, h('input', { type: 'checkbox', 'data-k': key, checked: value, onchange: (e) => set(e.target.checked) }), t(label));
export const select = (label, options, value, set, off) => h('label', { class: 'field' }, t(label), h('select', { 'data-k': label, disabled: off, onchange: (e) => set(e.target.value) },
  ...options.map(([v, s]) => h('option', { value: v, selected: String(v) === String(value) }, s))));
export const section = (title, ...kids) => h('section', {}, h('h3', {}, t(title)), ...kids);

/* ---------- menus ---------- */

let owner = null, closed = { by: null, at: 0 };
const list = $('menu');
list.addEventListener('beforetoggle', (e) => { if (e.newState === 'closed') { closed = { by: owner, at: performance.now() }; owner?.setAttribute?.('aria-expanded', 'false'); } });
list.onkeydown = (e) => {
  if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
  const all = [...list.querySelectorAll('button:enabled')], i = all.indexOf(document.activeElement), n = e.key === 'ArrowDown' ? i + 1 : i < 0 ? -1 : i - 1;
  e.preventDefault(); e.stopPropagation(); all.at(n % all.length)?.focus();
};
export function menu(at, items) {
  if (closed.by === at && performance.now() - closed.at < 250) return;
  owner = at;
  list.replaceChildren(...items.map((m) => m === '-' ? h('hr') : button(m.key, [icon(m.on ? 'check' : m.icon), h('span', {}, m.label), m.hint ? h('kbd', { dir: 'ltr' }, m.hint) : ''],
    () => { list.hidePopover(); m.run(); }, { role: m.on === undefined ? 'menuitem' : 'menuitemradio', 'aria-checked': m.on === undefined ? undefined : String(m.on), disabled: m.off })));
  list.showPopover();
  const b = at.getBoundingClientRect?.() || { left: at.x, bottom: at.y }, k = +document.documentElement.style.getPropertyValue('--ui') || 1;
  list.style.left = Math.max(6, Math.min(b.left, innerWidth - list.offsetWidth * k - 6)) / k + 'px';
  list.style.top = Math.max(6, Math.min(b.bottom + 6, innerHeight - list.offsetHeight * k - 6)) / k + 'px';
  at.setAttribute?.('aria-expanded', 'true');
  list.focus();
}

/* ---------- windows ---------- */

const isMac = /mac/i.test(navigator.userAgentData?.platform || navigator.platform || navigator.userAgent);
document.documentElement.dataset.os = isMac ? 'mac' : 'other';

document.querySelectorAll('dialog').forEach((d) => {
  const bar = d.querySelector('.bar-title');
  if (bar) {
    const closeBtn = h('button', {
      type: 'button',
      class: 'ib win-close',
      'data-tip': 'close',
      title: t('close'),
      'aria-label': t('close'),
      onclick: () => d.close(),
    }, icon('close'));
    if (isMac) bar.prepend(closeBtn);
    else bar.append(closeBtn);
  }
  // Cross-browser light-dismiss fallback for `closedby="any"` (Firefox / Safari)
  if (d.getAttribute('closedby') === 'any') {
    d.addEventListener('click', (e) => {
      if (e.target === d) d.close();
    });
  }
});
export const ask = (text, yes) => new Promise((ok) => {
  const d = $('ask');
  $('askText').textContent = text; $('askYes').textContent = yes; d.returnValue = '';
  d.onclose = () => ok(d.returnValue === 'yes');
  d.showModal();
});
