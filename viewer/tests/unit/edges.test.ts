// SPDX-License-Identifier: Apache-2.0 OR MIT
// Bounds that no fixture is large enough to reach.

import assert from "node:assert/strict";
import test from "node:test";
import { promisify } from "node:util";
import { Worker } from "node:worker_threads";
import { gzip } from "node:zlib";
import { readIndex, readSectionTable, readValues, type ArrayEntry, type Element } from "../../src/format/arrays.ts";
import { CAP, EgmapError, inflate, needPackedFits, u64, VersionError, viewOf } from "../../src/format/bytes.ts";
import { find, readDirectory, readHeader, readLeaf, readRoot, type Header } from "../../src/format/directory.ts";
import { list, object, parseJson, scalar, type Json } from "../../src/format/json.ts";
import { checkArrays } from "../../src/format/known.ts";
import type { Metadata } from "../../src/format/metadata.ts";
import { openMap } from "../../src/source/static.ts";
import { directory } from "../made.ts";
import { mapFile } from "./expected.ts";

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

test("the numbers of a directory are exact up to the last of 64 bits", () => {
  const most = [...Array.from({ length: 9 }, () => 0xff), 1];
  const over = [...Array.from({ length: 9 }, () => 0x80), 2];
  // Two entries of 1 byte: the first id, the step to the second, then runs, lengths and offsets.
  const read = (first: number[], step: number[]): BigUint64Array =>
    readDirectory(new Uint8Array([2, ...first, ...step, 1, 1, 1, 1, 1, 0]), "x").ids;
  assert.deepEqual([...read([0], most)], [0n, 2n ** 64n - 1n]);
  assert.deepEqual([...read(most.with(0, 0xfe), [1])], [2n ** 64n - 2n, 2n ** 64n - 1n]);
  assert.deepEqual([...read([0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 1], [1])], [2n ** 49n, 2n ** 49n + 1n]);
  // Both halves of the sum carry: 2^49 - 1 and 1.
  assert.deepEqual([...read([0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f], [1])], [2n ** 49n - 1n, 2n ** 49n]);
  assert.throws(() => read([1], most), /64 bits/);
  assert.throws(() => read([0], over), /64 bits/);
  assert.throws(() => read([0], [0]), /increase/);
  const length = (length: number[]): Float64Array => readDirectory(new Uint8Array([1, 0, 1, ...length, 1]), "x").lengths;
  assert.deepEqual([...length(most)], [2 ** 64]);
  assert.throws(() => length(over), /64 bits/);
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
});

test("a section table is whole, its names are each there once, and its ids fit in 32 bits", () => {
  const table = (nodes: bigint, regions: bigint, ...names: string[]): Uint8Array => {
    const bytes = new Uint8Array(48 + 64 * names.length);
    const view = viewOf(bytes);
    const write = (text: string, at: number): void => bytes.set(new TextEncoder().encode(text), at);
    write("EGMAPTBL", 0);
    view.setUint16(10, 1, true);
    view.setUint32(12, names.length, true);
    view.setBigUint64(16, nodes, true);
    view.setBigUint64(24, regions, true);
    for (const [i, name] of names.entries()) {
      write(name, 48 + 64 * i);
      view.setUint8(48 + 64 * i + 32, 1);
      view.setUint32(48 + 64 * i + 36, 1024, true);
      view.setBigUint64(48 + 64 * i + 56, 8n, true);
    }
    return bytes;
  };
  const read = (bytes: Uint8Array): string[] => readSectionTable(bytes, 0, 100).arrays.map(({ name }) => name);
  const [most, over] = [2n ** 32n - 1n, 2n ** 32n];
  const good = table(most, most, "a", "b");
  assert.deepEqual(read(good), ["a", "b"]);
  for (let length = 0; length < good.length; length++) {
    assert.throws(() => read(good.subarray(0, length)), EgmapError, `${length} bytes`);
  }
  const bad = [table(over, 1n, "a"), table(1n, over, "a"), table(1n, 0n, "a"), table(1n, 1n, "a", "a"), table(1n, 1n, "b", "a")];
  for (const bytes of bad) assert.throws(() => read(bytes), EgmapError);
});

test("leaves fill their part of the file in order, at most two levels deep", () => {
  const header = { leaves: { offset: 0, length: 100 }, tiles: { offset: 0, length: 50 } } as Header;
  // Two leaves of the first level at 0 and 60; the first has two of its own, at 10 and 30.
  const root = readRoot(directory([0, 0, 10, 0], [20, 60, 40, 0], [30, 0, 50, 1]), header);
  const above = readLeaf(directory([0, 10, 20, 0], [10, 30, 30, 0]), root, 0, header);
  const below = readLeaf(directory([10, 0, 49, 1], [19, 49, 1, 1]), above, 1, header);
  assert.deepEqual([find(root, 19), find(above, 19), find(below, 19), find(below, 15)],
    [{ leaf: 0 }, { leaf: 1 }, { tile: { offset: 49, length: 1 } }, null]);
  // The tiles of a leaf between two others lie between them.
  readLeaf(directory([0, 0, 10, 1], [1, 10, 50, 0], [2, 30, 5, 1]), root, 0, header);

  for (const [what, ...entries] of [
    ["a gap", [0, 10, 20, 0], [10, 31, 29, 0]], ["shared bytes", [0, 10, 21, 0], [10, 30, 30, 0]],
    ["not filled", [0, 10, 20, 0], [10, 30, 29, 0]], ["past the next leaf", [0, 10, 20, 0], [10, 30, 31, 0]],
    ["a foreign id", [0, 10, 20, 0], [20, 30, 30, 0]], ["another first id", [1, 10, 20, 0], [10, 30, 30, 0]],
    ["a run", [0, 10, 50, 2]], ["a tile past the tile data", [0, 10, 50, 0], [1, 1, 50, 1]],
    ["a gap between tiles", [0, 0, 10, 1], [1, 11, 1, 1], [2, 10, 50, 0]], ["tiles with shared bytes", [0, 0, 10, 1], [1, 9, 1, 1], [2, 10, 50, 0]],
  ] as const) assert.throws(() => readLeaf(directory(...entries), root, 0, header), EgmapError, what);
  // The leaf at 30 ends at 60: this one would fill the bytes from there to there.
  const full = { ...above, leavesEnd: 61 };
  assert.throws(() => readLeaf(directory([10, 60, 1, 0]), full, 1, header), /third level/);

  // The last leaf may hold the last id of 64 bits.
  const last = readRoot(directory([0, 0, 100, 0]), header);
  const id = 2n ** 64n - 1n;
  assert.equal(readLeaf(directory([0, 0, 1, 1], [id, 1, 1, 1]), last, 0, header).directory.ids[1], id);

  for (const [what, ...entries] of [
    ["not at the start", [0, 1, 99, 0]], ["shared bytes", [0, 0, 10, 0], [1, 9, 91, 0]],
    ["past the leaves", [0, 0, 101, 0]], ["no leaf", [0, 0, 50, 1]], ["a run", [0, 0, 100, 0], [1, 0, 1, 2]],
    ["a tile past the tile data", [0, 0, 100, 0], [1, 1, 50, 1]], ["no tile of zoom 0", [1, 0, 100, 0]],
  ] as const) assert.throws(() => readRoot(directory(...entries), header), EgmapError, what);
});

test("a map that is cut in its head is not whole, wherever the cut is", async () => {
  const map = await mapFile("one-node.egmap");
  const bytes = new Uint8Array(await map.slice(0, 1024).arrayBuffer());
  const table = 127 + u64(viewOf(bytes), 16);
  for (let size = 0; size <= table + 48; size++) {
    await assert.rejects(openMap(map.slice(0, size), 0), { name: "EgmapError", wrong: "cut" }, `${size} bytes`);
  }
});

test("a header is read up to its last bounds", () => {
  const read = (change: { root?: number; size?: number; zooms?: [number, number]; tiles?: bigint }): Header => {
    const bytes = new Uint8Array(127);
    const view = viewOf(bytes);
    bytes.set(new TextEncoder().encode("PMTiles"));
    const { root = 1, size = 20000, zooms = [0, 0], tiles = 1n } = change;
    [127, root, 0, 1].forEach((v, i) => view.setBigUint64(8 + 8 * i, BigInt(v), true));
    for (const at of [72, 80, 88]) view.setBigUint64(at, tiles, true);
    bytes.set([3], 7);
    bytes.set([1, 2, 2, 0, ...zooms], 96);
    return readHeader(bytes, size);
  };
  assert.equal(read({ root: 16384 - 127 }).root.length, 16384 - 127);
  assert.throws(() => read({ root: 16384 - 126 }), EgmapError);
  assert.equal(read({ root: 500, size: 627 }).root.length, 500);
  assert.throws(() => read({ root: 500, size: 626 }), EgmapError);
  assert.equal(read({ zooms: [0, 16] }).maxZoom, 16);
  assert.throws(() => read({ tiles: 0n }), /no tile/);
  for (const zooms of [[0, 17], [1, 2]] as [number, number][]) assert.throws(() => read({ zooms }), EgmapError);
});

test("the JSON is what JSON.parse takes, with every integer of 64 bits exact", () => {
  const plain = (json: Json): unknown => {
    const members = object(json);
    if (members !== undefined) return Object.fromEntries([...members].map(([k, v]) => [k, plain(v)]));
    const value = scalar(json);
    return value === undefined ? list(json, plain) : typeof value === "bigint" ? Number(value) : value;
  };
  const parsed = (read: () => unknown): unknown => {
    try {
      return { json: read() };
    } catch (e) {
      assert.ok(e instanceof EgmapError || e instanceof SyntaxError, String(e));
      return "refused";
    }
  };
  // Words over an alphabet, without a key that is there twice, which only this reader refuses.
  const marks = ["{", "}", "[", "]", ":", ",", '"', "\\", '"k":', '"é"', "0", "1", "-", ".", "e", "true", "null", " ", "\n", "\0"];
  let seed = 1;
  const random = (n: number): number => (seed = (seed * 48271) % 2147483647) % n;
  let taken = 0;
  for (let i = 0; i < 200_000; i++) {
    const inner = Array.from({ length: random(6) }, () => marks[random(marks.length)]).join("");
    const text = [inner, `[${inner}]`, `{"a":${inner}}`][random(3)]!;
    if (text.split('"k":').length > 2) continue;
    const said = parsed(() => JSON.parse(text));
    const is = parsed(() => plain(parseJson(new TextEncoder().encode(text))));
    assert.deepEqual(is, said, JSON.stringify(text));
    taken += Number(said !== "refused");
  }
  assert.ok(taken > 1000, `${taken} were JSON`);

  const read = (text: string): unknown => scalar(parseJson(new TextEncoder().encode(text)));
  for (const text of ["18446744073709551615", "-9223372036854775808", "0", "9007199254740993"]) assert.equal(read(text), BigInt(text));
  for (const text of ["18446744073709551616", "-9223372036854775809", "-0", "1.0", "1e3"]) {
    assert.ok(Object.is(read(text), Number(text)), text);
  }
});

test("metadata of 1 MiB is read in the 32 MiB that an open may hold, whatever is in it", async () => {
  // A thread that ends when it holds more; what it holds from the start counts too.
  const reading = `
    import { workerData } from "node:worker_threads";
    import { parseJson } from ${JSON.stringify(new URL("../../src/format/json.ts", import.meta.url))};
    import { readMetadata } from ${JSON.stringify(new URL("../../src/format/metadata.ts", import.meta.url))};
    const { bytes, table } = workerData;
    try { readMetadata(parseJson(bytes), table); } catch (e) { if (e.name !== "EgmapError") throw e; }`;
  const map = await mapFile("full.egmap");
  const { nodes, edges, summary } = (await openMap(map, 0)).about;
  const { offset, length } = readHeader(new Uint8Array(await map.slice(0, 127).arrayBuffer()), map.size).metadata;
  const said = new TextDecoder().decode(await inflate(new Uint8Array(await map.slice(offset, offset + length).arrayBuffer()), "x"));
  for (const [what, item] of [["lists", "[],"], ["objects", "{},"], ["lists of lists", "[[[[]]]],"], ["strings", '"",'],
    ["unknown steps", '{"":0},']] as const) {
    const many = `[${item.repeat(CAP).slice(0, Math.floor((CAP - said.length - 20) / item.length) * item.length - 1)}]`;
    for (const [where, json] of [
      ["an unknown key", said.replace("{", `{"x":${many},`)],
      ["the levels", said.replace(/"levels":\s*\[/, (found) => `${found}${many.slice(1, -1)},`)],
      ["the view", said.replace(/"view":\s*(?:null|\[)/, (found) => `"view":[${many.slice(1, -1)}${found.endsWith("[") ? "," : "]"}`)],
      ["a layer", said.replace(/"layers":\s*\{/, (found) => `${found}"x":${many},`)],
    ] as const) {
      assert.ok(json.length > said.length + CAP / 2);
      const thread = new Worker(new URL(`data:text/javascript,${encodeURIComponent(reading)}`), {
        workerData: { bytes: new TextEncoder().encode(json), table: { nodes, edges, summary } }, resourceLimits: { maxOldGenerationSizeMb: 32 },
      });
      const code = await new Promise((resolve) => thread.on("exit", resolve).on("error", resolve));
      assert.equal(code, 0, `${what} in ${where}`);
    }
  }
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

test("a map has the arrays that its nodes, its direction and its lists ask for, each as long as they say", async () => {
  type Change = { [name: string]: number | null };
  /** The arrays of a fixture with other lengths, `null` for one away, are those of a map (§ 5.3, § 7). */
  const isMap = async (name: string, change: Change, source: Partial<Metadata["source"]> = {}): Promise<boolean> => {
    const { about } = await openMap(await mapFile(`${name}.egmap`), 0);
    const arrays = new Map(about.arrays);
    for (const [array, count] of Object.entries(change)) {
      const element = array.startsWith("measures.") ? "u64" : "u32";
      if (count === null) assert.ok(arrays.delete(array), array);
      else arrays.set(array, { name: array, element, chunk: 1024, offset: 0, length: 0, ...arrays.get(array), count });
    }
    const metadata = { ...about.metadata, source: { ...about.metadata.source, ...source } };
    const table = { ...about, arrays: [], tables: [], skipped: [], end: 0 };
    try {
      checkArrays(table, metadata, arrays, []);
      return true;
    } catch (e) {
      assert.ok(e instanceof EgmapError, String(e));
      return false;
    }
  };
  const count = async (name: string, array: string): Promise<number> =>
    (await openMap(await mapFile(`${name}.egmap`), 0)).about.arrays.get(array)!.count;

  // One value for each link.
  for (const [name, array] of [["directed", "adjacency.dir"], ["full", "measures.m1.links"]] as const) {
    const links = await count(name, "adjacency.targets");
    assert.equal(await isMap(name, { [array]: links }), true, array);
    for (const other of [links - 1, links + 1]) assert.equal(await isMap(name, { [array]: other }), false, `${array}: ${other}`);
  }

  // A summary map may have the outer rows without the matrix, and the matrix without the outer rows.
  const { about } = await openMap(await mapFile("summary.egmap"), 0);
  const all = [...about.arrays.keys()];
  const away = (part: RegExp): Change => Object.fromEntries(all.filter((name) => part.test(name)).map((name) => [name, null]));
  const [matrix, outer] = [away(/^matrix\.|\.matrix/), away(/^outer\.|\.outer/)];
  assert.ok(Object.keys(matrix).length > 2 && Object.keys(outer).length > 2);
  for (const [others, rows] of [[matrix, outer], [outer, matrix]] as const) {
    assert.equal(await isMap("summary", others), true, "one of the two alone");
    for (const name of Object.keys(rows)) assert.equal(await isMap("summary", { ...others, [name]: null }), false, `without ${name}`);
  }

  // A map of a view has the ids of its nodes in the graph, also when it has no node.
  const view = [{ edges: "a > 1" }];
  assert.equal(await isMap("empty", { "nodes.graph": 0 }, { view }), true);
  assert.equal(await isMap("empty", {}, { view }), false);
  assert.equal(await isMap("empty", { "adjacency.loops": 1 }), false, "a loop of no node");
});

test("a tile of another version is refused as one, with the version", async () => {
  const map = await openMap(await mapFile("refused-whole-tile-of-another-version.egmap"), 0);
  await assert.rejects(map.tile(0, 0, 0), (e) => e instanceof VersionError && e.name === "VersionError" && e.found === "0.2");
});
