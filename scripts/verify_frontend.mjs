// Automated verification for Vectorin frontend:
// 1. 5-language i18n parity in wwwroot/text.js
// 2. Vector export writers (SVG, PDF, EPS, DXF splines & lines, EMF) + external pdftoppm/gs validation
// 3. Static verification of sanitizeSVG hardening rules in wwwroot/svg_parse.js
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { toDXF, toEMF, toEPS, toPDF, toSVG } from '../wwwroot/export.js';
import { LANGS, TEXT } from '../wwwroot/text.js';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(__dirname, '..');

// 1. Verify 5-language i18n parity
assert.equal(LANGS.length, 5, 'Expected 5 languages');
const keys = Object.keys(TEXT);
assert.ok(keys.length >= 290, `Expected >= 290 i18n keys, found ${keys.length}`);
for (const k of keys) {
  const row = TEXT[k];
  assert.ok(Array.isArray(row) && row.length === 5, `Key "${k}" must have exactly 5 translations`);
  for (let i = 0; i < 5; i++) {
    assert.ok(typeof row[i] === 'string' && row[i].trim().length > 0, `Key "${k}" lang index ${i} is empty`);
  }
}
console.log(`OK i18n parity: ${keys.length} keys × 5 languages`);

// 2. Build a representative multi-shape drawing with curves, hole, stroke & opacity
const sampleVec = {
  w: 200,
  h: 200,
  objects: [
    {
      color: [232, 184, 128],
      line: [36, 24, 10],
      width: 2,
      opacity: 1,
      traced: true,
      loops: [
        // Outer rounded square with a cubic curve
        {
          start: [20, 20],
          segs: [
            [180, 20],
            [190, 20, 190, 180, 180, 180],
            [20, 180],
            [10, 180, 10, 20, 20, 20],
          ],
        },
        // Inner cutout hole
        {
          start: [70, 70],
          segs: [[70, 130], [130, 130], [130, 70], [70, 70]],
        },
      ],
    },
    {
      color: [45, 95, 160],
      line: null,
      width: 0,
      opacity: 0.7,
      traced: false,
      loops: [
        {
          start: [100, 40],
          segs: [[140, 120], [60, 120], [100, 40]],
        },
      ],
    },
  ],
};

const opts = { mode: 'stacked', stroke: 0.3, dxf: 'splines', dxfDetail: 8 };
const svg = toSVG(sampleVec, opts);
assert.ok(svg.startsWith('<svg') && svg.includes('</svg>'));
assert.ok(svg.includes('fill-rule="evenodd"'));
console.log(`OK export SVG (${svg.length} bytes)`);

const pdf = toPDF(sampleVec, opts);
assert.ok(pdf.startsWith('%PDF-1.4') && pdf.includes('%%EOF'));
console.log(`OK export PDF (${pdf.length} bytes)`);

const eps = toEPS(sampleVec, opts);
assert.ok(eps.startsWith('%!PS-Adobe-3.0 EPSF-3.0') && eps.includes('%%EOF'));
console.log(`OK export EPS (${eps.length} bytes)`);

const dxfSplines = toDXF(sampleVec, { ...opts, dxf: 'splines' });
assert.ok(dxfSplines.includes('SPLINE') && dxfSplines.includes('EOF'));
const dxfLines = toDXF(sampleVec, { ...opts, dxf: 'lines' });
assert.ok(dxfLines.includes('POLYLINE') && dxfLines.includes('EOF'));
console.log(`OK export DXF (splines=${dxfSplines.length}B, lines=${dxfLines.length}B)`);

const emf = toEMF(sampleVec, opts);
assert.ok(emf instanceof Uint8Array && emf.length > 88);
console.log(`OK export EMF (${emf.length} bytes)`);

// Validate PDF via pdftoppm and EPS via gs if installed
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'vectorin-verify-'));
try {
  const pdfPath = path.join(tmp, 'sample.pdf');
  const epsPath = path.join(tmp, 'sample.eps');
  fs.writeFileSync(pdfPath, pdf);
  fs.writeFileSync(epsPath, eps);

  try {
    execFileSync('pdftoppm', ['-png', '-singlefile', pdfPath, path.join(tmp, 'out')], { stdio: 'pipe' });
    assert.ok(fs.existsSync(path.join(tmp, 'out.png')), 'pdftoppm did not produce PNG');
    console.log('OK pdftoppm rendered PDF cleanly');
  } catch (e) {
    if (e.code === 'ENOENT') console.log('SKIP pdftoppm not installed');
    else throw e;
  }

  try {
    execFileSync('gs', ['-dBATCH', '-dNOPAUSE', '-dSAFER', '-sDEVICE=nullpage', epsPath], { stdio: 'pipe' });
    console.log('OK Ghostscript validated EPS cleanly');
  } catch (e) {
    if (e.code === 'ENOENT') console.log('SKIP gs not installed');
    else throw e;
  }
} finally {
  fs.rmSync(tmp, { recursive: true, force: true });
}

// 3. Static hardening check for sanitizeSVG & ai.js preview
const svgParseSrc = fs.readFileSync(path.join(root, 'wwwroot/svg_parse.js'), 'utf8');
assert.ok(svgParseSrc.includes('export function sanitizeSVG'), 'sanitizeSVG export missing');
for (const tag of ['script', 'foreignobject', 'iframe', 'image']) {
  assert.ok(svgParseSrc.includes(`'${tag}'`), `sanitizeSVG missing blocked tag: ${tag}`);
}
assert.ok(svgParseSrc.includes("startsWith('on')"), 'sanitizeSVG must strip on* handlers');
assert.ok(svgParseSrc.includes("startsWith('javascript:')"), 'sanitizeSVG must block javascript: URLs');

const aiSrc = fs.readFileSync(path.join(root, 'wwwroot/ai.js'), 'utf8');
assert.ok(aiSrc.includes('sanitizeSVG'), 'ai.js must import/use sanitizeSVG');
assert.ok(!aiSrc.includes('html: lastResult.svg'), 'ai.js must not inject raw AI SVG via innerHTML');
assert.ok(aiSrc.includes('aiVisionConfirm'), 'ai.js must confirm before sending raster preview to external provider');
console.log('OK sanitizeSVG & AI preview hardening verified');

console.log('ALL FRONTEND CHECKS PASSED');
