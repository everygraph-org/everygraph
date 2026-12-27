// SPDX-License-Identifier: Apache-2.0 OR MIT
// The lists to draw against the tiles that tools/egmap.py reads.

import assert from "node:assert/strict";
import { test } from "node:test";
import { NEVER, type Tile } from "../../src/format/tile.ts";
import { ABOVE, type Line } from "../../src/links/line.ts";
import { DASHED, GREY, HATCHED, OUTLINE, sceneOf, short, written, type Discs, type Scene } from "../../src/scene/scene.ts";
import { Tree } from "../../src/scene/tree.ts";
import type { Source } from "../../src/source/source.ts";
import { openMap } from "../../src/source/static.ts";
import { expected, mapFile } from "./expected.ts";

type Row = [id: bigint, ...bigint[]];
interface SaidTile {
  z: bigint; x: bigint; y: bigint; regions: Row[]; nodes: Row[]; lines: bigint[][]; strings: string[];
}

const all = Infinity;
const opened = async (name: string): Promise<Source> => openMap(await mapFile(`${name}.egmap`), 1 << 26);

async function tilesAt(map: Source, z: number): Promise<Tile[]> {
  const places = Array.from({ length: 4 ** z }, (_, i) => [z, i % 2 ** z, Math.floor(i / 2 ** z)] as const);
  return (await Promise.all(places.map((place) => map.tile(...place)))).filter((tile) => tile !== null);
}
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
    for (const z of new Set(said.map(({ z }) => Number(z)))) {
      if (z > 5) continue;
      const tiles = said.filter((tile) => Number(tile.z) === z);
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
          const [id, , , , count, , , , , top] = regions[Number(row)]!;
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
  const mixed = sceneOf([...(await tilesAt(map, 3)), ...(await tilesAt(map, 1)), ...(await tilesAt(map, 2))], map.about, [], all);
  assert.deepEqual(mixed, alone);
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
  const closed = looks((await sceneAt(map, 0)).regions);
  assert.equal(closed.get(5)!.gone, NEVER, "no node is there at zoom 0");
});

test("a region of one node, and one of all, goes when that is there, with its label", async () => {
  for (const name of ["one-node", "two-nodes", "no-edge"]) {
    const { regions, labels } = await sceneAt(await opened(name), 0);
    assert.equal(looks(regions).get(1)!.gone, 0, name);
    assert.equal(labels.find(({ kind }) => kind === "region")!.off, 0, name);
  }
  // Region 2 of touching.egmap has one node, which is drawn from zoom 5.
  const map = await opened("touching");
  assert.equal(looks((await sceneAt(map, 4)).regions).get(2)!.gone, NEVER);
  assert.equal(looks((await sceneAt(map, 5)).regions).get(2)!.gone, 5);
});

test("an aggregate is grey with all in it, hatched while it is closed; the others have the colour of the file", async () => {
  const map = await opened("full");
  const tiles = await tilesAt(map, 3);
  const { regions, nodes } = sceneOf(tiles, map.about, [], all);
  const at = looks(regions);
  const parent = (await map.values("regions.parent", 0, map.about.regions)) as Uint32Array;
  const kind = (await map.values("regions.kind", 0, map.about.regions)) as Uint8Array;
  const isGrey = (id: number): boolean => id > 0 && (kind[id] === 2 || isGrey(parent[id]!));
  let greys = 0;
  for (const tile of tiles) {
    for (const [row, id] of tile.regions.id.entries()) {
      const { colour, how, outline, depth, open } = at.get(id)!;
      assert.equal(colour, isGrey(id) ? GREY : tile.regions.colour[row], `region ${id}`);
      assert.equal((how! & HATCHED) !== 0, kind[id] === 2, `region ${id}`);
      if (kind[id] === 2) assert.equal(outline, OUTLINE.thin);
      else assert.equal(outline === OUTLINE.top, depth === 1);
      if (kind[id] === 2) assert.ok(open! < NEVER, "it opens on nodes that have edges");
    }
    for (const [row, id] of tile.nodes.id.entries()) {
      const isIn = isGrey(tile.nodes.region[row]!);
      assert.equal(looks(nodes).get(id)!.colour, isIn ? GREY : tile.nodes.colour[row], `node ${id}`);
      greys += Number(isIn);
    }
  }
  assert.ok(greys > 0);
});

test("nodes without an edge stay on their hatched area", async () => {
  const map = await opened("touching");
  // Region 1 as the aggregate that a map puts them in; two of its nodes come at zoom 5.
  const tiles = (await tilesAt(map, 5)).map((tile) =>
    ({ ...tile, regions: { ...tile.regions, kind: tile.regions.kind.map((kind, i) => (tile.regions.id[i] === 1 ? 2 : kind)) } }));
  const { open, how, gone } = looks(sceneOf(tiles, map.about, [], all).regions).get(1)!;
  assert.deepEqual([open, how, gone], [NEVER, HATCHED, NEVER]);
});

test("a region that goes on past the tiles is taken as open once it is as large as an open one", async () => {
  const map = await opened("full");
  const parent = (await map.values("regions.parent", 0, map.about.regions)) as Uint32Array;
  const counts = { inside: 0, past: 0 };
  for (const tile of await tilesAt(map, 2)) {
    // One tile alone, without its nodes: of a region with no other in it nothing is seen.
    const none = Object.fromEntries(Object.entries(tile.nodes).map(([k, v]) => [k, v.subarray(0, 0)]));
    const at = looks(sceneOf([{ ...tile, nodes: none } as unknown as Tile], map.about, [], all).regions);
    const { id: ids, x, y, r } = tile.regions;
    const around = new Set<number>();
    for (const id of ids) for (let up = parent[id]!; up > 0; up = parent[up]!) around.add(up);
    for (const [row, id] of ids.entries()) {
      if (around.has(id)) continue;
      const isIn = (v: number, cell: number): boolean => v - r[row]! >= cell / 4 && v + r[row]! <= (cell + 1) / 4;
      const isInside = isIn(x[row]!, tile.x) && isIn(y[row]!, tile.y);
      counts[isInside ? "inside" : "past"]++;
      // From 12 pixels on (§ 3.1).
      const open = Math.max(tile.regions.zmin[row]!, Math.ceil(Math.log2(12 / (256 * r[row]!))));
      assert.equal(at.get(id)!.open, isInside ? NEVER : open, `region ${id}`);
    }
  }
  assert.ok(counts.inside > 0 && counts.past > 0, JSON.stringify(counts));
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
