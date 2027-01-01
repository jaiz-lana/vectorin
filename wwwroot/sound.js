// Soft sounds made by the program itself, so there are no sound files.
import { store } from './ui.js';

// [note in Hz, start in seconds, length in seconds, loudness, note it slides to]
const SOUNDS = {
  tap: [[880, 0, 0.07, 0.07, 620]],
  done: [[523.25, 0, 0.7, 0.07], [659.25, 0.09, 0.7, 0.07], [783.99, 0.18, 0.8, 0.07], [1046.5, 0.29, 1.3, 0.08], [2093, 0.29, 0.8, 0.012]], // C E G C, with a little shine on the last one
};
export function notes(ctx, name) {
  for (const [hz, at, long, loud, to] of SOUNDS[name]) {
    const t = ctx.currentTime + at, o = ctx.createOscillator(), g = ctx.createGain();
    o.frequency.setValueAtTime(hz, t);
    if (to) o.frequency.exponentialRampToValueAtTime(to, t + long);
    g.gain.setValueAtTime(0, t);
    g.gain.linearRampToValueAtTime(loud, t + 0.006); // a short rise and a long fall, so nothing clicks
    g.gain.exponentialRampToValueAtTime(0.0001, t + long);
    o.connect(g).connect(ctx.destination);
    o.start(t); o.stop(t + long);
  }
}

export let sounds = store.get('sounds', true);
export const setSounds = (v) => { sounds = v; store.set('sounds', v); };
let ctx;
export function play(name) {
  if (!sounds) return;
  try { ctx ||= new AudioContext(); ctx.resume(); notes(ctx, name); } catch (e) { console.warn(e); } // no sound device
}
addEventListener('click', (e) => { if (e.target.closest?.('button, input[type=checkbox]')) play('tap'); }, true);
