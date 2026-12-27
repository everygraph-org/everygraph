// SPDX-License-Identifier: Apache-2.0 OR MIT
// Maps that no writer makes: a fixture whose metadata, tiles or one array are other bytes, put
// at its end, where any length has room.

import assert from "node:assert/strict";
import { gzipSync } from "node:zlib";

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
  assert.ok(root.length <= old, "the new root directory is longer than the old one");
  const table = map.subarray(127 + old, 127 + old + 48 + 64 * map.readUInt32LE(127 + old + 12));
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
