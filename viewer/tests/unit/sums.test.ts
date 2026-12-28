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
import { saidOf } from "../../src/tools/caption.ts";
import type { Sums } from "../../src/links/sums.ts";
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

test("in every view the pairs with a line, the form of each and their order are those of the recount", async () => {
  let [seen, given] = [0, 0];
  const marks = { none: 0, dot: 0, head: 0 };
  const isNear = (is: number, told: number): boolean => Math.abs(is - told) < 1e-9;
  for (const [name, { views }] of await counted()) {
    const [source, all] = [await openMap(await mapFile(name), 1 << 26), views.filter(({ marks }) => marks !== undefined)];
    let at = 0;
    for await (const drawn of seenIn(source, all.map(({ view }) => view), (_, box, zoom, __, lines) => {
      const isIn = isInBox(box);
      return lines.filter(({ first, last, isDash, ends }) => first <= zoom && zoom < last && !isDash && ends.every((end) => isIn(end.isNode ? { ...end, r: 0 } : end)))
        .map((line) => ({ line, pair: line.ends.map(nameOf) as [string, string] }));
    })) {
      const { view, marks: told } = all[at++]!;
      const what = `${name} at ${JSON.stringify(view)}`;
      const forms = new Map(told!.map((one) => [[one[0], one[1]].sort().join(" - "), one]));
      assert.deepEqual(drawn.map(({ pair }) => pair.toSorted().join(" - ")).sort(), [...forms.keys()].sort(), what);
      let before = [-1, 0, 0];
      for (const { line, pair } of drawn) {
        const [a, , depth, width, ink, ...ends] = forms.get(pair.toSorted().join(" - "))!;
        const own = `${what}: ${pair.join(" - ")}`;
        assert.ok(isNear(line.width, width) && isNear(line.ink, ink), `${own} is ${line.width} px at ${line.ink}, not ${width} px at ${ink}`);
        assert.deepEqual(line.marks, a === pair[0] ? ends : ends.toReversed(), own);
        // Each lies on the ones before it: of the same depth the stronger, and of equals the wider.
        const now = [depth ?? Infinity, ink, width];
        const first = now.findIndex((value, i) => value !== before[i] && !isNear(value, before[i]!));
        assert.ok(first < 0 || now[first]! > before[first]!, `${own} lies on a stronger one`);
        before = now;
        for (const end of ends) marks[end]++;
        if (depth === null) given++;
        seen++;
      }
    }
  }
  assert.ok(seen > 1000 && given > 100 && Object.values(marks).every((count) => count > 100), JSON.stringify({ seen, given, marks }));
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
      const { me, isHere, total, unlisted, ends, lines, dashes, isShared } = lit!;
      assert.deepEqual([nameOf(me!), isHere], [said.thing, said.isHere], what);
      assert.ok(isAmount(total!.amount, said.total), `${what}: ${total!.amount} is not ${said.total}`);
      assert.ok(isAmount(unlisted.amount, said.unlisted), `${what}: ${unlisted.amount} is not ${said.unlisted}`);
      assert.deepEqual([total!.links, unlisted.links], said.links.map(BigInt), what);
      assert.equal(ends.reduce((sum, { links }) => sum + links, 0n) + unlisted.links, total!.links, what);
      for (const [i, way] of (said.ways ?? []).entries()) assert.ok(isAmount(total!.ways![i]!, way), `${what}: way ${i}`);
      const order = (a: readonly [string, ...unknown[]], b: readonly [string, ...unknown[]]): number => (a[0] < b[0] ? -1 : 1);
      const [is, told] = [ends.map(({ name, where, amount }) => [nameOf(name), where, amount] as const).sort(order), said.ends.toSorted(order)];
      assert.deepEqual(is.map(([name, where]) => [name, where]), told.map(([name, where]) => [name, where]), what);
      for (const [i, [end, , amount]] of is.entries()) assert.ok(isAmount(amount, told[i]![2]), `${what}: ${end} has ${amount}, not ${told[i]![2]}`);
      // The strongest first, and a line to each that is here.
      const by = isShared ? "amount" : "links";
      assert.ok(ends.every((end, i) => i === 0 || ends[i - 1]![by] >= end[by]), what);
      const here = ends.filter(({ where }) => where === "here");
      assert.equal(lines.length, here.length, what);
      assert.equal(dashes, lines.filter(({ isDash }) => isDash).length, what);
      for (const { where } of ends) wheres[where]++;
    }
  }
  assert.ok(Object.values(wheres).every((count) => count > 10), JSON.stringify(wheres));
});

test("the groups at the top, what is in them, in the circle of the small ones and between, and the pairs with the most between them are those of the recount", async () => {
  let [seen, small] = [0, 0];
  for (const [name, { overview: said }] of await counted()) {
    const source = await openMap(await mapFile(name), 1 << 26);
    const { arrays, metadata: { measures: [main] } } = source.about;
    const view = { x: 0.5, y: 0.5, zoom: 0, width: 256, height: 256 };
    for await (const overview of seenIn(source, [view], (layer) => layer.overview)) {
      const { groups, small: groupsInOne, links } = overview!;
      const { all, inside, small: many, ungrouped, pairs, between, strongest } = links!;
      assert.deepEqual(groups.map(({ name, nodes }) => [nameOf(name), nodes]), said.groups, name);
      assert.equal(groupsInOne, said.small?.groups ?? 0, name);
      assert.deepEqual([inside, many, ungrouped, between].map((part) => Number(part?.links ?? 0)), said.links, name);
      assert.equal(all.links, BigInt(said.links.reduce((sum, n) => sum + n)), name);
      // Each link of the bar is in one of them, but for a loop of a node that is in no region.
      if (!arrays.has("adjacency.loops")) assert.equal(all.links, source.about.edges, name);
      // A map with pairs that no list says has no number of them.
      assert.equal(pairs ?? said.pairs, said.pairs, name);
      for (const [is, told] of [[inside, said.inside], [many, said.small?.amount], [between, said.between]] as const) {
        assert.ok(is === null ? told === undefined : isAmount(is.amount, told!), `${name}: ${is?.amount} is not ${told}`);
      }
      // A loop of a node that is in no region joins nothing.
      const [whole] = await source.values(`measures.${main!.name}.internal`, 0, 1);
      if (typeof whole === "bigint" && !arrays.has("adjacency.loops")) {
        assert.equal([inside, many, ungrouped, between].reduce((sum, part) => sum + BigInt(part?.amount ?? 0), 0n), whole, name);
      }
      assert.deepEqual(strongest.map(({ ends }) => ends.map(({ name }) => nameOf(name))), said.most.map(([a, b]) => [a, b]), name);
      for (const [i, pair] of strongest.entries()) assert.ok(isAmount(Number(pair[links!.isShared ? "amount" : "links"]), said.most[i]![2]), `${name}: pair ${i}`);
      seen += strongest.length;
      small += groupsInOne;
    }
  }
  assert.ok(seen > 10 && small > 2, `${seen} pairs, ${small} small groups`);
});

/** Those of a made graph in a part of the map. */
async function sumsOf(graph: Graph, zoom: number, box: Area): Promise<Sums> {
  let told = Promise.withResolvers<void>();
  const layer = everyLine(graphSource(graph).source, () => told.resolve());
  for (;;) {
    layer.of({ tiles: [graphTile(graph)], zoom, area: [0, 0, 1, 1] });
    const sums = layer.sums(box, zoom);
    if (layer.isSettled) {
      layer.stop();
      return sums!;
    }
    await told.promise;
    told = Promise.withResolvers();
  }
}
/** The same as numbers. */
async function sumsIn(graph: Graph, zoom: number, box: Area): Promise<{ [key: string]: number }> {
  const { pairs, lines, dashes, drawn, leftOut, inside } = await sumsOf(graph, zoom, box);
  return { pairs, lines, dashes, drawn: Number(drawn), leftOut: Number(leftOut), inside: Number(inside) };
}

test("while the root is closed what joins its members is left out, and with what is in them that is the whole graph", async () => {
  // 60 regions of 4 nodes: a ring in each, and each node with one of the next region or of the one after.
  const graph: Graph = {
    nodes: 240, maxZoom: 4,
    regions: Array.from({ length: 60 }, (_, i) => ({ parent: 0, x: 0.1 + 0.08 * (i % 10), y: 0.2 + 0.1 * Math.floor(i / 10), r: 0.03, from: 4 * i, to: 4 * i + 4 })),
    links: Array.from({ length: 240 }, (_, i) => [[i, i % 4 === 3 ? i - 3 : i + 1], [i, (i + 4 + 4 * (i % 2)) % 240]] as const).flat(),
  };
  // It opens at 14 · √120 / 0.5 = 307 px, and that is zoom 0.26.
  const [far, near] = [await sumsOf(graph, 0.15, [0, 0, 1, 1]), await sumsOf(graph, 0.3, [0, 0, 1, 1])];
  const { isFar, pairs, lines, drawn, leftOut, inside } = far;
  assert.deepEqual({ isFar, pairs, lines, drawn, leftOut, inside }, { isFar: true, pairs: 120, lines: 0, drawn: 0n, leftOut: 240n, inside: 240n });
  assert.deepEqual([near.isFar, near.pairs, near.inside, (near.drawn as bigint) + (near.leftOut as bigint)], [false, 120, 240n, 240n]);
  assert.ok(near.lines > 0);
  // Of a part of the map, what has its two ends there.
  const part = await sumsOf(graph, 0.15, [0, 0, 0.5, 1]);
  assert.ok(0 < part.pairs && part.pairs < 120 && (part.inside as bigint) < 240n && part.lines === 0);
});

test("what the rounding of a sum leaves is not left out", async () => {
  // An aggregate of two aggregates, so that some pairs may have no row, and both links have one.
  const graph: Graph = {
    nodes: 4, maxZoom: 4, hasAmounts: true, links: [[0, 1, 0.3], [2, 3, 0.6]], place: (node) => [0.3 + 0.13 * node, 0.5],
    regions: [
      { parent: 0, x: 0.5, y: 0.5, r: 0.4, from: 0, to: 4, kind: 2 },
      ...[0, 2].map((i) => ({ parent: 1, x: 0.365 + 0.13 * i, y: 0.5, r: 0.15, from: i, to: i + 2, kind: 2 })),
      ...[0, 1, 2, 3].map((i) => ({ parent: i < 2 ? 2 : 3, x: 0.3 + 0.13 * i, y: 0.5, r: 0.05, from: i, to: i + 1 })),
    ],
  };
  const sums = await sumsOf(graph, 4, [0, 0, 1, 1]);
  assert.equal(sums.leftOut, 0);
  assert.deepEqual(saidOf(sums), ["2 of 2 connected pairs drawn: 100 % of the value between what is shown"]);
});

test("a loop is no part of what joins the things at the top", async () => {
  const graph: Graph = {
    nodes: 4, regions: [{ parent: 0, x: 0.3, y: 0.5, r: 0.2, from: 0, to: 2 }], links: [[0, 1], [1, 1], [0, 2], [2, 3], [2, 2], [3, 3]],
  };
  const told = Promise.withResolvers<void>();
  const layer = everyLine(graphSource(graph).source, () => told.resolve());
  if (layer.overview === undefined) await told.promise;
  const { groups, small, links } = layer.overview!;
  assert.deepEqual([groups.length, small, links!.inside.links, links!.between.links], [1, 0, 2n, 2n]);
  // A pair with a node is none of two groups.
  assert.deepEqual([links!.pairs, links!.strongest], [0, []]);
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
