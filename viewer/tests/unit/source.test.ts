// SPDX-License-Identifier: Apache-2.0 OR MIT
// The source of a map that is a file, against a server that a test tells what to answer. The
// tests of tests/browser/ are of what a browser does by itself.

import assert from "node:assert/strict";
import { openAsBlob } from "node:fs";
import { rm, writeFile } from "node:fs/promises";
import { test as base, type TestContext } from "node:test";
import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";
import { CAP, EgmapError } from "../../src/format/bytes.ts";
import type { Source } from "../../src/source/source.ts";
import { openMap } from "../../src/source/static.ts";
import { directory, withArray, withMetadata, withTiles } from "../made.ts";
import { answerRange, mapBytes, serve, type Server } from "../server.ts";
import { mapFile, OUT } from "./expected.ts";

const CACHE = 1 << 24;
const MAP = "directed.egmap";
/** More than the cap and the 4 KiB beside it. */
const TOO_LONG = new Uint8Array(CAP + 5000).fill(7);

/** A request that should end and does not would wait for ever. */
const test = (name: string, run: (t: TestContext) => Promise<void>): void => void base(name, { timeout: 30_000 }, run);

async function served(t: TestContext, name = MAP): Promise<{ server: Server; url: string }> {
  const server = await serve();
  t.after(() => server.close());
  return { server, url: `${server.url}/maps/${name}` };
}

/** Opens a map that is other bytes than those of a fixture. */
async function opened(t: TestContext, bytes: Buffer, cacheBytes = CACHE): Promise<{ server: Server; map: Source }> {
  const { server, url } = await served(t);
  server.answer = (request, response) => answerRange(request, response, bytes);
  return { server, map: await openMap(url, cacheBytes) };
}

const tile = (map: Source, signal: AbortSignal): Promise<unknown> => map.tile(0, 0, 0, signal);
const value = (map: Source, signal: AbortSignal): Promise<unknown> => map.values("order.map", 0, 1, signal);
// What waits, in which map, after how many answers. Tile 0 of two-levels.egmap is in a leaf of a leaf.
for (const [what, name, answered, ask] of [
  ["a tile", MAP, 0, tile], ["a leaf", "two-levels.egmap", 0, tile], ["a leaf of a leaf", "two-levels.egmap", 1, tile],
  ["a tile of a leaf", "two-levels.egmap", 2, tile], ["an index", MAP, 0, value], ["a chunk", MAP, 1, value],
  ["the head", MAP, 0, null], ["the tables and the metadata", MAP, 1, null],
] as const) {
  test(`who waits for ${what} and leaves ends the request`, async (t) => {
    const { server, url } = await served(t, name);
    const map = ask && (await openMap(url, CACHE));
    const before = server.asked.length;
    const leaver = new AbortController();
    const silent = Promise.withResolvers<void>();
    server.answer = (...args) => {
      if (server.asked.length <= before + answered) answerRange(...args);
      else silent.resolve();
    };
    const asked = map === null ? openMap(url, CACHE, leaver.signal) : ask!(map, leaver.signal);
    await silent.promise;
    leaver.abort();
    await assert.rejects(asked, { name: "AbortError" });
    assert.equal(await server.asked.at(-1)!.done, false);
    assert.equal(server.asked.length, before + answered + 1);
  });
}

test("a question that is cancelled before it is asked asks nothing", async (t) => {
  const { server, url } = await served(t);
  const signal = AbortSignal.abort();
  await assert.rejects(openMap(url, CACHE, signal), { name: "AbortError" });
  await assert.rejects(openMap(await mapFile(MAP), CACHE, signal), { name: "AbortError" });
  assert.equal(server.asked.length, 0);
});

test("a tile that is asked for at once by three is one request, and is then kept", async (t) => {
  const { server, map } = await opened(t, mapBytes(MAP));
  const before = server.asked.length;
  const [first, ...others] = await Promise.all([map.tile(1, 1, 1), map.tile(1, 1, 1), map.tile(1, 1, 1)]);
  assert.deepEqual([first!.z, first!.x, first!.y], [1, 1, 1]);
  for (const other of [...others, await map.tile(1, 1, 1)]) assert.equal(other, first);
  assert.equal(server.asked.length, before + 1);
});

/** An empty tile whose payload has 1,000 bytes: its header, and a block that a reader skips. */
function tileOf1000(z: number, x: number, y: number): Buffer {
  const payload = Buffer.alloc(1000);
  payload.write("EGMT\0\0\x04");
  payload[8] = z;
  payload.writeUInt32LE(x, 12);
  payload.writeUInt32LE(y, 16);
  payload.writeUInt32LE(5, 24);
  payload.writeUInt32LE(1, 28);
  payload.writeBigUInt64LE(960n, 32);
  return gzipSync(payload);
}

const PLACES: [z: number, x: number, y: number][] = [[0, 0, 0], [1, 0, 0], [1, 0, 1], [1, 1, 1]];
const TILES = PLACES.map((place) => tileOf1000(...place));
const CHUNKS = PLACES.map((_, i) => gzipSync(new Uint8Array(1024).fill(i)));
// In room for three of the four. A tile with nothing in it counts 1,024 bytes, and the index
// of the chunks 32 for each of them.
for (const [what, bytes, cacheBytes, ask] of [
  ["tile", withTiles(mapBytes(MAP), Buffer.concat(TILES), ...TILES.map(({ length }, i) =>
    [i, TILES.slice(0, i).reduce((sum, { length }) => sum + length, 0), length, 1] as const)),
  3 * 1024 / 0.75, (map: Source, i: number) => map.tile(...PLACES[i]!)],
  ["chunk", withArray(mapBytes("grouped.egmap"), "regions.name.bytes", 1024, 4096, CHUNKS),
    (3 * 1024 + 4 * 32) / 0.25, (map: Source, i: number) => map.values("regions.name.bytes", 1024 * i, 1024 * i + 1)],
] as const) {
  test(`a source keeps as many bytes of a ${what} as it was given room for, those asked for last`, async (t) => {
    const requests = async (cacheBytes: number, ...asked: number[]): Promise<number> => {
      const { server, map } = await opened(t, bytes, cacheBytes);
      const before = server.asked.length;
      for (const i of asked) await ask(map, i);
      return server.asked.length - before - (what === "chunk" ? 1 : 0);
    };
    assert.equal(await requests(cacheBytes, 0, 1, 2, 0, 1, 2), 3, "three have room");
    assert.equal(await requests(cacheBytes, 0, 1, 2, 0, 3, 0, 2, 3), 4, "the fourth takes the place of the second");
    assert.equal(await requests(cacheBytes, 0, 1, 2, 0, 3, 1), 5, "which is then asked for again");
    assert.ok(await requests(cacheBytes - 4, 0, 1, 2, 0) > 3, "two have room");
  });
}

test("tiles that touch are joined up to 1 MiB, and asked for in full", async (t) => {
  const length = 1 << 19;
  // They are no tiles; what counts is what is asked for.
  const bytes = withTiles(mapBytes(MAP), new Uint8Array(4 * length), [0, 0, length, 1], [1, length, length, 1],
    [2, 2 * length, length, 1], [3, 3 * length, length, 1]);
  const { server, map } = await opened(t, bytes);
  const before = server.asked.length;
  await Promise.all(([[0, 0, 0], [1, 0, 0], [1, 0, 1], [1, 1, 1]] as const).map(([z, x, y]) =>
    assert.rejects(map.tile(z, x, y), EgmapError)));
  const start = mapBytes(MAP).length;
  // They go out at once, so they arrive in any order.
  assert.deepEqual(server.asked.slice(before).map(({ from, to }) => [from - start, to - start]).sort(([a], [b]) => a! - b!),
    [[0, 2 * length], [2 * length, 4 * length]]);
});

test("an item longer than the cap allows is refused before it is asked for", async (t) => {
  const map = mapBytes(MAP);
  const chunk = [TOO_LONG];
  const cases: [string, Buffer, ((map: Source) => Promise<unknown>) | null][] = [
    ["the metadata", withMetadata(map, TOO_LONG), null],
    ["a table", withArray(map, "measures", 16384, 1, chunk), null],
    ["a tile", withTiles(map, TOO_LONG, [0, 0, TOO_LONG.length, 1]), (map) => map.tile(0, 0, 0)],
    ["a leaf", withTiles(map, TOO_LONG, [0, 0, TOO_LONG.length, 0]), (map) => map.tile(0, 0, 0)],
    ["a chunk", withArray(mapBytes("grouped.egmap"), "regions.name.bytes", 1024, 1, chunk),
      (map) => map.values("regions.name.bytes", 0, 1)],
  ];
  for (const [what, bytes, ask] of cases) {
    const { server, url } = await served(t);
    server.answer = (request, response) => answerRange(request, response, bytes);
    const asked = openMap(url, CACHE).then((map) => ask?.(map));
    await assert.rejects(asked, (e) => e instanceof EgmapError && /cap plus 4 KiB/.test(e.message), what);
    // Only the index after the item may be read.
    const start = bytes.indexOf(TOO_LONG);
    for (const { from, to } of server.asked.slice(1)) {
      assert.ok(to <= start || from >= start + TOO_LONG.length, `${what}: bytes ${from} to ${to} were asked for`);
    }
  }
});

test("a value is found in an array whose index is read in pieces", async (t) => {
  // 2,500 chunks, so three pieces of the index; the last chunk is not full.
  const count = 2500 * 1024 - 100;
  const values = Uint8Array.from({ length: count }, (_, i) => (i * 31 + (i >> 10) * 7) % 251);
  const chunks = Array.from({ length: 2500 }, (_, i) => gzipSync(values.subarray(1024 * i, 1024 * (i + 1))));
  const { map } = await opened(t, withArray(mapBytes("grouped.egmap"), "regions.name.bytes", 1024, count, chunks));
  for (const middle of [1024, 1024 * 1023, 1024 * 1024, 1024 * 1025, 1024 * 2048]) {
    const [from, to] = [middle - 3, middle + 1030];
    assert.deepEqual(await map.values("regions.name.bytes", from, to), values.slice(from, to), `from ${from}`);
  }
  assert.deepEqual(await map.values("regions.name.bytes", count - 1000, count), values.slice(-1000));
});

/** The bytes as a file of the user, whose parts are read by `slice` when `take` lets them. */
function fileOf(bytes: Buffer, take: (from: number, to: number) => "read" | "silent"): Blob {
  const file = new Blob([new Uint8Array(bytes)]);
  const { slice } = file;
  file.slice = (from, to) => {
    const part = slice.call(file, from, to);
    if (take(from!, to!) === "silent") part.arrayBuffer = () => new Promise(() => {});
    return part;
  };
  return file;
}

test("of 1,000 chunks that are asked for at once, few are read or decoded at one time", async () => {
  const [size, count] = [1 << 14, 1000];
  const chunk = gzipSync(new Uint8Array(size));
  const bytes = withArray(mapBytes("grouped.egmap"), "regions.name.bytes", size, count * size, Array(count).fill(chunk));
  let [begun, ended, most] = [0, 0, 0];
  const map = await openMap(fileOf(bytes, (from, to) => {
    if (to - from === chunk.length) most = Math.max(most, ++begun - ended);
    return "read";
  }), CACHE);
  await Promise.all(Array.from({ length: count }, async (_, i) => {
    assert.deepEqual(await map.values("regions.name.bytes", i * size, i * size + 1), new Uint8Array(1));
    ended++;
  }));
  assert.equal(begun, count);
  // The next one starts a little before the answer is there.
  assert.ok(8 <= most && most <= 16, `${most} at one time`);
});

/** A map whose tiles of zoom 0 to 3 each have a leaf directory of their own, and all the bytes of the top one. */
function withLeaves(name: string): Buffer {
  const [tile] = TILES as [Buffer];
  const leaves = Array.from({ length: 85 }, (_, id) => gzipSync(directory([id, 0, tile.length, 1])));
  let end = 0;
  return withTiles(withTiles(mapBytes(name), tile, [0, 0, tile.length, 1]), Buffer.concat(leaves),
    ...leaves.map(({ length }, id) => [id, (end += length) - length, length, 0] as const));
}

test("of 85 leaf directories that are asked for at once, few are read or decoded at one time", async () => {
  const bytes = withLeaves(MAP);
  const [leaves, tiles] = [40, 56].map((field) => Number(bytes.readBigUInt64LE(field))) as [number, number];
  let [begun, ended, most] = [0, 0, 0];
  const map = await openMap(fileOf(bytes, (from) => {
    if (from >= leaves) most = Math.max(most, ++begun - ended);
    // A tile is read when its leaf is decoded.
    else if (from === tiles) ended++;
    return "read";
  }), CACHE);
  const places = [0, 1, 2, 3].flatMap((z) => Array.from({ length: 4 ** z }, (_, i) => [z, i % 2 ** z, i >> z] as const));
  // Only the top one is what it says.
  await Promise.allSettled(places.map((place) => map.tile(...place)));
  assert.deepEqual([begun, ended], [85, 85]);
  assert.ok(8 <= most && most <= 16, `${most} at one time`);
});

test("a tile whose leaf directory is not there is read while a hundred chunks wait for no answer", async () => {
  const [bytes, chunk] = [withLeaves("grouped.egmap"), gzipSync(new Uint8Array(1024))];
  let silent = 0;
  const map = await openMap(fileOf(withArray(bytes, "regions.name.bytes", 1024, 100 * 1024, Array(100).fill(chunk)), (from, to) => {
    if (from < bytes.length || to - from !== chunk.length) return "read";
    silent++;
    return "silent";
  }), CACHE);
  for (let i = 0; i < 100; i++) void map.values("regions.name.bytes", 1024 * i, 1024 * i + 1);
  assert.equal((await map.tile(0, 0, 0))!.z, 0);
  assert.equal(silent, 8);
});

test("a request ends when the server is silent for a minute, not when it is slow, and gives its turn back", async (t) => {
  const bytes = withArray(mapBytes("grouped.egmap"), "regions.name.bytes", 1024, 20 * 1024, Array(20).fill(gzipSync(new Uint8Array(1024))));
  const { map } = await opened(t, bytes);
  await map.values("regions.name.bytes", 0, 1);
  t.mock.timers.enable({ apis: ["setInterval"] });
  // In the place of the browser's, whose parts come when they like.
  type Sent = { from: number; answer: PromiseWithResolvers<Response>; signal: AbortSignal };
  const sent: Sent[] = [];
  t.mock.method(globalThis, "fetch", (_: string, { headers, signal }: { headers: { Range: string }; signal: AbortSignal }) => {
    const answer = Promise.withResolvers<Response>();
    signal.addEventListener("abort", () => answer.reject(signal.reason));
    sent.push({ from: Number(/\d+/.exec(headers.Range)![0]), answer, signal });
    return answer.promise;
  });
  const settle = (): Promise<void> => new Promise((resolve) => setImmediate(resolve));
  // Every second chunk, so that none is joined with another.
  const ask = (i: number): Promise<string> => map.values("regions.name.bytes", 1024 * (2 * i + 1), 1024 * (2 * i + 1) + 1)
    .then(() => "read", (e: { fault: string; message: string }) => `${e.fault}: ${e.message}`);
  const read = Array.from({ length: 8 }, (_, i) => ask(i));
  await settle();
  assert.equal(sent.length, 8);
  // One of them comes a byte in 50 seconds: the server is not silent, so that all wait.
  const { from, answer } = sent[0]!;
  const length = gzipSync(new Uint8Array(1024)).length;
  let part!: ReadableStreamDefaultController<Uint8Array>;
  answer.resolve(new Response(new ReadableStream({ start: (controller) => { part = controller; } }), {
    status: 206, headers: { "Content-Range": `bytes ${from}-${from + length - 1}/${bytes.length}`, ETag: '"1"' },
  }));
  await settle();
  for (let at = 0; at < length; at++) {
    t.mock.timers.tick(50_000);
    part.enqueue(new Uint8Array(bytes.subarray(from + at, from + at + 1)));
    await settle();
  }
  assert.deepEqual(sent.map(({ signal }) => signal.aborted), Array(8).fill(false));
  part.close();
  assert.equal(await read[0], "read");
  t.mock.timers.tick(50_000);
  await settle();
  assert.deepEqual(sent.slice(1).map(({ signal }) => signal.aborted), Array(7).fill(false));
  t.mock.timers.tick(20_000);
  for (const said of await Promise.all(read.slice(1))) assert.match(said, /^unreachable: .*silent for 60 seconds/);
  for (let i = 0; i < 8; i++) void ask(i + (i < 1 ? 8 : 0));
  await settle();
  assert.equal(sent.length, 16);
});

test("a page that wakes with one late beat before the answer still takes it, and no beat stays", async (t) => {
  const beats = new Set<() => void>();
  t.mock.method(globalThis, "setInterval", (beat: () => void) => {
    beats.add(beat);
    return beat;
  });
  t.mock.method(globalThis, "clearInterval", (beat: () => void) => void beats.delete(beat));
  const { server, map } = await opened(t, mapBytes(MAP));
  assert.equal(beats.size, 0);
  const asked = Promise.withResolvers<() => void>();
  server.answer = (...args) => asked.resolve(() => answerRange(...args));
  const tile = map.tile(0, 0, 0);
  const answer = await asked.promise;
  assert.equal(beats.size, 1);
  for (const beat of beats) beat();
  answer();
  assert.equal((await tile)!.z, 0);
  assert.equal(beats.size, 0);
});

test("an answer is not read past what was asked for, nor when it is refused", async (t) => {
  // In the place of the browser's, whose stream does not say that it was left.
  let answer: Response;
  t.mock.method(globalThis, "fetch", () => Promise.resolve(answer));
  const range = (from: number, to: number): object => ({ "Content-Range": `bytes ${from}-${to}/1000000` });
  // The last number is how many parts of 16 KiB come: one is what the first request asks for.
  for (const [what, fault, status, headers, most] of [
    ["more bytes than the range", "incomplete", 206, range(0, 16383), 64], ["a later start", "incomplete", 206, range(1, 16383), 1],
    ["an earlier end", "incomplete", 206, range(0, 9), 1], ["no size", "incomplete", 206, { "Content-Range": "bytes 0-16383/*" }, 1],
    ["the whole file", "no-ranges", 200, {}, 64], ["an error", "status", 404, {}, 64],
    ["an error that may pass", "busy", 503, {}, 64], ["too many requests", "busy", 429, {}, 64],
    ["a request that took too long", "busy", 408, {}, 64], ["an error of the server", "busy", 500, {}, 64],
    ["no range that can be read", "hidden", 206, {}, 64],
  ] as const) {
    let [parts, isStopped] = [0, false];
    const body = new ReadableStream({
      pull: (controller) => (parts++ < most ? controller.enqueue(new Uint8Array(1 << 14)) : controller.close()),
      cancel: () => { isStopped = true; },
    });
    answer = new Response(body, { status, headers: { ...headers } });
    await assert.rejects(openMap("x", CACHE), { name: "SourceError", fault }, what);
    assert.ok(isStopped, `${what}: the rest of it still comes`);
  }
});

test("a file that changed on the server after the open is said to have changed", async (t) => {
  for (const [what, answer] of [
    ["it is shorter now", (_, response) => void response.writeHead(416).end()],
    ["another time and no tag", (request, response, map) =>
      answerRange(request, response, map, { "Last-Modified": "Sun, 27 Dec 2026 10:00:01 GMT" })],
  ] as [string, Server["answer"]][]) {
    const { server, url } = await served(t);
    server.answer = (request, response, map) =>
      answerRange(request, response, map, { "Last-Modified": "Sun, 27 Dec 2026 10:00:00 GMT" });
    const map = await openMap(url, CACHE);
    server.answer = answer;
    await assert.rejects(map.tile(0, 0, 0), { name: "SourceError", fault: "changed" }, what);
  }
});

test("a file of the user that changed on the disk is said to have changed", async (t) => {
  const path = fileURLToPath(new URL("changing.egmap", OUT));
  t.after(() => rm(path));
  await writeFile(path, mapBytes(MAP));
  const map = await openMap(await openAsBlob(path), CACHE);
  await writeFile(path, "another");
  await assert.rejects(map.tile(0, 0, 0), { name: "SourceError", fault: "changed" });
});
