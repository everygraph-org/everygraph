// SPDX-License-Identifier: Apache-2.0 OR MIT
// The lists to draw against the tiles that tools/egmap.py reads.

import assert from "node:assert/strict";
import { test } from "node:test";
import { NEVER, type Tile } from "../../src/format/tile.ts";
import { ABOVE, type Line } from "../../src/links/line.ts";
import { DASHED, HATCHED, OUTLINE, sceneOf, short, type Discs, type Scene } from "../../src/scene/scene.ts";
import { Tree } from "../../src/scene/tree.ts";
import type { Source } from "../../src/source/source.ts";
import { openMap } from "../../src/source/static.ts";
import { written } from "../../src/words.ts";
import { expected, mapFile } from "./expected.ts";

type Row = [id: bigint, ...bigint[]];
interface SaidTile {
  z: bigint; x: bigint; y: bigint; regions: Row[]; nodes: Row[]; lines: bigint[][]; strings: string[];
}

const all = Infinity;
const opened = async (name: string): Promise<Source> => openMap(await mapFile(`${name}.egmap`), 1 << 26);

/** Each tile of a zoom, or the nearest one above that is there, once. */
async function nearest<T>(z: number, at: (z: number, x: number, y: number) => T | null | Promise<T | null>): Promise<T[]> {
  const found = new Map<string, T>();
  for (let i = 0; i < 4 ** z; i++) {
    for (let up = 0; up <= z; up++) {
      const place = [z - up, (i % 2 ** z) >> up, Math.floor(i / 2 ** z) >> up] as const;
      const tile = found.get(place.join()) ?? (await at(...place));
      if (tile === null) continue;
      found.set(place.join(), tile);
      break;
    }
  }
  return [...found.values()];
}
const tilesAt = (map: Source, z: number): Promise<Tile[]> => nearest(z, (...place) => map.tile(...place));
const sceneAt = async (map: Source, z: number): Promise<Scene> => sceneOf(await tilesAt(map, z), map.about, [], all);

const bits = (values: Float32Array<ArrayBuffer>): number[] => [...new Uint32Array(values.buffer, values.byteOffset, values.length)];
const rowsOf = ({ count, id, place, zooms }: Discs): string[] =>
  Array.from({ length: count }, (_, i) => [id[i], ...bits(place.subarray(3 * i, 3 * i + 3)), zooms[4 * i]].join(" ")).sort();
const sorted = (set: Iterable<string>): string[] => [...new Set(set)].sort();

/** The label of a node as § 3.4 says it, by its bytes alone. */
const shortOf = (name: string): string => {
  const [head, tail] = [/^.{23}/su.exec(name)?.[0], /.{4}$/su.exec(name)?.[0]];
  if (/^.{0,24}$/su.test(name)) return name;
  return name.includes(" ") ? `${head!.trimEnd()}…` : `${/^.{6}/su.exec(name)![0]}…${tail!}`;
};

test("at each zoom the lists have the regions, the nodes and the labels of its tiles, each once", async () => {
  let compared = 0;
  for await (const line of expected()) {
    if (!("map" in line) || !("dump" in line) || line.dump === undefined) continue;
    const said = line.dump["tiles"] as unknown as SaidTile[];
    const map = await opened(line.map.replace(".egmap", ""));
    const byPlace = new Map(said.map((tile) => [[tile.z, tile.x, tile.y].join(), tile]));
    for (let z = 0; z <= Math.min(Math.max(...said.map(({ z }) => Number(z))), 5); z++) {
      const tiles = await nearest(z, (...place) => byPlace.get(place.join()) ?? null);
      const what: string = `${line.map} at zoom ${z}`;
      const scene = await sceneAt(map, z);
      const [zmin, zOn] = [8, 9];
      assert.deepEqual(rowsOf(scene.regions), sorted(tiles.flatMap(({ regions }) =>
        regions.map((row) => [row[0], row[1], row[2], row[3], row[zmin]].join(" ")))), `${what}: regions`);
      assert.deepEqual(rowsOf(scene.nodes), sorted(tiles.flatMap(({ nodes }) =>
        nodes.map((row) => [row[0], row[2], row[3], row[4], row[zmin]].join(" ")))), `${what}: nodes`);
      const labels = scene.labels.flatMap(({ kind, id, lines, count, top }) =>
        lines.map(({ text, on }) => [kind, id, text, on, count, top].join(" ")));
      const saidLabels = tiles.flatMap(({ regions, nodes, lines, strings }) => [
        ...lines.map(([row, text, on]) => {
          const [id, , , , count, , , , , , top] = regions[Number(row)]!;
          return ["region", id, strings[Number(text)], on, count!.toLocaleString("en-US"), top].join(" ");
        }),
        ...nodes.filter((row) => row[zOn]! < 255n).map((row) => ["node", row[0], shortOf(strings[Number(row[5])]!), row[zOn], null, NEVER].join(" ")),
      ]);
      assert.deepEqual(labels.sort(), sorted(saidLabels), `${what}: labels`);
      compared += scene.regions.count + scene.nodes.count + labels.length;
    }
  }
  assert.ok(compared > 1000, `${compared} compared`);
});

test("tiles of several zooms together give each entity once, with every line of its label", async () => {
  const map = await opened("full");
  const alone = await sceneAt(map, 3);
  const tiles = [...(await tilesAt(map, 3)), ...(await tilesAt(map, 1)), ...(await tilesAt(map, 2))];
  assert.ok(tiles.reduce((sum, { regions }) => sum + regions.id.length, 0) > 2 * alone.regions.count);
  const { labels, ...lists } = sceneOf(tiles, map.about, [], all);
  const { labels: own, ...ownLists } = alone;
  assert.deepEqual(lists, ownLists);
  // The tiles above also have lines of labels that have ended.
  assert.deepEqual(labels.filter(({ off }) => off > 12), own.filter(({ off }) => off > 12));
});

/** Some discs of a scene by id: zooms and look. */
const looks = ({ count, id, zooms, look }: Discs) => new Map(Array.from({ length: count }, (_, i) => {
  const [zmin, open, gone] = zooms.subarray(4 * i);
  const [colour, how, depth, outline] = look.subarray(4 * i);
  return [id[i]!, { zmin, open, gone, colour, how, depth, outline }] as const;
}));

test("the outline of a community stays, and that of a subdivision goes when its nodes are there", async () => {
  const map = await opened("grid");
  const at = looks((await sceneAt(map, 1)).regions);
  // Four communities of four subdivisions each; every node is drawn from zoom 1.
  for (const id of [1, 2, 3, 4]) assert.deepEqual([at.get(id)!.gone, at.get(id)!.how, at.get(id)!.open], [NEVER, 0, 0]);
  for (let id = 5; id <= 20; id++) assert.deepEqual([at.get(id)!.gone, at.get(id)!.how, at.get(id)!.open], [1, DASHED, 1]);
  // The name of a subdivision goes with its outline; that of a community stays until it is large.
  for (const { kind, id, off } of (await sceneAt(map, 1)).labels) if (kind === "region") assert.equal(off === 4, id > 4, `region ${id}`);
  const closed = looks((await sceneAt(map, 0)).regions);
  assert.equal(closed.get(5)!.gone, 1, "no node is there at zoom 0, and the tile says when");
});

test("the outline and the label of a region end together, when what they are around shows", async () => {
  // [map, zoom, region, zoom at which its outline ends, quarter at which its label does]
  for (const [name, z, id, gone, off] of [
    ["one-node", 0, 1, 0, null], ["two-nodes", 0, 1, 0, null], ["no-edge", 0, 1, 0, null],
    // One of one node, which is drawn from zoom 2, and one beside it of two: its radius is 330 px from zoom 3.69.
    ["lone", 0, 2, 2, 8], ["lone", 2, 1, NEVER, 15],
    // One of all, whose nodes are drawn from zoom 2, and one in a map that draws no node.
    ["opening", 1, 1, 2, 8], ["summary-of-one", 1, 1, NEVER, 20],
  ] as const) {
    const { regions, labels } = await sceneAt(await opened(name), z);
    assert.equal(looks(regions).get(id)!.gone, gone, `${name}: region ${id}`);
    assert.equal(labels.find((label) => label.kind === "region" && label.id === id)?.off ?? null, off, `${name}: region ${id}`);
  }
  // One of all that is too small to open at any zoom, so its nodes are never drawn.
  const map = await opened("closed");
  const tile = await map.tile(15, 9830, 19660);
  assert.equal(looks(sceneOf([tile!], map.about, [], all).regions).get(1)!.gone, NEVER);
});

test("an aggregate is hatched while it is closed, and each disc has the colour of the file", async () => {
  const map = await opened("full");
  const tiles = await tilesAt(map, 3);
  const { regions, nodes } = sceneOf(tiles, map.about, [], all);
  const at = looks(regions);
  const kind = (await map.values("regions.kind", 0, map.about.regions)) as Uint8Array;
  let aggregates = 0;
  for (const tile of tiles) {
    for (const [row, id] of tile.regions.id.entries()) {
      const { colour, how, outline, depth, open } = at.get(id)!;
      assert.equal(colour, tile.regions.colour[row], `region ${id}`);
      assert.equal((how! & HATCHED) !== 0, kind[id] === 2, `region ${id}`);
      aggregates += Number(kind[id] === 2);
      if (kind[id] === 2) assert.equal(outline, OUTLINE.thin);
      else assert.equal(outline === OUTLINE.top, depth === 1);
      if (kind[id] === 2) assert.ok(open! < NEVER, "it opens on nodes that have edges");
    }
    for (const [row, id] of tile.nodes.id.entries()) {
      assert.equal(looks(nodes).get(id)!.colour, tile.nodes.colour[row], `node ${id}`);
    }
  }
  assert.ok(aggregates > 0);
});

test("nodes without an edge stay on their hatched area", async () => {
  const map = await opened("touching");
  // Region 1 as the aggregate that a map puts them in.
  const tiles = (await tilesAt(map, 5)).map((tile) =>
    ({ ...tile, regions: { ...tile.regions, kind: tile.regions.kind.map((kind, i) => (tile.regions.id[i] === 1 ? 2 : kind)) } }));
  const { open, how, gone } = looks(sceneOf(tiles, map.about, [], all).regions).get(1)!;
  assert.deepEqual([open, how, gone], [NEVER, HATCHED, NEVER]);
});

test("the nodes that are drawn first are the first by zoom, then by degree, then by id", async () => {
  const map = await opened("full");
  const tiles = await tilesAt(map, 4);
  const said = new Map(tiles.flatMap(({ nodes }) => [...nodes.id.entries()].map(([row, id]) =>
    [id, { id, zmin: nodes.zmin[row]!, degree: Number(nodes.degree[row]) }] as const)));
  const order = [...said.values()].sort((a, b) => a.zmin - b.zmin || b.degree - a.degree || a.id - b.id).map(({ id }) => id);
  const { nodes, labels } = sceneOf(tiles, map.about, [], 7);
  assert.deepEqual([[...nodes.id], nodes.count], [order, 7]);
  assert.ok(labels.every(({ kind, id }) => kind === "region" || order.indexOf(id) < 7), "no name of a node that is not drawn");
});

test("the innermost region around a point is the smallest that it is in", () => {
  let seed = 7;
  const random = (): number => (seed = (seed * 48271) % 2147483647) / 2147483647;
  // Discs in discs: each inside one of those before it, beside its siblings.
  const discs = [{ x: 0.5, y: 0.5, r: 0.5 }];
  const parents = [-1];
  while (discs.length < 300) {
    const into = Math.floor(random() * discs.length);
    const { x, y, r } = discs[into]!;
    const part = r * (0.1 + 0.3 * random());
    const [way, far] = [2 * Math.PI * random(), (r - part) * random()];
    const disc = { x: x + far * Math.cos(way), y: y + far * Math.sin(way), r: part };
    const isApart = discs.every((other, i) => parents[i] !== into || Math.hypot(other.x - disc.x, other.y - disc.y) >= other.r + disc.r);
    if (isApart) {
      parents.push(into);
      discs.push(disc);
    }
  }
  const tree = new Tree(discs);
  assert.deepEqual(tree.parent, parents);
  for (let i = 0; i < 1000; i++) {
    const [x, y] = [random(), random()];
    const inside = [...discs.entries()].filter(([, disc]) => Math.hypot(disc.x - x, disc.y - y) < disc.r);
    assert.equal(tree.around(x, y), inside.sort(([, a], [, b]) => a.r - b.r)[0]?.[0] ?? -1);
  }
});

test("the lines of a depth come after its discs and before those of the next one", async () => {
  const map = await opened("full");
  const tiles = await tilesAt(map, 2);
  const line = (depth: number): Line => ({
    ends: [{ kind: "region", id: 1, x: 0.1, y: 0.1, r: 0.1 }, { kind: "node", id: 2, x: 0.6, y: 0.6, r: 0.1 }],
    bow: 0.1, width: 2, ink: 0.5, depth, first: 0, last: NEVER,
  });
  const lines = [line(0), line(1), line(1), line(ABOVE)];
  const { regions, layers, lines: listed } = sceneOf(tiles, map.about, lines, all);
  const depth = (disc: number): number => regions.look[4 * disc + 2]!;
  const drawn = layers.flatMap(({ discs, lines }) => [
    ...Array.from({ length: discs[1] - discs[0] }, (_, i) => `disc ${discs[0] + i}`),
    ...Array.from({ length: lines[1] - lines[0] }, (_, i) => `line ${lines[0] + i}`),
  ]);
  assert.equal(new Set(drawn).size, regions.count + lines.length, "each once");
  const place = (what: string): number => drawn.indexOf(what);
  for (let disc = 0; disc < regions.count; disc++) {
    if (disc > 0) assert.ok(place(`disc ${disc}`) > place(`disc ${disc - 1}`) && depth(disc) >= depth(disc - 1));
    for (const [i, { depth: of }] of lines.entries()) {
      assert.equal(place(`disc ${disc}`) < place(`line ${i}`), depth(disc) <= of, `disc ${disc} of depth ${depth(disc)}, line of depth ${of}`);
    }
  }
  assert.deepEqual([...listed.isNode.subarray(0, 2), listed.ends.length, listed.form.length, listed.zooms.length], [0, 1, 24, 12, 8]);
  assert.equal(sceneOf(tiles, map.about, [], all).layers.length, 1, "without a line all the discs go together");
});

test("a scene of no tile is empty", async () => {
  const { regions, nodes, labels, layers } = sceneOf([], (await opened("empty")).about, [], all);
  assert.deepEqual([regions.count, nodes.count, labels, layers], [0, 0, [], []]);
});

test("a name is in its short form, and a count has its commas", () => {
  for (const [name, is] of [
    ["", ""], ["x".repeat(24), "x".repeat(24)], ["0x00000000000000000004f1bb9ce0", "0x0000…9ce0"],
    ["Lista de episódios da série número 43", "Lista de episódios da s…"], ["twenty two characters.. and more", "twenty two characters..…"],
    ["🜁".repeat(25), `${"🜁".repeat(6)}…${"🜁".repeat(4)}`], ["🜁".repeat(24), "🜁".repeat(24)],
  ] as const) assert.equal(short(name), is);
  for (const [n, is] of [[0n, "0"], [999n, "999"], [1000n, "1,000"], [212418907n, "212,418,907"]] as const) assert.equal(written(n), is);
});
