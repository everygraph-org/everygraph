// SPDX-License-Identifier: Apache-2.0 OR MIT
// The selection and the address of a view, by the words of docs/api-sketch.md § 3.8.

import assert from "node:assert/strict";
import test from "node:test";
import { readAddress, writeAddress, type Address } from "../../src/view/address.ts";
import { clean, only, toggled, without, type Clause } from "../../src/view/selection.ts";
import type { Entity } from "../../src/view/view.ts";
import { sentenceOf, severalOf, type Called } from "../../src/words.ts";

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
  assert.deepEqual(clean([clause(a, "and not"), clause(b, "or"), clause(a, "or"), clause(b, "and")]), [clause(a, "or"), clause(b, "or"), clause(b, "and")]);
  // What is left after the first clause went adds, whatever it did before.
  assert.deepEqual(without([clause(a, "or"), clause(b, "and not")], clause(a, "or")), only(b));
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
