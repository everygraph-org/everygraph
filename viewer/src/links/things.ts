// SPDX-License-Identifier: Apache-2.0 OR MIT
// Where a region or a node is in the tree of the map, whatever the view is: what is around it,
// what is beside it and what is in it. It is the tree of the file, with the regions that are
// never drawn (docs/spec/egmap.md § 3.1).

import { need } from "../format/bytes.ts";
import type { Source } from "../source/source.ts";
import type { Name, Placed } from "./line.ts";
import type { Tree } from "./tree.ts";

/** A region or a node, and its place in the tree. The region 0 is the whole map. */
export interface Thing extends Placed {
  /** A node, or a region of one node, of which that node is what one sees. */
  readonly isNode: boolean;
  /** Its nodes by their map positions, `to` not included. */
  readonly from: number;
  readonly to: number;
  /** The regions that hold it, from the outermost in; a region is the last one itself. */
  readonly path: readonly number[];
  /** What an address calls it. */
  readonly key: string;
  /** Its place among all that is in the region around it, from 1 on: the regions by their size, then the nodes. */
  readonly rank: number;
  readonly of: number;
  /** The regions in it: the id of the first one, and how many there are. */
  readonly inside: { readonly first: number; readonly count: number };
  readonly isDrawn: boolean;
}

/** The region around a thing; 0 for the whole map. */
export const aroundOf = ({ name: { kind }, path }: Pick<Thing, "name" | "path">): number => path.at(kind === "node" ? -1 : -2) ?? 0;

/** What is in a region: its children, and the nodes that none of them holds, by their map positions. */
interface Members {
  readonly first: number;
  readonly regions: number;
  readonly loose: number;
  readonly nodes: number;
}
async function membersOf(source: Source, tree: Tree, id: number): Promise<Members> {
  const [[first, last], region] = await Promise.all([tree.children(id), tree.region(id)]);
  const loose = !source.about.arrays.has("order.map") ? region.to : last > first ? (await tree.region(last - 1)).to : region.from;
  need(loose <= region.to, `array regions.nodes: the children of region ${id} have more nodes than it`);
  return { first, regions: last - first, loose, nodes: region.to - loose };
}

/** The first map position of a region in a summary, which has none in the file: the order is the same as in every map (§ 5.5). */
async function firstOf(tree: Tree, path: readonly number[]): Promise<number> {
  let from = 0;
  for (const [i, id] of path.entries()) {
    const [first] = await tree.children(path[i - 1] ?? 0);
    from += (await tree.values("regions.nodes", first, id)).reduce<number>((sum, nodes) => sum + Number(nodes), 0);
  }
  return from;
}

export async function thingOf(source: Source, tree: Tree, name: Name, signal: AbortSignal): Promise<Thing> {
  const { kind, id } = name;
  const hasNodes = source.about.arrays.has("order.map");
  if (kind === "node") {
    const position = Number((await source.values("order.inverse", id, id + 1, signal))[0]);
    need(position < source.about.nodes, `array order.inverse: node ${id} is at no place`);
    const [place, path] = await Promise.all([source.values("positions", 2 * position, 2 * position + 2, signal), tree.pathTo(position)]);
    const { regions, loose, nodes } = await membersOf(source, tree, path.at(-1) ?? 0);
    return {
      name, at: { x: Number(place[0]), y: Number(place[1]), r: 0 }, isNode: true, from: position, to: position + 1, path, key: `n${id}`,
      rank: regions + position - loose + 1, of: regions + nodes, inside: { first: 0, count: 0 }, isDrawn: true,
    };
  }
  const [region, path, [first, last], isDrawn] = await Promise.all([tree.region(id), tree.path(id), tree.children(id), tree.isDrawn(id)]);
  const { x, y, r, to, from: start } = region;
  const ranks = await Promise.all(path.map(async (one, i) => one - (await tree.children(path[i - 1] ?? 0))[0] + 1));
  const around = await membersOf(source, tree, path.at(-2) ?? 0);
  const from = hasNodes ? start : await firstOf(tree, path);
  return {
    name, at: { x, y, r }, isNode: to - start === 1, from, to: from + to - start, path, key: ranks.join("."),
    rank: ranks.at(-1) ?? 1, of: id === 0 ? 1 : around.regions + around.nodes, inside: { first, count: last - first }, isDrawn,
  };
}

/** The thing that an address calls so; null when the map has none. */
export async function findThing(source: Source, tree: Tree, key: string, signal: AbortSignal): Promise<Thing | null> {
  const { nodes, arrays } = source.about;
  if (/^n\d+$/.test(key)) {
    const id = Number(key.slice(1));
    if (id >= nodes || !arrays.has("order.inverse")) return null;
    const at = Number((await source.values("order.inverse", id, id + 1, signal))[0]);
    return at < nodes && Number((await source.values("order.map", at, at + 1, signal))[0]) === id ? thingOf(source, tree, { kind: "node", id }, signal) : null;
  }
  if (!/^[1-9]\d*(\.[1-9]\d*)*$/.test(key)) return null;
  let id = 0;
  for (const rank of key.split(".").map(Number)) {
    const [first, last] = await tree.children(id);
    if (rank > last - first) return null;
    id = first + rank - 1;
  }
  return thingOf(source, tree, { kind: "region", id }, signal);
}

/** Where there are more things beside one, they are where the region around them is. */
const MOST_BESIDE = 4096;

/** The discs of all that is in the region around a thing, itself among them, or of that region; none stands for the whole map. */
export async function besideOf(source: Source, tree: Tree, name: Name, signal: AbortSignal): Promise<Placed["at"][]> {
  const around = aroundOf(await thingOf(source, tree, name, signal));
  const { first, regions, loose, nodes } = await membersOf(source, tree, around);
  const hasNodes = source.about.arrays.has("order.map");
  if (regions + nodes > MOST_BESIDE) return around === 0 ? [] : [await tree.region(around)];
  const [discs, places] = await Promise.all([
    tree.regions(Array.from({ length: regions }, (_, i) => first + i)),
    hasNodes ? source.values("positions", 2 * loose, 2 * (loose + nodes), signal) : [],
  ]);
  return [...discs, ...Array.from({ length: places.length / 2 }, (_, i) => ({ x: Number(places[2 * i]), y: Number(places[2 * i + 1]), r: 0 }))];
}

/** The ways from one thing to the next one: `in` leads to the first thing in it, `out` to the region around it. */
export type Way = "in" | "out" | "next" | "before" | "first" | "last";

/** What is there from a thing, or from the whole map; null for nothing. */
export async function nextTo(source: Source, tree: Tree, name: Name, way: Way, signal: AbortSignal): Promise<Thing | null> {
  const to = (kind: Name["kind"], id: number): Promise<Thing> => thingOf(source, tree, { kind, id }, signal);
  const thing = await thingOf(source, tree, name, signal);
  const isWhole = name.kind === "region" && name.id === 0;
  if (way === "in" ? thing.isNode : isWhole) return null;
  const around = aroundOf(thing);
  if (way === "out") return around === 0 ? null : to("region", around);
  const { first, regions, loose, nodes } = await membersOf(source, tree, way === "in" ? name.id : around);
  const at = { in: 1, first: 1, last: regions + nodes, next: thing.rank + 1, before: thing.rank - 1 }[way];
  if (at < 1 || at > regions + nodes) return null;
  if (at <= regions) return to("region", first + at - 1);
  const position = loose + at - regions - 1;
  return to("node", Number((await source.values("order.map", position, position + 1, signal))[0]));
}
