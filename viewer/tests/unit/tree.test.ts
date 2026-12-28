// SPDX-License-Identifier: Apache-2.0 OR MIT
// Which regions are drawn in which, and what the lines refuse of a file that breaks a rule: a
// reader by ranges trusts no value (docs/spec/egmap.md § 9).

import assert from "node:assert/strict";
import test from "node:test";
import { Amounts } from "../../src/links/amounts.ts";
import { contentsOf, linksOf, outerOf } from "../../src/links/contents.ts";
import { Tree } from "../../src/links/tree.ts";
import type { Source } from "../../src/source/source.ts";
import { broken, graphSource, type Graph } from "./graph.ts";

const { signal } = new AbortController();
const at = { x: 0.5, y: 0.5 };

test("a region of more than 90 % of the radius around it is never drawn, and what it holds is in its place", async () => {
  for (const [part, isDrawn] of [[0.89, true], [0.9, true], [0.91, false], [0.94, false]] as const) {
    const r = Math.fround(0.4);
    const { source } = graphSource({
      nodes: 6, links: [[0, 1]], regions: [
        { parent: 0, ...at, r, from: 0, to: 6 }, { parent: 1, ...at, r: Math.fround(part * r - 1e-8), from: 0, to: 4 },
        { parent: 2, ...at, r: 0.1, from: 0, to: 2 },
      ],
    });
    const { regions, nodes, members } = await new Tree(source, signal).inside(1);
    assert.deepEqual([regions.map(({ id }) => id), nodes, members], isDrawn ? [[2], [[4, 6]], 3] : [[3], [[2, 4], [4, 6]], 5], `${part}`);
  }
});

const GRAPH: Graph = {
  nodes: 8, links: [[0, 1], [0, 2], [0, 4], [1, 6]],
  regions: [{ parent: 0, ...at, r: 0.3, from: 0, to: 4 }, { parent: 0, ...at, r: 0.2, from: 4, to: 8 }, { parent: 1, ...at, r: 0.1, from: 0, to: 2 }],
};

test("a value that no file may have is refused with the name of its array", async () => {
  const { source } = graphSource(GRAPH);
  const lines = {
    inside: (from: Source) => new Tree(from, signal).inside(1),
    region: (from: Source) => new Tree(from, signal).region(1),
    node: (from: Source) => linksOf(from, Amounts.of(from)!, 0, signal),
    outer: (from: Source) => outerOf(from, new Tree(from, signal), Amounts.of(from)!, 3, signal),
    contents: async (from: Source) => {
      const tree = new Tree(from, signal);
      return contentsOf(from, tree, Amounts.of(from)!, await tree.inside(1), signal);
    },
  };
  for (const ask of Object.values(lines)) await ask(source);
  for (const [name, array, place, value, why] of [
    // Region 2 is after region 1.
    ["inside", "regions.parent", 1, 2, /regions.parent: 2, the parent of 1, does not come before it/],
    ["region", "regions.disc", 5, 0, /regions.disc: the radius of region 1 is not above 0/],
    ["region", "regions.disc", 5, -0.1, /regions.disc: the radius/],
    ["region", "regions.disc", 5, NaN, /regions.disc: the radius/],
    // The row of node 0 is 0 to 3, and there are 8 entries in all.
    ["node", "adjacency.offsets", 0, 4n, /adjacency.offsets: it is no list of adjacency.targets/],
    ["node", "adjacency.offsets", 1, 9n, /adjacency.offsets: it is no list/],
    ["contents", "adjacency.offsets", 3, 9n, /adjacency.offsets: it is no list/],
    ["outer", "outer.offsets", 3, 9n, /outer.offsets: it is no list of outer.regions/],
    ["outer", "outer.offsets", 4, 9n, /outer.offsets: it is no list/],
    ["node", "adjacency.targets", 1, 1, /adjacency.targets: the links of node 0 do not increase/],
    ["node", "adjacency.targets", 2, 8, /adjacency.targets: the links of node 0 do not increase, or lead to no node/],
  ] as const) {
    await assert.rejects(lines[name](broken(source, array, place, value)), why, `${name}: ${array}[${place}] = ${value}`);
  }
});

test("a node is said to be in the outermost group that does not hold them all", async () => {
  const around = { parent: 0, ...at, r: 0.45, from: 0, to: 8 };
  const inner = GRAPH.regions.map((region) => ({ ...region, parent: region.parent + 1 }));
  for (const [regions, homes] of [
    [GRAPH.regions, [1, 1, 2]], [[around, ...inner], [2, 2, 3]], [[around], [1, 1, 1]], [[GRAPH.regions[0]!], [1, 1, 0]],
  ] as const) {
    const tree = new Tree(graphSource({ ...GRAPH, regions }).source, signal);
    assert.deepEqual(await Promise.all([0, 3, 7].map((position) => tree.homeOf(position))), homes);
  }
});
