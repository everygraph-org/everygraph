// SPDX-License-Identifier: Apache-2.0 OR MIT
// Where a thing is in the tree of a map, and what several have together, against the links and the
// regions that the map was made from.

import assert from "node:assert/strict";
import test from "node:test";
import { Amounts } from "../../src/links/amounts.ts";
import type { Name } from "../../src/links/line.ts";
import { calledNode } from "../../src/links/names.ts";
import { besideOf, findThing, nextTo, thingOf, type Thing } from "../../src/links/things.ts";
import { togetherOf } from "../../src/links/together.ts";
import { Tree } from "../../src/links/tree.ts";
import { openMap } from "../../src/source/static.ts";
import { idle, resolved, type Join } from "../../src/view/selection.ts";
import { CACHE } from "./agrees.ts";
import { dumpOf, mapFile } from "./expected.ts";
import { broken, graphSource, type Graph, type GraphLink, type GraphRegion } from "./graph.ts";

const { signal } = new AbortController();
/** Numbers from 0 to 1, the same in every run. */
function numbers(seed: number): () => number {
  let state = seed;
  return () => (state = (state * 1_664_525 + 1_013_904_223) % 2 ** 32) / 2 ** 32;
}

/** A graph with groups in groups, some of one node and some that fill the one around them. */
function madeOf(seed: number, more: Partial<Graph> = {}): Graph {
  const random = numbers(seed);
  const nodes = 12 + Math.floor(random() * 40);
  const regions: GraphRegion[] = [];
  const level: { id: number; from: number; to: number; r: number }[] = [{ id: 0, from: 0, to: nodes, r: 0.5 }];
  // Each region is after those of the level around it, as in a file.
  for (const { id, from, to, r } of level) {
    const sizes: number[] = [];
    for (let left = to - from; left > 1 && random() < 0.8 && sizes.length < 5;) {
      const size = 1 + Math.floor(random() * left);
      if (size === to - from && id === 0) break;
      sizes.push(size);
      left -= size;
    }
    let at = from;
    for (const size of sizes.sort((a, b) => b - a)) {
      const region = { parent: id, x: 0.5, y: 0.5, r: Math.fround(r * (random() < 0.3 ? 0.95 : 0.6)), from: at, to: at += size };
      regions.push(region);
      if (regions.length < 60) level.push({ id: regions.length, ...region });
    }
  }
  const seen = new Set<string>();
  const links: GraphLink[] = [];
  for (let i = 0; i < 3 * nodes; i++) {
    const [a, b] = [Math.floor(random() * nodes), Math.floor(random() * nodes)].sort((a, b) => a - b) as [number, number];
    if (seen.has(`${a} ${b}`) || (a === b && random() < 0.7)) continue;
    seen.add(`${a} ${b}`);
    const [there, back] = [BigInt(1 + Math.floor(random() * 9)), more.isDirected && a !== b && random() < 0.5 ? BigInt(1 + Math.floor(random() * 9)) : null];
    links.push([a, b, there, back]);
  }
  return { nodes, regions, links, place: (node) => [node / nodes, 0.5], ...more };
}

test("the arrows go through each group once, the largest first and then its nodes, and each has a key that leads to it", async () => {
  let [groups, hidden] = [0, 0];
  for (let seed = 1; seed <= 40; seed++) {
    const { nodes, regions, source, tree } = (() => {
      const graph = madeOf(seed);
      const { source } = graphSource(graph);
      return { ...graph, source, tree: new Tree(source, signal) };
    })();
    /** What is in a region, as the graph says it. */
    const inside = (id: number): Name[] => {
      const { from, to } = id === 0 ? { from: 0, to: nodes } : regions[id - 1]!;
      const children = regions.flatMap((region, i) => (region.parent === id ? [{ id: i + 1, ...region }] : []));
      const loose = Array.from({ length: to - from }, (_, i) => from + i).filter((node) => !children.some((child) => child.from <= node && node < child.to));
      return [...children.map(({ id }): Name => ({ kind: "region", id })), ...loose.map((id): Name => ({ kind: "node", id }))];
    };
    const next = (name: Name, way: Parameters<typeof nextTo>[3]): Promise<Thing | null> => nextTo(source, tree, name, way, signal);
    const whole: Name = { kind: "region", id: 0 };
    assert.deepEqual([await next(whole, "out"), await next(whole, "next"), await next(whole, "last")], [null, null, null]);
    for (const [id, path] of [[0, []], ...regions.map((_, i) => {
      const path: number[] = [];
      for (let at = i + 1; at > 0; at = regions[at - 1]!.parent) path.unshift(at);
      return [i + 1, path] as const;
    })] as readonly (readonly [number, readonly number[]])[]) {
      const all = inside(id);
      const around: Name = { kind: "region", id };
      if (id > 0 && regions[id - 1]!.to - regions[id - 1]!.from === 1) {
        // What one sees of it is its node.
        assert.equal(await next(around, "in"), null);
        continue;
      }
      const [first, last] = [await next(around, "in"), await next(all.at(-1)!, "last")];
      assert.deepEqual([first?.name, last?.name], [all[0], all.at(-1)]);
      const seen: Name[] = [];
      for (let at = first; at !== null; at = await next(at.name, "next")) {
        const i = seen.push(at.name) - 1;
        const { name, key, rank, of, from, to } = at;
        assert.deepEqual([rank, of, at.path], [i + 1, all.length, name.kind === "region" ? [...path, name.id] : path]);
        assert.deepEqual([from, to], name.kind === "node" ? [name.id, name.id + 1] : [regions[name.id - 1]!.from, regions[name.id - 1]!.to]);
        assert.deepEqual((await findThing(source, tree, key, signal))?.name, name, `${seed}: ${key}`);
        assert.deepEqual((await next(name, "before"))?.name ?? null, all[i - 1] ?? null);
        assert.deepEqual((await next(name, "out"))?.name ?? null, id === 0 ? null : around);
        assert.deepEqual((await next(name, "first"))?.name, all[0]);
        if (!at.isDrawn) hidden++;
      }
      assert.deepEqual(seen, all);
      assert.equal((await besideOf(source, tree, all[0]!, signal)).length, all.length);
      groups++;
    }
  }
  assert.ok(groups > 200 && hidden > 50, `${groups} groups, ${hidden} things that are not drawn`);
});

test("an address that leads to nothing on this map finds nothing, whatever is written in it", async () => {
  const { source } = graphSource(madeOf(3));
  const tree = new Tree(source, signal);
  for (const key of ["", "0", "1.0", "999", "1.999", "n999", "n4294967295", "n99999999999999999999", "99999999999999999999", "n-1", "nx", "1.", ".1", "1..1", "-1", "01", "1e1", " 1", "n1.1", "<b>"]) {
    assert.equal(await findThing(source, tree, key, signal), null, key);
  }
});

test("a node has the number of the graph in a link and in words, also in a map of a view, which counts its own", async () => {
  for (const name of ["directed", "later"]) {
    const { arrays } = (await dumpOf(name)) as unknown as { arrays: Record<string, bigint[]> };
    const inGraph = arrays["nodes.graph"]!.map(Number);
    assert.notEqual(inGraph[1], 1);
    const map = await openMap(await mapFile(`${name}.egmap`), CACHE);
    const tree = new Tree(map, signal);
    const found: (number | undefined)[] = [];
    for (let called = 0; called < Number(map.about.metadata.source.nodes) + 2; called++) found.push((await findThing(map, tree, `n${called}`, signal))?.name.id);
    // Each number of the graph leads to its node, and one that the view left out to none.
    assert.deepEqual(found, found.map((_, called) => (inGraph.includes(called) ? inGraph.indexOf(called) : undefined)), name);
    for (const [id, called] of inGraph.entries()) {
      assert.equal((await thingOf(map, tree, { kind: "node", id }, signal)).key, `n${called}`, name);
      assert.equal((await calledNode(map, id, signal)).id, called, name);
    }
  }
  // Any numbers that increase, of one node too.
  for (let seed = 1; seed <= 60; seed++) {
    const random = numbers(seed);
    const inGraph: number[] = [];
    for (let last = -1; inGraph.length < 1 + (seed % 7) * 5;) inGraph.push(last += 1 + Math.floor(random() ** 3 * 9));
    const { source } = graphSource({ nodes: inGraph.length, regions: [], links: [], inGraph });
    const tree = new Tree(source, signal);
    for (let called = 0; called <= inGraph.at(-1)! + 1; called++) {
      const id = (await findThing(source, tree, `n${called}`, signal))?.name.id;
      assert.equal(id, inGraph.includes(called) ? inGraph.indexOf(called) : undefined, `${called} in ${inGraph.join()}`);
    }
  }
});

test("a node that the file has at two places is refused, not taken for another one", async () => {
  const { source } = graphSource(madeOf(3));
  for (const [array, value] of [["order.map", 5], ["order.inverse", 5], ["order.inverse", 4_000_000_000]] as const) {
    const map = broken(source, array, 4, value);
    await assert.rejects(findThing(map, new Tree(map, signal), "n4", signal), { name: "EgmapError" }, `${array} ${value}`);
  }
  const map = broken(graphSource({ nodes: 3, regions: [], links: [], inGraph: [1, 4, 6] }).source, "nodes.graph", 1, 7);
  await assert.rejects(calledNode(map, 1, signal), { name: "EgmapError" });
});

test("the links of a thing are read once, however many are selected with it", async () => {
  const [nodes, region] = [64, 4];
  const regions = Array.from({ length: nodes / region }, (_, i): GraphRegion => ({ parent: 0, x: 0.5, y: 0.5, r: 0.1, from: region * i, to: region * (i + 1) }));
  const { source, asked } = graphSource({ nodes, regions, links: Array.from({ length: nodes - 1 }, (_, i) => [i, i + 1] as const) });
  const [tree, amounts] = [new Tree(source, signal), Amounts.of(source)!];
  const things = await Promise.all(Array.from({ length: nodes }, (_, id) => thingOf(source, tree, { kind: "node", id }, signal)));
  asked.length = 0;
  const { measures } = await togetherOf(source, tree, amounts, things, [[0, nodes]], signal);
  assert.deepEqual([measures[0]!.inside, measures[0]!.outside], [BigInt(nodes - 1), [0n]]);
  assert.equal(asked.filter(({ array }) => array === "adjacency.targets").length, nodes);
});

test("several things have together what the links of their nodes have, each node once, or nothing is said of it", async () => {
  let [known, all] = [0, 0];
  for (let seed = 1; seed <= 150; seed++) {
    const random = numbers(seed);
    const isDirected = random() < 0.5;
    const graph = madeOf(1000 + seed, { isDirected, hasAmounts: random() < 0.5 });
    const { source } = graphSource(graph);
    const [tree, amounts] = [new Tree(source, signal), Amounts.of(source)!];
    for (let round = 0; round < 6; round++) {
      const names = Array.from({ length: 2 + Math.floor(random() * 3) }, (): Name =>
        (random() < 0.35 || graph.regions.length === 0 ? { kind: "node", id: Math.floor(random() * graph.nodes) } : { kind: "region", id: 1 + Math.floor(random() * graph.regions.length) }));
      const joins = names.map((_, i): Join => (i === 0 || random() < 0.6 ? "or" : random() < 0.5 ? "and" : "and not"));
      const things = await Promise.all(names.map((name) => thingOf(source, tree, name, signal)));
      let picked = new Set<number>();
      for (const [i, { from, to }] of things.entries()) {
        const nodes = new Set(Array.from({ length: to - from }, (_, i) => from + i));
        picked = new Set(joins[i] === "or" ? [...picked, ...nodes] : [...picked].filter((node) => nodes.has(node) === (joins[i] === "and")));
      }
      const spans = resolved(joins, things.map(({ from, to }) => [from, to]));
      const what = `${seed}: ${things.map(({ key }, i) => `${joins[i]} ${key}`).join(", ")}`;
      assert.deepEqual(spans.flatMap(([from, to]) => Array.from({ length: to - from }, (_, i) => from + i)), [...picked].sort((a, b) => a - b), what);
      // One is idle where the nodes are the same with it and without it.
      const upTo = (n: number): string => String(resolved(joins.slice(0, n), things.slice(0, n).map(({ from, to }) => [from, to])));
      assert.deepEqual(idle(joins, things.map(({ from, to }) => [from, to])), joins.map((_, i) => upTo(i + 1) === upTo(i)), what);
      const { nodes, measures } = await togetherOf(source, tree, amounts, things, spans, signal);
      assert.equal(nodes, picked.size, what);
      for (const { measure, inside, outside } of measures) {
        const [within, across] = [[0n], [0n, 0n]] as [bigint[], bigint[]];
        for (const [a, b, there, back] of graph.links) {
          const [out, into] = [there, back ?? null].map((amount) => (amount === null ? 0n : measure.kind === "pairs" ? 1n : amount as bigint)) as [bigint, bigint];
          const [hasA, hasB] = [picked.has(a), picked.has(b)];
          if (hasA && hasB) within[0] = within[0]! + out + into;
          else if (hasA || hasB) [across[0], across[1]] = [across[0]! + (hasA ? out : into), across[1]! + (hasA ? into : out)];
        }
        all++;
        if (inside === null || outside === null) continue;
        known++;
        assert.deepEqual([inside, outside], [within[0], isDirected ? across : [across[0]! + across[1]!]], `${what}, ${measure.kind}`);
      }
    }
  }
  assert.ok(known > 0.7 * all, `${known} of ${all} amounts`);
});
