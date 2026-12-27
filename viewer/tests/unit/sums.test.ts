// SPDX-License-Identifier: Apache-2.0 OR MIT
// The three amounts of a view, against the recount of sums.py, which takes the links one by one.

import assert from "node:assert/strict";
import test from "node:test";
import { everyLine } from "../../src/links/layer.ts";
import type { Sums } from "../../src/links/sums.ts";
import { Loader } from "../../src/load/loader.ts";
import type { Source } from "../../src/source/source.ts";
import { openMap } from "../../src/source/static.ts";
import { toMap, zoomIn, type Camera, type Size } from "../../src/view/view.ts";
import type { Area } from "../../src/links/line.ts";
import { counted, mapFile } from "./expected.ts";
import { graphSource, graphTile, type Graph } from "./graph.ts";

/** Of a reader who goes from view to view on one map. */
async function* sumsOf(source: Source, views: readonly (Camera & Size)[]): AsyncGenerator<Sums | null> {
  let told = Promise.withResolvers<void>();
  const changed = (): void => told.resolve();
  const loader = new Loader(source, (await source.tile(0, 0, 0))!, 1 << 24, changed);
  const layer = everyLine(source, changed);
  for (const view of views) {
    loader.want(view, view);
    for (;;) {
      layer.of(loader.held);
      const box = [...toMap(view, view, 0, 0), ...toMap(view, view, view.width, view.height)] as const;
      const sums = layer.sums(box, zoomIn(view));
      if (layer.isSettled && loader.held.isSettled) {
        yield sums;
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
  for (const [name, all] of maps) {
    const source = await openMap(await mapFile(name), 1 << 26);
    const { arrays, metadata: { measures: [main] } } = source.about;
    const [total] = await source.values(`measures.${main!.name}.internal`, 0, 1);
    let at = 0;
    for await (const sums of sumsOf(source, all.map(({ view }) => view))) {
      const { map, view, ...said } = all[at++]!;
      const what = `${map} at ${JSON.stringify(view)}`;
      assert.notEqual(sums, null, what);
      const { drawn, leftOut, inside, measure: _, isSigned: __, ...counts } = sums!;
      const { drawn: d, leftOut: l, inside: i, ...counted } = said;
      assert.deepEqual(counts, counted, what);
      for (const [is, told] of [[drawn, d], [leftOut, l], [inside, i]] as const) {
        if (typeof told === "string") assert.equal(is, BigInt(told), what);
        else assert.ok(typeof is === "number" && Math.abs(is - told) <= 1e-9 * Math.max(1, Math.abs(told)), `${what}: ${is} is not ${told}`);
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
