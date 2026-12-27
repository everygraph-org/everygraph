// SPDX-License-Identifier: Apache-2.0 OR MIT
// Maps that no writer makes: a fixture whose metadata, tiles or one array are other bytes, put
// at its end, where any length has room.

import assert from "node:assert/strict";
import { gzipSync } from "node:zlib";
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

/** `map` with `bytes` after it, and their place in the header at `field`. */
function appended(map: Buffer, field: number, bytes: Uint8Array): Buffer {
  const out = Buffer.concat([map, bytes]);
  out.writeBigUInt64LE(BigInt(map.length), field);
  out.writeBigUInt64LE(BigInt(bytes.length), field + 8);
  return out;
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
  return out;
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
  return out;
}

export interface MadeRegion {
  readonly id: number; readonly x: number; readonly y: number; readonly r: number; readonly nodes: number;
  readonly kind: number; readonly depth: number;
}
export interface MadeNode {
  readonly id: number; readonly region: number; readonly x: number; readonly y: number; readonly r: number;
  readonly degree: number;
}

export interface MadeTile {
  /** The top one without it. */
  readonly at?: readonly [z: number, x: number, y: number];
  readonly cover?: number;
  readonly regions?: readonly MadeRegion[];
  readonly nodes?: readonly MadeNode[];
}

/** `map` with these tiles alone, in the order of their ids, and `maxZoom`. */
export function withMadeTiles(map: Buffer, maxZoom: number, ...tiles: readonly MadeTile[]): Buffer {
  const payloads = tiles.map((tile) => gzipSync(tilePayload(tile)));
  let end = 0;
  const entries = tiles.map(({ at = [0, 0, 0] }, i): Entry => {
    const { length } = payloads[i]!;
    end += length;
    return [tileId(...at), end - length, length, 1];
  });
  const out = withTiles(map, Buffer.concat(payloads), ...entries);
  out.set([0, maxZoom], 100);
  return out;
}

/** The payload of a tile with these, all there from zoom 0 on, and no label (§ 4). */
function tilePayload({ at: [z, x, y] = [0, 0, 0], cover = 0, regions = [], nodes = [] }: MadeTile): Uint8Array {
  const parts: Buffer[] = [Buffer.alloc(24)];
  parts[0]!.write("EGMT");
  parts[0]!.writeUInt16LE(2, 6);
  parts[0]!.writeUInt8(z, 8);
  for (const [i, value] of [x, y, cover].entries()) parts[0]!.writeUInt32LE(value, 12 + 4 * i);
  const column = (values: readonly number[], width: 1 | 4 | 8, isFloat = false): Buffer => {
    const bytes = Buffer.alloc(Math.ceil((values.length * width) / 8) * 8);
    for (const [i, v] of values.entries()) {
      if (isFloat) bytes.writeFloatLE(v, 4 * i);
      else if (width === 8) bytes.writeBigUInt64LE(BigInt(v), 8 * i);
      else bytes.writeUIntLE(v, width * i, width);
    }
    return bytes;
  };
  const block = (number: number, rows: number, ...columns: Buffer[]): void => {
    if (rows === 0) return;
    const head = Buffer.alloc(16);
    const body = Buffer.concat(columns);
    head.writeUInt32LE(2 ** 31 + number, 0);
    head.writeUInt32LE(rows, 4);
    head.writeBigUInt64LE(BigInt(body.length), 8);
    parts.push(head, body);
  };
  const never = 255;
  block(1, regions.length, column(regions.map(({ id }) => id), 4), ...(["x", "y", "r"] as const).map((of) =>
    column(regions.map((region) => region[of]), 4, true)), column(regions.map(({ nodes }) => nodes), 8),
  column(regions.map(({ kind }) => kind), 1), column(regions.map(() => 0), 1), column(regions.map(({ depth }) => depth), 1),
  column(regions.map(() => 0), 1), column(regions.map(() => never), 1), column(regions.map(() => never), 1));
  block(2, nodes.length, column(nodes.map(({ id }) => id), 4), column(nodes.map(({ region }) => region), 4),
    ...(["x", "y", "r"] as const).map((of) => column(nodes.map((node) => node[of]), 4, true)), column(nodes.map(() => 0), 4),
    column(nodes.map(({ degree }) => degree), 8), column(nodes.map(() => 0), 1), column(nodes.map(() => 0), 1),
    column(nodes.map(() => never), 1));
  // One string, the empty one.
  block(4, 1, column([0], 4));
  return new Uint8Array(Buffer.concat(parts));
}
