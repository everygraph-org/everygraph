// SPDX-License-Identifier: Apache-2.0 OR MIT
// The layers of a map: a value for each node, and for each region what its nodes have together
// (docs/spec/egmap.md § 5.6). A number has one of a few steps, made of whole bins of the file.

import type { Values } from "../format/arrays.ts";
import { need } from "../format/bytes.ts";
import type { Layer } from "../format/metadata.ts";
import type { Source } from "../source/source.ts";
import { add } from "./amounts.ts";
import type { Amount } from "./rule.ts";

/** So many kinds have a hue, those with the most nodes; the others share the colour after them. */
export const KINDS = 9;
/** After the hues and the neutral come the colours of the steps, the least first, and what has no value. */
export const STEPS = { first: 10, count: 5 } as const;
export const NO_VALUE = STEPS.first + STEPS.count;
/** The token of the design system that a colour is: `--d1` to `--d9`, the neutral `--d10`, and `--m1` to `--m5` for the steps. */
export const tokenOf = (colour: number): string =>
  (colour < STEPS.first ? `--d${colour + 1}` : colour < NO_VALUE ? `--m${colour - STEPS.first + 1}` : tokenOf(KINDS));

/** What a layer says of some nodes together. */
export interface Summed {
  /** How many there are, and how many of them have a value. */
  readonly nodes: number;
  readonly count: number;
  /** Of numbers, null for kinds; 0 where none has a value. */
  readonly sum: Amount | null;
  readonly least: Amount | null;
  readonly most: Amount | null;
  /** How many have each kind, or are in each bin; null where the file does not say it. */
  readonly parts: readonly number[] | null;
}

/** What the colours of a layer stand for. */
export interface Scale {
  readonly name: string;
  readonly layer: Layer;
  /** Of numbers, the lowest value of each step, increasing; none for kinds, and where no node has a value. */
  readonly steps: readonly Amount[];
  /** The step of each bin; empty where the file has none. */
  readonly stepOf: readonly number[];
  /** Of all nodes of the map. */
  readonly whole: Summed;
}

const isFloat = ({ type }: Layer): boolean => type.startsWith("float");
/** Integers and decimals are exact, and a number is a binary64 value. */
const exact = (layer: Layer, value: number | bigint): Amount => (isFloat(layer) ? Number(value) : BigInt(value));

/** The colour of a step: from the first to the last, however many there are. */
const colourOfStep = (step: number, steps: number): number =>
  STEPS.first + (steps === 1 ? (STEPS.count - 1) / 2 : Math.round((step * (STEPS.count - 1)) / (steps - 1)));
const colourOfKind = (kind: number): number => Math.min(kind, KINDS);

/** Rows further apart than this are read apart, and no more values than this at once. */
const NEAR = 64;
const MOST_READ = 1 << 16;

/** The rows of `width` values of an array at these places, in their order; those that lie near each other are read together. */
async function rowsAt(source: Source, array: string, places: readonly number[], signal: AbortSignal, width = 1): Promise<Values[]> {
  const order = Array.from(places.keys()).sort((a, b) => places[a]! - places[b]!);
  const runs: number[][] = [];
  for (const i of order) {
    const run = runs.at(-1);
    const isNear = run !== undefined && places[i]! - places[run.at(-1)!]! <= NEAR && (places[i]! - places[run[0]!]! + 1) * width <= MOST_READ;
    if (isNear) run.push(i);
    else runs.push([i]);
  }
  const rows = new Array<Values>(places.length);
  await Promise.all(runs.map(async (run) => {
    const first = places[run[0]!]!;
    const read = await source.values(array, first * width, (places[run.at(-1)!]! + 1) * width, signal);
    for (const i of run) rows[i] = read.slice((places[i]! - first) * width, (places[i]! - first + 1) * width) as Values;
  }));
  return rows;
}

/** The map positions of nodes, their ids increasing, that no child of their region holds: these positions `from` to `to` have increasing ids (§ 5.5). */
export async function positionsIn(source: Source, ids: readonly number[], from: number, to: number, signal: AbortSignal): Promise<number[]> {
  if (ids.length === 0) return [];
  if (to - from > MOST_READ) {
    const middle = Math.floor((from + to) / 2);
    const pivot = Number((await source.values("order.map", middle, middle + 1, signal))[0]);
    const lower = ids.filter((id) => id < pivot);
    return (await Promise.all([
      positionsIn(source, lower, from, middle, signal), positionsIn(source, ids.slice(lower.length), middle, to, signal),
    ])).flat();
  }
  const order = await source.values("order.map", from, to, signal) as Uint32Array;
  return ids.map((id) => {
    let [low, high] = [0, order.length];
    while (low < high) {
      const at = (low + high) >>> 1;
      if (order[at]! < id) low = at + 1;
      else high = at;
    }
    need(order[low] === id, `array order.map: node ${id} is not among those of its region`);
    return from + low;
  });
}

/** The value of the node at each of these map positions; null for none, and of kinds the place in the legend. */
export async function valuesOf(source: Source, name: string, layer: Layer, positions: readonly number[], signal: AbortSignal): Promise<(Amount | null)[]> {
  const valid = `layers.${name}.valid`;
  const [values, bits] = await Promise.all([
    rowsAt(source, `layers.${name}.node`, positions, signal),
    source.about.arrays.has(valid) ? rowsAt(source, valid, positions.map((position) => position >>> 3), signal) : null,
  ]);
  return values.map(([value], i) => {
    if (bits !== null && ((Number(bits[i]![0]) >> (positions[i]! & 7)) & 1) === 0) return null;
    need(layer.legend === undefined || Number(value) < layer.legend.length, `array layers.${name}.node: ${value} is no kind of its legend`);
    return exact(layer, value!);
  });
}

/** What each of these regions has. `withParts` reads the kinds or bins too, which colour a region of kinds alone. */
export async function summedOf(source: Source, name: string, layer: Layer, ids: readonly number[], withParts: boolean, signal: AbortSignal): Promise<Summed[]> {
  const isNumber = layer.legend === undefined;
  const width = layer.legend?.length ?? source.about.arrays.get(`layers.${name}.bins`)?.count ?? 0;
  const read = (what: string): Promise<Values[]> => rowsAt(source, `layers.${name}.region.${what}`, ids, signal);
  const [nodes, counts, sums, least, most, parts] = await Promise.all([
    rowsAt(source, "regions.nodes", ids, signal), read("count"), ...(["sum", "min", "max"].map((what) => (isNumber ? read(what) : null))),
    (withParts || !isNumber) && width > 0 ? rowsAt(source, `layers.${name}.hist`, ids, signal, width) : null,
  ]) as [Values[], Values[], ...(Values[] | null)[]];
  return ids.map((_, i): Summed => {
    const one = (rows: Values[] | null | undefined): Amount | null => (rows ? exact(layer, rows[i]![0]!) : null);
    return {
      nodes: Number(nodes[i]![0]), count: Number(counts[i]![0]), sum: one(sums), least: one(least), most: one(most),
      parts: parts ? Array.from(parts[i]!, Number) : isNumber ? null : [],
    };
  });
}

/** The nodes with these values, as one region has them. */
export function summedNodes(layer: Layer, bins: readonly Amount[], values: readonly (Amount | null)[]): Summed {
  const all = values.filter((value) => value !== null).sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  const isNumber = layer.legend === undefined;
  const nothing = exact(layer, 0);
  const parts = new Array<number>(layer.legend?.length ?? bins.length).fill(0);
  for (const value of all) parts[isNumber ? bins.findLastIndex((bin) => bin <= value) : Number(value)]!++;
  return {
    nodes: values.length, count: all.length, parts: isNumber && bins.length === 0 ? null : parts,
    ...(isNumber ? { sum: all.reduce(add, nothing), least: all[0] ?? nothing, most: all.at(-1) ?? nothing } : { sum: null, least: null, most: null }),
  };
}

/** What several without a node of each other have together. */
export function joined(all: readonly Summed[]): Summed {
  const some = all.filter(({ count }) => count > 0);
  const of = (what: "sum" | "least" | "most", join: (a: Amount, b: Amount) => Amount): Amount | null =>
    some.reduce<Amount | null>((sum, one) => (sum === null || one[what] === null ? one[what] : join(sum, one[what])), null) ?? all[0]![what];
  return {
    nodes: all.reduce((sum, { nodes }) => sum + nodes, 0), count: all.reduce((sum, { count }) => sum + count, 0),
    sum: of("sum", add), least: of("least", (a, b) => (a < b ? a : b)), most: of("most", (a, b) => (a > b ? a : b)),
    parts: all[0]!.parts && all[0]!.parts.map((_, i) => all.reduce((sum, { parts }) => sum + parts![i]!, 0)),
  };
}

export async function scaleOf(source: Source, name: string, layer: Layer, signal: AbortSignal): Promise<Scale> {
  const [whole] = await summedOf(source, name, layer, [0], true, signal) as [Summed];
  const bins = await binsOf(source, name, layer, signal);
  if (layer.legend !== undefined || whole.count === 0) return { name, layer, steps: [], stepOf: bins.map(() => 0), whole };
  if (bins.length === 0) return { name, layer, steps: equalSteps(whole.least!, whole.most!), stepOf: [], whole };
  const cuts = cutsOf(whole.parts!);
  return { name, layer, steps: [0, ...cuts].map((bin) => bins[bin]!), stepOf: bins.map((_, bin) => cuts.filter((cut) => cut <= bin).length), whole };
}

/** The lowest value of each bin; none where the file has none. */
export async function binsOf(source: Source, name: string, layer: Layer, signal: AbortSignal): Promise<Amount[]> {
  const array = `layers.${name}.bins`;
  const count = source.about.arrays.get(array)?.count ?? 0;
  return count === 0 ? [] : Array.from(await source.values(array, 0, count, signal) as ArrayLike<number | bigint>, (bin) => exact(layer, bin));
}

/** The first bins of the steps after the first one, so that each step has as many nodes as the others, as far as whole bins can. */
export function cutsOf(parts: readonly number[]): number[] {
  let below = 0;
  const before = parts.map((nodes) => (below += nodes) - nodes);
  const all = below;
  // Neither below nor above it may be nothing.
  const cuts = Array.from(parts.keys()).filter((bin) => before[bin]! > 0 && before[bin]! < all && parts[bin - 1]! > 0);
  if (cuts.length === 0) return [];
  const wanted = Array.from({ length: STEPS.count - 1 }, (_, i) => (all * (i + 1)) / STEPS.count);
  return [...new Set(wanted.map((nodes) => cuts.reduce((best, cut) => (Math.abs(before[cut]! - nodes) < Math.abs(before[best]! - nodes) ? cut : best))))];
}

/** Steps of one width, where the file says nothing of how the numbers lie. */
function equalSteps(least: Amount, most: Amount): Amount[] {
  if (typeof least === "bigint") {
    const span = (most as bigint) - least + 1n;
    const count = span < BigInt(STEPS.count) ? span : BigInt(STEPS.count);
    return Array.from({ length: Number(count) }, (_, i) => least + (BigInt(i) * span) / count);
  }
  const steps = Array.from({ length: STEPS.count }, (_, i) => least + i * ((most as number) / STEPS.count - least / STEPS.count));
  return [...new Set(steps)];
}

/** The colour of the value of a node. */
export function colourOfValue({ layer, steps }: Scale, value: Amount | null): number {
  if (value === null) return NO_VALUE;
  if (layer.legend !== undefined) return colourOfKind(Number(value));
  return colourOfStep(Math.max(steps.findLastIndex((step) => step <= value), 0), steps.length);
}

/** The most of some counts, of equals the first. */
export const mostIn = (parts: readonly number[]): number => parts.reduce((best, nodes, i) => (nodes > parts[best]! ? i : best), 0);

/** The colour of nodes together: that of their mean, or of the kind that most of them have. */
export function colourOfSummed({ layer, steps }: Scale, { count, sum, parts }: Summed): number {
  if (count === 0) return NO_VALUE;
  if (layer.legend !== undefined) return colourOfKind(mostIn(parts!));
  // The mean is no integer, so the step is multiplied.
  const isIn = (step: Amount): boolean => (typeof sum === "bigint" ? (step as bigint) * BigInt(count) <= sum : (step as number) <= (sum as number) / count);
  return colourOfStep(Math.max(steps.findLastIndex(isIn), 0), steps.length);
}

/** One colour of the key: a step from a value up to the next one, which it has not, or a kind; and how many of some nodes have it. */
export interface Entry {
  readonly colour: number;
  readonly token: string;
  /** Null for the kinds that share a colour. */
  readonly kind: string | null;
  /** How many kinds. */
  readonly kinds: number;
  readonly from: Amount | null;
  readonly until: Amount | null;
  readonly nodes: number | null;
}
export function entriesOf({ layer: { legend }, steps, stepOf }: Scale, { parts }: Summed): Entry[] {
  if (legend !== undefined) {
    const one = (kind: string | null, kinds: number, first: number): Entry =>
      ({ colour: colourOfKind(first), token: tokenOf(colourOfKind(first)), kind, kinds, from: null, until: null, nodes: parts!.slice(first, first + kinds).reduce((sum, nodes) => sum + nodes, 0) });
    const others = legend.length - KINDS;
    // One kind alone needs no word for several.
    return [...legend.slice(0, KINDS).map((kind, i) => one(kind, 1, i)), ...(others > 0 ? [one(others === 1 ? legend[KINDS]! : null, others, KINDS)] : [])];
  }
  return steps.map((from, step): Entry => ({
    colour: colourOfStep(step, steps.length), token: tokenOf(colourOfStep(step, steps.length)), kind: null, kinds: 0, from, until: steps[step + 1] ?? null,
    nodes: parts && parts.reduce((sum, nodes, bin) => (stepOf[bin] === step ? sum + nodes : sum), 0),
  }));
}
