// SPDX-License-Identifier: Apache-2.0 OR MIT
// The three amounts of a view, against the recount of sums.py, which takes the links one by one.

import assert from "node:assert/strict";
import test from "node:test";
import { everyLine } from "../../src/links/layer.ts";
import { isInBox } from "../../src/links/sums.ts";
import { Loader } from "../../src/load/loader.ts";
import type { Source } from "../../src/source/source.ts";
import { openMap } from "../../src/source/static.ts";
import { toMap, zoomIn, type Camera, type Size } from "../../src/view/view.ts";
import type { Area, Line, LineLayer } from "../../src/links/line.ts";
import { counted, isAmount, mapFile, nameOf } from "./expected.ts";
import { graphSource, graphTile, type Graph } from "./graph.ts";

/** What a reader who goes from view to view on one map finds in each. */
async function* seenIn<V extends Camera & Size, T>(
  source: Source, views: readonly V[], ask: (layer: LineLayer, box: Area, zoom: number, view: V, lines: readonly Line[]) => T,
): AsyncGenerator<T> {
  let told = Promise.withResolvers<void>();
  const changed = (): void => told.resolve();
  const loader = new Loader(source, (await source.tile(0, 0, 0))!, 1 << 24, changed);
  const layer = everyLine(source, changed);
  for (const view of views) {
    loader.want(view, view);
    for (;;) {
      const { lines } = layer.of(loader.held);
      const box = [...toMap(view, view, 0, 0), ...toMap(view, view, view.width, view.height)] as const;
      const found = ask(layer, box, zoomIn(view), view, lines);
      if (layer.isSettled && loader.held.isSettled) {
        yield found;
        break;
      }
      await told.promise;
      told = Promise.withResolvers();
    }
  }
  loader.stop();
  layer.stop();
}

test("the three amounts of a view are those of a recount from the links", async () => {
  const maps = await counted();
  assert.ok(maps.size > 20, `${maps.size} maps`);
  let whole = 0;
  for (const [name, { views: all }] of maps) {
    const source = await openMap(await mapFile(name), 1 << 26);
    const { arrays, metadata: { measures: [main] } } = source.about;
    const [total] = await source.values(`measures.${main!.name}.internal`, 0, 1);
    let at = 0;
    for await (const sums of seenIn(source, all.map(({ view }) => view), (layer, box, zoom) => layer.sums(box, zoom))) {
      const { map, view, marks: _m, things: _t, ...said } = all[at++]!;
      const what = `${map} at ${JSON.stringify(view)}`;
      assert.notEqual(sums, null, what);
      const { drawn, leftOut, inside, measure: _, isSigned: __, ...counts } = sums!;
      const { drawn: d, leftOut: l, inside: i, ...counted } = said;
      assert.deepEqual(counts, counted, what);
      for (const [is, told] of [[drawn, d], [leftOut, l], [inside, i]] as const) {
        assert.ok(isAmount(is, told), `${what}: ${is} is not ${told}`);
      }
      // Of the whole map, with no loop that only an open region has.
      if (view.zoom > 0 || view.width !== 256 || arrays.has("adjacency.loops")) continue;
      whole++;
      if (typeof total === "bigint") assert.equal((drawn as bigint) + (leftOut as bigint) + (inside as bigint), total, what);
      else assert.ok(Math.abs((drawn as number) + (leftOut as number) + (inside as number) - Number(total)) <= 1e-9 * Number(total), what);
    }
  }
  assert.ok(whole > 10, `${whole} whole maps`);
});

test("in every view the pairs with a line are those of the recount", async () => {
  let seen = 0;
  for (const [name, { views }] of await counted()) {
    const [source, all] = [await openMap(await mapFile(name), 1 << 26), views.filter(({ marks }) => marks !== undefined)];
    let at = 0;
    for await (const marks of seenIn(source, all.map(({ view }) => view), (_, box, zoom, __, lines) => {
      const isIn = isInBox(box);
      return lines.filter(({ first, last, isDash, ends }) => first <= zoom && zoom < last && !isDash && ends.every((end) => isIn(end.isNode ? { ...end, r: 0 } : end)))
        .map(({ ends }) => ends.map(nameOf).sort().join(" - "));
    })) {
      const { view, marks: told } = all[at++]!;
      assert.deepEqual(marks.sort(), told!.map((pair) => pair.toSorted().join(" - ")).sort(), `${name} at ${JSON.stringify(view)}`);
      seen += marks.length;
    }
  }
  assert.ok(seen > 1000, `${seen} lines`);
});

test("what the links of a region or a node lead to is that of the recount, and all of it adds up to what crosses its edge", async () => {
  const wheres = { here: 0, away: 0, hidden: 0 };
  for (const [name, { views }] of await counted()) {
    const source = await openMap(await mapFile(name), 1 << 26);
    const all = views.flatMap(({ view, things = [] }) => things.map((thing) => ({ ...view, thing })));
    let at = 0;
    for await (const lit of seenIn(source, all, (layer, box, zoom, { thing: { thing } }) => {
      const [kind, id] = thing.split(" ") as ["region" | "node", string];
      return layer.lit({ kind, id: Number(id) }, box, zoom);
    })) {
      const { thing: said, ...view } = all[at++]!;
      const what = `${name}, ${said.thing} at ${JSON.stringify(view)}`;
      const { me, isHere, total, unlisted, ends, lines, dashes, isSigned } = lit!;
      assert.deepEqual([nameOf(me!), isHere], [said.thing, said.isHere], what);
      assert.ok(isAmount(total!.amount, said.total), `${what}: ${total!.amount} is not ${said.total}`);
      assert.ok(isAmount(unlisted, said.unlisted), `${what}: ${unlisted} is not ${said.unlisted}`);
      if (!isSigned) for (const [i, way] of (said.ways ?? []).entries()) assert.ok(isAmount(total!.ways![i]!, way), `${what}: way ${i}`);
      const order = (a: readonly [string, ...unknown[]], b: readonly [string, ...unknown[]]): number => (a[0] < b[0] ? -1 : 1);
      const [is, told] = [ends.map(({ name, where, amount }) => [nameOf(name), where, amount] as const).sort(order), said.ends.toSorted(order)];
      assert.deepEqual(is.map(([name, where]) => [name, where]), told.map(([name, where]) => [name, where]), what);
      for (const [i, [end, , amount]] of is.entries()) assert.ok(isAmount(amount, told[i]![2]), `${what}: ${end} has ${amount}, not ${told[i]![2]}`);
      // The strongest first, and a line to each that is here.
      if (!isSigned) assert.ok(ends.every(({ amount }, i) => i === 0 || ends[i - 1]!.amount >= amount), what);
      const here = ends.filter(({ where }) => where === "here");
      assert.equal(lines.length, here.length, what);
      assert.equal(dashes, lines.filter(({ isDash }) => isDash).length, what);
      for (const { where } of ends) wheres[where]++;
    }
  }
  assert.ok(Object.values(wheres).every((count) => count > 10), JSON.stringify(wheres));
});

test("what is in the regions at the top, between them, and the most tightly coupled pairs are those of the recount", async () => {
  let seen = 0;
  for (const [name, { overview: said }] of await counted()) {
    const source = await openMap(await mapFile(name), 1 << 26);
    const view = { x: 0.5, y: 0.5, zoom: 0, width: 256, height: 256 };
    for await (const overview of seenIn(source, [view], (layer) => layer.overview)) {
      const { regions, nodes, pairs, inside, between, coupled } = overview!;
      // A map with pairs that no list says has no number of them.
      assert.deepEqual([regions, nodes, pairs ?? said.pairs], [said.regions, said.nodes, said.pairs], name);
      assert.ok(isAmount(inside, said.inside) && isAmount(between, said.between), `${name}: ${inside} and ${between}`);
      assert.deepEqual(coupled.map(({ ends }) => ends.map(nameOf)), said.coupled.map(([a, b]) => [a, b]), name);
      for (const [i, { amount, times }] of coupled.entries()) {
        assert.ok(isAmount(amount, said.coupled[i]![2]) && Math.abs(times / said.coupled[i]![3] - 1) < 1e-9, `${name}: pair ${i}`);
      }
      seen += coupled.length;
    }
  }
  assert.ok(seen > 30, `${seen} pairs`);
});

/** Those of a made graph in a part of the map, as numbers. */
async function sumsIn(graph: Graph, zoom: number, box: Area): Promise<{ [key: string]: number }> {
  let told = Promise.withResolvers<void>();
  const layer = everyLine(graphSource(graph).source, () => told.resolve());
  for (;;) {
    layer.of({ tiles: [graphTile(graph)], zoom, area: [0, 0, 1, 1] });
    const sums = layer.sums(box, zoom);
    if (layer.isSettled) {
      layer.stop();
      const { pairs, lines, dashes, drawn, leftOut, inside } = sums!;
      return { pairs, lines, dashes, drawn: Number(drawn), leftOut: Number(leftOut), inside: Number(inside) };
    }
    await told.promise;
    told = Promise.withResolvers();
  }
}

test("a loop is no part of what joins the things at the top", async () => {
  const graph: Graph = {
    nodes: 4, regions: [{ parent: 0, x: 0.3, y: 0.5, r: 0.2, from: 0, to: 2 }], links: [[0, 1], [1, 1], [0, 2], [2, 3], [2, 2], [3, 3]],
  };
  const told = Promise.withResolvers<void>();
  const layer = everyLine(graphSource(graph).source, () => told.resolve());
  if (layer.overview === undefined) await told.promise;
  const { regions, nodes, inside, between, pairs } = layer.overview!;
  assert.deepEqual([regions, nodes, inside, between, pairs], [1, 2, 2n, 2n, 2]);
  layer.stop();
});

test("what joins two regions of one parent that are never drawn has no row, and is left out", async () => {
  // An aggregate of two aggregates, each with two regions of one node.
  const at = (i: number) => ({ x: 0.3 + 0.13 * i, y: 0.5 });
  const graph: Graph = {
    nodes: 4, maxZoom: 4,
    regions: [
      { parent: 0, x: 0.5, y: 0.5, r: 0.4, from: 0, to: 4, kind: 2 },
      ...[0, 2].map((i) => ({ parent: 1, x: at(i).x + 0.065, y: 0.5, r: 0.15, from: i, to: i + 2, kind: 2 })),
      ...[0, 1, 2, 3].map((i) => ({ parent: i < 2 ? 2 : 3, ...at(i), r: 0.05, from: i, to: i + 1 })),
    ],
    links: [[0, 1], [1, 2], [0, 3], [2, 3]], place: (node) => [at(node).x, 0.5],
  };
  const all = await sumsIn(graph, 4, [0, 0, 1, 1]);
  assert.deepEqual(all, { pairs: 2, lines: 2, dashes: 0, drawn: 2, leftOut: 2, inside: 0 });
  // With one member in the view nothing joins two of them.
  assert.equal((await sumsIn(graph, 4, [0.25, 0.4, 0.35, 0.6]))["leftOut"], 0);
});

test("a region of one node is in the view with its centre, as the node is", async () => {
  const graph: Graph = {
    nodes: 3, maxZoom: 6, links: [[0, 1], [0, 2]], place: (node) => [[0.29, 0.31, 0.8][node]!, 0.5],
    regions: [{ parent: 0, x: 0.3, y: 0.5, r: 0.02, from: 0, to: 2 }, { parent: 0, x: 0.8, y: 0.5, r: 0.1, from: 2, to: 3 }],
  };
  const box = (right: number): Area => [0, 0, right, 1];
  // As one band, then as the link that it gave way to.
  for (const zoom of [0, 6]) {
    const [pairs, more] = [(await sumsIn(graph, zoom, box(0.75)))["pairs"], (await sumsIn(graph, zoom, box(0.81)))["pairs"]];
    assert.equal(more! - pairs!, 1, `zoom ${zoom}`);
  }
});

test("the leaves with a dash are counted, those in the view", async () => {
  const place = (node: number): [number, number] => (node === 0 ? [0.5, 0.5]
    : [0.5 + 0.3 * Math.cos(2 * Math.PI * (node + 0.5) / 400), 0.5 + 0.3 * Math.sin(2 * Math.PI * (node + 0.5) / 400)]);
  const star: Graph = {
    nodes: 401, maxZoom: 6, regions: [{ parent: 0, x: 0.5, y: 0.5, r: 0.45, from: 0, to: 401 }],
    links: Array.from({ length: 400 }, (_, i) => [0, i + 1] as const), place,
  };
  assert.deepEqual(await sumsIn(star, 6, [0, 0, 1, 1]), { pairs: 400, lines: 105, dashes: 295, drawn: 105, leftOut: 295, inside: 0 });
  const half = await sumsIn(star, 6, [0, 0, 1, 0.5]);
  assert.deepEqual([half["pairs"], half["lines"]! + half["dashes"]!], [200, 200]);
});
