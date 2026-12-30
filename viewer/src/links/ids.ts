// SPDX-License-Identifier: Apache-2.0 OR MIT
// The numbers of a node: the one that the map gives it, its place in the order of the map, and the
// one that the graph gives it. A map of a view counts its own nodes, so there the first and the last
// differ (docs/spec/egmap.md § 5.5), and a person is told the last one alone.

import { need } from "../format/bytes.ts";
import type { Source } from "../source/source.ts";

const GRAPH = "nodes.graph";

const valueAt = async (source: Source, array: string, at: number, signal: AbortSignal): Promise<number> =>
  Number((await source.values(array, at, at + 1, signal))[0]);

/** The map position of a node. */
export async function positionOf(source: Source, id: number, signal: AbortSignal): Promise<number> {
  const at = await valueAt(source, "order.inverse", id, signal);
  need(at < source.about.nodes, `array order.inverse: node ${id} is at no place`);
  need(await valueAt(source, "order.map", at, signal) === id, `array order.map: node ${id} is not at its place`);
  return at;
}

/** What the graph calls a node of the map. */
export async function inGraph(source: Source, id: number, signal: AbortSignal): Promise<number> {
  const { arrays, metadata: { source: { nodes } } } = source.about;
  if (!arrays.has(GRAPH)) return id;
  const called = await valueAt(source, GRAPH, id, signal);
  need(called < nodes, `array ${GRAPH}: node ${id} is none of the graph`);
  return called;
}

/** The node of the map that the graph calls so; null when the map does not have it. */
export async function inMap(source: Source, called: number, signal: AbortSignal): Promise<number | null> {
  const { nodes, arrays, metadata: { source: { nodes: all } } } = source.about;
  if (!arrays.has(GRAPH)) return called < nodes ? called : null;
  // They increase, so no more are before one than the view left out, and none is after its own number.
  let [low, high] = [Math.max(called - (Number(all) - nodes), 0), Math.min(called + 1, nodes)];
  while (low < high) {
    const middle = Math.floor((low + high) / 2);
    const there = await valueAt(source, GRAPH, middle, signal);
    if (there === called) return middle;
    if (there < called) low = middle + 1;
    else high = middle;
  }
  return null;
}
