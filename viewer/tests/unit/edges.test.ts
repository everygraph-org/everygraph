// SPDX-License-Identifier: Apache-2.0 OR MIT
// Bounds that no fixture is large enough to reach.

import assert from "node:assert/strict";
import test from "node:test";
import { promisify } from "node:util";
import { gzip } from "node:zlib";
import { readIndex, readValues, type ArrayEntry, type Element } from "../../src/format/arrays.ts";
import { CAP, EgmapError, inflate, needPackedFits, u64, viewOf } from "../../src/format/bytes.ts";

const array = (element: Element, chunk: number, count: number, length: number): ArrayEntry =>
  ({ name: "a", element, chunk, count, offset: 1000, length });

test("an item decodes to the cap, and to no byte more", async () => {
  const packed = async (length: number): Promise<Uint8Array<ArrayBuffer>> =>
    new Uint8Array(await promisify(gzip)(new Uint8Array(length)));
  assert.equal((await inflate(await packed(CAP), "x")).length, CAP);
  await assert.rejects(inflate(await packed(CAP + 1), "x"), EgmapError);
  needPackedFits(CAP + 4096, "x");
  assert.throws(() => needPackedFits(CAP + 4097, "x"), EgmapError);
});

test("a stored number above 2^53 stays above every place in a file", () => {
  const bytes = new Uint8Array(8);
  for (const value of [2n ** 53n, 2n ** 53n + 1n, 2n ** 64n - 1n]) {
    viewOf(bytes).setBigUint64(0, value, true);
    assert.ok(u64(viewOf(bytes), 0) > Number.MAX_SAFE_INTEGER);
  }
});

test("a piece in the middle of a chunk index is checked against its neighbours and the end", () => {
  // Four chunks, whose index starts at byte 40 of the array.
  const four = array("u64", 128, 512, 40 + 8 * 5);
  const index = (...at: number[]): Uint8Array => new Uint8Array(new BigUint64Array(at.map(BigInt)).buffer);
  assert.deepEqual(readIndex(four, 1, 3, index(10, 20, 30)), [{ offset: 10, length: 10 }, { offset: 20, length: 10 }]);
  assert.deepEqual(readIndex(four, 2, 4, index(20, 30, 40)).at(-1), { offset: 30, length: 10 });
  assert.deepEqual(readIndex(four, 0, 1, index(0, 10)), [{ offset: 0, length: 10 }]);
  for (const [from, to, at] of [
    [0, 1, [1, 10]], // the first chunk does not start the array
    [2, 4, [20, 30, 39]], // the last does not end at the index
    [1, 3, [10, 20, 41]], // past the start of the index
    [1, 3, [10, 10, 20]], [1, 3, [10, 9, 20]], // not increasing
  ] as const) assert.throws(() => readIndex(four, from, to, index(...at)), EgmapError, `${from} to ${to}: ${at.join()}`);
  // A chunk that is larger than any gzip of the cap is refused before it is asked for.
  const large = array("u64", 128, 128, CAP + 5000 + 16);
  assert.throws(() => readIndex(large, 0, 1, index(0, CAP + 5000)), /cap plus 4 KiB/);
});

test("a decimal has at most the digits of its type, on both sides of zero", () => {
  const stored = (value: bigint, words: number): Uint8Array =>
    new Uint8Array(new BigUint64Array(Array.from({ length: words }, (_, i) => BigInt.asUintN(64, value >> BigInt(64 * i)))).buffer);
  for (const [element, words, digits] of [["i128", 2, 38n], ["i256", 4, 76n]] as const) {
    const read = (value: bigint): unknown => readValues(array(element, 64, 1, 0), [stored(value, words)], 0, 1);
    const most = 10n ** digits - 1n;
    for (const value of [most, -most, 0n, -1n, 2n ** 64n, -(2n ** 64n)]) assert.deepEqual(read(value), [value]);
    for (const value of [most + 1n, -most - 1n]) assert.throws(() => read(value), EgmapError, `${value}`);
  }
});
