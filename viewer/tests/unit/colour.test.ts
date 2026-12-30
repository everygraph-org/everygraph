// SPDX-License-Identifier: Apache-2.0 OR MIT
// The colours of a map by a level and by a layer, against what tools/egmap.py reads: the colours
// that the writer chose for the top level, and the value of each node.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { Colours, type Key } from "../../src/links/colour.ts";
import type { MapHandle } from "../../src/core/map.ts";
import { huesOf, NEUTRAL, touch } from "../../src/links/hues.ts";
import { thingOf, type Thing } from "../../src/links/things.ts";
import { Tree } from "../../src/links/tree.ts";
import { colourOfSummed, colourOfValue, cutsOf, entriesOf, joined, NO_VALUE, positionsIn, scaleOf, summedOf, type Entry } from "../../src/links/values.ts";
import { openMap } from "../../src/source/static.ts";
import type { Source } from "../../src/source/source.ts";
import type { Layer as LayerInfo } from "../../src/format/metadata.ts";
import { valueSaid } from "../../src/tools/key.ts";
import { resolved } from "../../src/view/selection.ts";
import { COLOUR } from "../../src/words.ts";
import { dumpOf, mapFile } from "./expected.ts";
import { broken, graphSource } from "./graph.ts";

const { signal } = new AbortController();

interface SharedMap { readonly name: string; readonly tops: readonly [x: number, y: number, r: number, nodes: number, neutral: boolean][]; readonly hues: readonly number[] }
const shared = JSON.parse(readFileSync(new URL("../shared/hues.json", import.meta.url), "utf8")) as { readonly maps: readonly SharedMap[] };

test("the hues of real groups are those that the writer of a map gives them", () => {
  for (const { name, tops, hues } of shared.maps) {
    assert.deepEqual([...huesOf(tops.map(([x, y, r, nodes, isNeutral]) => ({ x, y, r, nodes, isNeutral })))], hues, name);
  }
});

test("where nine hues are not enough each is used, and a group without one has the neutral", () => {
  // Twelve in one place touch each other.
  const all = Array.from({ length: 12 }, (_, i) => ({ x: 0.5, y: 0.5, r: 0.1, nodes: 20 - i, isNeutral: i === 11 }));
  const hues = [...huesOf(all)];
  assert.deepEqual([new Set(hues.slice(0, 11)).size, hues[11]], [9, NEUTRAL]);
  assert.deepEqual([...huesOf([])], []);
});

/** The map, its tree, and each of its tiles in the dump. */
async function opened(name: string): Promise<{ source: Source; tree: Tree; colours: Colours; tiles: (readonly [number, number, number])[]; arrays: { [name: string]: (bigint | string)[] } }> {
  const [source, dump] = [await openMap(await mapFile(`${name}.egmap`), 1 << 26), await dumpOf(name) as unknown as { tiles: { z: bigint; x: bigint; y: bigint }[]; arrays: { [name: string]: (bigint | string)[] } }];
  const tree = new Tree(source, signal);
  return { source, tree, colours: new Colours(source, tree, () => {}), tiles: dump.tiles.map(({ z, x, y }) => [Number(z), Number(x), Number(y)] as const), arrays: dump.arrays };
}
/** What is asked for until it is known. */
async function known<T>(ask: () => T | undefined, { painted, keys }: Colours): Promise<T> {
  for (;;) {
    const value = ask();
    if (value !== undefined) return value;
    for (const { failure } of [painted, keys]) if (failure !== undefined) throw failure;
    await new Promise(setImmediate);
  }
}

test("the level at the top, computed here, has the colours that the writer put in every tile", async () => {
  let entities = 0;
  for (const name of ["full", "grouped", "directed", "directed-pairs", "many", "placed", "grid", "folded", "deep"]) {
    const { source, colours, tiles } = await opened(name);
    for (const at of tiles) {
      const tile = (await source.tile(...at))!;
      const painted = await colours.byLevel(tile, 1);
      assert.deepEqual([[...Array.from(painted.regions)], [...Array.from(painted.nodes)]], [[...tile.regions.colour], [...tile.nodes.colour]], `${name} ${at.join("/")}`);
      entities += tile.regions.id.length + tile.nodes.id.length;
    }
  }
  assert.ok(entities > 500, `${entities}`);
});

test("the groups of a deeper level have hues of their own, and all in one has its hue", async () => {
  const seen = { hued: 0, above: 0, unsplit: 0, touching: 0 };
  for (const name of ["full", "grouped", "directed-pairs", "many", "placed"]) {
    const { source, tree, colours, tiles, arrays } = await opened(name);
    const parents = arrays["regions.parent"]!.map(Number);
    const depths: number[] = [0];
    for (const [id, parent] of parents.entries()) if (id > 0) depths.push(depths[parent]! + 1);
    const isLeftOver = (id: number): boolean => id > 0 && ([2, 3, 7].includes(Number(arrays["regions.kind"]![id])) || isLeftOver(parents[id]!));
    for (const level of [2, 3]) {
      const hues = new Map<number, number>();
      for (const at of tiles) {
        const tile = (await source.tile(...at))!;
        const painted = await known(() => colours.of(tile, level), colours);
        for (const [i, id] of tile.regions.id.entries()) hues.set(id, painted.regions[i]!);
        // A node has the colour of its region.
        for (const [i, home] of tile.nodes.region.entries()) if (hues.has(home)) assert.equal(painted.nodes[i], hues.get(home), `${name}: node ${tile.nodes.id[i]}`);
      }
      for (const [id, hue] of hues) {
        const parent = parents[id]!;
        const isSplit = parents.includes(id);
        const what = `${name} level ${level}: region ${id}`;
        if (isLeftOver(id) || (depths[id]! < level && isSplit)) assert.equal(hue, NEUTRAL, what);
        else assert.ok(hue < NEUTRAL, what);
        if (depths[id]! > level && hues.has(parent) && !isLeftOver(id)) assert.equal(hue, hues.get(parent), what);
        if (depths[id]! < level) seen[isSplit ? "above" : "unsplit"]++;
        else seen.hued++;
      }
      const [regions, ids] = [await tree.regions([...parents.keys()]), [...hues.keys()].filter((id) => depths[id] === level && !isLeftOver(id))];
      for (const a of ids) {
        for (const b of ids) {
          if (a >= b || parents[a] !== parents[b] || !touch(regions[a]!, regions[b]!)) continue;
          assert.notEqual(hues.get(a), hues.get(b), `${name} level ${level}: ${a} and ${b}`);
          seen.touching++;
        }
      }
    }
  }
  for (const [what, count] of Object.entries(seen)) assert.ok(count > 3, `${what}: ${count}`);
});

/** A value of a dump in the type of a layer. */
function decoded(type: string, value: bigint | string): number | bigint {
  if (typeof value === "string") return value.length === 64 ? BigInt.asIntN(256, BigInt(`0x${value}`)) : BigInt(value);
  if (type === "float32") return new Float32Array(new Uint32Array([Number(value)]).buffer)[0]!;
  return type === "float64" ? new Float64Array(new BigUint64Array([value]).buffer)[0]! : value;
}
const isIn = (value: number | bigint, { from, until }: Entry): boolean => from! <= value && (until === null || value < until);
const isNear = (a: number | bigint, b: number | bigint): boolean => (typeof a === "bigint" ? a === b : Math.abs(a - Number(b)) <= 1e-9 * Math.max(1, Math.abs(a)));

for (const map of ["full", "grouped"]) {
  test(`every number of the key and every colour of a layer of ${map} comes from the values of the nodes`, async () => {
    const { source, tree, colours, tiles, arrays } = await opened(map);
    const { nodes, regions, metadata: { layers } } = source.about;
    let [counted, coloured] = [0, 0];
    for (const [name, layer] of layers) {
      const bits = arrays[`layers.${name}.valid`];
      const values = arrays[`layers.${name}.node`]!.map((value, at) =>
        (bits === undefined || (Number(bits[at >> 3]) >> (at & 7)) & 1 ? decoded(layer.type, value) : null));
      const spanOf = (id: number): [number, number] => {
        const first = Number(arrays["regions.first"]![id]);
        return [first, first + Number(arrays["regions.nodes"]![id])];
      };
      const scale = await scaleOf(source, name, layer, signal);
      const check = (key: Key, of: readonly (number | bigint | null)[], what: string): void => {
        const some = of.filter((value) => value !== null);
        assert.deepEqual([key.summed.nodes, key.summed.count], [of.length, some.length], what);
        const hasParts = source.about.arrays.has(`layers.${name}.hist`);
        // What no entry has is nothing.
        if (hasParts) assert.equal(key.entries.reduce((sum, { nodes }) => sum + nodes!, 0), some.length, what);
        for (const entry of key.entries) {
          const here = some.filter((value) => (layer.legend === undefined ? isIn(value, entry) : layer.legend[Number(value)] === entry.kind));
          assert.equal(entry.nodes, hasParts ? here.length : null, `${what}: ${entry.kind ?? entry.from}`);
          for (const value of here) assert.equal(colourOfValue(scale, value), entry.colour, what);
        }
        if (some.length === 0 || !hasParts) assert.equal(key.most, null, what);
        else assert.equal(key.most!.nodes, Math.max(...key.entries.map(({ nodes }) => nodes!)), what);
        if (layer.legend === undefined && some.length > 0) {
          const sum = some.reduce((sum, value) => (typeof sum === "bigint" ? sum + (value as bigint) : sum + Number(value)), layer.type.startsWith("float") ? 0 : 0n);
          assert.ok(isNear(key.summed.sum!, sum), `${what}: the sum ${key.summed.sum} is not ${sum}`);
          for (const [is, isBefore] of [[key.summed.least!, (a, b) => a < b], [key.summed.most!, (a, b) => a > b]] as [number | bigint, (a: number | bigint, b: number | bigint) => boolean][]) {
            assert.ok(some.some((value) => value === is) && !some.some((value) => isBefore(value, is)), `${what}: ${is}`);
          }
        }
        counted++;
      };
      const key = (things: readonly Thing[], spans: readonly (readonly [number, number])[] | null) => known(() => colours.key(name, things, spans), colours);
      check((await key([], null))!, values, `${name} of the map`);
      const things = await Promise.all(Array.from({ length: regions - 1 }, (_, i) => thingOf(source, tree, { kind: "region", id: i + 1 }, signal)));
      for (const thing of things) {
        const one = (await key([thing], [spanOf(thing.name.id)]))!;
        const of = values.slice(...spanOf(thing.name.id));
        check(one, of, `${name} of region ${thing.name.id}`);
        // The colour is that of the mean, or of the kind of most.
        const [summed] = await summedOf(source, name, layer, [thing.name.id], false, signal);
        const some = of.filter((value) => value !== null);
        const mean = some.reduce<number>((sum, value) => sum + Number(value), 0) / some.length;
        const entry = some.length === 0 ? undefined : layer.legend === undefined
          // Beside the lowest value of a step, a mean in binary64 can be on the other side of it.
          ? one.entries.findLast(({ from }) => Number(from) <= mean) ?? one.entries[0] : one.most;
        const isBeside = layer.legend === undefined && one.entries.some(({ from }) => Math.abs(Number(from) - mean) <= 1e-9 * Math.abs(mean));
        if (!isBeside) assert.equal(colourOfSummed(scale, summed!), entry?.colour ?? NO_VALUE, `${name} of region ${thing.name.id}`);
      }
      // Two groups and a node beside them, together.
      const node = await thingOf(source, tree, { kind: "node", id: Number(arrays["order.map"]![nodes - 1]) }, signal);
      const parts = [...things.filter(({ path }) => path.length === 1).slice(0, 2).filter(({ to }) => to < nodes), node];
      const spans = resolved(parts.map(() => "or"), parts.map(({ from, to }) => [from, to]));
      check((await key(parts, spans))!, spans.flatMap(([from, to]) => values.slice(from, to)), `${name} of several`);
      // What is left of a group without one inside it is in no row of the file.
      const inner = things.find(({ path, isNode }) => path.length === 2 && !isNode)!;
      const outer = things.find(({ name: { id } }) => id === inner.path[0])!;
      if (inner.to - inner.from < outer.to - outer.from) {
        assert.equal(await key([outer, inner], resolved(["or", "and not"], [[outer.from, outer.to], [inner.from, inner.to]])), null);
      }

      for (const at of tiles) {
        const tile = (await source.tile(...at))!;
        const painted = await known(() => colours.of(tile, name), colours);
        for (const [i, id] of tile.nodes.id.entries()) {
          assert.equal(painted.nodes[i], colourOfValue(scale, values[Number(arrays["order.inverse"]![id])]!), `${name}: node ${id} in ${at.join("/")}`);
          coloured++;
        }
        const summed = await summedOf(source, name, layer, [...tile.regions.id], false, signal);
        assert.deepEqual([...Array.from(painted.regions)], summed.map((one) => colourOfSummed(scale, one)));
      }
    }
    assert.ok(counted > 100 && coloured > 200, `${counted} keys, ${coloured} nodes`);
  });
}

test("the steps of a number are whole bins, each with as many nodes as the others as far as they can", () => {
  for (const [parts, cuts] of [
    [[10, 10, 10, 10, 10], [1, 2, 3, 4]], [[20, 20, 20, 20, 20, 20, 20, 20, 20, 20], [2, 4, 6, 8]],
    // A first bin of most of the nodes is a step of its own.
    [[90, 5, 3, 1, 1], [1]], [[60, 10, 10, 10, 10], [1, 3]], [[1, 1, 98], [2]],
    // An empty bin goes with the step before it, or begins one, and never is one.
    [[5, 0, 0, 5], [1]], [[0, 0, 5, 0], []], [[0, 5, 5, 0], [2]], [[7], []], [[0, 0], []], [[], []],
  ] as const) assert.deepEqual(cutsOf(parts), cuts, `[${parts.join()}]`);
});

/** A map in memory with one layer of numbers, by map position, and no bins. */
const plain = (values: readonly bigint[]): Source => {
  const { source } = graphSource({ nodes: values.length, regions: [], links: [] });
  const sum = values.reduce((a, b) => a + b, 0n);
  const least = values.reduce((a, b) => (a < b ? a : b));
  const arrays: { readonly [name: string]: readonly bigint[] } = {
    "layers.l1.node": values, "layers.l1.region.count": [BigInt(values.length)], "layers.l1.region.sum": [sum], "layers.l1.region.min": [least], "layers.l1.region.max": [values.reduce((a, b) => (a > b ? a : b))],
  };
  return { about: source.about, tile: source.tile, values: (name, from, to) => (name in arrays ? Promise.resolve(arrays[name]!.slice(from, to)) : source.values(name, from, to)) };
};
const NUMBERS = { title: "n", type: "int64", origin: { unknown: "{}" } } as unknown as Parameters<typeof scaleOf>[2];

test("without bins a number has steps of one width, and the key no count", async () => {
  for (const [values, steps] of [[[0n, 9n], [0n, 2n, 4n, 6n, 8n]], [[4n, 6n], [4n, 5n, 6n]], [[-3n, -3n], [-3n]]] as const) {
    const scale = await scaleOf(plain(values), "l1", NUMBERS, signal);
    assert.deepEqual(scale.steps, steps);
    assert.deepEqual(entriesOf(scale, scale.whole).map(({ from, nodes }) => [from, nodes]), steps.map((from) => [from, null]));
    assert.deepEqual([values[0], values.at(-1)!].map((value) => colourOfValue(scale, value)), steps.length === 1 ? [12, 12] : [10, 14]);
    assert.equal(joined([scale.whole, scale.whole]).parts, null);
  }
});

test("a node is found among those of its region in a run of any length, and a file where it is not there is refused", async () => {
  const nodes = 200_000;
  // Every third id, so that some are not there.
  const order = Uint32Array.from({ length: nodes }, (_, i) => 3 * i);
  let read = 0;
  const source = { values: (_: string, from: number, to: number) => {
    read += to - from;
    return Promise.resolve(order.slice(from, to));
  } } as unknown as Source;
  const positions = [0, 1, 77_777, 99_999, 100_000, 199_999];
  assert.deepEqual(await positionsIn(source, positions.map((at) => 3 * at), 0, nodes, signal), positions);
  assert.deepEqual(await positionsIn(source, [], 0, nodes, signal), []);
  assert.ok(read < 200_010, `${read} values were read`);
  read = 0;
  assert.deepEqual(await positionsIn(source, [30], 0, nodes, signal), [10]);
  assert.ok(read < 65_000, `${read} values were read`);
  await assert.rejects(positionsIn(source, [31], 0, nodes, signal), /array order.map: node 31 is not among those of its region/);
});

test("the share of a kind is its own, also where the kinds that share a colour have more nodes together", () => {
  const legend = Array.from({ length: 12 }, (_, i) => `kind ${i}`);
  const summed = { nodes: 10, count: 10, sum: null, least: null, most: null, parts: [4, 0, 0, 0, 0, 0, 0, 0, 0, 2, 2, 2] };
  const layer = { title: "kind", type: "category", legend } as unknown as LayerInfo;
  const scale = { name: "l1", layer, steps: [], stepOf: [], whole: summed };
  const entries = entriesOf(scale, summed);
  assert.equal(entries.at(-1)!.nodes, 6);
  const key: Key = { scale, summed, entries, most: entries.at(-1)! };
  const map = { state: { colour: "l1" }, source: { about: { metadata: { layers: new Map([["l1", layer]]) } } }, key: () => key } as unknown as MapHandle;
  assert.equal(valueSaid(map, { kind: "region", id: 1 }), COLOUR.mostly("kind 0", "40 %"));
});

test("a kind that the legend does not have is refused", async () => {
  const source = await openMap(await mapFile("full.egmap"), 1 << 24);
  const [name] = [...source.about.metadata.layers].find(([, { legend }]) => legend?.length === 2)!;
  const other = new Colours(broken(source, `layers.${name}.node`, 0, 2), new Tree(source, signal), () => {});
  const node = await thingOf(source, new Tree(source, signal), { kind: "node", id: Number((await source.values("order.map", 0, 1))[0]) }, signal);
  await assert.rejects(known(() => other.key(name, [node], [[0, 1]]), other), /array layers\.l12\.node: 2 is no kind of its legend/);
});
