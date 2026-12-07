/* Generates tray icons (32x32 PNG) and app.ico (256 PNG-in-ICO) for basalt-monitor.
   Zero dependencies: PNG via zlib, CRC32 by hand. */
const fs = require('fs');
const path = require('path');
const zlib = require('zlib');

/* ---- png encoder ---- */
let table = null;
function crc32(buf) {
  if (!table) {
    table = new Uint32Array(256);
    for (let n = 0; n < 256; n++) {
      let c = n;
      for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
      table[n] = c >>> 0;
    }
  }
  let crc = 0xffffffff;
  for (const b of buf) crc = table[(crc ^ b) & 0xff] ^ (crc >>> 8);
  return (crc ^ 0xffffffff) >>> 0;
}
function chunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const td = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(td), 0);
  return Buffer.concat([len, td, crc]);
}
function png(width, height, rgba) {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;   // bit depth
  ihdr[9] = 6;   // color type RGBA
  const raw = Buffer.alloc((width * 4 + 1) * height);
  for (let y = 0; y < height; y++) {
    raw[y * (width * 4 + 1)] = 0; // filter none
    rgba.copy(raw, y * (width * 4 + 1) + 1, y * width * 4, (y + 1) * width * 4);
  }
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', ihdr),
    chunk('IDAT', zlib.deflateSync(raw, { level: 9 })),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}
function icoFromPng(p) {
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0);
  header.writeUInt16LE(1, 2); // type: icon
  header.writeUInt16LE(1, 4); // count
  const entry = Buffer.alloc(16);
  entry[0] = 0; entry[1] = 0; entry[2] = 0; entry[3] = 0; // 256x256
  entry.writeUInt16LE(1, 4);  // planes
  entry.writeUInt16LE(32, 6); // bpp
  entry.writeUInt32LE(p.length, 8);
  entry.writeUInt32LE(22, 12); // data offset
  return Buffer.concat([header, entry, p]);
}

/* ---- drawing ---- */
const hexToRgb = h => [parseInt(h.slice(1, 3), 16), parseInt(h.slice(3, 5), 16), parseInt(h.slice(5, 7), 16)];
function hexVerts(cx, cy, r) {
  const v = [];
  for (let i = 0; i < 6; i++) {
    const a = Math.PI / 180 * (60 * i);
    v.push([cx + r * Math.cos(a), cy + r * Math.sin(a)]);
  }
  return v;
}
function inPoly(x, y, v) {
  let inside = false;
  for (let i = 0, j = v.length - 1; i < v.length; j = i++) {
    const [xi, yi] = v[i], [xj, yj] = v[j];
    if ((yi > y) !== (yj > y) && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi) inside = !inside;
  }
  return inside;
}
function draw(size, dotHex, ss) {
  const s = size / 32;
  const hexes = [
    { v: hexVerts(16 * s, 8.5 * s, 6.2 * s), c: hexToRgb('#ffab2e') },
    { v: hexVerts(9.8 * s, 21.5 * s, 5.6 * s), c: hexToRgb('#ff7d1f') },
    { v: hexVerts(22.2 * s, 21.5 * s, 5.6 * s), c: hexToRgb('#98938a') },
  ];
  const dot = hexToRgb(dotHex);
  const dcx = 26.3 * s, dcy = 26.3 * s, dr = 4.2 * s, dring = 5.5 * s;
  const px = Buffer.alloc(size * size * 4);
  const inv = 1 / (ss * ss);
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      let r = 0, g = 0, b = 0, a = 0;
      for (let sy = 0; sy < ss; sy++) {
        for (let sx = 0; sx < ss; sx++) {
          const fx = x + (sx + .5) / ss, fy = y + (sy + .5) / ss;
          let cr = 0, cg = 0, cb = 0, hit = false;
          for (const h of hexes) {
            if (inPoly(fx, fy, h.v)) { [cr, cg, cb] = h.c; hit = true; break; }
          }
          const dd = Math.hypot(fx - dcx, fy - dcy);
          if (dd <= dring) { // dark ring + dot on top
            if (dd <= dr) { [cr, cg, cb] = dot; } else { [cr, cg, cb] = [13, 13, 15]; }
            hit = true;
          }
          if (hit) { r += cr; g += cg; b += cb; a += 255; }
        }
      }
      const o = (y * size + x) * 4;
      px[o] = Math.round(r * inv);
      px[o + 1] = Math.round(g * inv);
      px[o + 2] = Math.round(b * inv);
      px[o + 3] = Math.round(a * inv);
    }
  }
  return px;
}

const outDir = path.join(__dirname, '..', 'icons');
fs.mkdirSync(outDir, { recursive: true });
fs.writeFileSync(path.join(outDir, 'icon_ok.png'), png(32, 32, draw(32, '#79d465', 3)));
fs.writeFileSync(path.join(outDir, 'icon_warn.png'), png(32, 32, draw(32, '#ffb020', 3)));
fs.writeFileSync(path.join(outDir, 'icon_bad.png'), png(32, 32, draw(32, '#ff5340', 3)));
fs.writeFileSync(path.join(outDir, 'app.ico'), icoFromPng(png(256, 256, draw(256, '#ffab2e', 2))));
// tauri-build embeds icons/icon.ico as the exe icon
fs.writeFileSync(path.join(outDir, 'icon.ico'), icoFromPng(png(256, 256, draw(256, '#ffab2e', 2))));
console.log('icons written to', outDir);
