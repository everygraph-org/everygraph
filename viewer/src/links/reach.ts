// SPDX-License-Identifier: Apache-2.0 OR MIT
// What the links of one region, or of one node, lead to in a view (docs/spec/egmap.md § 3.8,
// "The links of one thing"): each link has one end there, and the ends add up to all of them.

import { plus, turned, type Joint } from "./amounts.ts";
import { MOST_MEMBERS, type Contents, type Joined, type Links, type Single } from "./contents.ts";
import type { Name } from "./line.ts";
import { LEAST_BOW, LINK_BOW, NODE_LINES } from "./rule.ts";
import type { Inside, Region } from "./tree.ts";

/** Where an end is: drawn in the view, outside the view, or in the view and too small to be drawn. */
export type Where = "here" | "away" | "hidden";

/** Something that links lead to, all those that lead there together. */
export interface Reached {
  readonly name: Name;
  readonly x: number;
  readonly y: number;
  /** Null for a node. */
  readonly r: number | null;
  /** From what it is about to this. */
  readonly joint: Joint;
  readonly bow: number;
  readonly where: Where;
}

/** What is known of a view, and what is asked for: undefined while it is not here. */
export interface Seen {
  readonly scale: number;
  readonly isIn: (disc: { readonly x: number; readonly y: number; readonly r: number | null }) => boolean;
  /** The scale from which it is drawn, `Infinity` when no tile here has it. */
  readonly from: (name: Name) => number;
  readonly inside: (id: number) => Inside | undefined;
  readonly group: (id: number) => (Contents & { readonly order: readonly { readonly pair: Joined; readonly bow: number }[] }) | undefined;
  /** The node at a map position. */
  readonly single: (position: number) => Single | undefined;
}

const whereOf = ({ scale, isIn, from }: Seen, name: Name, disc: { x: number; y: number; r: number | null }): Where =>
  (!isIn(disc) ? "away" : from(name) <= scale ? "here" : "hidden");

/** A region of one node is its point. */
export const discOf = ({ x, y, r, from, to }: Region): { x: number; y: number; r: number | null } => ({ x, y, r: to - from === 1 ? null : r });

/** Of a region: its siblings, and the regions outside the one around it that `outer` has. */
export function ofRegion(id: number, outer: readonly { readonly region: Region; readonly joint: Joint }[], seen: Seen): Reached[] | undefined {
  const inside = seen.inside(id);
  const group = inside && seen.group(inside.around);
  if (group === undefined) return undefined;
  const { inside: { regions }, ids, members, order } = group;
  const own = regions.findIndex((region) => region.id === id);
  const near = new Set(regions.map((region) => region.id));
  const put = (name: Name, disc: { x: number; y: number; r: number | null }, joint: Joint, bow: number): Reached =>
    ({ name, ...disc, joint, bow, where: whereOf(seen, name, disc) });
  return [
    ...order.filter(({ pair }) => pair.a === own || pair.b === own).map(({ pair, bow }) => {
      const far = pair.a === own ? pair.b : pair.a;
      const name: Name = far < regions.length ? { kind: "region", id: regions[far]!.id } : { kind: "node", id: ids[far - regions.length]! };
      const disc = far < regions.length ? discOf(regions[far]!) : { x: members[far]!.x, y: members[far]!.y, r: null };
      return pair.a === own ? put(name, disc, pair, bow) : put(name, disc, turned(pair), -bow);
    }),
    ...outer.filter(({ region }) => !near.has(region.id)).map(({ region, joint }) =>
      put({ kind: "region", id: region.id }, discOf(region), joint, LEAST_BOW)),
  ];
}

/**
 * Of a node: each node of an open region in the view; of all others the outermost region that
 * holds them and not the node, as far as it is closed or outside the view. Of the nodes in a region
 * of too many members, the strongest alone, as many as have a line.
 */
export function ofNode(at: number, { targets, joint }: Links, seen: Seen): Reached[] | undefined {
  const reached: Reached[] = [];
  /** The links to nodes of which no group here has the place. */
  const loose: number[] = [];
  const put = (link: number, { id, x, y }: Single): void => {
    const [name, disc]: [Name, { x: number; y: number; r: null }] = [{ kind: "node", id }, { x, y, r: null }];
    reached.push({ name, ...disc, joint: joint(link), bow: at < targets[link]! ? LINK_BOW : -LINK_BOW, where: whereOf(seen, name, disc) });
  };
  const firstFrom = (position: number): number => {
    let [low, high] = [0, targets.length];
    while (low < high) {
      const middle = (low + high) >>> 1;
      if (targets[middle]! < position) low = middle + 1;
      else high = middle;
    }
    return low;
  };
  const together = (from: number, to: number): Joint => {
    let sum = joint(from);
    for (let link = from + 1; link < to; link++) sum = plus(sum, joint(link));
    return sum;
  };
  /** Whether all of it was known. */
  const look = (id: number): boolean => {
    const inside = seen.inside(id);
    if (inside === undefined) return false;
    let isKnown = true;
    // Both are in map order, so only what a link leads to is looked at.
    const { regions, nodes } = inside;
    let link = firstFrom(inside.region.from);
    for (const region of regions.toSorted((a, b) => a.from - b.from)) {
      if (link >= targets.length) break;
      if (targets[link]! >= region.to) continue;
      const [from, to] = [firstFrom(region.from), firstFrom(region.to)];
      link = to;
      if (from === to) continue;
      const name: Name = { kind: "region", id: region.id };
      const disc = discOf(region);
      const holdsBoth = region.from <= at && at < region.to;
      const isOpen = !holdsBoth && seen.isIn(disc) && seen.from(name) <= seen.scale && (seen.inside(region.id)?.open ?? Infinity) <= seen.scale;
      if (holdsBoth || isOpen) isKnown = look(region.id) && isKnown;
      else reached.push({ name, ...disc, joint: together(from, to), bow: LEAST_BOW, where: whereOf(seen, name, disc) });
    }
    const runs = nodes.map(([from, to]) => [firstFrom(from), firstFrom(to)] as const).filter(([from, to]) => from < to);
    if (inside.members > MOST_MEMBERS) {
      for (const [from, to] of runs) for (let link = from; link < to; link++) loose.push(link);
      return isKnown;
    }
    const group = runs.length > 0 ? seen.group(id) : undefined;
    if (runs.length > 0 && group === undefined) return false;
    const places = new Map(group?.nodes.map((position, i) => [position, i]));
    for (const [from, to] of runs) {
      for (let link = from; link < to; link++) {
        const i = places.get(targets[link]!)!;
        const { x, y } = group!.members[regions.length + i]!;
        put(link, { id: group!.ids[i]!, x, y });
      }
    }
    return isKnown;
  };
  if (!look(0)) return undefined;
  // Of equals the first one: how far it is no list here says.
  const amounts = new Map(loose.map((link) => [link, joint(link).amount]));
  const strongest = loose.sort((a, b) => (amounts.get(a)! > amounts.get(b)! ? -1 : amounts.get(a)! < amounts.get(b)! ? 1 : a - b)).slice(0, NODE_LINES);
  const singles = strongest.map((link) => seen.single(targets[link]!));
  if (singles.includes(undefined)) return undefined;
  for (const [i, link] of strongest.entries()) put(link, singles[i]!);
  return reached;
}
