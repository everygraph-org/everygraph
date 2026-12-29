// SPDX-License-Identifier: Apache-2.0 OR MIT
// The words that a reader finds, and those that they must not.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { isolated, linkCount, nameOf, ofGroup, ofNode, ofSplit, ofWhole, PANEL, said, titleOf, type Called, type WholeSaid } from "../../src/words.ts";

const called = (more: Partial<Called> = {}): Called => ({ kind: "group", id: 1, name: "ann", isGiven: false, groups: 0, nodes: 40, ...more });
const most = { called: called(), part: "12 %", others: 0, column: null };

test("no word for the reader is one of the format or of the code", () => {
  const code = readFileSync(new URL("../../src/words.ts", import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\/|\/\/.*/g, "");
  assert.ok(code.includes("Largest groups") && code.length > 5000);
  assert.deepEqual(code.match(/region|\bedges?\b|expected|aggregate|communit/gi) ?? [], []);
});

test("a circle has its own name, that of its main node, or how much it holds", () => {
  const forms = [
    called(), called({ isGiven: true }), called({ name: null }), called({ name: null, nodes: 1 }), called({ kind: "small", name: null, groups: 2731 }),
    called({ kind: "small", name: null, groups: 1 }), called({ kind: "ungrouped", name: null }), called({ kind: "node", isGiven: true }), called({ kind: "node", name: null, id: 7 }),
  ];
  assert.deepEqual(forms.map((one) => nameOf(one)), ["ann", "ann", "Group of 40 nodes", "Group of 1 node", "2,731 small groups", "1 small group", "Nodes in no group", "ann", "node 7"]);
  assert.deepEqual(forms.map(said), ["the group of ann", "the group ann", "a group of 40 nodes", "a group of 1 node", "2,731 small groups", "1 small group", "the nodes in no group", "ann", "node 7"]);
  assert.equal(PANEL.both(called({ name: null }), called({ name: null, nodes: 1200 })), "Groups of 40 and 1,200 nodes");
  assert.equal(PANEL.both(called(), called({ name: null })), "ann and Group of 40 nodes");
});

test("where nothing beside it says so, a group with a number or a hash for a name is said to be a group", () => {
  const hash = "0x28c6c06298d514db089934071355e5743bf21d60";
  const [people, number, address] = [called(), called({ name: "376496" }), called({ name: hash })];
  assert.deepEqual([people, number, address, called({ name: "12", isGiven: true }), called({ name: null })].map((one) => titleOf(one)),
    ["ann", "Group of 376496", `Group of ${hash}`, "Group 12", "Group of 40 nodes"]);
  assert.equal(titleOf(address, true), "Group of 0x28c6…1d60");
  // A word of the letters of a hash is a word, and a node is no group.
  assert.deepEqual([titleOf(called({ name: "facade" })), titleOf(called({ name: "376496", kind: "node" }))], ["facade", "376496"]);
  assert.deepEqual([people, number].map(PANEL.kind), ["Group of", "Group"]);
});

test("the sentence of the whole map is right for each kind of graph", () => {
  const whole = (more: Partial<WholeSaid> = {}): string =>
    ofWhole({ nodes: 90, groups: 3, small: 0, isOne: false, links: linkCount(100), inside: "82 %", column: null, ...more });
  assert.equal(whole(), "82 % of the links stay inside a group.");
  assert.equal(whole({ column: "minutes" }), "82 % of the links stay inside a group, by minutes.");
  assert.equal(whole({ small: 2 }), "82 % of the links stay inside the groups that are drawn one by one.");
  assert.equal(whole({ inside: "under 1 %" }), "Under 1 % of the links stay inside a group.");
  assert.equal(whole({ small: 3 }), "All its groups are small, and one circle stands for them.");
  assert.equal(whole({ links: linkCount(0) }), "It has no links, so nothing joins the groups.");
  assert.equal(whole({ groups: 1, isOne: true, links: linkCount(5) }), "All its nodes are in one group.");
  assert.equal(whole({ groups: 1, isOne: true, links: linkCount(0) }), "All its nodes are in one group. It has no links.");
  assert.equal(whole({ groups: 0 }), "This graph has nodes, and none of them is in a group.");
  assert.equal(whole({ links: null }), "A summary: it has the groups, and no single node or link.");
  assert.equal(whole({ nodes: 0, groups: 0 }), "This graph has no nodes.");
});

test("a split says how strong it is, or that nobody computed it, and what is not split says nothing", () => {
  assert.equal(ofSplit(null, true), "The strength of the groups and of their splits was not computed.");
  assert.equal(ofSplit(null, false), "");
  assert.equal(ofSplit({ isWeak: true, bits: [1234567.4, 1230000] }, false),
    "Its split into smaller groups is weak: 1,234,567 bits describe the links with it, and 1,230,000 without it.");
  assert.equal(ofSplit({ isWeak: false, bits: [1000.5, 1200.25] }, true),
    "The split into these groups is not weak: 1,001 bits describe the links with it, and 1,200 without it.");
  assert.equal(ofSplit({ isWeak: false, bits: [0, 0] }, false), "");
});

test("the sentence of a group says how large it is and what it is joined to most", () => {
  assert.equal(ofGroup(called(), 100, most), "40 nodes, 40 % of the graph. Most joined to the group of ann: 12 % of its links to the outside.");
  assert.equal(ofGroup(called({ name: null }), 100, { ...most, column: "minutes" }), "40 % of the graph. Most joined to the group of ann: 12 % of its links to the outside, by minutes.");
  assert.equal(ofGroup(called(), 100, { ...most, others: 2 }), "40 nodes, 40 % of the graph. Most joined to the group of ann and, as much, to 2 others: 12 % of its links to the outside each.");
  assert.equal(ofGroup(called({ nodes: 100 }), 100, null), "100 nodes, 100 % of the graph. Nothing outside is joined to it.");
  assert.equal(ofGroup(called({ kind: "small", name: null, groups: 5 }), 100, undefined), "40 nodes, 40 % of the graph, in groups too small to be drawn one by one.");
});

test("the sentence of a node says where it is and what it is joined to most", () => {
  assert.equal(ofNode(called(), false, most), "In the group of ann. Most joined to the group of ann: 12 % of its links.");
  assert.equal(ofNode(called(), true, null), "The main node of its group, which has 40 nodes. No other node is joined to it.");
  assert.equal(ofNode(called({ kind: "small", name: null, groups: 5 }), false, undefined), "In one of 5 small groups.");
  assert.equal(ofNode(called({ kind: "ungrouped", name: null }), false, null), "In no group. No other node is joined to it.");
  assert.equal(ofNode(called({ kind: "small", name: null, groups: 1 }), false, undefined), "In a small group.");
  assert.equal(ofNode(called({ nodes: 1 }), false, null), "In a group of its own. No other node is joined to it.");
  assert.equal(ofNode(called({ nodes: 1 }), true, most), "In a group of its own. Most joined to the group of ann: 12 % of its links.");
  assert.equal(ofNode(null, false, undefined), "");
});

test("a name of a file changes the order of its own characters alone, and one that changes none stays as it is", () => {
  const [open, close] = ["\u2068", "\u2069"];
  assert.deepEqual(["ann", "Größe 7", "地図", "\u202e25", "a\u2069\u202eb", "שלום", "a\nb", "a\u2029b"].map(isolated),
    ["ann", "Größe 7", "地図", `${open}25${close}`, `${open}ab${close}`, `${open}שלום${close}`, "a\nb", `${open}ab${close}`]);
  const turned = called({ name: "\u202eann" });
  for (const text of [nameOf(turned), titleOf(turned), said(turned), said({ ...turned, kind: "node" }), PANEL.both(turned, called()), ofGroup(turned, 100, { ...most, called: turned })]) {
    assert.ok(!text.includes("\u202e"), text);
  }
  assert.equal(said(turned), `the group of ${open}ann${close}`);
});

test("one thing is said to be one", () => {
  assert.match(PANEL.unlisted("1", true), /^1 more is not listed: it leads to a single node$/);
  assert.match(PANEL.unlisted("2", false), /^2 more are not listed: they lead to single nodes/);
});
