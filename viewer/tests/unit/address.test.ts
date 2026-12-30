// SPDX-License-Identifier: Apache-2.0 OR MIT
// The selection and the address of a view, by the words of docs/api-sketch.md § 3.8.

import assert from "node:assert/strict";
import test from "node:test";
import type { MapHandle } from "../../src/core/map.ts";
import { coloured, idOf, writtenColour } from "../../src/page/state.ts";
import type { About } from "../../src/source/source.ts";
import { readAddress, writeAddress, type Address } from "../../src/view/address.ts";
import { clean, only, resolved, toggled, without, type Clause, type Span } from "../../src/view/selection.ts";
import type { Entity } from "../../src/view/view.ts";
import { NOTICE, sentenceOf, severalOf, type Called } from "../../src/words.ts";

const NONE: Address = { of: null, view: null, clauses: [], links: "automatic", colour: 1 };

test("a link has each clause in its order, and is read as it was written", () => {
  for (const [text, clauses] of [
    // The example of the section: (5 or 10) and not 5.2.
    ["select=5&also=10&not=5.2", [["5", "or"], ["10", "or"], ["5.2", "and not"]]],
    ["select=5&also=10,n7&and=3&also=4", [["5", "or"], ["10", "or"], ["n7", "or"], ["3", "and"], ["4", "or"]]],
    ["select=n17", [["n17", "or"]]],
  ] as const) {
    const address: Address = { ...NONE, clauses: clauses.map(([key, join]) => ({ key, join })) };
    assert.equal(writeAddress(address), text);
    assert.deepEqual(readAddress(text), address);
  }
  const all: Address = { of: "0badf00d", view: { x: 0.25, y: 0.625, zoom: 3.5 }, clauses: [{ key: "5", join: "or" }], links: "none", colour: "a & b = c #é" };
  assert.deepEqual(readAddress(writeAddress(all)), all);
  assert.equal(writeAddress(NONE), "");
  assert.equal(writeAddress({ ...NONE, of: "0badf00d", links: "selection" }), "links=selection");
  for (const [text, colour] of [["level=2", 2], ["layer=2", "2"], ["layer=a%20%26%20b", "a & b"], ["layer=", ""]] as const) {
    assert.equal(writeAddress({ ...NONE, of: "0badf00d", colour }), text);
    assert.equal(readAddress(text).colour, colour);
  }
  assert.equal(readAddress("level=1").colour, 1);
});

test("a layer comes back from what an address calls it, whatever the titles are, and a colour that the map has not is that of the groups", () => {
  // Two layers have one title, and a third one has the name of the second as its title.
  const layers = new Map([["l1", { title: "risk" }], ["l2", { title: "risk" }], ["l3", { title: "l2" }], ["l4", { title: "l4" }], ["l5", { title: "age" }]]);
  const map = { source: { about: { metadata: { layers, levels: [{}, {}] } } } } as unknown as MapHandle;
  for (const colour of [...layers.keys(), 1, 2]) assert.deepEqual(coloured(map, writtenColour(map, colour)), { colour, notice: null });
  assert.deepEqual([...layers.keys()].map((name) => writtenColour(map, name)), ["risk", "l2", "l3", "l4", "age"]);
  for (const colour of [0, 1.5, 3, "speed"]) assert.deepEqual(coloured(map, colour), { colour: 1, notice: NOTICE.noColour });
  // Why the rest of a link does not hold says more.
  assert.equal(coloured(map, 3, NOTICE.otherMap).notice, NOTICE.otherMap);
});

test("a view in a link is that of the screen to a tenth of a pixel, at every zoom", () => {
  for (const zoom of [-1.37, 0, 5.123, 20.99]) {
    const view = { x: 0.123456789012345, y: 0.987654321098765, zoom };
    const { x, y, zoom: said } = readAddress(writeAddress({ ...NONE, view })).view!;
    const k = 256 * 2 ** zoom;
    assert.ok(Math.abs(x - view.x) * k <= 0.1 && Math.abs(y - view.y) * k <= 0.1 && Math.abs(said - zoom) <= 0.005, `zoom ${zoom}: ${x} ${y} ${said}`);
  }
});

test("what is no part of an address is left out, and the rest is read", () => {
  assert.deepEqual(readAddress("view=1,2&links=all&toString=3&select=&also=5,,6"), { ...NONE, clauses: [{ key: "5", join: "or" }, { key: "6", join: "or" }] });
  for (const view of ["", "1,2,x", "1,2,Infinity", "1,2,3,4", ",,"]) assert.equal(readAddress(`view=${view}`).view, null, view);
});

test("a link names the graph and all that its tree was made with, and nothing that leaves the tree as it is", () => {
  type Made = { readonly [key: string]: unknown };
  const source: Made = { graph: "ab", nodes: 9n, view: null, hierarchy: { from: "result", algorithm: "eg-communities" }, weight: { kind: "pairs" }, layout: { kind: "discs" }, seed: 1n, engine: "0.2" };
  const about: Made = { nodes: 9, regions: 3, edges: 8n, summary: 0, maxZoom: 2, tileCount: 5 };
  const id = (inAbout: Made = {}, inSource: Made = {}, metadata: Made = {}): string =>
    idOf({ ...about, ...inAbout, metadata: { name: "a", levels: [], ...metadata, source: { ...source, ...inSource } } } as unknown as About);
  const others = [
    id(), id({ regions: 4 }), id({}, { graph: "cd" }), id({}, { view: [{ nodes: "x > 1" }] }), id({}, { hierarchy: { from: "column" } }),
    id({}, { weight: { kind: "sum", column: "amount" } }), id({}, { weight: { kind: "sum", column: "value" } }), id({}, { layout: { kind: "force" } }), id({}, { seed: 2n }),
  ];
  assert.equal(new Set(others).size, others.length, others.join());
  assert.equal(id({}, { engine: "0.3" }, { name: "b" }), id());
});

const thing = (kind: Entity["kind"], id: number): Entity => ({ kind, id });
const clause = (value: Entity, join: Clause["join"]): Clause => ({ kind: "point", value, join });

test("a thing is added once and taken away by the same gesture, and the first clause always adds", () => {
  const [a, b, node] = [thing("region", 1), thing("region", 2), thing("node", 1)];
  const two = toggled(only(a), b);
  assert.deepEqual(two, [clause(a, "or"), clause(b, "or")]);
  assert.deepEqual(toggled(two, a), only(b));
  assert.deepEqual(toggled(only(a), a), []);
  // A node inside a group is another clause, also with the same number.
  assert.deepEqual(toggled(only(a), node), [clause(a, "or"), clause(node, "or")]);
});

test("a clause is left out only where that changes nothing, and what is taken from nothing is nothing", () => {
  const [a, b] = [thing("region", 1), thing("region", 2)];
  // "select=1&and=2&also=1" is the first group again.
  const again = [clause(a, "or"), clause(b, "and"), clause(a, "or")];
  assert.deepEqual(clean(again), again);
  assert.deepEqual(clean([clause(a, "or"), clause(b, "or"), clause(a, "or"), clause(b, "and"), clause(a, "and not"), clause(b, "and")]),
    [clause(a, "or"), clause(b, "or"), clause(b, "and"), clause(a, "and not")]);
  // Without the group that it was taken from, the other one is not what is left.
  assert.deepEqual(without([clause(a, "or"), clause(b, "and not")], 0), []);
  assert.deepEqual(without([clause(a, "or"), clause(b, "and")], 0), only(b));
  assert.deepEqual(without(again, 2), again.slice(0, 2));
  assert.deepEqual(clean([clause(a, "and not"), clause(b, "or")]), only(b));

  const joins = ["or", "and", "and not"] as const;
  const spans: Span[] = [[0, 6], [3, 9], [4, 5]];
  const nodesOf = (all: readonly Clause[]): string => String(resolved(all.map(({ join }) => join), all.map(({ value }) => spans[value.id]!)));
  for (let made = 0; made < 9 ** 4; made++) {
    const all = [0, 1, 2, 3].map((i) => Math.floor(made / 9 ** i) % 9).map((n) => clause(thing("region", n % 3), joins[Math.floor(n / 3)]!));
    const kept = clean(all);
    // The first one that does not take away adds.
    const from = all.findIndex(({ join }) => join !== "and not");
    const meant = all.slice(from < 0 ? all.length : from).map((one, i): Clause => (i === 0 ? { ...one, join: "or" } : one));
    assert.equal(nodesOf(kept), nodesOf(meant), JSON.stringify(all));
    assert.deepEqual(clean(kept), kept);
  }
});

test("several are said as a person picked them, and what takes nodes away in other words", () => {
  const called = (more: Partial<Called>): Called => ({ kind: "group", id: 1, name: null, isGiven: false, groups: 0, nodes: 9, ...more });
  const [hub, bridge, given] = [called({ name: "Lending hub" }), called({ name: "Bridge 7" }), called({ name: "Vaults", isGiven: true })];
  const [named, node] = [called({ kind: "node", name: "Ada", nodes: 1 }), called({ kind: "node", id: 17, nodes: 1 })];
  const said = (...clauses: (readonly [Called, Clause["join"]])[]): readonly string[] => {
    const all = clauses.map(([called, join]) => ({ called, join }));
    return [severalOf(all), sentenceOf(all)];
  };
  assert.deepEqual(said([hub, "or"], [bridge, "or"]), ["2 groups", "The group of Lending hub and the group of Bridge 7."]);
  assert.deepEqual(said([hub, "or"], [named, "or"], [node, "or"], [node, "or"]), ["1 group and 3 nodes", "The group of Lending hub, node Ada, node 17 and node 17."]);
  assert.deepEqual(said([hub, "or"], [bridge, "or"], [given, "and"], [node, "and not"]),
    ["a part of 2 groups", "The group of Lending hub and the group of Bridge 7; of these, only those in the group Vaults; without node 17."]);
  assert.deepEqual(said([called({ kind: "small", groups: 12 }), "or"], [called({ kind: "ungrouped" }), "or"]), ["12 groups and the nodes in no group", "12 small groups and the nodes in no group."]);
});
