// SPDX-License-Identifier: Apache-2.0 OR MIT
// The search by a name: which names have a text in them, in which order, and how many there are.

import assert from "node:assert/strict";
import test from "node:test";
import type { Values } from "../../src/format/arrays.ts";
import { EgmapError } from "../../src/format/bytes.ts";
import { findAll, findersOf, matchOf, NEARNESS, type Finder, type Hit } from "../../src/links/search.ts";
import type { Source } from "../../src/source/source.ts";
import { openMap } from "../../src/source/static.ts";
import { mapFile } from "./expected.ts";

const { signal } = new AbortController();

/** A source of the names and the sizes of the groups, from 1 on, with what was asked of it. */
function named(names: readonly string[], sizes: readonly number[], spoil: (offsets: bigint[]) => void = () => {}): Source {
  const parts = ["", ...names].map((name) => Buffer.from(name));
  const offsets = [0n];
  for (const { length } of parts) offsets.push(offsets.at(-1)! + BigInt(length));
  spoil(offsets);
  const arrays: { [name: string]: Values } = {
    "regions.name.offsets": BigUint64Array.from(offsets), "regions.name.bytes": new Uint8Array(Buffer.concat(parts)), "regions.nodes": BigUint64Array.from([0, ...sizes], BigInt),
  };
  return {
    about: { regions: parts.length, arrays: new Map(Object.entries(arrays).map(([name, { length: count }]) => [name, { count }])) },
    values: (name: string, from: number, to: number) => Promise.resolve(arrays[name]!.slice(from, to)),
  } as unknown as Source;
}

test("a text is found whatever its case and the way its accents are written, and where it is in the name", () => {
  assert.deepEqual(matchOf("Harbour", "HARBOUR"), { nearness: NEARNESS.same, part: [0, 7] });
  assert.deepEqual(matchOf("Harbour east", "harb"), { nearness: NEARNESS.begins, part: [0, 4] });
  assert.deepEqual(matchOf("The harbour", "harb"), { nearness: NEARNESS.has, part: [4, 8] });
  assert.equal(matchOf("Harbour", "harbor"), null);
  assert.equal(matchOf("Re\u0301gion", "r\u00e9g")!.nearness, NEARNESS.begins);
  // The letters of this name are not at the places of those that were compared: nothing is marked, rather than another part.
  assert.deepEqual(matchOf("Re\u0301gion", "gion")!.part, [0, 0]);
  // One letter is longer in lower case and another one shorter with its accent: the two names have one length, and other places.
  assert.deepEqual([matchOf("\u0130e\u0301x", "\u00e9")!.part, matchOf("\u0130e\u0301x", "x")!.part], [[0, 0], [3, 4]]);
  // It is a text and no pattern.
  assert.equal(matchOf("abc", "a.c"), null);
});

test("of many names the nearest come first, of equals the largest, and the total counts all, over every block", async () => {
  const count = 10_000;
  const names = Array.from({ length: count }, (_, i) => (i % 3 === 0 ? `lend ${i}` : i % 3 === 1 ? "" : `x lend ${i}`));
  const sizes = Array.from({ length: count }, (_, i) => (i * 7919) % 10_007);
  names[9_000] = "Lend";
  const [finder] = findersOf(named(names, sizes)) as [Finder];
  assert.equal(finder.of, "groups");
  const { hits, total } = await finder.find("lend", 8, signal);
  const all = names.flatMap((name, i) => (name === "" ? [] : [{ name, id: i + 1, size: sizes[i]!, near: name === "Lend" ? 0 : name.startsWith("lend") ? 1 : 2 }]))
    .sort((a, b) => a.near - b.near || b.size - a.size || a.id - b.id);
  assert.equal(total, all.length);
  assert.deepEqual(hits.map(({ name, text, size }) => [name.id, text, size]), all.slice(0, 8).map(({ id, name, size }) => [id, name, size]));
  assert.deepEqual(await finder.find("nobody", 8, signal), { hits: [], total: 0 });
});

test("a map without names has nothing to search, and offsets that break the rule are said so", async () => {
  assert.deepEqual(findersOf(named(["", ""], [1, 1])), []);
  const [finder] = findersOf(named(["one", "two"], [1, 1], (offsets) => { offsets[2] = 99n; })) as [Finder];
  await assert.rejects(finder.find("one", 8, signal), EgmapError);
});

test("a node is found by its identifier, with its type, and never said to be the one where the map has cut that", async () => {
  const [numbers] = findersOf(await openMap(await mapFile("typed.egmap"), 1 << 20)) as [Finder];
  const [titles] = findersOf(await openMap(await mapFile("searched.egmap"), 1 << 20)) as [Finder];
  assert.deepEqual([numbers.of, titles.of], ["nodes", "nodes"]);
  const said = async (finder: Finder, text: string): Promise<unknown[]> => {
    const { hits, total } = await finder.find(text, 8, signal);
    return [total, ...hits.map(({ name, text, part: [from, to], nearness, type }) => [name.kind, name.id, type, text.slice(0, 7), text.slice(from, to).length, nearness])];
  };
  assert.deepEqual(await said(numbers, "1"), [3, ["node", 0, "user", "1", 1, NEARNESS.same], ["node", 4, "film", "1", 1, NEARNESS.same], ["node", 3, "user", "10", 1, NEARNESS.begins]]);
  assert.deepEqual(await said(numbers, "film:1"), [1, ["node", 4, "film", "1", 1, NEARNESS.same]]);
  // The other spellings come after those that begin so.
  assert.deepEqual(await said(titles, "roma"), [5, ["node", 1, null, "roma", 4, NEARNESS.same], ["node", 4, null, "roman", 4, NEARNESS.begins],
    ["node", 2, null, "ROMA", 4, NEARNESS.begins], ["node", 0, null, "Roma", 4, NEARNESS.begins], ["node", 3, null, "Romania", 4, NEARNESS.begins]]);
  const long = "Ä long title ".repeat(150);
  const { hits } = await titles.find(`${long}a`, 8, signal);
  assert.deepEqual(hits.map(({ text, nearness }) => [text.endsWith("…"), nearness]), [[true, NEARNESS.begins], [true, NEARNESS.begins]]);
});

test("two finders are joined by how near their names are, those of the groups first, with both totals", async () => {
  const hit = (kind: "region" | "node", id: number, nearness: Hit["nearness"], type: string | null = null): Hit =>
    ({ name: { kind, id }, text: "1", part: [0, 1], nearness, size: 1, type });
  const of = (of: Finder["of"], total: number, ...hits: Hit[]): Finder => ({ of, find: () => Promise.resolve({ hits, total }) });
  // Two nodes of two types have one number: both are there, each with its type.
  const { hits, total } = await findAll([
    of("groups", 40, hit("region", 1, NEARNESS.same), hit("region", 2, NEARNESS.has)), of("nodes", 2, hit("node", 7, NEARNESS.same, "user"), hit("node", 9, NEARNESS.same, "film")),
  ], "1", 3, signal);
  assert.equal(total, 42);
  assert.deepEqual(hits.map(({ name, type }) => [name.kind, name.id, type]), [["region", 1, null], ["node", 7, "user"], ["node", 9, "film"]]);
  assert.deepEqual(await findAll([], "1", 3, signal), { isAll: true, hits: [], total: 0 });

  // An index that is damaged or does not answer takes nothing from the groups.
  const lost: Finder = { of: "nodes", find: () => Promise.reject(new EgmapError("a page")) };
  const { isAll, ...left } = await findAll([of("groups", 40, hit("region", 1, NEARNESS.same)), lost], "1", 3, signal);
  assert.deepEqual([isAll, left.total, left.hits.map(({ name }) => name.id)], [false, 40, [1]]);
  await assert.rejects(findAll([lost, lost], "1", 3, signal), EgmapError);
});

test("a space at an end of the text is of an identifier that has it, and else of nothing", async () => {
  const names = ["a", " b", "c "];
  const find: Source["find"] = (text) => {
    const hits = names.flatMap((name, node) => (name.startsWith(text) ? [{ node, text: name, isWhole: true, type: null, as: "same" as const }] : []));
    return Promise.resolve({ hits, total: hits.length });
  };
  const source = named(["b", "c d"], [1, 1]);
  const all = async (text: string): Promise<[string[], number]> => {
    const { hits, total } = await findAll(findersOf({ ...source, find }), text, 8, signal);
    return [hits.map(({ name: { kind, id } }) => `${kind} ${id}`).sort(), total];
  };
  assert.deepEqual(await all(" b"), [["node 1", "region 1"], 2]);
  assert.deepEqual(await all("c "), [["node 2", "region 2"], 2]);
  assert.deepEqual(await all(" a "), [["node 0"], 1]);
});
