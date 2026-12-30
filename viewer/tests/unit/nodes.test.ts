// SPDX-License-Identifier: Apache-2.0 OR MIT
// A node is found by its identifier: every name of the maps of viewer/check.sh against what
// tools/egmap.py reads of them, and the requests that this takes of a server.

import assert from "node:assert/strict";
import { readdir } from "node:fs/promises";
import { test, type TestContext } from "node:test";
import { checkChunk, type ArrayEntry } from "../../src/format/arrays.ts";
import { EgmapError, inflate } from "../../src/format/bytes.ts";
import type { Metadata } from "../../src/format/metadata.ts";
import { NodeSearch, type NodeHits } from "../../src/format/search.ts";
import type { Source } from "../../src/source/source.ts";
import { openMap } from "../../src/source/static.ts";
import { answerRange, serve, type Server } from "../server.ts";
import { tried } from "./agrees.ts";
import { dumpOf, mapFile, OUT } from "./expected.ts";

const CACHE = 1 << 24;
const ALL = 1000;

const opened = async (name: string): Promise<Source> => openMap(await mapFile(`${name}.egmap`), CACHE);
/** The names of a map in the order of the search, each with its node. */
async function namesOf(name: string): Promise<[text: string, node: number][]> {
  const { search } = (await dumpOf(name)) as { search: [string, bigint][] };
  return search.map(([text, node]) => [text, Number(node)]);
}
const said = ({ hits }: NodeHits): string[] => hits.map(({ as, type, text }) => `${as} ${type === null ? "" : `${type}:`}${text}`);

test("a text finds each node whose identifier begins so, in order, with how many there are", async (t) => {
  let asked = 0;
  for (const name of ["searched", "typed"]) {
    const [map, names] = [await opened(name), await namesOf(name)];
    const texts = new Set(names.flatMap(([text]) => [...text].map((_, i, all) => all.slice(0, i + 1).join("")).concat(`${text}\0`, `${text}\u{10ffff}`)));
    for (const text of texts) {
      asked++;
      const { hits, total } = await map.find!(text, ALL);
      // A longer text than the map keeps is that of all that begin alike.
      const begins = names.filter(([own]) => own.startsWith(text) || (Buffer.byteLength(own) > 1024 && text.startsWith(own)));
      assert.deepEqual(hits.filter(({ as }) => as !== "spelled").map(({ text, node }) => [text, node]), begins, text);
      assert.equal(total, hits.length, text);
      for (const { as, text: own, isWhole } of hits) {
        assert.equal(isWhole, Buffer.byteLength(own) <= 1024, own);
        if (as !== "spelled") assert.equal(as === "same", own === text && isWhole, `${own} for ${text}`);
      }
      // What there is no room for is counted.
      assert.deepEqual(await map.find!(text, 1), { hits: hits.slice(0, 1), total }, text);
    }
    assert.equal((await map.find!("", 3)).total, names.length);
  }
  t.diagnostic(`${asked} texts`);
});

test("an identifier that the map has cut is never said to be the one", async () => {
  const map = await opened("searched");
  const long = "Ä long title ".repeat(150);
  for (const text of [`${long}a`, `${long}c`, long]) {
    const { hits, total } = await map.find!(text, ALL);
    assert.deepEqual([total, hits.length], [2, 2]);
    assert.ok(hits.every(({ as, isWhole }) => as === "begins" && !isWhole));
  }
  const { hits: [whole, cut] } = await map.find!("x".repeat(1024), ALL);
  assert.deepEqual([whole!.as, whole!.isWhole, cut!.as, cut!.isWhole], ["same", true, "begins", false]);

  // The characters at the cut differ in the last of their three bytes, which is the 1,026th.
  const names = ["\u540d", "\u540e"].map((last) => `${"名".repeat(341)}${last}`);
  const { search } = pageOf(names.map((name, node) => [name, node]), []);
  for (const [node, name] of names.entries()) {
    assert.deepEqual((await search.find(`${name}…`, ALL)).hits.map((hit) => hit.node), [node]);
  }
});

test("a name is given and counted once, also where another spelling or its type leads to the same text in the map", async () => {
  const find = async (map: string, text: string): Promise<[string[], number]> => {
    const { hits, total } = await (await opened(map)).find!(text, ALL);
    return [hits.map(({ as, type, node }) => `${as} ${type} ${node}`), total];
  };
  // Only the letter after the cut has a case.
  assert.deepEqual(await find("searched", `${"名".repeat(400)}a`), [["begins null 22"], 1]);
  const text = "a:".repeat(800);
  assert.deepEqual(await find("alike", text), [["begins a 0", "begins A 2"], 2]);
  // What follows the type, and all of the text in lower case.
  assert.deepEqual(await find("alike", `A:${text}`), [["begins A 2", "spelled a 0"], 2]);
  // The page has only the second byte of it: the first is that of the name before it too.
  assert.deepEqual(await find("alike", "ê"), [["same A 5"], 1]);
});

test("a type before an identifier finds the node of that type, and both have theirs", async () => {
  const map = await opened("typed");
  const find = async (text: string): Promise<[string[], number]> => {
    const found = await map.find!(text, ALL);
    return [said(found), found.total];
  };
  assert.deepEqual(await find("1"), [["same user:1", "same film:1", "begins user:10"], 3]);
  assert.deepEqual(await find("film:1"), [["same film:1"], 1]);
  assert.deepEqual(await find("user:10"), [["same user:10"], 1]);
  for (const none of ["place:1", "film:10", "film:", ":1", "book:1", "film:1:"]) assert.deepEqual(await find(none), [[], 0], none);
});

test("other spellings come after the text as it is written, and are counted where the list has no room", async () => {
  const map = await opened("searched");
  const find = async (text: string, most: number): Promise<[string[], number]> => {
    const found = await map.find!(text, most);
    return [said(found), found.total];
  };
  const roma = ["same roma", "begins roman", "spelled ROMA", "spelled Roma", "spelled Romania"];
  assert.deepEqual(await find("roma", ALL), [roma, 5]);
  assert.deepEqual(await find("roma", 3), [roma.slice(0, 3), 5]);
  assert.deepEqual(await find("roma", 2), [roma.slice(0, 2), 5]);
  assert.deepEqual(await find("rOMa", ALL), [["spelled roma", "spelled roman", "spelled ROMA", "spelled Roma", "spelled Romania"], 5]);
  // A letter and its accent apart.
  assert.deepEqual(await find("zu\u0308", ALL), [["spelled zürich", "spelled Zürich"], 2]);
  assert.deepEqual(await find("\ud83d", ALL), [[], 0], "half of a character");
});

/** The search of a map that has only names, in one page: how often it was read, and how often gone through, which `through` hears of at the start of each. */
function pageOf(names: readonly [text: string, node: number][], types: readonly [string, number][], stop?: AbortSignal, through?: (times: number) => void): { search: NodeSearch; read: () => number; gone: () => number } {
  const encoded = names.map(([text]) => Buffer.from(text));
  const sharedOf = (i: number): number => {
    if (i === 0) return 0;
    const [a, b] = [encoded[i - 1]!, encoded[i]!];
    if (a.equals(b)) return b.length;
    const end = b.findIndex((byte, at) => byte !== a[at]);
    return end < 0 ? b.length : end;
  };
  const shared = names.map((_, i) => sharedOf(i));
  const own = Buffer.concat(encoded.map((text, i) => text.subarray(shared[i])));
  const steps = names.map(([, node], i) => node - (names[i - 1]?.[1] ?? 0));
  const numbers = (values: number[]): Buffer => Buffer.from(values.flatMap((value) => {
    const bytes: number[] = [];
    for (; value >= 128; value = Math.floor(value / 128)) bytes.push(value % 128 + 128);
    return [...bytes, value];
  }));
  const page = new Uint8Array(Buffer.concat([
    numbers([0, names.length, 0, own.length, ...encoded.flatMap((text, i) => [text.length, shared[i]!])]),
    own, numbers(steps.map((step) => (step < 0 ? -2 * step - 1 : 2 * step))),
  ]));
  let read = 0;
  const gone = new Set<number>();
  const level = { name: "search.0", chunk: 1 << 20, length: page.length + 16 } as ArrayEntry;
  const node_types = types.map(([name, nodes]) => ({ name, nodes }));
  const search = new NodeSearch([level], names.length, { node_types } as unknown as Metadata, () => {
    const [i, one] = [read++, page.subarray()];
    // Whoever goes through a page takes its texts from it so.
    one.subarray = (from, to) => {
      if (!gone.has(i)) {
        gone.add(i);
        through?.(gone.size);
      }
      return page.subarray(from, to);
    };
    return Promise.resolve(one);
  }, stop);
  return { search, read: () => read, gone: () => gone.size };
}

test("another spelling has a letter and its accents in one form after its change of case too", async () => {
  // In upper case the letter comes apart from both its accents; the composed form joins it to one.
  const upper = "\u03aa\u0301";
  const { search } = pageOf([[upper, 0]], []);
  const { hits } = await search.find("\u0390", ALL);
  assert.deepEqual(hits.map(({ text, as }) => [text, as]), [[upper, "spelled"]]);
});

test("a page of two hundred thousand equal names is gone through a few times for any text, and a stop is seen between them", async (t) => {
  const [text, count] = ["x".repeat(1024), 200_000];
  const names = Array.from({ length: count }, (_, node): [string, number] => [text, node]);
  const types: [string, number][] = [["a", 70_001], ["b", count - 70_001]];
  const { search, read, gone } = pageOf(names, types);
  const asked = async (of: string): Promise<[total: number, times: number]> => {
    const before = read();
    const { total } = await search.find(of, 8);
    return [total, read() - before];
  };
  const start = performance.now();
  const one = await asked(text);
  const middle = performance.now();
  const typed = await asked(`b:${text}`);
  t.diagnostic(`${Math.round(middle - start)} ms for a text, ${Math.round(performance.now() - middle)} ms with its type`);
  assert.deepEqual([one, typed], [[count, 8], [count - 70_001, 12]]);
  assert.equal(gone(), read());

  // A stop that comes while a page is gone through is seen before the next one, of all look-ups of the text.
  for (const at of [1, 2]) {
    const stop = new AbortController();
    const stopped = pageOf(names, types, stop.signal, (times) => { if (times === at) setTimeout(() => stop.abort()); });
    await assert.rejects(stopped.search.find(`b:${text}`, 8), { name: "AbortError" });
    // Nobody waits for the others now, and they do not go on either.
    await new Promise((resolve) => { setTimeout(resolve, 50); });
    assert.equal(stopped.gone(), at);
    assert.ok(stopped.read() > 2);
  }
});

/** The search of a map that keeps each page it has read, by its pages and not from its open; `wait` is called before each. */
async function searchOf(file: string, wait: (key: string) => Promise<void> = () => Promise.resolve()): Promise<NodeSearch> {
  const bytes = await mapFile(file);
  const { about } = await openMap(bytes, CACHE);
  const levels = [0, 1, 2].map((k) => about.arrays.get(`search.${k}`)!);
  const pages = new Map<string, Uint8Array>();
  return new NodeSearch(levels, about.nodes, about.metadata, async (level, i, { offset, length }) => {
    const key = `${level.name} ${offset}`;
    await wait(key);
    const kept = pages.get(key);
    if (kept !== undefined) return kept;
    const page = await inflate(new Uint8Array(await bytes.slice(level.offset + offset, level.offset + offset + length).arrayBuffer()), "a page");
    checkChunk(level, i, page);
    pages.set(key, page);
    return page;
  });
}

async function served(t: TestContext, name: string): Promise<{ server: Server; map: Source; taken: () => number[] }> {
  const server = await serve();
  t.after(() => server.close());
  const map = await openMap(`${server.url}/maps/${name}.egmap`, CACHE);
  let before = server.asked.length;
  /** The bytes of each request since the last call. */
  const taken = (): number[] => {
    const bytes = server.asked.slice(before).map(({ from, to }) => to - from);
    before = server.asked.length;
    return bytes;
  };
  return { server, map, taken };
}

test("a server that only gives ranges of a file is asked for one page a level, and for none twice", async (t) => {
  const { map, taken } = await served(t, "searched");
  const levels = [0, 1, 2].map((k) => map.about.arrays.get(`search.${k}`)!);
  assert.equal(map.about.arrays.has("search.3"), false);
  assert.equal((await map.find!("名前", 1)).hits[0]!.text, "名前");
  const first = taken();
  assert.equal(first.length, levels.length);
  assert.equal(first[0], levels[2]!.length - 16, "the root, without its chunk index");
  await map.find!("名前", 1);
  assert.deepEqual(taken(), []);
  // Two look-ups, for where the names begin and end, meet at the root.
  await map.find!("Roman", 2);
  assert.ok(taken().length <= 2 * (levels.length - 1));
});

test("a text with letters waits for a server as often as one without, for its spellings are asked for together", async () => {
  /** How often `text` waits, where all that is asked for at once comes at once, and nothing comes twice. */
  const waits = async (text: string): Promise<number> => {
    let have: Set<string> | null = null;
    let [times, next]: [number, Promise<void> | null] = [0, null];
    const search = await searchOf("searched.egmap", async (key) => {
      if (have === null || have.has(key)) return;
      next ??= new Promise((resolve) => {
        times++;
        setTimeout(() => { next = null; resolve(); }, 20);
      });
      await next;
      have.add(key);
    });
    // The first time reads the pages, so that the second waits for nothing else.
    await search.find(text, 1);
    have = new Set();
    await search.find(text, 1);
    return times;
  };
  assert.deepEqual([await waits("名前"), await waits("roma"), await waits("rOMa")], [3, 3, 3]);
});

test("a page that did not come is the error of that look-up alone, and one that is damaged stays one", async (t) => {
  const { server, map } = await served(t, "searched");
  server.answer = (_, response) => response.writeHead(503).end();
  await assert.rejects(map.find!("roma", 5), { name: "SourceError" });
  server.answer = answerRange;
  assert.equal((await map.find!("roma", 5)).total, 5);
  const damaged = await openMap(await mapFile("refused-whole-search-lengths-shift.egmap"), CACHE);
  await assert.rejects(damaged.find!("", ALL), EgmapError);
});

test("each look-up in a table with one thing wrong is right or an error", async (t) => {
  const names = await namesOf("searched");
  let [placed, right, wrong] = [0, 0, 0];
  const unseen: string[] = [];
  for (const file of await readdir(new URL("maps/", OUT))) {
    if (!file.startsWith("refused-whole-search-")) continue;
    // All names together, and each at its place.
    const search = await searchOf(file);
    const at = (from: number, to: number): Promise<unknown> => tried(async () => (await search.names(from, to)).map(({ text, node }) => [text, node]));
    if (!(await at(0, names.length) instanceof EgmapError)) unseen.push(/search-(.*)\.egmap/.exec(file)![1]!);
    // Nothing in the pages says that a node is in the place of another.
    if (/node-twice|name-of-another/.test(file)) continue;
    for (const place of names.keys()) {
      const found = await at(place, place + 1);
      if (found instanceof EgmapError) continue;
      placed++;
      assert.deepEqual(found, [names[place]], `${file}: ${place}`);
    }
    // Nor that a bound hides the name after it.
    if (/bound-is-a-name/.test(file)) continue;
    for (const [text] of names) {
      const map = await openMap(await mapFile(file), CACHE);
      const found = await tried(async () => (await map.find!(text, ALL)).hits.filter(({ as }) => as !== "spelled").map(({ text, node }) => [text, node]));
      if (found instanceof EgmapError) wrong++;
      else {
        right++;
        assert.deepEqual(found, names.filter(([own]) => own.startsWith(text)), `${file}: ${text.slice(0, 20)}`);
      }
    }
  }
  // An error is that of its look-up: the next one in the same search can be right.
  assert.ok(placed > 400 && right > 100 && wrong > 100, `${placed} at their places`);
  assert.deepEqual(unseen.sort(), ["index-bound-is-a-name", "index-child", "name-of-another", "node-twice", "unnamed-between"]);
  t.diagnostic(`${placed} at their places, ${right} right, ${wrong} errors`);
});

test("a map without a search of its nodes has no such question", async () => {
  assert.equal((await opened("typed-without-search")).find, undefined);
  assert.equal((await opened("full")).find, undefined);
});
