// SPDX-License-Identifier: Apache-2.0 OR MIT
// The widths of the texts of a map (docs/spec/egmap.md § 3.4), read from the shipped fonts:
// a label that the builder of a map accepts does not cover another in the viewer.
//
//   node design/system/tools/widths.mjs           write the table, for the builder and for the viewer
//   node design/system/tools/widths.mjs --check   fail if one of the two is out of date
//
// Names are in Inter at the optical size of 12 px: those of nodes at --weight-regular, those of
// regions at --weight-semibold. Numbers, addresses and identifiers are in JetBrains Mono, whose
// characters all have one width. The table has the advance of each character that Inter has, the
// wider of the two weights, in thousandths of the font size, rounded up. Kerning is left out: a
// line with it is seldom wider.
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { brotliDecompressSync } from 'node:zlib';
import { fileURLToPath } from 'node:url';

const root = new URL('../', import.meta.url);
const tokens = readFileSync(new URL('tokens.css', root), 'utf8');
const WEIGHTS = ['regular', 'semibold'].map((name) => +new RegExp(`--weight-${name}:\\s*(\\d+)`).exec(tokens)[1]);
const OPTICAL = 12;

// The tables that a WOFF2 file holds (https://www.w3.org/TR/WOFF2/), by their tags.
const TAGS = ('cmap head hhea hmtx maxp name OS/2 post cvt  fpgm glyf loca prep CFF  VORG EBDT EBLC gasp hdmx kern ' +
  'LTSH PCLT VDMX vhea vmtx BASE GDEF GPOS GSUB EBSC JSTF MATH CBDT CBLC COLR CPAL SVG  sbix acnt avar bdat bloc ' +
  'bsln cvar fdsc feat fmtx fvar gvar hsty just lcar mort morx opbd prop trak Zapf Silf Glat Gloc Feat Sill')
  .match(/.{4}(?= |$)/g);

function open(name) {
  const file = readFileSync(new URL(`fonts/${name}`, root));
  if (file.toString('latin1', 0, 4) !== 'wOF2') throw new Error(`${name} is not a WOFF2 file`);
  let at = 48;
  const base128 = () => {
    let value = 0, byte;
    do { byte = file[at++]; value = value * 128 + (byte & 127); } while (byte & 128);
    return value;
  };
  const entries = [];
  for (let i = 0; i < file.readUInt16BE(12); i++) {
    const flags = file[at++];
    const tag = (flags & 63) === 63 ? file.toString('latin1', at, at += 4) : TAGS[flags & 63];
    const length = base128();
    // glyf and loca are transformed at version 0, every other table at another one.
    const transformed = (tag === 'glyf' || tag === 'loca') === (flags >> 6 === 0);
    entries.push({ tag, transformed, length: transformed ? base128() : length });
  }
  const data = brotliDecompressSync(file.subarray(at, at + file.readUInt32BE(20)));
  const tables = {};
  let start = 0;
  for (const { tag, transformed, length } of entries) {
    tables[tag] = { data: data.subarray(start, start + length), transformed };
    start += length;
  }
  return (tag) => {
    if (tables[tag]?.transformed) throw new Error(`${name}: ${tag} is transformed`);
    return tables[tag]?.data;
  };
}

// The glyph of each code point, from the format 12 or 4 of cmap.
function glyphs(cmap) {
  const found = new Map();
  let best = null;
  for (let i = 0; i < cmap.readUInt16BE(2); i++) {
    const [platform, at] = [cmap.readUInt16BE(4 + 8 * i), cmap.readUInt32BE(8 + 8 * i)];
    const format = cmap.readUInt16BE(at);
    if ((platform === 0 || platform === 3) && (format === 12 || (format === 4 && best?.format !== 12))) best = { format, at };
  }
  const at = best.at;
  if (best.format === 12) {
    for (let g = 0; g < cmap.readUInt32BE(at + 12); g++) {
      const [first, last, glyph] = [0, 4, 8].map((o) => cmap.readUInt32BE(at + 16 + 12 * g + o));
      for (let c = first; c <= last; c++) found.set(c, glyph + c - first);
    }
    return found;
  }
  const n = cmap.readUInt16BE(at + 6) / 2;
  for (let s = 0; s < n; s++) {
    const word = (column) => at + 14 + 2 * column * n + (column ? 2 : 0) + 2 * s;
    const [last, first, delta, offset] = [0, 1, 2, 3].map((c) => cmap.readUInt16BE(word(c)));
    for (let c = first; c <= last && c < 0xffff; c++) {
      const glyph = offset ? cmap.readUInt16BE(word(3) + offset + 2 * (c - first)) : c;
      if (glyph) found.set(c, (glyph + delta) & 0xffff);
    }
  }
  return found;
}

// The place of each axis of the font from −1 to 1, after `avar`.
function place(table, wanted) {
  const fvar = table('fvar'), avar = table('avar');
  let map = 8;
  return Array.from({ length: fvar.readUInt16BE(8) }, (_, a) => {
    const at = fvar.readUInt16BE(4) + a * fvar.readUInt16BE(10);
    const [least, usual, most] = [4, 8, 12].map((o) => fvar.readInt32BE(at + o) / 65536);
    const v = Math.min(most, Math.max(least, wanted[fvar.toString('latin1', at, at + 4)] ?? usual));
    let x = v < usual ? (v - usual) / (usual - least) : v > usual ? (v - usual) / (most - usual) : 0;
    if (avar) {
      const pairs = Array.from({ length: avar.readUInt16BE(map) }, (_, p) =>
        [2, 4].map((o) => avar.readInt16BE(map + 4 * p + o) / 16384));
      map += 2 + 4 * pairs.length;
      const k = pairs.findIndex(([from]) => from >= x);
      if (k > 0) {
        const [[x0, y0], [x1, y1]] = [pairs[k - 1], pairs[k]];
        x = y0 + (y1 - y0) * (x - x0) / (x1 - x0);
      } else if (k === 0) x = pairs[0][1];
    }
    return x;
  });
}

// What a glyph's advance gains at the place `x`, from HVAR.
function variation(hvar, x) {
  const store = hvar.readUInt32BE(4), map = hvar.readUInt32BE(8);
  const regions = store + hvar.readUInt32BE(store + 2);
  const scalars = Array.from({ length: hvar.readUInt16BE(regions + 2) }, (_, r) => x.reduce((all, v, a) => {
    const at = regions + 4 + 6 * (r * x.length + a);
    const [from, peak, to] = [0, 2, 4].map((o) => hvar.readInt16BE(at + o) / 16384);
    if (peak === 0) return all;
    if (v <= from || v >= to) return v === peak ? all : 0;
    return all * (v < peak ? (v - from) / (peak - from) : (to - v) / (to - peak));
  }, 1));
  return (glyph) => {
    let [outer, inner] = [0, glyph];
    if (map) {
      const format = hvar[map + 1], wide = hvar[map] === 1;
      const count = wide ? hvar.readUInt32BE(map + 2) : hvar.readUInt16BE(map + 2);
      const size = (format >> 4 & 3) + 1, bits = (format & 15) + 1;
      const entry = hvar.readUIntBE(map + (wide ? 6 : 4) + Math.min(glyph, count - 1) * size, size);
      [outer, inner] = [Math.floor(entry / 2 ** bits), entry % 2 ** bits];
    }
    const data = store + hvar.readUInt32BE(store + 8 + 4 * outer);
    const words = hvar.readUInt16BE(data + 2), long = words >> 15, first = words & 0x7fff;
    const count = hvar.readUInt16BE(data + 4), small = long ? 2 : 1;
    let at = data + 6 + 2 * count + inner * small * (count + first), sum = 0;
    for (let i = 0; i < count; i++) {
      const size = i < first ? 2 * small : small;
      sum += hvar.readIntBE(at, size) * scalars[hvar.readUInt16BE(data + 6 + 2 * i)];
      at += size;
    }
    return sum;
  };
}

// The advance of each character in thousandths of the font size, rounded up.
function advances(name, wanted) {
  const table = open(name);
  const [hmtx, hvar] = [table('hmtx'), table('HVAR')];
  const [count, em] = [table('hhea').readUInt16BE(34), table('head').readUInt16BE(18)];
  const more = hvar ? variation(hvar, place(table, wanted)) : () => 0;
  return [...glyphs(table('cmap'))].sort((a, b) => a[0] - b[0]).map(([c, glyph]) => {
    const own = hmtx.readUInt16BE(4 * Math.min(glyph, count - 1));
    return [c, Math.ceil(Math.round(own + more(glyph)) * 1000 / em)];
  });
}

const [regular, semibold] = WEIGHTS.map((wght) => advances('InterVariable.woff2', { wght, opsz: OPTICAL }));
const inter = regular.map(([c, w], i) => [c, Math.max(w, semibold[i][1])]);
const mono = new Set(advances('JetBrainsMono-Regular.woff2', {}).filter(([, w]) => w > 0).map(([, w]) => w));
if (mono.size !== 1) throw new Error(`JetBrains Mono has the widths ${[...mono]}`);

const runs = [];
for (const [c, w] of inter) {
  const last = runs.at(-1);
  if (last && last.first + last.widths.length === c) last.widths.push(w);
  else runs.push({ first: c, widths: [w] });
}
const lines = (widths) => {
  const text = [];
  for (const w of widths) {
    if (!text.length || `${text.at(-1)} ${w},`.length > 92) text.push(`        ${w},`);
    else text[text.length - 1] += ` ${w},`;
  }
  return text.join('\n');
};
const by = `// Written by design/system/tools/widths.mjs from the fonts of design/system/fonts: run it
// again after a change of them. \`--check\` fails when this file differs.`;
const rust = `// SPDX-License-Identifier: Apache-2.0 OR MIT
${by}

/// The width of every character of \`JetBrains\` Mono, in thousandths of the font size.
pub const MONO: u32 = ${[...mono][0]};

/// The first character of each run of characters that Inter has, and their widths at the
/// weight ${WEIGHTS.join(' or ')}, the wider one, in thousandths of the font size.
#[rustfmt::skip]
pub const INTER: &[(u32, &[u16])] = &[
${runs.map((r) => `    (0x${r.first.toString(16).toUpperCase()}, &[\n${lines(r.widths)}\n    ]),`).join('\n')}
];
`;
const script = `// SPDX-License-Identifier: Apache-2.0 OR MIT
${by}

/** The width of every character of JetBrains Mono, in thousandths of the font size. */
export const MONO = ${[...mono][0]};

/**
 * A line for each run of characters that Inter has: the first one, and their widths at the
 * weight ${WEIGHTS.join(' or ')}, the wider one, in thousandths of the font size. Numbers of base 36.
 */
export const INTER = \`
${runs.map((r) => [r.first, ...r.widths].map((n) => n.toString(36)).join(' ')).join('\n')}
\`;
`;
for (const [path, text] of [['crates/everygraph-map/src/builder/text/table.rs', rust], ['viewer/src/draw/table.ts', script]]) {
  const out = new URL(`../../${path}`, root);
  if (!process.argv.includes('--check')) writeFileSync(out, text);
  else if (!existsSync(out) || readFileSync(out, 'utf8') !== text) {
    console.error(`${fileURLToPath(out)} is out of date: run node design/system/tools/widths.mjs`);
    process.exitCode = 1;
  }
}
