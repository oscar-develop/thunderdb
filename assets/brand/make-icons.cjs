// Generates the app icons from the original logo.
// Usage: node make-icons.cjs <path to a node_modules/sharp>
// Crops the black frame and makes the corners transparent.
const fs = require('fs');
const path = require('path');
const sharp = require(path.resolve(process.argv[2]));
const dir = __dirname;

// Icon rectangle inside the original image (measured on the pixels).
const L = 82, T = 83, W = 1083, H = 1086;
// The corners are a superellipse, not an arc: exponent and radius fitted to the original.
const R = 320, N = 2.276;

function outline() {
  const corner = [];
  for (let i = 0; i <= 90; i++) {
    const a = (i / 90) * (Math.PI / 2);
    corner.push([R * Math.pow(Math.cos(a), 2 / N), R * Math.pow(Math.sin(a), 2 / N)]);
  }
  const p = [];
  for (const [x, y] of corner) p.push([W - R + x, R - y]);
  for (const [x, y] of [...corner].reverse()) p.push([R - x, R - y]);
  for (const [x, y] of corner) p.push([R - x, H - R + y]);
  for (const [x, y] of [...corner].reverse()) p.push([W - R + x, H - R + y]);
  return p.map((q) => q.map((v) => v.toFixed(2)).join(',')).join(' ');
}

function ico(images) {
  const head = Buffer.alloc(6 + 16 * images.length);
  head.writeUInt16LE(1, 2);
  head.writeUInt16LE(images.length, 4);
  let offset = head.length;
  images.forEach(({ size, png }, i) => {
    const o = 6 + 16 * i;
    head[o] = head[o + 1] = size === 256 ? 0 : size;
    head.writeUInt16LE(1, o + 4);
    head.writeUInt16LE(32, o + 6);
    head.writeUInt32LE(png.length, o + 8);
    head.writeUInt32LE(offset, o + 12);
    offset += png.length;
  });
  return Buffer.concat([head, ...images.map((i) => i.png)]);
}

function icns(images) {
  const chunks = images.map(({ type, png }) => {
    const h = Buffer.alloc(8);
    h.write(type, 0, 'latin1');
    h.writeUInt32BE(png.length + 8, 4);
    return Buffer.concat([h, png]);
  });
  const body = Buffer.concat(chunks);
  const h = Buffer.alloc(8);
  h.write('icns', 0, 'latin1');
  h.writeUInt32BE(body.length + 8, 4);
  return Buffer.concat([h, body]);
}

(async () => {
  const mask = Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg" width="${W}" height="${H}"><polygon fill="#fff" points="${outline()}"/></svg>`);
  const cut = await sharp(path.join(dir, 'logo-original.webp'))
    .extract({ left: L, top: T, width: W, height: H })
    .ensureAlpha()
    .composite([{ input: mask, blend: 'dest-in' }])
    .png().toBuffer();
  const png = (size) => sharp(cut).resize(size, size, { fit: 'fill', kernel: 'lanczos3' }).png({ compressionLevel: 9 }).toBuffer();
  fs.writeFileSync(path.join(dir, 'icon-1024.png'), await png(1024));
  fs.writeFileSync(path.join(dir, 'icon-256.png'), await png(256));
  const sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256];
  fs.writeFileSync(path.join(dir, 'icon.ico'), ico(await Promise.all(sizes.map(async (size) => ({ size, png: await png(size) })))));
  const mac = [['ic07', 128], ['ic08', 256], ['ic09', 512], ['ic10', 1024]];
  fs.writeFileSync(path.join(dir, 'icon.icns'), icns(await Promise.all(mac.map(async ([type, size]) => ({ type, png: await png(size) })))));
  // Preview on white to check the corners.
  if (process.argv[3]) await sharp(await png(512)).flatten({ background: '#fff' }).png().toFile(process.argv[3]);
})();
