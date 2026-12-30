// SPDX-License-Identifier: Apache-2.0 OR MIT
// What the entries of the matrix, of the outer rows and of the adjacency amount to
// (docs/spec/egmap.md § 5.3), and which measure the lines go by (§ 3.8).

import type { Values } from "../format/arrays.ts";
import type { Measure } from "../format/metadata.ts";
import type { Source } from "../source/source.ts";
import { linkCount, type LinkCount } from "../words.ts";
import type { Amount } from "./rule.ts";

/** Of a pair, from its first member to its second one, and back. */
export type Ways = readonly [there: Amount, back: Amount];

/** Some links: how many they are, and what they come to in the main measure, which of a signed one can be 0 or less. */
export interface Both {
  readonly links: LinkCount;
  readonly amount: Amount;
}

/** What joins two things. */
export interface Joint {
  /** In the measure that counts, both ways together. */
  readonly amount: Amount;
  /** The same for each way; null in a graph without directions. */
  readonly ways: Ways | null;
  /** In the main measure, both ways together, and each way in a graph with directions. */
  readonly main: Amount;
  readonly mainWays: Ways | null;
  /** How many pairs of the graph. */
  readonly links: number;
}

/** Where the entries are, from the names of the arrays. */
export type Place = "matrix" | "outer" | "links";

// Two amounts of one measure have one type.
export const add = (a: Amount, b: Amount): Amount => (typeof a === "bigint" ? a + (b as bigint) : a + (b as number));
export const less = (a: Amount, b: Amount): Amount => (typeof a === "bigint" ? a - (b as bigint) : a - (b as number));
/** What is left of a whole without its parts. Of a sum that is rounded it may be the rounding: then it is 0. */
export function restOf(whole: Amount, parts: readonly Amount[]): Amount {
  const rest = parts.reduce(less, whole);
  return typeof rest === "number" && Math.abs(rest) <= 1e-9 * Math.abs(Number(whole)) ? 0 : rest;
}
export const plusBoth = (a: Both, b: Both): Both => ({ links: linkCount(a.links + b.links), amount: add(a.amount, b.amount) });
export const addWays = (a: Ways | null, b: Ways | null): Ways | null => a && b && [add(a[0], b[0]), add(a[1], b[1])];
export const plus = (a: Joint, b: Joint): Joint => ({
  amount: add(a.amount, b.amount), main: add(a.main, b.main), links: a.links + b.links,
  ways: addWays(a.ways, b.ways), mainWays: addWays(a.mainWays, b.mainWays),
});
const back = (ways: Ways | null): Ways | null => ways && [ways[1], ways[0]];
/** The same, seen from its other end. */
export const turned = (joint: Joint): Joint => ({ ...joint, ways: back(joint.ways), mainWays: back(joint.mainWays) });

const WIDTH = { least: 1.5, tenfold: 0.8, most: 4.5 } as const;
/** The least and the most that a line of the map stands for in a measure, between regions or nodes, and how wide one of an amount is, in pixels. */
export function widthsOf({ between_nodes, between_regions }: Measure): { readonly least: Amount; readonly most: Amount; readonly of: (amount: Amount) => number } {
  const extents = [between_nodes, between_regions].filter((extent) => extent !== null);
  const by = (isBefore: (a: Amount, b: Amount) => boolean, all: Amount[]): Amount => all.reduce((a, b) => (isBefore(b, a) ? b : a), all[0] ?? 0n);
  const [least, most] = [by((a, b) => a < b, extents.map(({ least }) => least)), by((a, b) => a > b, extents.map(({ most }) => most))];
  const [low, high] = [Number(least), Number(most)];
  const top = low > 0 ? Math.min(WIDTH.tenfold * Math.log10(high / low), WIDTH.most) : WIDTH.most;
  return { least, most, of: (amount) => WIDTH.least + top * Math.sqrt(Math.sqrt(low < high ? (Number(amount) - low) / (high - low) : 0)) };
}

export class Amounts {
  /** The measure that counts: the order, the coupling, the width and the arrows go by it. */
  readonly counted: Measure;
  /** The one that is said. */
  readonly main: Measure;
  readonly isDirected: boolean;
  /** Whether an amount of the main measure may be negative. */
  readonly isSigned: boolean;
  /** How many links there are. */
  readonly pairs: Measure;
  /** Whether a loop may have an amount below 0: no extent of the file has the loops, and no array says what one of them has. */
  readonly #hasLoopsOfSum: boolean;
  readonly #source: Source;

  /** Null for a map without links: a summary, or one without a node. */
  static of(source: Source): Amounts | null {
    const { arrays, metadata: { measures } } = source.about;
    const pairs = measures.find(({ kind }) => kind === "pairs");
    return pairs !== undefined && arrays.has("adjacency.targets") ? new Amounts(source, pairs) : null;
  }

  private constructor(source: Source, pairs: Measure) {
    const { measures, mainIsKnown, source: { directed } } = source.about.metadata;
    this.#source = source;
    this.pairs = pairs;
    this.isDirected = directed;
    // Only the main measure and `pairs` have amounts for the links.
    this.main = mainIsKnown ? measures[0]! : pairs;
    this.isSigned = [this.main.between_regions, this.main.between_nodes].some((extent) => extent !== null && extent.least < 0);
    this.counted = this.isSigned ? pairs : this.main;
    this.#hasLoopsOfSum = this.main.kind === "sum" && (source.about.arrays.get("adjacency.loops")?.count ?? 0) > 0;
  }

  /**
   * Whether a part of these links is said by the main measure: where some of that may be below 0, or
   * all of it is 0, it is a part of their number.
   */
  isShared(all: Both, hasLoops: boolean): boolean {
    return !this.isSigned && !(hasLoops && this.#hasLoopsOfSum) && all.amount > 0;
  }

  /** What the entries `from` to `to` of a list say, by their place after `from`. */
  async of(place: Place, from: number, to: number, signal: AbortSignal): Promise<(i: number) => Joint> {
    const measures = [...new Set([this.pairs, this.main])];
    const read = await Promise.all(measures.map((measure) => this.read(measure, place, from, to, signal)));
    const [pairs, main] = [read[0]!, read.at(-1)!];
    const counted = this.counted === this.main ? main : pairs;
    const sum = ([there, back]: Values[], i: number): Amount => (back === undefined ? there![i]! : add(there![i]!, back[i]!));
    const waysOf = ([there, back]: Values[], i: number): Ways | null => (this.isDirected ? [there![i]!, back![i]!] : null);
    return (i) => ({
      amount: sum(counted, i), main: sum(main, i), links: Number(sum(pairs, i)), ways: waysOf(counted, i), mainWays: waysOf(main, i),
    });
  }

  /** Whether the file has an amount of this measure for each link. */
  isOfLinks(measure: Measure): boolean {
    return measure === this.pairs || measure === this.main;
  }

  /** The amounts of each way, or of the only one. */
  async read(measure: Measure, place: Place, from: number, to: number, signal: AbortSignal): Promise<Values[]> {
    if (measure.kind === "pairs" && place === "links") {
      if (!this.isDirected) return [new BigUint64Array(to - from).fill(1n)];
      const ways = await this.#source.values("adjacency.dir", from, to, signal) as Uint8Array;
      return [1, 2].map((way) => BigUint64Array.from(ways, (code) => BigInt((code & way) / way)));
    }
    return Promise.all(this.ways.map((way) =>
      this.#source.values(`measures.${measure.name}.${place}${way}`, from, to, signal)));
  }

  /** The names of the arrays with the amounts of the matrix. */
  get ofMatrix(): readonly string[] {
    return [...new Set([this.pairs, this.main])].flatMap(({ name }) => this.ways.map((way) => `measures.${name}.matrix${way}`));
  }

  /** The ends of the names of the arrays, one for each way. */
  get ways(): readonly string[] {
    return this.isDirected ? [".out", ".in"] : [""];
  }

  /** The names of the arrays with what crosses the edge of a region. */
  crossingOf({ name }: Measure): readonly string[] {
    return (this.isDirected ? ["out", "in"] : ["external"]).map((way) => `measures.${name}.${way}`);
  }
}
