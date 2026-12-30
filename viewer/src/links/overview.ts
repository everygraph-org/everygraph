// SPDX-License-Identifier: Apache-2.0 OR MIT
// What a map has at the top, before anything is selected: its groups, and where the links are.

import type { Measure } from "../format/metadata.ts";
import type { Source } from "../source/source.ts";
import { linkCount } from "../words.ts";
import { less, plusBoth, restOf, widthsOf, type Amounts, type Both } from "./amounts.ts";
import { contentsOf } from "./contents.ts";
import type { Held, Overview, Placed, Sized } from "./line.ts";
import { kindOf, mergedIn } from "./names.ts";
import type { Amount } from "./rule.ts";
import { isPartial, type Sizes } from "./sums.ts";
import { SUBCOMMUNITY, type Inside, type Region, type Tree } from "./tree.ts";

/** How many of the pairs at the top are said. */
const MOST_PAIRS = 10;

export const placed = ({ id, x, y, r }: Region): Placed => ({ name: { kind: "region", id }, at: { x, y, r } });
/** By how many nodes it has, the largest first. */
const bySize = (a: Region, b: Region): number => b.to - b.from - (a.to - a.from) || a.id - b.id;

export async function sizesOf(tree: Tree, measure: Measure, id: number): Promise<Sizes> {
  const { regions, holders } = await tree.inside(id);
  const array = `measures.${measure.name}.internal`;
  const [[own], ...inside] = await Promise.all([tree.values(array, id, id + 1), ...holders.map(({ first, last }) => tree.values(array, first, last))]) as [[Amount], ...Amount[][]];
  const all = new Map(holders.flatMap(({ first }, i) => inside[i]!.map((amount, j) => [first + j, amount] as const)));
  return { own, of: regions.map((region) => all.get(region.id)!) };
}

/** `amounts` is null for a map without links. */
export async function overviewOf(source: Source, tree: Tree, amounts: Amounts | null, stop: AbortSignal): Promise<Overview> {
  let inside = await tree.inside(0);
  // A region that holds the whole graph says nothing of it, when there are groups in it: a
  // subcommunity is none.
  while (inside.regions.length === 1 && inside.nodes.length === 0 && kindOf(inside.regions[0]!.kind) === "group") {
    const inner = await tree.inside(inside.regions[0]!.id);
    if (!inner.regions.some(({ kind }) => kind !== SUBCOMMUNITY)) break;
    inside = inner;
  }
  const kinds = inside.regions.map(({ kind }) => kindOf(kind));
  const [merged, links] = await Promise.all([
    Promise.all(inside.regions.filter((_, i) => kinds[i] === "small").map((region) => mergedIn(source, region.id, stop))),
    amounts && heldIn(source, tree, amounts, inside, kinds, stop),
  ]);
  return {
    groups: inside.regions.filter((_, i) => kinds[i] === "group").sort(bySize).map((region): Sized => ({ ...placed(region), nodes: region.to - region.from })),
    small: merged.reduce((sum, n) => sum + n, 0), links,
  };
}

/** Where the links are, by the kinds of the regions. */
async function heldIn(source: Source, tree: Tree, amounts: Amounts, inside: Inside, kinds: readonly string[], stop: AbortSignal): Promise<Held> {
  const { regions, region: { id } } = inside;
  const [contents, main, count] = await Promise.all([
    contentsOf(source, tree, amounts, inside, stop), sizesOf(tree, amounts.main, id), sizesOf(tree, amounts.pairs, id),
  ]);
  const nothing: Both = { links: linkCount(0), amount: less(main.own, main.own) };
  const inThe = (kind: string): Both => regions.map((_, i): Both => ({ links: linkCount(count.of[i]!), amount: main.of[i]! }))
    .filter((_, i) => kinds[i] === kind).reduce(plusBoth, nothing);
  const pairs = contents.pairs === null || isPartial(inside) ? null
    : contents.pairs.map(({ a, b, links, main }) => ({ a, b, links: linkCount(links), amount: main }));
  // What is in the root and in no region of it has the loops of its nodes too, which join nothing.
  const between = pairs === null ? { links: linkCount(restOf(count.own, count.of)), amount: restOf(main.own, main.of) } : pairs.reduce<Both>(plusBoth, nothing);
  const parts = {
    inside: inThe("group"), small: kinds.includes("small") ? inThe("small") : null, ungrouped: kinds.includes("ungrouped") ? inThe("ungrouped") : null, between,
  };
  const all = Object.values(parts).reduce<Both>((sum, part) => (part === null ? sum : plusBoth(sum, part)), nothing);
  const isShared = amounts.isShared(all, true);
  const { least, most, of } = widthsOf(amounts.counted);
  const widths: Held["widths"] = { ends: [{ amount: least, px: of(least) }, { amount: most, px: of(most) }], measure: amounts.counted };
  // A circle of many small groups is not one group, nor is a node.
  const ofGroups = pairs?.filter(({ a, b }) => kinds[a] === "group" && kinds[b] === "group") ?? null;
  const by = isShared ? "amount" : "links";
  return {
    ...parts, all, pairs: ofGroups && ofGroups.length, measure: amounts.main, isShared, widths,
    strongest: (ofGroups ?? []).toSorted((p, q) => (p[by] > q[by] ? -1 : p[by] < q[by] ? 1 : p.a - q.a || p.b - q.b)).slice(0, MOST_PAIRS)
      .map(({ a, b, links, amount }) => ({ ends: [placed(regions[a]!), placed(regions[b]!)], links, amount })),
  };
}
