// SPDX-License-Identifier: Apache-2.0 OR MIT
// The lines of whole maps: what holds of them in every view, whatever the tiles are.

import assert from "node:assert/strict";
import { readdir } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { NEVER, type Tile } from "../../src/format/tile.ts";
import { everyLine } from "../../src/links/layer.ts";
import type { Line, LineLayer, Lit } from "../../src/links/line.ts";
import { tilesOf } from "../../src/load/loader.ts";
import type { Source } from "../../src/source/source.ts";
import { openMap } from "../../src/source/static.ts";
import { mapFile, OUT } from "./expected.ts";
import { graphSource, graphTile, type Graph } from "./graph.ts";

const SIZE = { width: 900, height: 700 };
/** More would take minutes, and each map has the same few kinds of region. */
const MOST_NODES = 20_000;

const names = (await readdir(fileURLToPath(new URL("maps/", OUT)))).filter((name) => name.endsWith(".egmap") && !name.startsWith("refused-"));

/** The tiles that a view asks for; the nearest one above in the place of one that is not there. */
async function tilesAt(source: Source, x: number, y: number, zoom: number): Promise<Tile[]> {
  const found = await Promise.all(tilesOf({ x, y, zoom }, SIZE, source.about).map(async ([z, i, j]) => {
    for (let up = 0; ; up++) {
      const tile = await source.tile(z - up, i >>> up, j >>> up);
      if (tile !== null) return tile;
    }
  }));
  return [...new Set(found)];
}

/** Every line of these tiles, once nothing more comes. */
const linesAt = async (source: Source, tiles: readonly Tile[], zoom: number): Promise<readonly Line[]> =>
  (await litAt(source, tiles, zoom, null)).lines;

/** The same, with what is lit with this under the pointer. */
async function litAt(
  source: Source, tiles: readonly Tile[], zoom: number, what: Parameters<LineLayer["lit"]>[0],
): Promise<{ lines: readonly Line[]; lit: Lit | null }> {
  let told = Promise.withResolvers<void>();
  const layer = everyLine(source, () => told.resolve());
  let [lines, lit] = [layer.of(tiles, zoom), layer.lit(what)];
  while (!layer.isSettled) {
    await told.promise;
    told = Promise.withResolvers();
    [lines, lit] = [layer.of(tiles, zoom), layer.lit(what)];
  }
  assert.equal(layer.failure, undefined);
  layer.stop();
  return { lines, lit };
}

const nameOf = ({ ends: [a, b] }: Line): string => `${a.kind} ${a.id} - ${b.kind} ${b.id}`;

async function* maps(): AsyncGenerator<[name: string, source: Source]> {
  for (const name of names) {
    const source = await openMap(await mapFile(name), 1 << 26);
    if (source.about.nodes <= MOST_NODES) yield [name, source];
  }
}

test("a line is the same whichever tiles have its two ends", async () => {
  let compared = 0;
  for await (const [name, source] of maps()) {
    const zoom = Math.min(2, source.about.maxZoom);
    const all = new Map((await linesAt(source, await tilesAt(source, 0.5, 0.5, zoom), zoom)).map((line) => [nameOf(line), line]));
    for (const [x, y] of [[0.3, 0.3], [0.7, 0.6]] as const) {
      for (const line of await linesAt(source, await tilesAt(source, x, y, zoom), zoom)) {
        const same = all.get(nameOf(line));
        if (same === undefined) continue;
        assert.deepEqual(line, same, `${name}: ${nameOf(line)}`);
        compared++;
      }
    }
  }
  assert.ok(compared > 0);
});

test("going closer takes no line away but a band, and that for its links", async () => {
  let seen = 0;
  for await (const [name, source] of maps()) {
    if (source.about.maxZoom === 0) continue;
    const lines = async (zoom: number): Promise<readonly Line[]> => linesAt(source, await tilesAt(source, 0.5, 0.5, zoom), zoom);
    for (let zoom = 0; zoom < source.about.maxZoom; zoom++) {
      const [far, near] = [await lines(zoom), new Map((await lines(zoom + 1)).map((line) => [nameOf(line), line]))];
      const tiles = await tilesAt(source, 0.5, 0.5, zoom + 1);
      const here = new Set(tiles.flatMap(({ regions, nodes }) => [...Array.from(regions.id, (id) => `region ${id}`), ...Array.from(nodes.id, (id) => `node ${id}`)]));
      for (const line of far) {
        if (line.last !== NEVER) assert.ok(line.ends.some(({ kind }) => kind === "region"), `${name}: ${nameOf(line)} goes`);
        if (!line.ends.every(({ kind, id }) => here.has(`${kind} ${id}`)) || line.last <= zoom + 1) continue;
        seen++;
        assert.deepEqual(near.get(nameOf(line))?.first, line.first, `${name}: ${nameOf(line)} at zoom ${zoom}`);
      }
    }
  }
  assert.ok(seen > 0);
});

test("a region has its lines while 262,144 entries say them all, and none with one more", async () => {
  // Two nodes that one link joins, of which the first has all other links of the map.
  const graph = (far: number): Graph => ({
    nodes: 2 + far, maxZoom: 6,
    regions: [{ parent: 0, x: 0.3, y: 0.5, r: 0.2, from: 0, to: 2 }, { parent: 0, x: 0.7, y: 0.5, r: 0.2, from: 2, to: 2 + far }],
    links: [[0, 1], ...Array.from({ length: far }, (_, i) => [0, 2 + i] as const)],
    place: (node) => (node === 0 ? [0.25, 0.5] : node === 1 ? [0.35, 0.5] : [0.7, 0.5]),
  });
  for (const [entries, isThere] of [[262_144, true], [262_145, false]] as const) {
    // The link inside is an entry of both of its nodes.
    const made = graph(entries - 2);
    const lines = await linesAt(graphSource(made).source, [graphTile(made, [0, 1])], 0);
    assert.equal(lines.some((line) => nameOf(line) === "node 0 - node 1"), isThere, `${entries} entries`);
  }
});

test("a band gives way to its links over 16,384 nodes, and never over one more", async () => {
  for (const [nodes, isEnding] of [[16_384, true], [16_385, false]] as const) {
    const graph: Graph = {
      nodes, maxZoom: 6, links: [[0, nodes - 1]],
      regions: [{ parent: 0, x: 0.25, y: 0.5, r: 0.2, from: 0, to: 8192 }, { parent: 0, x: 0.75, y: 0.5, r: 0.2, from: 8192, to: nodes }],
    };
    const lines = await linesAt(graphSource(graph).source, [graphTile(graph, [0, nodes - 1])], 6);
    const band = lines.find((line) => nameOf(line) === "region 1 - region 2")!;
    assert.equal(band.last < NEVER, isEnding, `${nodes} nodes`);
    const link = lines.find((line) => nameOf(line) === `node 0 - node ${nodes - 1}`);
    assert.equal(link?.first, isEnding ? band.last : undefined, `${nodes} nodes: the link comes where the band goes`);
  }
});

/** Nodes around the first one, which has the middle, in one region with the whole graph. */
const star = (leaves: number, more: Partial<Graph> = {}): Graph => ({
  nodes: leaves + 1, maxZoom: 6, regions: [{ parent: 0, x: 0.5, y: 0.5, r: 0.45, from: 0, to: leaves + 1 }],
  links: Array.from({ length: leaves }, (_, i) => [0, i + 1] as const),
  place: (node) => (node === 0 ? [0.5, 0.5]
    : [0.5 + 0.3 * Math.cos(2 * Math.PI * node / leaves), 0.5 + 0.3 * Math.sin(2 * Math.PI * node / leaves)]),
  ...more,
});

test("a node has 105 lines in its leaf, and each other neighbour without another link a dash from its own side", async () => {
  for (const leaves of [105, 106, 400]) {
    // The last leaf has a link to the one before it too: it has no dash.
    const plain = star(leaves);
    const graph = { ...plain, links: [...plain.links, [leaves - 1, leaves] as const] };
    const lines = await linesAt(graphSource(graph).source, [graphTile(graph)], 6);
    const whole = lines.filter(({ isDash }) => !isDash);
    const dashes = lines.filter(({ isDash }) => isDash);
    assert.equal(whole.filter(({ ends }) => ends.some(({ id }) => id === 0)).length, 105, `${leaves} leaves`);
    const without = new Set(Array.from({ length: leaves }, (_, i) => i + 1));
    for (const { ends } of whole) for (const { id } of ends) if (ends.some((end) => end.id === 0)) without.delete(id);
    without.delete(leaves - 1);
    without.delete(leaves);
    assert.deepEqual(new Set(dashes.map(({ ends }) => ends[0].id)), without);
    assert.ok(dashes.every(({ ends }) => ends[1].id === 0));
  }
});

test("an arrow has its head where more goes in, and two when the smaller amount is half of the larger", async () => {
  const cases = [
    [5n, null, ["none", "head"]], [null, 5n, ["head", "none"]], [10n, 4n, ["none", "head"]], [10n, 5n, ["head", "head"]],
    [4n, 10n, ["head", "none"]], [7n, 7n, ["head", "head"]],
  ] as const;
  const graph = star(cases.length, {
    isDirected: true, hasAmounts: true, links: cases.map(([there, back], i) => [0, i + 1, there, back] as const),
  });
  const lines = await linesAt(graphSource(graph).source, [graphTile(graph)], 6);
  for (const [i, [there, back, marks]] of cases.entries()) {
    const line = lines.find(({ ends }) => ends[1].id === i + 1)!;
    assert.deepEqual([line.marks, line.amount], [marks, (there ?? 0n) + (back ?? 0n)], `${there} and ${back}`);
  }
});

test("a negative amount makes the lines go by the pairs, and is still what a line says", async () => {
  const graph = star(3, { hasAmounts: true, links: [[0, 1, -5n], [0, 2, 9n], [0, 3, 2n]] });
  const lines = await linesAt(graphSource(graph).source, [graphTile(graph)], 6);
  assert.deepEqual(new Set(lines.map(({ width }) => width)), new Set([1.5]));
  assert.deepEqual(lines.map(({ amount }) => amount).sort(), [-5n, 2n, 9n].sort());
});

/** Two regions in one, and a third beside it; their nodes have links across. */
const nested: Graph = {
  nodes: 40, maxZoom: 8,
  regions: [
    { parent: 0, x: 0.3, y: 0.5, r: 0.25, from: 0, to: 20 }, { parent: 0, x: 0.8, y: 0.5, r: 0.14, from: 20, to: 40 },
    { parent: 1, x: 0.2, y: 0.5, r: 0.1, from: 0, to: 10 }, { parent: 1, x: 0.42, y: 0.5, r: 0.1, from: 10, to: 20 },
  ],
  links: [[0, 1], [0, 10], [0, 11], [1, 12], [0, 20], [0, 21], [2, 22], [10, 23], [20, 21]],
  place: (node) => [[0.2, 0.42, 0.8, 0.8][Math.floor(node / 10)]! + 0.05 * Math.cos(node), 0.5 + 0.05 * Math.sin(node)],
};

test("under the pointer a region has a line to all that pairs join it to, inside its parent and outside", async () => {
  const lit = async (id: number, zoom: number): Promise<(readonly [string, string])[]> => {
    const { lit } = await litAt(graphSource(nested).source, [graphTile(nested)], zoom, { kind: "region", id });
    return lit!.lines.toReversed().map((line, i) => [nameOf(line), lit!.amounts[i]!.text] as const);
  };
  // The inner one: three links to its sibling, and three to the region beside its parent.
  assert.deepEqual((await lit(3, 1)).sort(), [["region 3 - region 2", "3"], ["region 3 - region 4", "3"]]);
  assert.deepEqual(await lit(1, 1), [["region 1 - region 2", "4"]]);
});

test("under the pointer a node has all its links: to each node of an open region, and to a closed region together", async () => {
  const lit = async (zoom: number): Promise<string[]> => {
    const { lit } = await litAt(graphSource(nested).source, [graphTile(nested)], zoom, { kind: "node", id: 0 });
    return lit!.lines.map((line, i) => `${nameOf(line)}: ${lit!.amounts.at(-1 - i)!.text}`).sort();
  };
  const [near, far] = [await lit(8), await lit(0)];
  assert.deepEqual(near, ["node 0 - node 10: 1", "node 0 - node 11: 1", "node 0 - node 1: 1", "node 0 - node 20: 1", "node 0 - node 21: 1"]);
  assert.deepEqual(far, ["node 0 - node 1: 1", "node 0 - region 2: 2", "node 0 - region 4: 2"]);
});

test("each link has one mark at every scale: its own line, a band, or none in a closed region", async () => {
  const { source } = graphSource(nested);
  const lines = await linesAt(source, [graphTile(nested)], 8);
  const holds = ({ kind, id }: Line["ends"][number], node: number): boolean => {
    if (kind === "node") return id === node;
    const { from, to } = nested.regions[id - 1]!;
    return from <= node && node < to;
  };
  for (let zoom = 0; zoom <= 12; zoom += 0.25) {
    const there = lines.filter(({ first, last }) => first <= zoom && zoom < last);
    for (const [a, b] of nested.links) {
      const marks = there.filter(({ ends: [from, to] }) => (holds(from, a) && holds(to, b)) || (holds(from, b) && holds(to, a)));
      assert.ok(marks.length <= 1, `zoom ${zoom}: ${a} - ${b} has ${marks.map(nameOf).join(", ")}`);
      if (zoom === 12) assert.equal(marks.length, 1, `${a} - ${b} has no mark near by`);
    }
  }
});

test("a node with 262,144 links lights them all; with one more, none, and its degree is said", async () => {
  for (const [links, isAll] of [[262_144, true], [262_145, false]] as const) {
    // The node is with a second one in its own region, and all others are in a closed one.
    const graph: Graph = {
      nodes: links + 1, maxZoom: 0,
      regions: [{ parent: 0, x: 0.3, y: 0.5, r: 0.2, from: 0, to: 2 }, { parent: 0, x: 0.7, y: 0.5, r: 0.15, from: 2, to: links + 1 }],
      links: Array.from({ length: links }, (_, i) => [0, i + 1] as const),
      place: (node) => (node === 0 ? [0.25, 0.5] : node === 1 ? [0.35, 0.5] : [0.7, 0.5]),
    };
    const { source, asked } = graphSource(graph);
    const { lit } = await litAt(source, [graphTile(graph, [0, 1])], 0, { kind: "node", id: 0 });
    assert.equal(lit!.degree, isAll ? null : BigInt(links));
    assert.deepEqual(lit!.lines.map(nameOf), isAll ? ["node 0 - node 1", "node 0 - region 2"] : []);
    const most = Math.max(...asked.filter(({ array }) => array === "adjacency.targets").map(({ from, to }) => to - from), 0);
    assert.equal(most, isAll ? links : 0);
  }
});

test("a band stays over a region whose links are more than 262,144 entries, so none of them is without a mark", async () => {
  for (const [entries, isEnding] of [[262_144, true], [262_145, false]] as const) {
    // The first node has all links: one in its region, one in the next one, the others far away.
    const far = entries - 3;
    const graph: Graph = {
      nodes: 4 + far, maxZoom: 10,
      regions: [
        { parent: 0, x: 0.2, y: 0.3, r: 0.1, from: 0, to: 2 }, { parent: 0, x: 0.5, y: 0.3, r: 0.1, from: 2, to: 4 },
        { parent: 0, x: 0.5, y: 0.75, r: 0.2, from: 4, to: 4 + far },
      ],
      links: [[0, 1], [0, 2], ...Array.from({ length: far }, (_, i) => [0, 4 + i] as const)],
    };
    const lines = await linesAt(graphSource(graph).source, [graphTile(graph, [0, 1, 2, 3])], 10);
    assert.equal(lines.find((line) => nameOf(line) === "region 1 - region 2")!.last < NEVER, isEnding, `${entries} entries`);
    assert.equal(lines.some((line) => nameOf(line) === "node 0 - node 2"), isEnding);
  }
});
