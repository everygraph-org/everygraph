// SPDX-License-Identifier: Apache-2.0 OR MIT
// A node is found by its identifier: every name of the maps of viewer/check.sh against what
// tools/egmap.py reads of them, and the requests that this takes of a server.

import assert from "node:assert/strict";
import { readdir } from "node:fs/promises";
import { test, type TestContext } from "node:test";
import { EgmapError } from "../../src/format/bytes.ts";
import type { NodeHits } from "../../src/format/search.ts";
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
      const { hits, total, spelled } = await map.find!(text, ALL);
      // A longer text than the map keeps is that of all that begin alike.
      const begins = names.filter(([own]) => own.startsWith(text) || (Buffer.byteLength(own) > 1024 && text.startsWith(own)));
      assert.deepEqual(hits.filter(({ as }) => as !== "spelled").map(({ text, node }) => [text, node]), begins, text);
      assert.equal(total - spelled!, begins.length, text);
      for (const { as, text: own, isWhole } of hits) {
        assert.equal(isWhole, Buffer.byteLength(own) <= 1024, own);
        if (as !== "spelled") assert.equal(as === "same", own === text && isWhole, `${own} for ${text}`);
      }
      const few = await map.find!(text, 1);
      assert.deepEqual(few.hits, hits.slice(0, 1), text);
      if (begins.length > 0) assert.deepEqual([few.total, few.spelled], [begins.length, null], text);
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

test("other spellings come after the text as it is written, while the list has room", async () => {
  const map = await opened("searched");
  const find = async (text: string, most: number): Promise<[string[], number, number | null]> => {
    const found = await map.find!(text, most);
    return [said(found), found.total, found.spelled];
  };
  const roma = ["same roma", "begins roman", "spelled ROMA", "spelled Roma", "spelled Romania"];
  assert.deepEqual(await find("roma", ALL), [roma, 5, 3]);
  assert.deepEqual(await find("roma", 3), [roma.slice(0, 3), 5, 3]);
  assert.deepEqual(await find("roma", 2), [roma.slice(0, 2), 2, null]);
  assert.deepEqual(await find("rOMa", ALL), [["spelled roma", "spelled roman", "spelled ROMA", "spelled Roma", "spelled Romania"], 5, 5]);
  // A letter and its accent apart.
  assert.deepEqual(await find("zu\u0308", ALL), [["spelled zürich", "spelled Zürich"], 2, 2]);
  assert.deepEqual(await find("\ud83d", ALL), [[], 0, null], "half of a character");
});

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
  let [right, wrong] = [0, 0];
  for (const file of await readdir(new URL("maps/", OUT))) {
    // Nothing in the pages says that a node is in the place of another.
    if (!file.startsWith("refused-whole-search-") || /node-twice|name-of-another/.test(file)) continue;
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
  assert.ok(right > 100 && wrong > 100);
  t.diagnostic(`${right} right, ${wrong} errors`);
});

test("a map without a search of its nodes has no such question", async () => {
  assert.equal((await opened("typed-without-search")).find, undefined);
  assert.equal((await opened("full")).find, undefined);
});
