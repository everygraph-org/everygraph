// SPDX-License-Identifier: Apache-2.0 OR MIT
// The links that a band stands for, each once the band gave way.

import type { Joint } from "./amounts.ts";
import type { Rows } from "./contents.ts";
import type { Inside } from "./tree.ts";

/** By id, with all that are around each of them. */
export type Insides = ReadonlyMap<number, Inside>;

/** The name of a member of a region: the regions come before the nodes, and each by its number. */
export const keyOf = (kind: "region" | "node", number: number): string => `${kind === "region" ? "r" : "n"}${number}`;

/** From the root to a region, the keys of all that hold it and its own. */
function wayTo(insides: Insides, home: Inside): string[] {
  const way: string[] = [];
  for (let inside: Inside | undefined = home; inside !== undefined; inside = insides.get(inside.around)) {
    way.push(keyOf("region", inside.region.id));
    if (inside.region.id === 0) break;
  }
  return way.reverse();
}

/** The key of the band between two members of one region. */
export function bandOf(a: string, b: string): string {
  const isTurned = a[0] === b[0] ? Number(a.slice(1)) > Number(b.slice(1)) : a[0] === "n";
  return isTurned ? `${b} ${a}` : `${a} ${b}`;
}

/** Finds the zoom of a band by the two nodes of a link: for most of them it follows from their regions alone. */
function finder(insides: Insides, untilOf: ReadonlyMap<string, number>): (a: number, home: Inside, b: number, other: Inside) => number | undefined {
  const ways = new Map<Inside, string[]>();
  const wayOf = (home: Inside): string[] => {
    let way = ways.get(home);
    if (way === undefined) ways.set(home, way = wayTo(insides, home));
    return way;
  };
  const known = new Map<Inside, Map<Inside, { readonly until: number | undefined }>>();
  return (a, home, b, other) => {
    let ofHome = known.get(home);
    if (ofHome === undefined) known.set(home, ofHome = new Map());
    const found = ofHome.get(other);
    if (found !== undefined) return found.until;
    const [left, right] = [wayOf(home), wayOf(other)];
    // The two are in the same regions as far as the one that has the band.
    let at = 0;
    while (at < left.length && left[at] === right[at]) at++;
    const until = untilOf.get(bandOf(left[at] ?? keyOf("node", a), right[at] ?? keyOf("node", b)));
    if (at < left.length && at < right.length) ofHome.set(other, { until });
    return until;
  };
}

/**
 * The links between these nodes, by map position, that are no pair of one region, and of which the
 * band gives way at a scale that `untilOf` has.
 */
export function* linksUnder<N extends { readonly home: Inside }>(
  rows: Iterable<Rows>, insides: Insides, nodes: ReadonlyMap<number, N>, untilOf: ReadonlyMap<string, number>,
): Generator<{ readonly one: N; readonly other: N; readonly until: number; readonly joint: Joint }> {
  if (untilOf.size === 0) return;
  const find = finder(insides, untilOf);
  for (const { from, starts, targets, joint } of rows) {
    for (let row = 0; row + 1 < starts.length; row++) {
      const one = nodes.get(from + row);
      if (one === undefined) continue;
      for (let link = starts[row]!; link < starts[row + 1]!; link++) {
        const target = targets[link]!;
        // Each link from its first node; one of one region is a pair of that.
        if (target <= from + row) continue;
        const other = nodes.get(target);
        if (other === undefined || other.home === one.home) continue;
        const until = find(from + row, one.home, target, other.home);
        if (until !== undefined) yield { one, other, until, joint: joint(link) };
      }
    }
  }
}
