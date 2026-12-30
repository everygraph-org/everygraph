// SPDX-License-Identifier: Apache-2.0 OR MIT
// How much of the graph the lines of a view show: the three amounts of docs/spec/egmap.md
// § 3.8, each an exact sum of what the arrays say.

import type { Measure } from "../format/metadata.ts";
import { add, restOf, type Joint } from "./amounts.ts";
import { MOST_MEMBERS, type Contents, type Joined } from "./contents.ts";
import type { Area } from "./line.ts";
import { discOf } from "./reach.ts";
import type { Amount } from "./rule.ts";
import type { Inside } from "./tree.ts";
import { bandOf, keyOf, linksUnder, type Insides } from "./under.ts";

/** Of what joins the things in a view. */
export interface Sums {
  /** The main one, which the amounts are of, and whether some of it may be negative: then no part of it is a share. */
  readonly measure: Measure;
  readonly isSigned: boolean;
  /** Whether the whole map is too small here for any line. */
  readonly isFar: boolean;
  /** How many pairs of these things are joined, and how many have a line: a band that gave way counts as its links. */
  readonly pairs: number;
  readonly lines: number;
  /** How many of the others show a dash. */
  readonly dashes: number;
  readonly drawn: Amount;
  readonly leftOut: Amount;
  readonly inside: Amount;
}

/** Of the main measure, what is in a region, and in each of the regions that are its members. */
export interface Sizes {
  readonly own: Amount;
  readonly of: readonly Amount[];
}

/** An open region in the lines of a view. */
export interface Opened extends Contents {
  readonly order: readonly { readonly pair: Joined; readonly room: number }[];
}

export interface Counted {
  readonly box: Area;
  readonly scale: number;
  readonly insides: Insides;
  /** The scale from which a region or a node is drawn, `Infinity` when no tile has it, and 0 for a region around a tile. */
  readonly regionFrom: (id: number) => number;
  readonly nodeFrom: (id: number) => number;
  /** Of the bands that give way, by `bandOf`. */
  readonly untilOf: ReadonlyMap<string, number>;
  /** Undefined while they are not known. */
  readonly groupOf: (id: number) => Opened | undefined;
  readonly sizesOf: (id: number) => Sizes | undefined;
  readonly measure: Measure;
  readonly isSigned: boolean;
}

/** Whether what joins some members of a region has no row: these are in two regions of one parent that are never drawn. */
export const isPartial = ({ holders }: Inside): boolean =>
  holders.some(({ first, last }) => holders.filter(({ id }) => first <= id && id < last).length > 1);

/** Whether a part of the map has something of a disc, or a point. */
export const isInBox = ([left, top, right, bottom]: Area) => ({ x, y, r }: { readonly x: number; readonly y: number; readonly r: number | null }): boolean => {
  const [dx, dy] = [Math.max(left - x, x - right, 0), Math.max(top - y, y - bottom, 0)];
  return dx * dx + dy * dy <= (r ?? 0) * (r ?? 0);
};

/** Null while something of it is not known. */
export function sumsOf({ box, scale, insides, regionFrom, nodeFrom, untilOf, groupOf, sizesOf, measure, isSigned }: Counted): Sums | null {
  const isIn = isInBox(box);
  const isOpen = (id: number): boolean => regionFrom(id) <= scale && (insides.get(id)?.open ?? Infinity) <= scale;

  let [pairs, lines, dashes] = [0, 0, 0];
  const nothing: Amount = measure.type === "float64" ? 0 : 0n;
  let [drawn, leftOut, inside] = [nothing, nothing, nothing];
  const count = ({ main }: Joint, isLine: boolean): void => {
    pairs++;
    if (isLine) [lines, drawn] = [lines + 1, add(drawn, main)];
    else leftOut = add(leftOut, main);
  };
  const nodes = new Map<number, { readonly home: Inside; readonly from: number }>();
  const groups: Opened[] = [];
  for (const open of insides.values()) {
    const { region: { id }, regions } = open;
    // The root also while it is closed: then none of its pairs has a line.
    if (id !== 0 && (!isOpen(id) || !isIn(open.region))) continue;
    const there = regions.map((region) => isIn(discOf(region)));
    const closed = regions.flatMap((region, i) => (there[i] && !isOpen(region.id) ? [i] : []));
    let group: Opened | undefined;
    if (open.nodes.length > 0 || there.filter(Boolean).length > 1) {
      group = groupOf(id);
      if (group === undefined) return null;
      groups.push(group);
      for (const [i, position] of group.nodes.entries()) {
        const isThere = isIn(group.members[regions.length + i]!);
        there.push(isThere);
        if (isThere) nodes.set(position, { home: open, from: nodeFrom(group.ids[i]!) });
      }
    }
    // Where some pairs have no row, all that joins the members is known, and not where it is.
    const isPart = group !== undefined && (group.pairs === null || isPartial(open)) && (open.members > MOST_MEMBERS || there.filter(Boolean).length > 1);
    if (closed.length > 0 || isPart) {
      const sizes = sizesOf(id);
      if (sizes === undefined) return null;
      for (const i of closed) inside = add(inside, sizes.of[i]!);
      if (isPart) leftOut = add(leftOut, restOf(sizes.own, [...sizes.of, ...(group!.pairs ?? []).map(({ main }) => main)]));
    }
    if (group === undefined) continue;
    const { ids, order, areSingle } = group;
    const from = (i: number): number => (i < regions.length ? regionFrom(regions[i]!.id) : nodeFrom(ids[i - regions.length]!));
    const key = (i: number): string => (i < regions.length ? keyOf("region", regions[i]!.id) : keyOf("node", group.nodes[i - regions.length]!));
    for (const { pair, room } of order) {
      const { a, b } = pair;
      if (!there[a] || !there[b]) continue;
      if (a < regions.length && scale >= (untilOf.get(bandOf(key(a), key(b))) ?? Infinity)) continue;
      const first = Math.max(open.open, from(a), from(b));
      count(pair, Math.max(room, first) <= scale);
      if (room === Infinity && first <= scale && (areSingle[a] || areSingle[b])) dashes++;
    }
  }
  for (const { one, other, until, joint } of linksUnder(groups.flatMap(({ rows }) => rows), insides, nodes, untilOf)) {
    if (scale >= until) count(joint, Math.max(one.from, other.from) <= scale);
  }
  return { measure, isSigned, isFar: !isOpen(0), pairs, lines, dashes, drawn, leftOut, inside };
}
