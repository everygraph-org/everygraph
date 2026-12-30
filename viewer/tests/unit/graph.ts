// SPDX-License-Identifier: Apache-2.0 OR MIT
// A map made from its links, in memory: the arrays of docs/spec/egmap.md § 5.3 that the lines
// come from, and one tile with all that is drawn. The node ids are the map positions.

import type { ArrayEntry, Values } from "../../src/format/arrays.ts";
import type { Extent, Measure } from "../../src/format/metadata.ts";
import type { Tile } from "../../src/format/tile.ts";
import type { Amount } from "../../src/links/rule.ts";
import type { About, Source } from "../../src/source/source.ts";

export interface GraphRegion {
  /** A region before it; the root is there without being in the list, as region 0. */
  readonly parent: number;
  readonly x: number;
  readonly y: number;
  readonly r: number;
  /** Its nodes, `to` not included, those of its children among them. */
  readonly from: number;
  readonly to: number;
  readonly kind?: number;
  /** Of one that stands for many. */
  readonly merged?: number;
  /** The hue that a file has for it, 0 without it. */
  readonly colour?: number;
  /** Its main nodes, the first one alone without it. */
  readonly mains?: readonly number[];
}
/** Two nodes, or one with a loop, and in a graph with amounts that of the pair, or of the pair each way: null for no pair. */
export type GraphLink = readonly [a: number, b: number, there?: Amount | null, back?: Amount | null];

export interface Graph {
  readonly nodes: number;
  /** By id, from 1 on. */
  readonly regions: readonly GraphRegion[];
  readonly links: readonly GraphLink[];
  readonly place?: (node: number) => readonly [x: number, y: number];
  readonly isDirected?: boolean;
  /** The links say an amount, which is the main measure; without it that is `pairs`. */
  readonly hasAmounts?: boolean;
  /** What such an amount is: a number has the type `float64`, an integer that of a decimal with this scale, or `events`. */
  readonly scale?: number;
  readonly areEvents?: boolean;
  readonly maxZoom?: number;
  /** In a map of a view, what the graph calls each node. */
  readonly inGraph?: readonly number[];
}

/** In the place of a main member that there is not. */
export const NONE = 4294967295;
/** The chunk of every array: small, so that what is read is a small part of them. */
const CHUNK = 1024;

type Flow = { pairs: [number, number]; amounts: [Amount, Amount] };
const add = (a: Amount, b: Amount): Amount => (a === 0n ? b : b === 0n ? a : typeof a === "bigint" ? a + (b as bigint) : a + (b as number));

/** The source, and what was asked of it: each reading of an array. */
export function graphSource({
  nodes, regions: listed, links, place = () => [0.5, 0.5], isDirected = false, hasAmounts = false, scale = 0, areEvents = false, maxZoom = 0, inGraph,
}: Graph): { source: Source; asked: { array: string; from: number; to: number }[] } {
  const regions = [{ parent: 0, x: 0.5, y: 0.5, r: 0.5, from: 0, to: nodes, kind: 5, merged: 0 }, ...listed];
  const flows = (): Map<number, Flow>[] => regions.map(() => new Map());
  const [matrix, outer, inside, crossing] = [flows(), flows(), flows(), flows()];
  const adjacency = Array.from({ length: nodes }, () => [] as [number, Flow][]);
  const put = (row: Map<number, Flow>, key: number, { pairs: [p, q], amounts: [v, w] }: Flow): void => {
    const one = row.get(key) ?? { pairs: [0, 0], amounts: [0n, 0n] };
    row.set(key, { pairs: [one.pairs[0] + p, one.pairs[1] + q], amounts: [add(one.amounts[0], v), add(one.amounts[1], w)] });
  };
  const turned = ({ pairs: [p, q], amounts: [v, w] }: Flow): Flow => ({ pairs: [q, p], amounts: [w, v] });
  const wayTo = (node: number): number[] => regions.flatMap(({ from, to }, id) => (from <= node && node < to ? [id] : []));
  const ways = Array.from({ length: nodes }, (_, node) => wayTo(node));
  for (const [a, b, there = 1n, back = null] of links) {
    const flow: Flow = { pairs: [Number(there !== null), Number(back !== null)], amounts: [there ?? 0n, back ?? 0n] };
    if (a === b) {
      for (const id of ways[a]!) put(inside[id]!, 0, flow);
      continue;
    }
    for (const [from, to, one] of [[a, b, flow], [b, a, turned(flow)]] as const) adjacency[from]!.push([to, one]);
    const [up, over] = [ways[a]!, ways[b]!];
    const shared = up.filter((id) => over.includes(id));
    for (const id of shared) put(inside[id]!, 0, flow);
    const [left, right] = [up.slice(shared.length), over.slice(shared.length)];
    for (const [own, other, one] of [[left, right, flow], [right, left, turned(flow)]] as const) {
      for (const id of own) put(crossing[id]!, 0, one);
      if (other.length > 0) for (const id of own.slice(1)) put(outer[id]!, other[0]!, one);
    }
    if (left.length === 0 || right.length === 0) continue;
    const first = regions.findIndex(({ parent }, id) => id > 0 && parent === shared.at(-1));
    const [i, j] = [left[0]! - first + 1, right[0]! - first + 1];
    put(matrix[shared.at(-1)!]!, i < j ? i * 65536 + j : j * 65536 + i, i < j ? flow : turned(flow));
  }

  const arrays = new Map<string, Values>();
  const starts = (rows: readonly { readonly length: number }[]): bigint[] => {
    let sum = 0;
    return [0n, ...rows.map(({ length }) => BigInt(sum += length))];
  };
  const sorted = (rows: readonly Map<number, Flow>[]): [number, Flow][][] => rows.map((row) => [...row].sort(([a], [b]) => a - b));
  const lists = { matrix: sorted(matrix), outer: sorted(outer), links: adjacency.map((row) => row.sort(([a], [b]) => a - b)) };
  for (const [place, offsets, values] of [
    ["matrix", "matrix.offsets", "matrix.pairs"], ["outer", "outer.offsets", "outer.regions"], ["links", "adjacency.offsets", "adjacency.targets"],
  ] as const) {
    arrays.set(offsets, BigUint64Array.from(starts(lists[place])));
    arrays.set(values, Uint32Array.from(lists[place].flatMap((row) => row.map(([key]) => key))));
  }
  const measures = hasAmounts ? ["m1", "m2"] : ["m1"];
  /** Numbers are amounts of a `float64` measure. */
  const isFloat = links.some(([, , there, back]) => typeof there === "number" || typeof back === "number");
  const extents = new Map<string, { regions: Extent | null; nodes: Extent | null }>();
  for (const name of measures) {
    const isPairs = name === measures.at(-1);
    const typed = (values: Amount[]): Values => (isFloat && !isPairs ? Float64Array.from(values, Number) : values as bigint[]);
    const both = ({ pairs, amounts }: Flow): [Amount, Amount] => (isPairs ? [BigInt(pairs[0]), BigInt(pairs[1])] : amounts);
    const one = (flow: Flow | undefined): [Amount, Amount] => (flow === undefined ? [0n, 0n] : both(flow));
    const sum = (flow: Flow | undefined): Amount => add(...one(flow));
    const each = (array: string, list: readonly (Flow | undefined)[], [there, back]: readonly [string, string]): void => {
      if (!isDirected) arrays.set(array, typed(list.map(sum)));
      else for (const [way, at] of [[there, 0], [back, 1]] as const) arrays.set(`${array}${way}`, typed(list.map((flow) => one(flow)[at])));
    };
    arrays.set(`measures.${name}.internal`, typed(inside.map((row) => sum(row.get(0)))));
    const across = crossing.map((row) => row.get(0));
    if (isDirected) each(`measures.${name}`, across, [".out", ".in"]);
    else arrays.set(`measures.${name}.external`, typed(across.map(sum)));
    for (const place of ["matrix", "outer", "links"] as const) {
      if (place !== "links" || !isPairs) each(`measures.${name}.${place}`, lists[place].flat().map(([, flow]) => flow), [".out", ".in"]);
    }
    const extent = (rows: readonly (readonly [number, Flow])[]): Extent | null => {
      const all = rows.map(([, flow]) => sum(flow)).sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
      return all.length === 0 ? null : { least: all[0], most: all.at(-1) } as Extent;
    };
    extents.set(name, { regions: extent([...lists.matrix, ...lists.outer].flat()), nodes: extent(lists.links.flat()) });
  }
  if (isDirected) {
    arrays.set("adjacency.dir", Uint8Array.from(lists.links.flat(), ([, { pairs }]) => pairs[0] + 2 * pairs[1]));
  }
  const loops = links.flatMap(([a, b]) => (a === b ? [a] : []));
  if (loops.length > 0) arrays.set("adjacency.loops", Uint32Array.from(loops.toSorted((a, b) => a - b)));
  const discs = regions.flatMap(({ x, y, r }) => [x, y, r]);
  arrays.set("regions.disc", Float32Array.from(discs));
  arrays.set("regions.parent", Uint32Array.from(regions, ({ parent }) => parent));
  arrays.set("regions.kind", Uint8Array.from(regions, ({ kind = 0 }) => kind));
  arrays.set("regions.merged", Uint32Array.from(regions, ({ merged = 0 }) => merged));
  arrays.set("regions.main", Uint32Array.from((regions as readonly GraphRegion[]).flatMap(({ from, mains = [from] }) => [0, 1, 2].map((i) => mains[i] ?? NONE))));
  arrays.set("regions.first", BigUint64Array.from(regions, ({ from }) => BigInt(from)));
  arrays.set("regions.nodes", BigUint64Array.from(regions, ({ from, to }) => BigInt(to - from)));
  arrays.set("order.inverse", Uint32Array.from({ length: nodes }, (_, i) => i));
  arrays.set("order.map", Uint32Array.from({ length: nodes }, (_, i) => i));
  if (inGraph !== undefined) arrays.set("nodes.graph", Uint32Array.from(inGraph));
  arrays.set("positions", Float32Array.from(Array.from({ length: nodes }, (_, i) => place(i)).flat()));

  const about = {
    nodes, regions: regions.length, edges: BigInt(links.length), summary: 0, maxZoom, tileCount: 1, unknown: [],
    arrays: new Map([...arrays].map(([name, { length: count }]) => [name, { name, chunk: CHUNK, count } as ArrayEntry])),
    metadata: {
      mainIsKnown: true, source: { directed: isDirected, nodes: BigInt((inGraph?.at(-1) ?? nodes - 1) + 1) },
      measures: measures.map((name): Measure => ({
        name, ...(name === measures.at(-1) ? { kind: "pairs", type: "uint64" } : areEvents ? { kind: "events", type: "uint64" } : { kind: "sum", column: "value", ...(isFloat ? { type: "float64" } : { type: "decimal128", scale }) }),
        between_regions: extents.get(name)!.regions, between_nodes: extents.get(name)!.nodes,
      })),
    },
  } as unknown as About;
  const asked: { array: string; from: number; to: number }[] = [];
  return {
    asked,
    source: {
      about, tile: () => Promise.reject(new Error("no tile is asked for")),
      values(array, from, to) {
        asked.push({ array, from, to });
        return Promise.resolve(arrays.get(array)!.slice(from, to) as Values);
      },
    },
  };
}

/** The same source with another value at one place of an array, as a file that breaks a rule has it. */
export const broken = (source: Source, array: string, at: number, value: number | bigint): Source => ({
  ...source,
  async values(name, from, to, signal) {
    const values = await source.values(name, from, to, signal);
    if (name === array && from <= at && at < to) (values as (number | bigint)[])[at - from] = value;
    return values;
  },
});

/** The regions of a graph that are drawn (docs/spec/egmap.md § 3.1), each with its id and how deep it is. */
export function drawnIn(listed: Graph["regions"]): (GraphRegion & { readonly id: number; readonly depth: number })[] {
  /** Of each region, the root the first, how deep it is, and the kind and the radius that its children have around them. */
  const all = [{ depth: 0, kind: 5, limit: Infinity, isDrawn: false }];
  for (const { parent, kind = 0, r } of listed) {
    const around = all[parent]!;
    const isDrawn = !(kind === 2 && around.kind === 2) && 10 * r <= 9 * around.limit;
    all.push({ depth: around.depth + 1, kind, limit: isDrawn ? r : around.limit, isDrawn });
  }
  return listed.map((region, i) => ({ ...region, id: i + 1, depth: all[i + 1]!.depth })).filter(({ id }) => all[id]!.isDrawn);
}

/** A tile with every region of a graph that is drawn, and these nodes, all from zoom 0. */
export function graphTile({ regions: listed, nodes, links, place = () => [0.5, 0.5] }: Graph, shown: Iterable<number> = Array(nodes).keys()): Tile {
  const regions = drawnIn(listed);
  const dots = [...shown];
  const degrees = new Uint32Array(nodes);
  for (const [a, b] of links) for (const end of [a, b]) degrees[end]!++;
  const home = (node: number): number => listed.findLastIndex(({ from, to }) => from <= node && node < to) + 1;
  const zeros = (count: number): Uint8Array<ArrayBuffer> => new Uint8Array(count);
  const floats = (values: readonly number[]): Float32Array<ArrayBuffer> => Float32Array.from(values);
  return {
    z: 0, x: 0, y: 0, cover: 0, strings: [""],
    regions: {
      id: Uint32Array.from(regions, ({ id }) => id), x: floats(regions.map(({ x }) => x)), y: floats(regions.map(({ y }) => y)),
      r: floats(regions.map(({ r }) => r)), name: new Uint32Array(regions.length),
      merged: new Uint32Array(regions.length), nodes: BigUint64Array.from(regions, ({ from, to }) => BigInt(to - from)),
      kind: Uint8Array.from(regions, ({ kind = 0 }) => kind), colour: zeros(regions.length),
      depth: Uint8Array.from(regions, ({ depth }) => depth), zmin: zeros(regions.length), zNodes: zeros(regions.length),
      zOn: zeros(regions.length).fill(255), zFull: zeros(regions.length).fill(255), zTop: zeros(regions.length).fill(255),
      zEdge: zeros(regions.length).fill(255), zOff: zeros(regions.length).fill(255),
    },
    nodes: {
      id: Uint32Array.from(dots), region: Uint32Array.from(dots, home), name: new Uint32Array(dots.length),
      x: floats(dots.map((node) => place(node)[0])), y: floats(dots.map((node) => place(node)[1])),
      r: floats(dots.map(() => 1e-3)), degree: BigUint64Array.from(dots, (node) => BigInt(degrees[node]!)), colour: zeros(dots.length),
      zmin: zeros(dots.length), zOn: zeros(dots.length).fill(255), zBelow: zeros(dots.length).fill(255),
    },
  };
}
