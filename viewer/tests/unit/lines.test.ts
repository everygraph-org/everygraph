// SPDX-License-Identifier: Apache-2.0 OR MIT
// The lines of whole maps: what holds of them in every view, whatever the tiles are.

import assert from "node:assert/strict";
import { readdir } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { NEVER, type Tile } from "../../src/format/tile.ts";
import { everyLine } from "../../src/links/layer.ts";
import { Amounts } from "../../src/links/amounts.ts";
import { outerOf } from "../../src/links/contents.ts";
import { Tree } from "../../src/links/tree.ts";
import type { Area, Drawn, Line, LineLayer, Lit } from "../../src/links/line.ts";
import { tilesOf } from "../../src/load/loader.ts";
import { ringsFor, sceneOf, type Discs } from "../../src/scene/scene.ts";
import type { Source } from "../../src/source/source.ts";
import { openMap } from "../../src/source/static.ts";
import { fade, scaleOf, toScreen, type Camera } from "../../src/view/view.ts";
import { mapFile, OUT } from "./expected.ts";
import { graphSource, graphTile, type Graph } from "./graph.ts";

const SIZE = { width: 900, height: 700 };
const ALL: Area = [0, 0, 1, 1];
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
  (await litAt(source, tiles, zoom, null)).drawn.lines;

/** The same, with what is lit with this under the pointer. */
async function litAt(
  source: Source, tiles: readonly Tile[], zoom: number, what: Parameters<LineLayer["lit"]>[0], box = ALL,
): Promise<{ drawn: Drawn; lit: Lit | null }> {
  let told = Promise.withResolvers<void>();
  const layer = everyLine(source, () => told.resolve());
  let [drawn, lit] = [layer.of({ tiles, zoom, area: ALL }), layer.lit(what, box, zoom)];
  while (!layer.isSettled) {
    await told.promise;
    told = Promise.withResolvers();
    [drawn, lit] = [layer.of({ tiles, zoom, area: ALL }), layer.lit(what, box, zoom)];
  }
  assert.equal(layer.failure, undefined);
  layer.stop();
  return { drawn, lit };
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

/** Checks at each eighth of a zoom around that of a view that no more is there of a line than of what is at each of its ends. */
async function assertEnds(what: string, source: Source, tiles: readonly Tile[], { x, y, zoom }: Camera): Promise<number> {
  const parents = await source.values("regions.parent", 0, source.about.regions);
  const { drawn } = await litAt(source, tiles, zoom, null);
  const scene = sceneOf(tiles, source.about, (id) => Number(parents[id]), drawn);
  const placeOf = ({ id }: Discs): Map<number, number> => new Map(Array.from(id, (one, i) => [one, i]));
  const [regions, nodes] = [placeOf(scene.regions), placeOf(scene.nodes)];
  // The node of a region of one node, which is there in its place.
  const homes = new Map(tiles.flatMap(({ nodes: { id, region } }) => Array.from(id, (one, i) => [region[i]!, one] as const)));
  const nodeAt = (id: number | undefined, at: number): number => (nodes.has(id!) ? fade(at, scene.nodes.zooms[4 * nodes.get(id!)!]!) : 0);
  let seen = 0;
  for (let at = zoom - 0.5; at < zoom + 0.5; at += 0.125) {
    // A line with an end outside the view is not drawn.
    const isIn = ({ isNode, r, ...end }: Line["ends"][number]): boolean => {
      const [px, py] = toScreen({ x, y, zoom: at }, SIZE, end.x, end.y);
      return Math.hypot(Math.max(-px, px - SIZE.width, 0), Math.max(-py, py - SIZE.height, 0)) <= (isNode ? 0 : r * scaleOf(at));
    };
    const there = (line: Line): number => (line.ends.every(isIn) ? fade(at, line.first) * (1 - fade(at, line.last)) : 0);
    const discAt = (id: number): number => {
      const [zmin, , gone] = scene.regions.zooms.subarray(4 * regions.get(id)!);
      return fade(at, zmin!) * (1 - fade(at, gone!));
    };
    const check = (line: Line, ringOf: (id: number) => number): void => {
      if (there(line) === 0) return;
      for (const { kind, id, isNode } of line.ends) {
        // Of what comes while the outline goes, the two together.
        const end = kind === "node" ? nodeAt(id, at) : discAt(id) + (isNode ? nodeAt(homes.get(id), at) : ringOf(id));
        assert.ok(end >= there(line) - 1e-6, `${what}, zoom ${at}: ${nameOf(line)} ends at ${kind} ${id}, of which there is ${end}`);
      }
      seen++;
    };
    for (const line of drawn.lines) check(line, () => 0);
    const pointers = [...scene.regions.id.slice(0, 6)].map((id) => ({ kind: "region", id }) as const);
    for (const pointer of at === zoom ? pointers : []) {
      const { lit } = await litAt(source, tiles, zoom, pointer);
      const [x, y, r] = scene.regions.place.subarray(3 * regions.get(pointer.id)!) as unknown as [number, number, number];
      const { place, form } = ringsFor(scene, { ...pointer, x, y, r, isNode: false, isDashed: false }, lit?.lines ?? [], []);
      const rings = new Map(Array.from({ length: form.length / 4 }, (_, i) => [`${place.subarray(3 * i, 3 * i + 3)}`, fade(at, form[4 * i + 2]!)]));
      for (const line of lit?.lines ?? []) {
        check(line, (id) => rings.get(`${scene.regions.place.subarray(3 * regions.get(id)!, 3 * regions.get(id)! + 3)}`) ?? 0);
      }
    }
  }
  return seen;
}

test("each line ends at something that is drawn, at every zoom, also with a region under the pointer", async () => {
  let seen = 0;
  for await (const [name, source] of maps()) {
    for (let zoom = 0; zoom <= source.about.maxZoom; zoom++) {
      const [x, y] = zoom % 2 === 0 ? [0.5, 0.5] : [0.4, 0.35];
      seen += await assertEnds(name, source, await tilesAt(source, x, y, zoom), { x, y, zoom });
    }
  }
  assert.ok(seen > 1000, `${seen} lines`);
  // Subdivisions that show their nodes from zoom 0, joined by bands that stay for long or for ever; the last one has one node.
  const size = 9000;
  const graph: Graph = {
    nodes: 2 * size + 1, maxZoom: 2, place: (node) => (node === 2 * size ? [0.5, 0.8] : [node < size ? 0.25 : 0.75, 0.4]),
    regions: [
      { parent: 0, x: 0.25, y: 0.4, r: 0.2, from: 0, to: size, kind: 1 }, { parent: 0, x: 0.75, y: 0.4, r: 0.2, from: size, to: 2 * size, kind: 1 },
      { parent: 0, x: 0.5, y: 0.8, r: 0.05, from: 2 * size, to: 2 * size + 1, kind: 1 },
    ],
    links: [[0, size], [1, 2 * size], [size, 2 * size]],
  };
  const made = graphSource(graph).source;
  for (let zoom = 0; zoom <= 2; zoom++) {
    assert.ok(await assertEnds("made", made, [graphTile(graph, [0, 1, size, 2 * size])], { x: 0.5, y: 0.5, zoom }) > 0);
  }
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
    // Lit from its other end, it is the same arrow.
    const { lit } = await litAt(graphSource(graph).source, [graphTile(graph)], 6, { kind: "node", id: i + 1 });
    assert.deepEqual(lit!.lines.map(({ ends, marks, bow }) => [ends.map(({ id }) => id), marks, bow]), [[[i + 1, 0], marks.toReversed(), -line.bow]]);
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

test("a region beside one that is never drawn has one line to each region in that, and each sees the same arrow", async () => {
  // Region 2 fills region 1, so regions 4 and 5 stand beside region 3; the outer row of 4 has 3 too.
  const graph: Graph = {
    nodes: 20, isDirected: true, links: [[0, 15], [1, 16], [8, 0]],
    regions: [
      { parent: 0, x: 0.5, y: 0.5, r: 0.25, from: 0, to: 20 }, { parent: 1, x: 0.5, y: 0.5, r: 0.24, from: 0, to: 15 },
      { parent: 1, x: 0.5, y: 0.7, r: 0.04, from: 15, to: 20 },
      { parent: 2, x: 0.4, y: 0.5, r: 0.08, from: 0, to: 8 }, { parent: 2, x: 0.6, y: 0.5, r: 0.08, from: 8, to: 15 },
    ],
  };
  const lit = async (id: number): Promise<{ line: Line; marks: readonly string[]; bow: number; amount: unknown }[]> =>
    (await litAt(graphSource(graph).source, [graphTile(graph, [])], 2, { kind: "region", id })).lit!.lines
      .map((line) => ({ line, marks: line.marks, bow: line.bow, amount: line.amount }));
  const [from4, from3] = [(await lit(4)).filter(({ line }) => line.ends[1].id === 3), await lit(3)];
  assert.deepEqual([from4.length, from3.length], [1, 1]);
  assert.deepEqual([from4[0]!.marks, from4[0]!.amount], [["none", "head"], 2n]);
  assert.deepEqual([nameOf(from3[0]!.line), from3[0]!.marks, from3[0]!.bow], ["region 3 - region 4", ["head", "none"], -from4[0]!.bow]);
});

test("a node and its region say each way in the main measure, also where some of it is below 0", async () => {
  const graph: Graph = {
    nodes: 4, maxZoom: 6, isDirected: true, hasAmounts: true, links: [[0, 2, -5n, 2n], [0, 1, 4n], [3, 0, 9n]],
    regions: [{ parent: 0, x: 0.3, y: 0.5, r: 0.2, from: 0, to: 2 }, { parent: 0, x: 0.75, y: 0.5, r: 0.2, from: 2, to: 4 }],
  };
  const total = async (kind: "region" | "node", id: number) =>
    (await litAt(graphSource(graph).source, [graphTile(graph)], 6, { kind, id })).lit!.total;
  assert.deepEqual(await total("node", 0), { links: 4n, amount: 10n, ways: [-1n, 11n] });
  assert.deepEqual(await total("node", 2), { links: 2n, amount: -3n, ways: [2n, -5n] });
  assert.deepEqual(await total("region", 1), { links: 3n, amount: 6n, ways: [-5n, 11n] });
});

test("what no list says of a region is said to be so: a link to a node beside the region around it", async () => {
  const graph: Graph = { ...nested, nodes: 41, links: [...nested.links, [0, 40]] };
  const { source } = graphSource(graph);
  for (const [id, unlisted] of [[3, 1n], [4, 0n], [1, 0n]] as const) {
    const { lit } = await litAt(source, [graphTile(graph)], 1, { kind: "region", id });
    assert.deepEqual(lit!.unlisted, { links: unlisted, amount: unlisted }, `region ${id}`);
    assert.equal(lit!.ends.reduce((sum, { amount }) => sum + (amount as bigint), lit!.unlisted.amount as bigint), lit!.total!.amount);
    // The part of an end is one of all links, those that are not listed too.
    assert.equal(lit!.ends[0]!.part, Number(lit!.ends[0]!.amount) / Number(lit!.total!.amount));
  }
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

/** A region of so many nodes, beside one of two nodes that have a link to its first and its last one. */
const large = (nodes: number, more: Partial<Graph> = {}): Graph => ({
  nodes: nodes + 2, maxZoom: 10,
  regions: [{ parent: 0, x: 0.3, y: 0.5, r: 0.25, from: 0, to: nodes }, { parent: 0, x: 0.8, y: 0.5, r: 0.1, from: nodes, to: nodes + 2 }],
  links: [[0, nodes], [nodes - 1, nodes + 1], [5, 200_000], [5, 6], [nodes, nodes + 1]],
  place: (node) => (node >= nodes ? [0.78 + 0.04 * (node - nodes), 0.5] : [0.1 + 0.4 * (node / nodes), 0.5]), ...more,
});

test("of a region with more than 262,145 members no list is read whole, open or closed, and what is in it is still said", async () => {
  for (const [nodes, isRead] of [[262_145, true], [262_146, false]] as const) {
    const graph = large(nodes);
    const { source, asked } = graphSource(graph);
    /** The longest part of a list with a value for each node or more that was read at once. */
    const most = (): number => Math.max(...asked.filter(({ array }) => /^(order|positions|adjacency)/.test(array)).map(({ from, to }) => to - from), 0);
    let told = Promise.withResolvers<void>();
    const layer = everyLine(source, () => told.resolve());
    const settled = async <T>(ask: () => T): Promise<T> => {
      for (;;) {
        const found = ask();
        if (layer.isSettled) return found;
        await told.promise;
        told = Promise.withResolvers();
      }
    };
    const tile = graphTile(graph, [0, 5, 6, 200_000, nodes, nodes + 1]);
    // The panel with nothing selected, from far.
    const { groups, links } = (await settled(() => layer.overview))!;
    const { inside, between } = links!;
    assert.deepEqual([groups.map(({ nodes }) => nodes), inside.amount, between.amount], [[nodes, 2], 3n, 2n]);
    const at = async (zoom: number) => settled(() => {
      const { lines } = layer.of({ tiles: [tile], zoom, area: ALL });
      return { lines, sums: layer.sums(ALL, zoom)! };
    });
    await at(0);
    assert.ok(most() < 1024, `${most()} values are read of a closed region`);
    // Near by both are open.
    const { lines, sums } = await at(10);
    assert.equal(lines.some((line) => nameOf(line) === "node 5 - node 6"), isRead);
    // What is not read is left out: 2 links in the region, and the band over it stays.
    assert.deepEqual([sums.drawn, sums.leftOut, sums.inside], isRead ? [5n, 0n, 0n] : [3n, 2n, 0n]);
    assert.equal(most() >= nodes, isRead);
    const lit = (await settled(() => layer.lit({ kind: "node", id: 5 }, ALL, 10)))!;
    assert.deepEqual(lit.lines.map(nameOf).sort(), ["node 5 - node 200000", "node 5 - node 6"]);
    assert.deepEqual([lit.total!.amount, lit.unlisted.amount], [2n, 0n]);
    layer.stop();
  }
});

test("of a node with many neighbours in a region of too many members the 105 strongest are listed, and the rest is said", async () => {
  const nodes = 262_146;
  const links = Array.from({ length: 300 }, (_, i) => [0, 1000 + i, BigInt(1 + ((i * 7) % 300))] as const);
  const graph = large(nodes, { links: [...links, [0, nodes, 1n]], hasAmounts: true });
  const { source, asked } = graphSource(graph);
  const { lit } = await litAt(source, [graphTile(graph, [0, ...links.map(([, node]) => node), nodes])], 10, { kind: "node", id: 0 });
  const amounts = lit!.ends.map(({ amount }) => amount);
  assert.deepEqual(amounts, [...Array.from({ length: 105 }, (_, i) => BigInt(300 - i)), 1n]);
  assert.equal(lit!.unlisted.amount, BigInt(195 * 196 / 2));
  assert.ok(asked.every(({ array, from, to }) => !/^(order|positions)/.test(array) || to - from <= 4));
});

test("an outer row of more than 262,144 regions is not read", async () => {
  for (const [far, isRead] of [[262_144, true], [262_145, false]] as const) {
    const { source, asked } = graphSource({
      nodes: 3 + far, regions: [
        { parent: 0, x: 0.3, y: 0.5, r: 0.2, from: 0, to: 2 }, { parent: 1, x: 0.3, y: 0.5, r: 0.1, from: 0, to: 1 },
      ], links: [[0, 1], [0, 2]],
    });
    // The row of region 2 as a file with so many entries has it: each leads to region 1.
    const { arrays } = source.about;
    const long: Source = {
      about: { ...source.about, arrays: new Map([...arrays].map(([name, entry]) => [name, /outer(?!\.offsets)/.test(name) ? { ...entry, count: far } : entry])) },
      tile: source.tile,
      values: async (array, from, to, signal) => {
        if (array === "outer.offsets") return BigUint64Array.from({ length: to - from }, (_, i) => (from + i > 2 ? BigInt(far) : 0n));
        if (!array.includes("outer")) return source.values(array, from, to, signal);
        asked.push({ array, from, to });
        return array === "outer.regions" ? new Uint32Array(to - from).fill(1) : new BigUint64Array(to - from).fill(1n);
      },
    };
    const stop = new AbortController().signal;
    const { row } = await outerOf(long, new Tree(long, stop), Amounts.of(long)!, 2, stop);
    assert.equal(row.length, isRead ? far : 0);
    assert.equal(Math.max(...asked.filter(({ array }) => array === "outer.regions").map(({ from, to }) => to - from)), isRead ? far : 0);
  }
});

test("a region with 200,000 nodes of its own around a child that covers the view has its lines", async () => {
  const own = 200_000;
  const graph: Graph = {
    nodes: own + 4, maxZoom: 12, links: [[0, 1], [1, 2], [2, 3], [3, 4]],
    regions: [
      { parent: 0, x: 0.5, y: 0.5, r: 0.45, from: 0, to: own + 4 },
      { parent: 1, x: 0.5, y: 0.5, r: 0.2, from: 0, to: 4 },
    ],
  };
  // The tiles there have the child, and not the region around it.
  const { regions, ...tile } = graphTile(graph, [0, 1, 2, 3]);
  const only = Object.fromEntries(Object.entries(regions).map(([name, values]) => [name, values.slice(1)])) as unknown as Tile["regions"];
  const lines = await linesAt(graphSource(graph).source, [{ ...tile, regions: only }], 12);
  assert.deepEqual(lines.map(nameOf).sort(), ["node 0 - node 1", "node 1 - node 2", "node 2 - node 3"]);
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

/** Two regions, each of 30 with 4 nodes that a ring joins; one link joins the two. */
const leaves = Array.from({ length: 60 }, (_, i) => ({
  parent: 1 + Math.floor(i / 30), x: (i < 30 ? 0.12 : 0.62) + 0.05 * (i % 6), y: 0.35 + 0.05 * (Math.floor(i / 6) % 5), r: 0.02, from: 4 * i, to: 4 * i + 4,
}));
const twoOf30: Graph = {
  nodes: 240, maxZoom: 9, links: [[0, 239], ...Array.from({ length: 240 }, (_, i) => [i, i % 4 === 3 ? i - 3 : i + 1] as const)],
  regions: [{ parent: 0, x: 0.25, y: 0.5, r: 0.22, from: 0, to: 120 }, { parent: 0, x: 0.75, y: 0.5, r: 0.22, from: 120, to: 240 }, ...leaves],
  place: (node) => [leaves[Math.floor(node / 4)]!.x, leaves[Math.floor(node / 4)]!.y],
};

test("a far view reads nothing of what is in closed regions, and a band that gave way does not come back nearer", async () => {
  const { source, asked } = graphSource(twoOf30);
  let told = Promise.withResolvers<void>();
  const layer = everyLine(source, () => told.resolve());
  const seen: { zoom: number; isBand: boolean; isWhole: boolean }[] = [];
  for (let zoom = 0; zoom <= 9; zoom++) {
    for (let isWhole = false; !isWhole;) {
      const { lines } = layer.of({ tiles: [graphTile(twoOf30)], zoom, area: ALL });
      isWhole = layer.isSettled;
      seen.push({ zoom, isWhole, isBand: lines.some((line) => nameOf(line) === "region 1 - region 2" && line.last > zoom) });
      if (!isWhole) await told.promise;
      told = Promise.withResolvers();
    }
    // The first node of a leaf is asked for when that is looked at.
    if (zoom === 0) assert.ok(!asked.some(({ array }) => array === "adjacency.offsets"), "a closed region was looked into");
  }
  layer.stop();
  const gone = seen.findIndex(({ isBand, isWhole }) => isWhole && !isBand);
  assert.ok(gone > 0 && seen[0]!.zoom === 0, "the band goes at some zoom");
  assert.ok(seen.slice(gone).every(({ isBand }) => !isBand), JSON.stringify(seen.slice(gone)));
});

test("a pointer that comes and goes while the lines and the colours load takes nothing from them", async () => {
  const [{ source }, tile] = [graphSource(twoOf30), graphTile(twoOf30)];
  /** What is there when no more is waited for. */
  const whole = async (between: (layer: LineLayer) => void): Promise<{ lines: readonly Line[]; colours: unknown }> => {
    let told = Promise.withResolvers<void>();
    const layer = everyLine(source, () => told.resolve());
    for (;;) {
      const [{ lines }, colours] = [layer.of({ tiles: [tile], zoom: 6, area: ALL }), layer.painted(tile, 2)];
      between(layer);
      if (layer.isSettled) {
        layer.stop();
        return { lines, colours };
      }
      await told.promise;
      told = Promise.withResolvers();
    }
  };
  const calm = await whole(() => {});
  assert.ok(calm.lines.length > 100 && calm.colours !== undefined);
  assert.deepEqual(await whole((layer) => {
    for (const what of [{ kind: "region", id: 1 }, null] as const) {
      layer.begin();
      layer.lit(what, ALL, 6);
      layer.sweep(false);
    }
  }), calm);
});

test("what is outside the area of the view has the lines that are known, and nothing is read for it", async () => {
  const { source, asked } = graphSource(twoOf30);
  let told = Promise.withResolvers<void>();
  const layer = everyLine(source, () => told.resolve());
  const lines = async (area: Area): Promise<Set<string>> => {
    for (;;) {
      const { lines } = layer.of({ tiles: [graphTile(twoOf30)], zoom: 7, area });
      if (layer.isSettled) return new Set(lines.map(nameOf));
      await told.promise;
      told = Promise.withResolvers();
    }
  };
  // The nodes of the right region are in the second half of the adjacency.
  const isRight = ({ array, from }: { array: string; from: number }): boolean => array === "positions" && from >= 2 * 120;
  const left = await lines([0, 0, 0.45, 1]);
  assert.ok(left.has("node 0 - node 1") && !left.has("node 120 - node 121"));
  assert.ok(!asked.some(isRight), "a region outside the area was read");
  const right = await lines([0.55, 0, 1, 1]);
  assert.ok(right.has("node 120 - node 121") && right.has("node 0 - node 1"), "what was known is still drawn");
  layer.stop();
});

test("a band to a region of one node gives way to its link", async () => {
  const graph: Graph = {
    nodes: 5, maxZoom: 6, links: [[0, 1], [0, 4]],
    regions: [{ parent: 0, x: 0.3, y: 0.5, r: 0.2, from: 0, to: 4 }, { parent: 0, x: 0.8, y: 0.5, r: 0.005, from: 4, to: 5 }],
    place: (node) => (node === 4 ? [0.8, 0.5] : [0.25 + 0.03 * node, 0.5]),
  };
  const lines = await linesAt(graphSource(graph).source, [graphTile(graph)], 6);
  const [band, link] = ["region 1 - region 2", "node 0 - node 4"].map((name) => lines.find((line) => nameOf(line) === name));
  assert.ok(0 < band!.last && band!.last < 6);
  assert.equal(link?.first, band!.last);
});
