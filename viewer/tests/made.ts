// SPDX-License-Identifier: Apache-2.0 OR MIT
// Maps that no writer makes: a fixture whose metadata, tiles or one array are other bytes, put
// at its end, where any length has room.

import assert from "node:assert/strict";
import { crc32, gzipSync } from "node:zlib";
import { tileId } from "../src/format/directory.ts";

type Entry = readonly [id: number | bigint, offset: number, length: number, run: number];

/** A directory of entries (id, offset, length, run), each offset written out (§ 2.3). */
export function directory(...entries: readonly Entry[]): Uint8Array {
  const out: number[] = [];
  const write = (value: number | bigint): void => {
    let v = BigInt(value);
    for (; v >= 128n; v >>= 7n) out.push(Number(v & 127n) + 128);
    out.push(Number(v));
  };
  write(entries.length);
  entries.forEach(([id], i) => write(BigInt(id) - BigInt(entries[i - 1]?.[0] ?? 0)));
  for (const [, , , run] of entries) write(run);
  for (const [, , length] of entries) write(length);
  for (const [, offset] of entries) write(offset + 1);
  return new Uint8Array(out);
}

const at = (map: Buffer, field: number): number => Number(map.readBigUInt64LE(field));

/** `map` itself, with the checksum of its head where that has a whole section table (§ 5.1). */
export function sealed<B extends Buffer>(map: B): B {
  const table = 127 + at(map, 16);
  if (map.toString("latin1", table, table + 8) !== "EGMAPTBL") return map;
  const end = table + 48 + 64 * map.readUInt32LE(table + 12);
  if (end > Math.min(map.length, 16384)) return map;
  map.writeUInt32LE(0, table + 44);
  map.writeUInt32LE(crc32(map.subarray(0, end)), table + 44);
  return map;
}

/** `map` with `bytes` after it, and their place in the header at `field`. */
function appended(map: Buffer, field: number, bytes: Uint8Array): Buffer {
  const out = Buffer.concat([map, bytes]);
  out.writeBigUInt64LE(BigInt(map.length), field);
  out.writeBigUInt64LE(BigInt(bytes.length), field + 8);
  return sealed(out);
}

export const withMetadata = (map: Buffer, packed: Uint8Array): Buffer => appended(map, 24, packed);

/** With this root directory; an entry of run 1 is a place in `bytes`, one of run 0 the place of a leaf there. */
export function withTiles(map: Buffer, bytes: Uint8Array, ...entries: readonly Entry[]): Buffer {
  const hasLeaves = entries.some(([, , , run]) => run === 0);
  const out = appended(map, hasLeaves ? 40 : 56, bytes);
  const old = at(map, 16);
  const root = gzipSync(directory(...entries));
  const table = map.subarray(127 + old, 127 + old + 48 + 64 * map.readUInt32LE(127 + old + 12));
  assert.ok(127 + root.length + table.length <= 16384, "the head has no room for the new root directory");
  out.set(root, 127);
  out.set(table, 127 + root.length);
  out.writeBigUInt64LE(BigInt(root.length), 16);
  for (const count of [72, 80, 88]) out.writeBigUInt64LE(BigInt(entries.length), count);
  return sealed(out);
}

/** With one more entry in the section table, of an array of elements of this code: the head has free bytes after the last one. */
export function withEntry(map: Buffer, name: string, code: number): Buffer {
  const out = Buffer.from(map);
  const table = 127 + at(map, 16);
  const count = map.readUInt32LE(table + 12);
  const end = table + 48 + 64 * count;
  assert.ok(end + 64 <= 16384 && map.subarray(end, end + 64).every((byte) => byte === 0), "the head has no room for one more entry");
  const names = Array.from({ length: count }, (_, i) => map.toString("latin1", table + 48 + 64 * i, table + 80 + 64 * i).replace(/\0+$/, ""));
  const place = table + 48 + 64 * names.filter((one) => one < name).length;
  out.copyWithin(place + 64, place, end);
  out.fill(0, place, place + 64);
  out.write(name, place, "latin1");
  out.writeUInt8(code, place + 32);
  out.writeUInt32LE(count + 1, table + 12);
  return sealed(out);
}

/** With an array of the section table that has these chunks, and the index of them. */
export function withArray(map: Buffer, name: string, chunk: number, count: number, chunks: readonly Uint8Array[]): Buffer {
  const table = 127 + at(map, 16);
  const entry = Array.from({ length: map.readUInt32LE(table + 12) }, (_, i) => table + 48 + 64 * i)
    .find((entry) => map.toString("latin1", entry, entry + 32).replace(/\0+$/, "") === name);
  assert.ok(entry !== undefined, `no array ${name}`);
  const index = new BigUint64Array(chunks.length + 1);
  chunks.forEach(({ length }, i) => { index[i + 1] = index[i]! + BigInt(length); });
  const out = appended(map, entry + 48, Buffer.concat([...chunks, new Uint8Array(index.buffer)]));
  out.writeUInt32LE(chunk, entry + 36);
  out.writeBigUInt64LE(BigInt(count), entry + 40);
  return sealed(out);
}

export interface MadeRegion {
  readonly id: number; readonly x: number; readonly y: number; readonly r: number; readonly nodes: number;
  readonly kind: number; readonly depth: number;
  /** 0 without it, as the colour and the first zoom. */
  readonly parent?: number; readonly colour?: number; readonly zmin?: number;
  /** Of its label: the name, how many small regions it says, and the quarters of a zoom, each never without it. */
  readonly name?: string; readonly merged?: number;
  readonly zOn?: number; readonly zFull?: number; readonly zTop?: number; readonly zEdge?: number; readonly zOff?: number;
}
export interface MadeNode {
  readonly id: number; readonly region: number; readonly x: number; readonly y: number; readonly r: number;
  readonly degree: number;
  readonly colour?: number; readonly zmin?: number;
  /** Its name, and the quarters from which it is there, and from which it is below the disc: never, and as soon as it is there. */
  readonly name?: string; readonly zOn?: number; readonly zBelow?: number;
}

export interface MadeTile {
  /** The top one without it. */
  readonly at?: readonly [z: number, x: number, y: number];
  readonly cover?: number;
  readonly regions?: readonly MadeRegion[];
  readonly nodes?: readonly MadeNode[];
}

/** `map` with these tiles alone, the parents of their regions, and `maxZoom`. */
export function withMadeTiles(map: Buffer, maxZoom: number, ...made: readonly MadeTile[]): Buffer {
  const idOf = ({ at = [0, 0, 0] }: MadeTile): number => tileId(...at);
  const tiles = made.toSorted((a, b) => idOf(a) - idOf(b));
  const count = at(map, 127 + at(map, 16) + 24);
  const parents = new Uint32Array(count);
  for (const { id, parent = 0 } of tiles.flatMap(({ regions = [] }) => regions)) parents[id] = parent;
  /** The first zoom of the nodes in each region, at any depth. */
  const first = new Map<number, number>();
  for (const { region, zmin = 0 } of tiles.flatMap(({ nodes = [] }) => nodes)) {
    for (let id = region; id > 0; id = parents[id]!) first.set(id, Math.min(first.get(id) ?? 255, zmin));
  }
  const payloads = tiles.map((tile) => gzipSync(tilePayload(tile, first)));
  let end = 0;
  const entries = tiles.map((tile, i): Entry => {
    const { length } = payloads[i]!;
    end += length;
    return [idOf(tile), end - length, length, 1];
  });
  const out = withTiles(map, Buffer.concat(payloads), ...entries);
  out.set([0, maxZoom], 100);
  return withArray(out, "regions.parent", Math.max(count, 256), count, [gzipSync(new Uint8Array(parents.buffer))]);
}

/** The payload of a tile with these (§ 4). */
function tilePayload(
  { at: [z, x, y] = [0, 0, 0], cover = 0, regions = [], nodes = [] }: MadeTile, first: ReadonlyMap<number, number>,
): Uint8Array {
  const parts: Buffer[] = [Buffer.alloc(24)];
  parts[0]!.write("EGMT");
  parts[0]!.writeUInt16LE(5, 6);
  parts[0]!.writeUInt8(z, 8);
  for (const [i, value] of [x, y, cover].entries()) parts[0]!.writeUInt32LE(value, 12 + 4 * i);
  const block = (number: number, rows: number, ...columns: Buffer[]): void => {
    if (rows === 0) return;
    const head = Buffer.alloc(16);
    const body = Buffer.concat(columns);
    head.writeUInt32LE(2 ** 31 + number, 0);
    head.writeUInt32LE(rows, 4);
    head.writeBigUInt64LE(BigInt(body.length), 8);
    parts.push(head, body);
  };
  const strings = [...new Set([...nodes, ...regions].map(({ name = "" }) => name))]
    .map((text) => Buffer.from(text)).sort(Buffer.compare);
  const place = (text = ""): number => strings.findIndex((one) => one.equals(Buffer.from(text)));
  const never = 255;
  block(1, regions.length, u32(regions, ({ id }) => id), ...discs(regions), u32(regions, ({ name }) => place(name)),
    u32(regions, ({ kind, merged = kind === 2 || kind === 3 ? 1 : 0 }) => merged), column(8, regions, ({ nodes }) => nodes),
    u8(regions, ({ kind }) => kind), u8(regions, ({ colour = 0 }) => colour), u8(regions, ({ depth }) => depth),
    u8(regions, ({ zmin = 0 }) => zmin), u8(regions, ({ id }) => first.get(id) ?? never),
    ...(["zOn", "zFull", "zTop", "zEdge", "zOff"] as const).map((of) => u8(regions, (region) => region[of] ?? never)));
  block(2, nodes.length, u32(nodes, ({ id }) => id), u32(nodes, ({ region }) => region), ...discs(nodes),
    u32(nodes, ({ name }) => place(name)), column(8, nodes, ({ degree }) => degree), u8(nodes, ({ colour = 0 }) => colour),
    u8(nodes, ({ zmin = 0 }) => zmin), u8(nodes, ({ zOn = never }) => zOn), u8(nodes, ({ zOn = never, zBelow = zOn }) => zBelow));
  let end = 0;
  const ends = u32(strings, ({ length }) => (end += length));
  block(3, strings.length, ends, column(1, [...Buffer.concat(strings)], (byte) => byte));
  return new Uint8Array(Buffer.concat(parts));
}

/** One value for each of `rows`, and zeros up to a multiple of 8 bytes. */
function column<T>(width: 1 | 4 | 8, rows: readonly T[], of: (row: T) => number, isFloat = false): Buffer {
  const bytes = Buffer.alloc(Math.ceil((rows.length * width) / 8) * 8);
  for (const [i, row] of rows.entries()) {
    if (isFloat) bytes.writeFloatLE(of(row), 4 * i);
    else if (width === 8) bytes.writeBigUInt64LE(BigInt(of(row)), 8 * i);
    else bytes.writeUIntLE(of(row), width * i, width);
  }
  return bytes;
}
const u8 = <T>(rows: readonly T[], of: (row: T) => number): Buffer => column(1, rows, of);
const u32 = <T>(rows: readonly T[], of: (row: T) => number): Buffer => column(4, rows, of);
const discs = (rows: readonly { x: number; y: number; r: number }[]): Buffer[] =>
  (["x", "y", "r"] as const).map((of) => column(4, rows, (row) => row[of], true));
