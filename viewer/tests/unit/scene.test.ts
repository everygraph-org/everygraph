// SPDX-License-Identifier: Apache-2.0 OR MIT
// The lists to draw against the tiles that tools/egmap.py reads.

import assert from "node:assert/strict";
import { test } from "node:test";
import { NEVER, type Tile } from "../../src/format/tile.ts";
import { ABOVE, type Drawn, type Line } from "../../src/links/line.ts";
import { DASH, DASHED, HATCHED, linesFor, OUTLINE, sceneOf, type Discs, type Label, type ParentOf, type Scene } from "../../src/scene/scene.ts";
import type { Source } from "../../src/source/source.ts";
import { openMap } from "../../src/source/static.ts";
import { short, written } from "../../src/words.ts";
import { expected, mapFile } from "./expected.ts";

const NO_LINES: Drawn = { lines: [], bandsEnd: new Map(), loops: [] };

type Row = [id: bigint, ...bigint[]];
interface SaidTile {
  z: bigint; x: bigint; y: bigint; regions: Row[]; nodes: Row[]; strings: string[];
}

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
const parentsOf = async (map: Source): Promise<ParentOf> => {
  const parents = await map.values("regions.parent", 0, map.about.regions);
  return (id) => Number(parents[id]);
};
const drawnFrom = async (map: Source, tiles: readonly Tile[]): Promise<Scene> => sceneOf(tiles, map.about, await parentsOf(map), NO_LINES);
const sceneAt = async (map: Source, z: number): Promise<Scene> => drawnFrom(map, await tilesAt(map, z));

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

/** A label at each quarter: where it is and what it says. */
type Told = [stand: string, name: string, count: string | null] | null;
const QUARTERS = Array.from({ length: 81 }, (_, q) => q);

/** What the label of a region says at a quarter, by § 3.4, from the row of the tile. */
const regionAt = ([, , , , , merged, nodes, , , , , , on, full, top, edge, off]: Row, name: string, q: number): Told => {
  const many = (n: bigint, one: string): string => `${n.toLocaleString("en-US")} ${one}${n === 1n ? "" : "s"}`;
  if (q < on! || q >= off!) return null;
  const stand = q >= edge! ? "outline" : q >= top! ? "top" : "middle";
  if (name === "" && merged === 0n) return [stand, many(nodes!, "node"), null];
  const isLong = stand !== "outline" && q >= full!;
  if (merged! > 0n && !isLong && stand !== "outline") return [stand, merged!.toLocaleString("en-US"), merged === 1n ? "group" : "groups"];
  return [stand, merged! > 0n ? many(merged!, isLong ? "small group" : "group") : name, isLong ? many(nodes!, "node") : nodes!.toLocaleString("en-US")];
};
const nodeAt = (name: string, on: bigint, below: bigint, q: number): Told => (q < on ? null : [q < below ? "middle" : "below", shortOf(name), null]);
const labelAt = ({ looks, off }: Label, q: number): Told => {
  const look = q < off ? looks.findLast(({ from }) => from <= q) : undefined;
  return look === undefined ? null : [look.stand, look.name, look.count];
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
      const [zOn, zBelow] = [9, 10];
      assert.deepEqual(rowsOf(scene.regions), sorted(tiles.flatMap(({ regions }) =>
        regions.map((row) => [row[0], row[1], row[2], row[3], row[10]].join(" ")))), `${what}: regions`);
      assert.deepEqual(rowsOf(scene.nodes), sorted(tiles.flatMap(({ nodes }) =>
        nodes.map((row) => [row[0], row[2], row[3], row[4], row[8]].join(" ")))), `${what}: nodes`);
      const labels = scene.labels.map((label) => JSON.stringify([label.kind, label.id, QUARTERS.map((q) => labelAt(label, q))]));
      const saidLabels = tiles.flatMap(({ regions, nodes, strings }) => [
        ...regions.filter((row) => row[12] !== 255n)
          .map((row) => JSON.stringify(["region", Number(row[0]), QUARTERS.map((q) => regionAt(row, strings[Number(row[4])]!, q))])),
        ...nodes.filter((row) => row[zOn] !== 255n)
          .map((row) => JSON.stringify(["node", Number(row[0]), QUARTERS.map((q) => nodeAt(strings[Number(row[5])]!, row[zOn]!, row[zBelow]!, q))])),
      ]);
      assert.deepEqual(labels.sort(), sorted(saidLabels), `${what}: labels`);
      compared += scene.regions.count + scene.nodes.count + labels.length;
    }
  }
  assert.ok(compared > 1000, `${compared} compared`);
});

test("tiles of several zooms together give each entity once", async () => {
  const map = await opened("full");
  const alone = await sceneAt(map, 3);
  const tiles = [...(await tilesAt(map, 3)), ...(await tilesAt(map, 1)), ...(await tilesAt(map, 2))];
  assert.ok(tiles.reduce((sum, { regions }) => sum + regions.id.length, 0) > 2 * alone.regions.count);
  assert.deepEqual(await drawnFrom(map, tiles), alone);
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

test("an outline ends when what it is around shows, and no label is there without it", async () => {
  // [map, zoom, region, zoom at which its outline ends]
  for (const [name, z, id, gone] of [
    ["one-node", 0, 1, 0], ["two-nodes", 0, 1, 0], ["no-edge", 0, 1, 0],
    // One of one node, which is drawn from zoom 2, and one beside it of two.
    ["lone", 0, 2, 2], ["lone", 2, 1, NEVER],
    // One of all, whose nodes are drawn from zoom 2, and one in a map that draws no node.
    ["opening", 1, 1, 2], ["summary-of-one", 1, 1, NEVER],
  ] as const) {
    const { regions, labels } = await sceneAt(await opened(name), z);
    const at = looks(regions);
    assert.equal(at.get(id)!.gone, gone, `${name}: region ${id}`);
    for (const { kind, id, off } of labels) if (kind === "region") assert.ok(off <= 4 * at.get(id)!.gone!, `${name}: region ${id}`);
  }
  // One of all that is too small to open at any zoom, so its nodes are never drawn.
  const map = await opened("closed");
  const tile = await map.tile(15, 9830, 19660);
  assert.equal(looks((await drawnFrom(map, [tile!])).regions).get(1)!.gone, NEVER);
});

test("an aggregate is hatched while it is closed, and each disc has the colour of the file", async () => {
  const map = await opened("full");
  const tiles = await tilesAt(map, 3);
  const { regions, nodes } = await drawnFrom(map, tiles);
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
  const { open, how, gone } = looks((await drawnFrom(map, tiles)).regions).get(1)!;
  assert.deepEqual([open, how, gone], [NEVER, HATCHED, NEVER]);
});

test("the nodes are in the order of their importance: by zoom, then by degree, then by id", async () => {
  const map = await opened("full");
  const tiles = await tilesAt(map, 4);
  const said = new Map(tiles.flatMap(({ nodes }) => [...nodes.id.entries()].map(([row, id]) =>
    [id, { id, zmin: nodes.zmin[row]!, degree: Number(nodes.degree[row]) }] as const)));
  const order = [...said.values()].sort((a, b) => a.zmin - b.zmin || b.degree - a.degree || a.id - b.id).map(({ id }) => id);
  const { nodes } = await drawnFrom(map, tiles);
  assert.deepEqual([[...nodes.id], nodes.count], [order, order.length]);
});

/** A tile with these regions and nodes, each with what the test does not say. */
function tileOf(
  regions: readonly { id: number; kind?: number; depth?: number; zmin?: number; zNodes?: number; nodes?: number }[],
  nodes: readonly { id: number; region: number; degree?: number }[] = [],
): Tile {
  const u8 = <T>(rows: readonly T[], of: (row: T) => number) => Uint8Array.from(rows, of);
  const u32 = <T>(rows: readonly T[], of: (row: T) => number) => Uint32Array.from(rows, of);
  const place = (rows: readonly unknown[]) => ({ x: new Float32Array(rows.length), y: new Float32Array(rows.length), r: new Float32Array(rows.length).fill(0.1) });
  return {
    z: 0, x: 0, y: 0, cover: 0, strings: ["a name"],
    regions: {
      ...place(regions), id: u32(regions, ({ id }) => id), nodes: BigUint64Array.from(regions, ({ nodes = 5 }) => BigInt(nodes)),
      name: u32(regions, () => 0), merged: u32(regions, () => 0),
      kind: u8(regions, ({ kind = 0 }) => kind), colour: u8(regions, () => 0), depth: u8(regions, ({ depth = 1 }) => depth),
      zmin: u8(regions, ({ zmin = 0 }) => zmin), zNodes: u8(regions, ({ zNodes = NEVER }) => zNodes), zOn: u8(regions, () => NEVER),
      zFull: u8(regions, () => NEVER), zTop: u8(regions, () => NEVER), zEdge: u8(regions, () => NEVER), zOff: u8(regions, () => NEVER),
    },
    nodes: {
      ...place(nodes), id: u32(nodes, ({ id }) => id), region: u32(nodes, ({ region }) => region), name: u32(nodes, () => 0),
      degree: BigUint64Array.from(nodes, ({ degree = 1 }) => BigInt(degree)), colour: u8(nodes, () => 0), zmin: u8(nodes, () => 0),
      zOn: u8(nodes, () => NEVER), zBelow: u8(nodes, () => 0),
    },
  };
}
const FIGURES = { nodes: 1000 };

test("a region opens with the first of what is in it, a region or a node, whether these are held or not", () => {
  // 1 holds 2, which is not drawn and holds 3 and 4; 5 has nodes alone, and 6 nothing that is drawn.
  const parents = [0, 0, 1, 2, 2, 0, 0];
  const tile = tileOf([
    { id: 1, zNodes: 7 }, { id: 3, depth: 3, zmin: 5, zNodes: 7 }, { id: 4, depth: 3, zmin: 4, zNodes: 9 }, { id: 5, zNodes: 6 }, { id: 6 },
  ]);
  const opens = (parentOf: ParentOf) => [...looks(sceneOf([tile], FIGURES, parentOf, NO_LINES).regions)].map(([id, { open }]) => [id, open]);
  assert.deepEqual(opens((id) => parents[id]), [[1, 4], [3, 7], [4, 9], [5, 6], [6, NEVER]]);
  // Before the parents are there, what the tile says of the nodes.
  assert.deepEqual(opens(() => undefined), [[1, 7], [3, 7], [4, 9], [5, 6], [6, NEVER]]);
});

test("a node in a region that is not held has the depth of the nearest one around it, and is a node of that", () => {
  const parents = [0, 0, 1, 2, 0];
  const tile = tileOf([{ id: 1 }, { id: 2, depth: 2 }, { id: 4 }], [{ id: 10, region: 3 }, { id: 11, region: 1 }, { id: 12, region: 4 }]);
  const scene = sceneOf([tile], FIGURES, (id) => parents[id], NO_LINES);
  assert.deepEqual([...looks(scene.nodes)].map(([id, { depth }]) => [id, depth]), [[10, 2], [11, 1], [12, 1]]);
  assert.equal(looks(scene.regions).get(2)!.outline, OUTLINE.leaf);
});

test("an outline is wide at the top, thinner below, and thin where nodes are or an area is hatched", () => {
  const parents = [0, 0, 1, 1, 1, 1, 1, 0];
  const tile = tileOf([
    { id: 1 }, { id: 2, depth: 2 }, { id: 3, depth: 2 }, { id: 4, depth: 2, kind: 2 }, { id: 5, depth: 2, kind: 3 }, { id: 6, depth: 2, kind: 7 },
    { id: 7, kind: 6 },
  ], [{ id: 10, region: 3 }]);
  const at = looks(sceneOf([tile], FIGURES, (id) => parents[id], NO_LINES).regions);
  const { top, below, leaf, thin } = OUTLINE;
  assert.deepEqual([...at].map(([id, { outline, how }]) => [id, outline, how]), [
    [1, top, 0], [2, below, 0], [3, leaf, 0], [4, thin, HATCHED], [5, thin, HATCHED], [6, thin, HATCHED], [7, top, 0],
  ], "an aggregate, an other and the ungrouped are hatched");
});

test("a hatched area with an edge at any depth in it opens, and one without stays closed", () => {
  const parents = [0, 0, 1, 0, 3];
  const tile = (degree: number): Tile => tileOf([{ id: 1, kind: 2, zNodes: 0 }, { id: 2, depth: 2 }],
    [{ id: 10, region: 1, degree: 0 }, { id: 11, region: 2, degree }]);
  const open = (degree: number) => looks(sceneOf([tile(degree)], FIGURES, (id) => parents[id], NO_LINES).regions).get(1)!.open;
  assert.deepEqual([open(1), open(0)], [0, NEVER]);
});

test("a scene asks for the parent of a region a fixed number of times, however many there are and whatever is around them", () => {
  // All beside each other; all in one, below 200 that no tile has; and each in the one before it.
  const many = 20_000;
  for (const [what, parentOf] of [
    ["none in another", () => 0], ["below a chain", (id) => (id > 200 ? 200 : id - 1)], ["each in another", (id) => id - 1],
  ] as [string, (id: number) => number][]) {
    let asked = 0;
    const ids = Array.from({ length: many }, (_, i) => 201 + i);
    const tile = tileOf(ids.map((id) => ({ id })), ids.map((id) => ({ id, region: id })));
    const { regions } = sceneOf([tile], FIGURES, (id) => {
      asked++;
      return parentOf(id);
    }, NO_LINES);
    assert.equal(regions.count, many);
    assert.ok(asked <= 2 * many, `${what}: ${asked} times`);
  }
});

test("the lines of a depth come after its discs and before those of the next one", async () => {
  const map = await opened("full");
  const tiles = await tilesAt(map, 2);
  const line = (depth: number): Line => ({
    ends: [{ kind: "region", id: 1, x: 0.1, y: 0.1, r: 0.1, isNode: false }, { kind: "node", id: 2, x: 0.6, y: 0.6, r: 0.1, isNode: true }],
    bow: 0.1, width: 2, ink: 0.5, depth, first: 0, last: NEVER, marks: ["dot", "head"], isDash: depth === 1, amount: 1n,
  });
  const lines = [line(0), line(1), line(1), line(ABOVE)];
  const { regions, layers, lines: listed } = sceneOf(tiles, map.about, await parentsOf(map), { lines, bandsEnd: new Map(), loops: [] });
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
  // At rest a line that ends at a circle has no mark at either end, and one of two nodes has its own.
  assert.deepEqual([...listed.look.subarray(0, 8)], [0, 1, 0, 0, 0, 1, DASH, 0]);
  assert.deepEqual([...linesFor(lines, undefined, true).look.subarray(0, 8)], [0, 1, 1, 2, 0, 1, 1 + DASH, 2]);
  const ends = line(0).ends.map((end) => ({ ...end, isNode: true })) as unknown as Line["ends"];
  assert.deepEqual([...linesFor([{ ...line(0), ends }]).look], [1, 1, 1, 2]);
  assert.deepEqual([listed.ends.length, listed.form.length, listed.zooms.length], [24, 12, 8]);
  assert.equal((await drawnFrom(map, tiles)).layers.length, 1, "without a line all the discs go together");
});

test("a scene of no tile is empty", async () => {
  const { regions, nodes, labels, layers } = await drawnFrom(await opened("empty"), []);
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
