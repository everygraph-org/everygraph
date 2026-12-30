// SPDX-License-Identifier: Apache-2.0 OR MIT
// The members of a region and what joins them two by two, wherever the view is, from the
// matrix, the outer rows and the adjacency (docs/spec/egmap.md § 3.8).

import type { Values } from "../format/arrays.ts";
import { need } from "../format/bytes.ts";
import type { Source } from "../source/source.ts";
import { add, plus, turned, type Amounts, type Both, type Joint, type Ways } from "./amounts.ts";
import { linkCount } from "../words.ts";
import type { Amount, Member, Pair } from "./rule.ts";
import type { Inside, Region, Tree } from "./tree.ts";

/** Two members and what joins them, from `a` to `b`. */
export interface Joined extends Pair, Joint {}

/** The links of a run of nodes, to nodes everywhere. */
export interface Rows {
  /** The first of the nodes, a map position. */
  readonly from: number;
  /** Where the links of each start in `targets`, and where the last ones end. */
  readonly starts: readonly number[];
  readonly targets: Uint32Array;
  readonly joint: (link: number) => Joint;
}

export interface Contents {
  readonly inside: Inside;
  /** The regions as `Inside` has them, then the nodes. */
  readonly members: readonly Member[];
  /** The map position of each node, and its id in the graph; none where the region has more than `MOST_MEMBERS`. */
  readonly nodes: readonly number[];
  readonly ids: readonly number[];
  /** Null where the region has too many of them, or the file has none (§ 3.8). */
  readonly pairs: readonly Joined[] | null;
  readonly rows: readonly Rows[];
  /** Whether a node has one link in the whole graph, by its place after the regions. */
  readonly areSingle: readonly boolean[];
  /** The nodes with a kept loop, by their places after the regions. */
  readonly loops: readonly number[];
}

/** The most entries that are read for the pairs of one region, for its outer row, or for the links of one node. */
export const MOST_ENTRIES = 262_144;
/** The most members of a region that are read: a node with as many links, and all that they lead to. */
export const MOST_MEMBERS = MOST_ENTRIES + 1;
/** A parent of more children has no matrix (docs/spec/egmap.md § 5.3). */
export const MOST_IN_MATRIX = 65_535;

export type Span = readonly [from: number, to: number];

/** A list of the file: where the rows start, and what they have. */
export interface List {
  readonly starts: string;
  readonly values: string;
}
export const MATRIX: List = { starts: "matrix.offsets", values: "matrix.pairs" };
export const OUTER: List = { starts: "outer.offsets", values: "outer.regions" };
export const ADJACENCY: List = { starts: "adjacency.offsets", values: "adjacency.targets" };

export async function contentsOf(
  source: Source, tree: Tree, amounts: Amounts, inside: Inside, signal: AbortSignal,
): Promise<Contents> {
  const { regions, nodes: runs, holders } = inside;
  if (inside.members > MOST_MEMBERS) {
    return {
      inside, members: regions.map((region) => ({ ...region, volume: 0 })),
      nodes: [], ids: [], pairs: null, rows: [], areSingle: [], loops: [],
    };
  }
  // All that depends on nothing else is asked for at once.
  const [places, names, entries, starts, sizes] = await Promise.all([
    Promise.all(runs.map(([from, to]) => source.values("positions", 2 * from, 2 * to, signal))),
    Promise.all(runs.map(([from, to]) => source.values("order.map", from, to, signal))),
    entriesOf(source, tree, inside),
    Promise.all(runs.map(async ([from, to]) =>
      checkedStarts(source, ADJACENCY, listOf(await source.values(ADJACENCY.starts, from, to + 1, signal))))),
    volumesOf(tree, amounts, inside),
  ]);
  const ids = names.flatMap((run) => Array.from(run, Number));
  const nodes = runs.flatMap(([from, to]) => Array.from({ length: to - from }, (_, i) => from + i));
  const points = places.flatMap((run) => Array.from({ length: run.length / 2 }, (_, i) => ({ x: Number(run[2 * i]), y: Number(run[2 * i + 1]) })));
  const without = (): Contents => ({
    members: [...regions.map((region) => ({ ...region, volume: 0 })), ...points.map((point) => ({ ...point, r: null, volume: 0 }))],
    inside, nodes, ids, pairs: null, rows: [], areSingle: [], loops: [],
  });
  if (entries > MOST_ENTRIES) return without();

  const far = regions.map((region, i) => ({ ...region, i })).filter(({ parent }) => parent !== inside.region.id);
  const [loops, blocks, outer] = await Promise.all([
    loopsIn(source, tree, nodes),
    Promise.all(holders.map(({ id }) => spanOf(source, tree, MATRIX, id, id + 1))),
    Promise.all(far.map(({ id }) => spanOf(source, tree, OUTER, id, id + 1))),
  ]);

  const read = async (list: List, place: "matrix" | "outer" | "links", [from, to]: Span) => {
    const [values, joint] = await Promise.all([
      source.values(list.values, from, to, signal) as Promise<Uint32Array>, amounts.of(place, from, to, signal),
    ]);
    return { values, joint };
  };
  const pairs: Joined[] = [];
  const at = new Map(regions.map(({ id }, i) => [id, i]));
  const join = (a: number, b: number, joint: Joint): void =>
    void pairs.push(a < b ? { a, b, ...joint } : { a: b, b: a, ...turned(joint) });
  await Promise.all([
    ...holders.map(async ({ first: from }, i) => {
      const { values, joint } = await read(MATRIX, "matrix", blocks[i]!);
      for (const [entry, ranks] of values.entries()) {
        const [a, b] = [at.get(from + (ranks >>> 16) - 1), at.get(from + (ranks & 0xffff) - 1)];
        // What joins one that is never drawn is in the rows of what it holds.
        if (a !== undefined && b !== undefined && a !== b) join(a, b, joint(entry));
      }
    }),
    ...far.map(async ({ i: a }, row) => {
      const { values, joint } = await read(OUTER, "outer", outer[row]!);
      for (const [entry, id] of values.entries()) {
        const b = at.get(id);
        if (b !== undefined && a !== b) join(a, b, joint(entry));
      }
    }),
  ]);

  const rows = await Promise.all(runs.map(async ([from], run): Promise<Rows> => {
    const own = starts[run]!;
    const { values, joint } = await read(ADJACENCY, "links", [own[0]!, own.at(-1)!]);
    return { from, starts: own.map((start) => start - own[0]!), targets: values, joint };
  }));
  const memberAt = finder(inside);
  const volumes: Amount[] = [];
  for (const { from, starts, targets, joint } of rows) {
    for (let row = 0; row + 1 < starts.length; row++) {
      const me = memberAt(from + row)!;
      let volume: Amount | undefined;
      let last: { b: number; joint: Joint } | undefined;
      for (let link = starts[row]!; link < starts[row + 1]!; link++) {
        const one = joint(link);
        volume = volume === undefined ? one.amount : add(volume, one.amount);
        const b = memberAt(targets[link]!);
        // Between two nodes, from the first one alone.
        if (b === undefined || (b >= regions.length && b <= me)) continue;
        if (b >= regions.length) join(me, b, one);
        else if (last?.b === b) last.joint = plus(last.joint, one);
        else {
          if (last !== undefined) join(me, last.b, last.joint);
          last = { b, joint: one };
        }
      }
      if (last !== undefined) join(me, last.b, last.joint);
      volumes.push(volume ?? 0);
    }
  }
  return {
    members: [
      ...regions.map((region) => ({ ...region, volume: sizes.get(region.id)! })),
      ...points.map((point, i) => ({ ...point, r: null, volume: volumes[i]! })),
    ],
    inside, nodes, ids, pairs, rows, loops,
    areSingle: rows.flatMap(({ starts }) => starts.slice(1).map((end, i) => end - starts[i]! === 1)),
  };
}

const LOOPS = "adjacency.loops";
/** Which of these nodes, map positions that increase, have a kept loop. */
export async function loopsIn(source: Source, tree: Tree, nodes: readonly number[]): Promise<number[]> {
  const count = source.about.arrays.get(LOOPS)?.count ?? 0;
  if (count === 0 || nodes.length === 0) return [];
  const firstFrom = async (position: number): Promise<number> => {
    let [low, high] = [0, count];
    while (low < high) {
      const middle = (low + high) >>> 1;
      if ((await tree.values(LOOPS, middle, middle + 1))[0]! < position) low = middle + 1;
      else high = middle;
    }
    return low;
  };
  const [from, to] = [await firstFrom(nodes[0]!), await firstFrom(nodes.at(-1)! + 1)];
  const there = new Set((await tree.values(LOOPS, from, to)).map(Number));
  return nodes.flatMap((position, i) => (there.has(position) ? [i] : []));
}

/** How many entries say the pairs of a region; more than can be when the file has not all of them. */
async function entriesOf(source: Source, tree: Tree, { region, regions, nodes, members, holders }: Inside): Promise<number> {
  if (members > MOST_MEMBERS || holders.some(({ first, last }) => last - first > MOST_IN_MATRIX)) return Infinity;
  const spans = await Promise.all([
    ...holders.map(({ id }) => spanOf(source, tree, MATRIX, id, id + 1)),
    ...regions.filter(({ parent }) => parent !== region.id).map(({ id }) => spanOf(source, tree, OUTER, id, id + 1)),
    ...nodes.map(([from, to]) => spanOf(source, tree, ADJACENCY, from, to)),
  ]);
  return spans.reduce((sum, [from, to]) => sum + to - from, 0);
}

/** From which scale a region and each drawn one in it are open. */
export interface AllOpen {
  readonly from: number;
  /** Not every region was looked at, and it can be later than `from`. */
  readonly isLeast: boolean;
}

/**
 * The scale from which this region and each drawn one in it are open; never when one of them has
 * no pairs. It is looked for up to `limit` alone: past it, the first one that is closed there says
 * enough, and what is in the others is not read.
 */
export async function allOpen(source: Source, tree: Tree, id: number, limit: number): Promise<AllOpen> {
  let from = 0;
  // By depth: no region is open before the one around it.
  for (let level = [id]; level.length > 0;) {
    const insides = await Promise.all(level.map((one) => tree.inside(one)));
    for (const { open } of insides) from = Math.max(from, open);
    if (from > limit) return { from, isLeast: true };
    for (const entries of await Promise.all(insides.map((inside) => entriesOf(source, tree, inside)))) {
      if (entries > MOST_ENTRIES) return { from: Infinity, isLeast: false };
    }
    level = insides.flatMap(({ regions }) => regions.map((region) => region.id));
  }
  return { from, isLeast: false };
}

/**
 * Reads the first value of each list that the lines come from, beside the first tile: so where the
 * chunks of a list are is known when one of them is needed, and the first ones, of the root, are here.
 */
export function readAhead(source: Source, amounts: Amounts, signal: AbortSignal): void {
  const { arrays } = source.about;
  const crossed = [`measures.${amounts.counted.name}.internal`, ...amounts.crossingOf(amounts.counted)];
  for (const array of ["regions.parent", "regions.disc", "regions.kind", "regions.first", "regions.nodes", MATRIX.starts, MATRIX.values, ...amounts.ofMatrix, ...crossed]) {
    // Who needs it asks again, and says why it is not there.
    if (arrays.get(array)!.count > 0) source.values(array, 0, 1, signal).catch(() => {});
  }
}

/** Where the entries of the rows `from` to `to` are, `to` not included. */
export async function spanOf(source: Source, tree: Tree, list: List, from: number, to: number): Promise<Span> {
  const [[start], [end]] = await Promise.all([from, to].map((row) => tree.values(list.starts, row, row + 1))) as [[Amount], [Amount]];
  return checkedStarts(source, list, [start, end]) as [number, number];
}

/** What is inside a region, and what leaves and enters it. */
export interface Outer {
  readonly inside: Both;
  /** Its outer row: the regions outside its parent that a pair joins to it; none when they are too many. */
  readonly row: readonly { readonly region: Region; readonly joint: Joint }[];
  /** All that crosses its edge, and in a graph with directions each way of it in the main measure. */
  readonly total: Both & { readonly ways: Ways | null };
}

export async function outerOf(source: Source, tree: Tree, amounts: Amounts, id: number, signal: AbortSignal): Promise<Outer> {
  const [from, end] = await spanOf(source, tree, OUTER, id, id + 1);
  const to = end - from > MOST_ENTRIES ? from : end;
  const [ids, joint, ways, links, inside] = await Promise.all([
    source.values(OUTER.values, from, to, signal), amounts.of("outer", from, to, signal),
    ...[amounts.main, amounts.pairs].map((measure) =>
      Promise.all(amounts.crossingOf(measure).map(async (array) => (await tree.values(array, id, id + 1))[0]!))) as [Promise<Amount[]>, Promise<Amount[]>],
    Promise.all([amounts.main, amounts.pairs].map(async ({ name }) => (await tree.values(`measures.${name}.internal`, id, id + 1))[0]!)) as Promise<[Amount, Amount]>,
  ]);
  const row = Array.from(ids, Number);
  for (const one of row) need(one < source.about.regions, `array ${OUTER.values}: there is no region ${one}`);
  const regions = await tree.regions(row);
  return {
    row: regions.map((region, i) => ({ region, joint: joint(i) })), inside: { amount: inside[0], links: linkCount(inside[1]) },
    total: { links: linkCount(links.reduce(add)), amount: ways.reduce(add), ways: amounts.isDirected ? ways as unknown as Ways : null },
  };
}

/** A node with all its links. */
export interface Own {
  /** Its map position, and its place. */
  readonly at: number;
  readonly x: number;
  readonly y: number;
  readonly degree: number;
  /** Null when they are too many. */
  readonly links: Links | null;
}
export interface Links {
  readonly targets: Uint32Array;
  readonly joint: (link: number) => Joint;
}

/** All the links of one node, by its id in the graph. */
export async function linksOf(source: Source, amounts: Amounts, id: number, signal: AbortSignal): Promise<Own> {
  const from = Number((await source.values("order.inverse", id, id + 1, signal))[0]);
  need(from < source.about.nodes, `array order.inverse: node ${id} is at no place`);
  const [said, place] = await Promise.all([
    source.values(ADJACENCY.starts, from, from + 2, signal), source.values("positions", 2 * from, 2 * from + 2, signal),
  ]);
  const starts = checkedStarts(source, ADJACENCY, listOf(said));
  const [x, y] = Array.from(place, Number) as [number, number];
  const own = { at: from, x, y, degree: starts[1]! - starts[0]! };
  if (own.degree > MOST_ENTRIES) return { ...own, links: null };
  const [targets, joint] = await Promise.all([
    source.values(ADJACENCY.values, starts[0]!, starts[1]!, signal) as Promise<Uint32Array>,
    amounts.of("links", starts[0]!, starts[1]!, signal),
  ]);
  need(targets.every((target, i) => target < source.about.nodes && (i === 0 || targets[i - 1]! < target)),
    `array ${ADJACENCY.values}: the links of node ${id} do not increase, or lead to no node`);
  return { ...own, links: { targets, joint } };
}

/** A node by its map position. */
export interface Single {
  readonly id: number;
  readonly x: number;
  readonly y: number;
}
export async function singleAt(source: Source, position: number, signal: AbortSignal): Promise<Single> {
  const [ids, place] = await Promise.all([
    source.values("order.map", position, position + 1, signal), source.values("positions", 2 * position, 2 * position + 2, signal),
  ]);
  return { id: Number(ids[0]), x: Number(place[0]), y: Number(place[1]) };
}

const listOf = (values: Values): Amount[] => Array.from<Amount>(values as ArrayLike<Amount>);

/** Where rows start, as a list of the file says it. */
function checkedStarts(source: Source, { starts, values }: List, said: readonly Amount[]): number[] {
  const all = said.map(Number);
  need(all.every((start, i) => i === 0 || all[i - 1]! <= start) && all.at(-1)! <= source.about.arrays.get(values)!.count,
    `array ${starts}: it is no list of ${values}`);
  return all;
}

/** Of a region of which these are the members, the member that has the node at a map position. */
function finder({ regions, nodes }: Inside): (position: number) => number | undefined {
  let first = regions.length;
  const spans = [
    ...regions.map(({ from, to }, i) => ({ from, to, first: i, isNode: 0 })),
    ...nodes.map(([from, to]) => {
      first += to - from;
      return { from, to, first: first - (to - from), isNode: 1 };
    }),
  ].sort((a, b) => a.from - b.from);
  return (position) => {
    let [low, high] = [0, spans.length];
    while (low < high) {
      const middle = (low + high) >>> 1;
      if (spans[middle]!.to <= position) low = middle + 1;
      else high = middle;
    }
    const span = spans[low];
    return span === undefined || position < span.from ? undefined : span.first + span.isNode * (position - span.from);
  };
}

/** Twice what is inside each region, and what crosses its edge. */
async function volumesOf(tree: Tree, amounts: Amounts, { regions, holders }: Inside): Promise<Map<number, Amount>> {
  const volumes = new Map<number, Amount>();
  if (regions.length === 0) return volumes;
  await Promise.all(holders.map(async ({ first: from, last: to }) => {
    const [internal, ...crossing] = await Promise.all(
      [`measures.${amounts.counted.name}.internal`, ...amounts.crossingOf(amounts.counted)].map((array) => tree.values(array, from, to)));
    for (const [i, inside] of internal!.entries()) {
      volumes.set(from + i, crossing.reduce((sum, values) => add(sum, values[i]!), add(inside, inside)));
    }
  }));
  return volumes;
}
