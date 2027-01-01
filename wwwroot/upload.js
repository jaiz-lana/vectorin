// The start screen's drop zone and its file row, adapted from "Smooth Upload Dropzone" (https://transitions.dev/studio.html?id=cUy8TSmfW8b).
// The row follows the real work on the picture, and its small picture sharpens with it.
import { $, h, t } from './ui.js';

const ms = (name) => parseFloat(getComputedStyle($('empty')).getPropertyValue(name));
const calm = matchMedia('(prefers-reduced-motion: reduce)');
const fileSize = (b) => (b < 1024 ? b + ' B' : b < 1048576 ? (b / 1024).toFixed(0) + ' KB' : (b / 1048576).toFixed(1) + ' MB');
const short = (n) => (n.length > 26 ? n.slice(0, 16) + '…' + n.slice(-8) : n);
const CHECK = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M5.250 12.703 9.404 17.370 18.750 6.870"/></svg>'; // Heroicons, Copyright (c) Tailwind Labs, Inc. MIT License

export function receive(file) {
  let part = 0, words = '', swap = 0, timer = 0, picture = null;
  const thumb = h('canvas', { width: 1, height: 1 }), status = h('span', { class: 'up-status' }), pct = h('span', { class: 'up-pct' }, '0%'), fill = h('span', { class: 'up-fill' });
  const li = h('li', { class: 'up-row' }, h('span', { class: 'up-thumb' }, thumb),
    h('div', { class: 'up-info' }, h('span', { class: 'up-name', title: file.name, dir: 'auto' }, short(file.name)), h('span', { class: 'up-meta' }, status, h('span', {}, '·'), h('bdi', {}, fileSize(file.size)))),
    h('div', { class: 'up-end' }, pct, h('span', { class: 'up-check', 'aria-hidden': 'true', html: CHECK })), h('div', { class: 'up-bar' }, fill));
  const receiving = (on) => { $('empty').classList.toggle('receiving', on); $('btnPaste').hidden = on; $('btnStop').hidden = !on; };
  const look = () => {
    const n = calm.matches || part === 1 ? 64 : 4 << Math.floor(part * 4);
    if (!picture || thumb.width === n) return;
    const s = Math.min(picture.width, picture.height), g = Object.assign(thumb, { width: n, height: n }).getContext('2d');
    g.imageSmoothingQuality = 'high';
    g.drawImage(picture, (picture.width - s) / 2, (picture.height - s) / 2, s, s, 0, 0, n, n);
  };
  const say = (text) => {
    if (text === words) return;
    words = text;
    if (!status.textContent) { status.textContent = text; return; }
    if (swap) return; // the running change shows the newest words
    status.classList.add('is-exit');
    swap = setTimeout(() => { swap = 0; status.textContent = words; status.className = 'up-status is-enter-start'; void status.offsetHeight; status.classList.remove('is-enter-start'); }, ms('--text-swap-dur'));
  };
  $('upList').replaceChildren(li);
  receiving(true);
  void li.offsetHeight;
  li.classList.add('is-open');

  const row = {
    done: false,
    show(canvas) { picture = canvas; look(); },
    step(text, to) { part = Math.max(part, to); say(text); pct.textContent = Math.floor(part * 100) + '%'; fill.style.transform = `scaleX(${part})`; look(); },
    remove() { clearTimeout(swap); clearTimeout(timer); if (li.isConnected) { li.remove(); receiving(false); } },
    finish(then) {
      row.done = true; row.step(t('upDone'), 1);
      li.classList.add('is-done'); $('btnStop').hidden = true;
      timer = setTimeout(() => {
        li.style.height = li.offsetHeight + 'px'; void li.offsetHeight;
        li.classList.add('is-leaving');
        timer = setTimeout(() => { row.remove(); then(); }, ms('--leave-dur') + 30);
      }, ms('--leave-hold') + 500); // the check is drawn during the first half second
    },
  };
  return row;
}

let errorTimer;
export function refuse(text) {
  const box = $('btnOpen2'), shake = 2 * (ms('--shake-dur-a') + ms('--shake-dur-b'));
  $('upError').textContent = text;
  $('empty').classList.add('is-error');
  box.classList.remove('is-shaking'); void box.offsetWidth; box.classList.add('is-shaking');
  clearTimeout(errorTimer);
  errorTimer = setTimeout(() => { $('empty').classList.remove('is-error'); box.classList.remove('is-shaking'); }, shake + ms('--revert-hold'));
}
