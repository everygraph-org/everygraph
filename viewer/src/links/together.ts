// SPDX-License-Identifier: Apache-2.0 OR MIT
// What several things have together: their nodes, each once, and for each measure how much is
// inside and how much goes to the outside (docs/api-sketch.md § 3.8). What the file cannot give
// exactly is null.

import type { Measure } from "../format/metadata.ts";
import type { Source } from "../source/source.ts";
import { add, restOf, type Amounts, type Place } from "./amounts.ts";
import {
  ADJACENCY, loopsIn, MATRIX, MOST_ENTRIES, MOST_IN_MATRIX, OUTER, spanOf, type List, type Span,
} from "./contents.ts";
import type { Amount } from "./rule.ts";
import type { Thing } from "./things.ts";
import type { Tree } from "./tree.ts";

/** How much of one measure is inside, and how much leaves and enters; of a graph without directions one amount crosses. */
export interface Crossing {
  readonly measure: Measure;
  readonly inside: Amount | null;
  readonly outside: readonly Amount[] | null;
}
export interface Together {
  readonly nodes: number;
  /** One for each measure of the map, the main one first. */
  readonly measures: readonly Crossing[];
}

/** What joins more things two by two is not read: a link can name thousands. */
const MOST_THINGS = 64;

/** From the one to the other, and back; of a graph without directions one amount for both. Null where the file has no such amount. */
type Flow = readonly Amount[] | null;

export const nodesIn = (spans: readonly Span[]): number => spans.reduce((sum, [from, to]) => sum + to - from, 0);

/** The things that are together all nodes of these spans, none in another; null where a part of one was taken away. */
export function partsOf(things: readonly Thing[], spans: readonly Span[]): Thing[] | null {
  const isIn = (a: Thing, from: number, to: number): boolean => from <= a.from && a.to <= to;
  const whole = things.filter((thing) => spans.some(([from, to]) => isIn(thing, from, to)));
  const parts = whole.filter((thing, i) => !whole.some((other, j) => i !== j && isIn(thing, other.from, other.to) && (other.to - other.from > thing.to - thing.from || j < i)));
  return parts.reduce((sum, { from, to }) => sum + to - from, 0) === nodesIn(spans) ? parts : null;
}

export async function togetherOf(
  source: Source, tree: Tree, amounts: Amounts | null, things: readonly Thing[], spans: readonly Span[], signal: AbortSignal,
): Promise<Together> {
  const nodes = nodesIn(spans);
  if (amounts === null) return { nodes, measures: [] };
  const { measures } = source.about.metadata;
  const parts = partsOf(things, spans);
  if (parts === null || parts.length > MOST_THINGS) return { nodes, measures: measures.map((measure) => ({ measure, inside: null, outside: null })) };
  const reader = new Reader(source, tree, amounts, signal);
  const pairs = parts.flatMap((a, i) => parts.slice(i + 1).map((b) => [a, b] as const));
  const [own, between] = await Promise.all([
    Promise.all(parts.map((part) => reader.own(part, measures))), Promise.all(pairs.map(([a, b]) => reader.between(a, b, measures))),
  ]);
  return {
    nodes,
    measures: measures.map((measure, m): Crossing => {
      const nothing: Amount = measure.type === "float64" ? 0 : 0n;
      const sum = (all: readonly Amount[]): Amount => all.reduce(add, nothing);
      const flows = between.map((all) => all[m]!).filter((flow) => flow !== null);
      if (flows.length < between.length) return { measure, inside: null, outside: null };
      const joined = sum(flows.map(sum));
      const inside = own.map((all) => all[m]!.inside);
      const crossing = own.map((all) => all[m]!.crossing);
      return {
        measure, inside: inside.includes(null) ? null : add(sum(inside as Amount[]), joined),
        // What joins two of them leaves the one and enters the other.
        outside: crossing.includes(null) ? null : amounts.ways.map((_, way) =>
          restOf(sum((crossing as (readonly Amount[])[]).map((ways) => ways[way]!)), amounts.isDirected ? [joined] : [joined, joined])),
      };
    }),
  };
}

class Reader {
  readonly #source: Source;
  readonly #tree: Tree;
  readonly #amounts: Amounts;
  readonly #signal: AbortSignal;
  /** Each row that was read: every pair asks for those of its two things. */
  readonly #rows = new Map<string, Promise<Uint32Array>>();

  constructor(source: Source, tree: Tree, amounts: Amounts, signal: AbortSignal) {
    [this.#source, this.#tree, this.#amounts, this.#signal] = [source, tree, amounts, signal];
  }

  /** What is inside one thing and what crosses its edge, in each measure. */
  async own(thing: Thing, measures: readonly Measure[]): Promise<{ readonly inside: Amount | null; readonly crossing: Flow }[]> {
    const { name: { kind, id }, from, to } = thing;
    if (kind === "region") {
      const read = async (array: string): Promise<Amount> => (await this.#tree.values(array, id, id + 1))[0]!;
      return Promise.all(measures.map(async (measure) => ({
        inside: await read(`measures.${measure.name}.internal`), crossing: await Promise.all(this.#amounts.crossingOf(measure).map(read)),
      })));
    }
    const [loops, crossing] = await Promise.all([loopsIn(this.#source, this.#tree, [from]), this.#along(from, to, null, measures)]);
    return measures.map((measure, m) => ({
      // Of a loop the file says that it is there, and not what it comes to.
      inside: loops.length === 0 ? (measure.type === "float64" ? 0 : 0n) : measure.kind === "pairs" ? 1n : null, crossing: crossing[m]!,
    }));
  }

  /** What joins two things of which none holds the other. */
  async between(a: Thing, b: Thing, measures: readonly Measure[]): Promise<Flow[]> {
    if (a.name.kind === "node") return this.#along(a.from, a.to, b, measures);
    if (b.name.kind === "node") return (await this.#along(b.from, b.to, a, measures)).map(turned);
    let shared = 0;
    while (a.path[shared] === b.path[shared]) shared++;
    const [top, other] = [a.path[shared]!, b.path[shared]!];
    const [isTop, isOtherTop] = [a.path.length, b.path.length].map((deep) => deep === shared + 1);
    if (isTop && isOtherTop) {
      const [first, last] = await this.#tree.children(a.path[shared - 1] ?? 0);
      if (last - first <= MOST_IN_MATRIX) return this.#ofSiblings(a.path[shared - 1] ?? 0, top - first + 1, other - first + 1, measures);
      return this.#ofLinks(a, b, measures);
    }
    if (isTop) return (await this.#ofRow(b, top, measures)).map(turned);
    const row = await this.#ofRow(a, other, measures);
    // Where nothing joins it to the region around the other one, nothing joins the two.
    if (isOtherTop || row.every((flow) => flow?.every((amount) => Number(amount) === 0))) return row;
    return this.#ofLinks(a, b, measures);
  }

  /** From all the links of the smaller one, where no list has the two. */
  async #ofLinks(a: Thing, b: Thing, measures: readonly Measure[]): Promise<Flow[]> {
    return a.to - a.from <= b.to - b.from ? this.#along(a.from, a.to, b, measures) : (await this.#along(b.from, b.to, a, measures)).map(turned);
  }

  /** Between two children of a region, by their ranks. */
  async #ofSiblings(parent: number, i: number, j: number, measures: readonly Measure[]): Promise<Flow[]> {
    const pair = Math.min(i, j) * 65_536 + Math.max(i, j);
    const flows = await this.#sums(MATRIX, "matrix", await spanOf(this.#source, this.#tree, MATRIX, parent, parent + 1), (key) => key === pair, measures);
    return i < j ? flows : flows.map(turned);
  }

  /** From a region to one outside its parent. */
  async #ofRow({ name: { id } }: Thing, other: number, measures: readonly Measure[]): Promise<Flow[]> {
    return this.#sums(OUTER, "outer", await spanOf(this.#source, this.#tree, OUTER, id, id + 1), (region) => region === other, measures);
  }

  /** From some nodes to those of a thing, or to all of the others. */
  async #along(from: number, to: number, other: Thing | null, measures: readonly Measure[]): Promise<Flow[]> {
    const span = await spanOf(this.#source, this.#tree, ADJACENCY, from, to);
    return this.#sums(ADJACENCY, "links", span, (target) => other === null || (other.from <= target && target < other.to), measures);
  }

  /** The sums of the entries of a list that are asked for. */
  async #sums(list: List, place: Place, [from, to]: Span, isAsked: (value: number) => boolean, measures: readonly Measure[]): Promise<Flow[]> {
    if (to - from > MOST_ENTRIES || !this.#source.about.arrays.has(list.values)) return measures.map(() => null);
    const row = `${list.values} ${from} ${to}`;
    if (!this.#rows.has(row)) this.#rows.set(row, this.#source.values(list.values, from, to, this.#signal) as Promise<Uint32Array>);
    const values = await this.#rows.get(row)!;
    const at = Array.from(values.keys()).filter((i) => isAsked(values[i]!));
    return Promise.all(measures.map(async (measure): Promise<Flow> => {
      const nothing: Amount = measure.type === "float64" ? 0 : 0n;
      if (at.length === 0) return this.#amounts.ways.map(() => nothing);
      if (place === "links" && !this.#amounts.isOfLinks(measure)) return null;
      const ways = await this.#amounts.read(measure, place, from + at[0]!, from + at.at(-1)! + 1, this.#signal);
      return ways.map((way) => at.reduce<Amount>((sum, i) => add(sum, way[i - at[0]!]!), nothing));
    }));
  }
}

const turned = (flow: Flow): Flow => flow && [...flow].reverse();
