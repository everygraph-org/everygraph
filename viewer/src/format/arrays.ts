// SPDX-License-Identifier: Apache-2.0 OR MIT
// The section table, the second-level tables, and the chunks of an array (§ 5.1, § 5.2, § 5.4).

import { CAP, crc32, formatAt, hasMagic, isZero, need, needFormat, needInFile, u64, viewOf, type Span } from "./bytes.ts";

/** The element types by their code; code 0 is none. */
const ELEMENTS = [
  undefined, "u8", "u16", "u32", "u64", "f32", "i32", "i64", "f64", "table", "i128", "i256",
] as const;
export type Element = Exclude<(typeof ELEMENTS)[number], undefined>;

const WIDTH: Record<Element, number> =
  { u8: 1, u16: 2, u32: 4, u64: 8, f32: 4, i32: 4, i64: 8, f64: 8, table: 64, i128: 16, i256: 32 };

/** The values of a piece of an array; those of 16 and 32 bytes are bigints. */
export type Values =
  | Uint8Array<ArrayBuffer> | Uint16Array<ArrayBuffer> | Uint32Array<ArrayBuffer>
  | BigUint64Array<ArrayBuffer> | Int32Array<ArrayBuffer> | BigInt64Array<ArrayBuffer>
  | Float32Array<ArrayBuffer> | Float64Array<ArrayBuffer> | bigint[];

/** The families whose arrays are in a second-level table of that name. */
const FAMILIES: ReadonlySet<string> = new Set(["attributes", "layers", "measures", "time"]);

export interface ArrayEntry extends Span {
  readonly name: string;
  readonly element: Element;
  /** Values in a chunk. */
  readonly chunk: number;
  readonly count: number;
}

/** An array of an element code that this reader does not know: only its place counts. */
export interface SkippedArray extends Span {
  readonly name: string;
}

export interface Entries {
  readonly arrays: ArrayEntry[];
  readonly tables: ArrayEntry[];
  readonly skipped: SkippedArray[];
}

export interface SectionTable extends Entries {
  readonly nodes: number;
  readonly regions: number;
  readonly edges: bigint;
  /** 0 for a full map, else the `k` of a summary map (§ 7). */
  readonly summary: number;
  /** Where the table ends in the file. */
  readonly end: number;
}

const TABLE_BYTES = 48;
/** Where the table has the checksum of the head. */
const CHECKSUM = 44;
const ENTRY_BYTES = 64;
const NAME_BYTES = 32;

const MAGIC = "EGMAPTBL";

/** Where the section table at `start` ends, in the first bytes of a file of `size` bytes. */
function endOfTable(first: Uint8Array, start: number, size: number): number {
  const needTo = (end: number): void => need(end <= first.length,
    "the section table does not end within the first 16 KiB", first.length < size ? "broken" : "cut");
  needTo(start + TABLE_BYTES);
  const end = start + TABLE_BYTES + ENTRY_BYTES * viewOf(first).getUint32(start + 12, true);
  needTo(end);
  return end;
}

/**
 * Asks that the head with a section table at `start`, if it is there, is of this format, and then
 * that it is as it was written, before it has other rules (§ 5.1, § 8).
 */
export function checkHead(first: Uint8Array, start: number, size: number): void {
  if (!hasMagic(first, start, MAGIC) || first.length < start + 12) return;
  const view = viewOf(first);
  needFormat(formatAt(view, start + 8), "section table");
  const end = endOfTable(first, start, size);
  const [before, after] = [first.subarray(0, start + CHECKSUM), first.subarray(start + CHECKSUM + 4, end)];
  need(view.getUint32(start + CHECKSUM, true) === crc32(after, crc32(new Uint8Array(4), crc32(before))),
    "the checksum of the header, the root directory and the section table is wrong");
}

/** Asks that the first bytes of a file have a section table at `start`, as far as they go. */
export function needTableMagic(first: Uint8Array, start: number): void {
  need(first.length < start + MAGIC.length || hasMagic(first, start, MAGIC), "not a map: bad section table magic", "no-map");
}

/** Reads the section table, of this format, at `start` of the first bytes of a file of `size` bytes. */
export function readSectionTable(first: Uint8Array, start: number, size: number): SectionTable {
  needTableMagic(first, start);
  const end = endOfTable(first, start, size);
  const view = viewOf(first.subarray(start));
  const nodes = u64(view, 16);
  const regions = u64(view, 24);
  need(regions >= 1, "the section table counts no region");
  need(nodes < 2 ** 32 && regions < 2 ** 32, "section table: more nodes or regions than 32 bits number");
  return {
    nodes, regions, edges: view.getBigUint64(32, true), summary: view.getUint32(40, true), end,
    ...readEntries(first.subarray(start + TABLE_BYTES, end), null, size),
  };
}

/** Reads the entries of the section table, or of the second-level table of `family`. */
export function readEntries(bytes: Uint8Array, family: string | null, size: number): Entries {
  const view = viewOf(bytes);
  const out: Entries = { arrays: [], tables: [], skipped: [] };
  let last = "";
  for (let at = 0; at < bytes.length; at += ENTRY_BYTES) {
    const field = bytes.subarray(at, at + NAME_BYTES);
    const zero = field.indexOf(0);
    const used = zero < 0 ? NAME_BYTES : zero;
    // The pattern allows ASCII alone, whose order as text is that of its bytes.
    const name = String.fromCharCode(...field.subarray(0, used));
    need(/^[a-z0-9._-]+$/.test(name) && isZero(field.subarray(used)), "section table: a name is not valid");
    need(last < name, "section table: names are not in increasing order");
    last = name;
    const what = `array ${name}`;
    const element = ELEMENTS[view.getUint8(at + 32)];
    need(isZero(bytes.subarray(at + 33, at + 36)), `section table: reserved bytes not zero for ${name}`);
    const chunk = view.getUint32(at + 36, true);
    const count = u64(view, at + 40);
    const span = { offset: u64(view, at + 48), length: u64(view, at + 56) };
    needInFile(span, size, what);

    const inTable = `${what}: the arrays of a family are in its second-level table`;
    const [prefix] = name.split(".", 1) as [string];
    need((name !== prefix && FAMILIES.has(prefix) ? prefix : null) === family, inTable);
    need(!FAMILIES.has(name) || element === "table", `${inTable}, which it is not`);
    need(family === null || element !== "table", `${inTable}, and no table`);
    if (element === undefined || (element === "table" && !FAMILIES.has(name))) {
      out.skipped.push({ name, ...span });
      continue;
    }
    const bytesInChunk = chunk * WIDTH[element];
    need(1024 <= bytesInChunk && bytesInChunk <= CAP, `${what}: a chunk does not decode to 1 KiB to 1 MiB`);
    need(8 * (Math.ceil(count / chunk) + 1) <= span.length, `${what}: shorter than its chunk index`);
    (element === "table" ? out.tables : out.arrays).push({ name, element, chunk, count, ...span });
  }
  return out;
}

/** Refuses a file of which two parts share bytes (§ 2.1). */
export function needApart(parts: readonly (readonly [what: string, span: Span])[]): void {
  const sorted = parts.filter(([, { length }]) => length > 0).sort(([, a], [, b]) => a.offset - b.offset);
  for (const [i, [what, { offset }]] of sorted.entries()) {
    if (i === 0) continue;
    const [before, span] = sorted[i - 1]!;
    need(span.offset + span.length <= offset, `${before} and ${what} overlap`);
  }
}

export const chunksOf = ({ count, chunk }: ArrayEntry): number => Math.ceil(count / chunk);

/** Where the index entries that bound chunks `from` to `to`, `to` not included, are. */
export function indexSpan(array: ArrayEntry, from: number, to: number): Span {
  const start = array.offset + array.length - 8 * (chunksOf(array) + 1);
  return { offset: start + 8 * from, length: 8 * (to - from + 1) };
}

/** Reads those entries: where each chunk is, from the start of the array. */
export function readIndex(array: ArrayEntry, from: number, to: number, bytes: Uint8Array): Span[] {
  const what = `array ${array.name}`;
  const chunks = chunksOf(array);
  const end = array.length - 8 * (chunks + 1);
  const view = viewOf(bytes);
  const at = Array.from({ length: to - from + 1 }, (_, i) => u64(view, 8 * i));
  need((from > 0 || at[0] === 0) && (to < chunks || at.at(-1) === end) && at.at(-1)! <= end,
    `${what}: the chunks do not fill it`);
  return at.slice(1).map((next, i) => {
    need(at[i]! < next, `${what}: the chunk index does not increase`);
    return { offset: at[i]!, length: next - at[i]! };
  });
}

export function checkChunk({ name, element, chunk, count }: ArrayEntry, i: number, bytes: Uint8Array): void {
  need(bytes.length === Math.min(chunk, count - i * chunk) * WIDTH[element],
    `array ${name} chunk ${i}: wrong decoded size`);
}

/** Reads `count` values from the `from`th one of these decoded chunks, which follow each other. */
export function readValues(
  { name, element }: ArrayEntry, chunks: readonly Uint8Array[], from: number, count: number,
): Values {
  const what = `array ${name}`;
  const bytes = new Uint8Array(count * WIDTH[element]);
  let at = -from * WIDTH[element];
  for (const chunk of chunks) {
    bytes.set(chunk.subarray(Math.max(-at, 0), bytes.length - at), Math.max(at, 0));
    at += chunk.length;
  }
  const { buffer } = bytes;
  // Every platform with a browser is little-endian, as the file is.
  switch (element) {
    case "u8":
    case "table": return bytes;
    case "u16": return new Uint16Array(buffer);
    case "u32": return new Uint32Array(buffer);
    case "u64": return new BigUint64Array(buffer);
    case "i32": return new Int32Array(buffer);
    case "i64": return new BigInt64Array(buffer);
    case "f32": return finite(new Float32Array(buffer), what);
    case "f64": return finite(new Float64Array(buffer), what);
    case "i128": return decimals(bytes, 2, 38, what);
    case "i256": return decimals(bytes, 4, 76, what);
  }
}

function finite<T extends Float32Array | Float64Array>(values: T, what: string): T {
  for (const v of values) need(Number.isFinite(v) && !Object.is(v, -0), `${what}: a float is not finite, or is −0.0`);
  return values;
}

/** Integers of `words` × 64 bits in two's complement, of at most `digits` digits (§ 1). */
function decimals(bytes: Uint8Array, words: number, digits: number, what: string): bigint[] {
  const view = viewOf(bytes);
  const width = 8 * words;
  const most = 10n ** BigInt(digits);
  return Array.from({ length: bytes.length / width }, (_, i) => {
    let value = view.getBigInt64(i * width + width - 8, true);
    for (let word = words - 2; word >= 0; word--) {
      value = (value << 64n) | view.getBigUint64(i * width + 8 * word, true);
    }
    need(-most < value && value < most, `${what}: more digits than its type holds`);
    return value;
  });
}
