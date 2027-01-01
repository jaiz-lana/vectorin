// Reads the flattened composite stored in 8-bit RGB, grayscale and CMYK Photoshop files.
export function readPSD(buffer) {
  const d = new DataView(buffer), u8 = new Uint8Array(buffer);
  if (d.getUint32(0) !== 0x38425053 || d.getUint16(4) !== 1) throw new Error('PSD');
  const ch = d.getUint16(12), h = d.getUint32(14), w = d.getUint32(18), depth = d.getUint16(22), mode = d.getUint16(24);
  const base = { 1: 1, 3: 3, 4: 4 }[mode];
  if (depth !== 8 || !base || ch < base || w * h > 3e8) throw new Error('PSD: only 8-bit RGB, grayscale and CMYK');
  let p = 26;
  for (let i = 0; i < 2; i++) p += 4 + d.getUint32(p);
  const layerStart = p + 4, layerBytes = d.getUint32(p);
  // A negative layer count marks the first extra channel as transparency.
  const alpha = ch > base && layerBytes > 6 && d.getInt16(layerStart + 4) < 0;
  p = layerStart + layerBytes;
  const packed = d.getUint16(p), N = w * h, planes = [];
  p += 2;
  if (packed > 1) throw new Error('PSD: unsupported compression');
  let rows = p;
  if (packed) p += ch * h * 2;
  for (let c = 0; c < base + (alpha ? 1 : 0); c++) {
    const out = new Uint8Array(N);
    if (!packed) { out.set(u8.subarray(p, p + N)); p += N; }
    else for (let y = 0; y < h; y++, rows += 2) {
      const end = p + d.getUint16(rows);
      let o = y * w;
      while (p < end) {
        const n = d.getInt8(p++);
        if (n >= 0) { out.set(u8.subarray(p, p + n + 1), o); p += n + 1; o += n + 1; }
        else if (n > -128) { out.fill(u8[p++], o, o + 1 - n); o += 1 - n; }
      }
    }
    planes.push(out);
  }
  const px = new Uint8ClampedArray(N * 4);
  for (let i = 0; i < N; i++) {
    if (mode === 4) for (let k = 0; k < 3; k++) px[i * 4 + k] = (planes[k][i] * planes[3][i]) / 255; // stored inverted
    else for (let k = 0; k < 3; k++) px[i * 4 + k] = planes[mode === 1 ? 0 : k][i];
    px[i * 4 + 3] = alpha ? planes[base][i] : 255;
  }
  return new ImageData(px, w, h);
}
