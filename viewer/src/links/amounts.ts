// SPDX-License-Identifier: Apache-2.0 OR MIT
// What the entries of the matrix, of the outer rows and of the adjacency amount to
// (docs/spec/egmap.md § 5.3), and which measure the lines go by (§ 3.8).

import type { Values } from "../format/arrays.ts";
import type { Measure } from "../format/metadata.ts";
import type { Source } from "../source/source.ts";
import type { Amount } from "./rule.ts";

/** Of a pair, from its first member to its second one, and back. */
export type Ways = readonly [there: Amount, back: Amount];

/** What joins two things. */
export interface Joint {
  /** In the measure that counts, both ways together. */
  readonly amount: Amount;
  /** The same for each way; null in a graph without directions. */
  readonly ways: Ways | null;
  /** In the main measure, both ways together. */
  readonly main: Amount;
  /** How many pairs of the graph. */
  readonly links: number;
}

/** Where the entries are, from the names of the arrays. */
type Place = "matrix" | "outer" | "links";

// Two amounts of one measure have one type.
export const add = (a: Amount, b: Amount): Amount => (typeof a === "bigint" ? a + (b as bigint) : a + (b as number));
export const less = (a: Amount, b: Amount): Amount => (typeof a === "bigint" ? a - (b as bigint) : a - (b as number));
export const plus = (a: Joint, b: Joint): Joint => ({
  amount: add(a.amount, b.amount), main: add(a.main, b.main), links: a.links + b.links,
  ways: a.ways === null || b.ways === null ? null : [add(a.ways[0], b.ways[0]), add(a.ways[1], b.ways[1])],
});
/** The same, seen from its other end. */
export const turned = (joint: Joint): Joint => ({ ...joint, ways: joint.ways && [joint.ways[1], joint.ways[0]] });

export class Amounts {
  /** The measure that counts: the order, the coupling, the width and the arrows go by it. */
  readonly counted: Measure;
  /** The one that is said. */
  readonly main: Measure;
  readonly isDirected: boolean;
  /** Whether an amount of the main measure may be negative. */
  readonly isSigned: boolean;
  readonly #source: Source;
  readonly #pairs: Measure;

  /** Null for a map without links: a summary, or one without a node. */
  static of(source: Source): Amounts | null {
    const { arrays, metadata: { measures } } = source.about;
    const pairs = measures.find(({ kind }) => kind === "pairs");
    return pairs !== undefined && arrays.has("adjacency.targets") ? new Amounts(source, pairs) : null;
  }

  private constructor(source: Source, pairs: Measure) {
    const { measures, mainIsKnown, source: { directed } } = source.about.metadata;
    this.#source = source;
    this.#pairs = pairs;
    this.isDirected = directed;
    // Only the main measure and `pairs` have amounts for the links.
    this.main = mainIsKnown ? measures[0]! : pairs;
    this.isSigned = [this.main.between_regions, this.main.between_nodes].some((extent) => extent !== null && extent.least < 0);
    this.counted = this.isSigned ? pairs : this.main;
  }

  /** What the entries `from` to `to` of a list say, by their place after `from`. */
  async of(place: Place, from: number, to: number, signal: AbortSignal): Promise<(i: number) => Joint> {
    const measures = [...new Set([this.#pairs, this.main])];
    const read = await Promise.all(measures.map((measure) => this.#read(measure, place, from, to, signal)));
    const [pairs, main] = [read[0]!, read.at(-1)!];
    const counted = this.counted === this.main ? main : pairs;
    const sum = ([there, back]: Values[], i: number): Amount => (back === undefined ? there![i]! : add(there![i]!, back[i]!));
    return (i) => ({
      amount: sum(counted, i), main: sum(main, i), links: Number(sum(pairs, i)),
      ways: this.isDirected ? [counted[0]![i]!, counted[1]![i]!] : null,
    });
  }

  /** The amounts of each way, or of the only one. */
  async #read(measure: Measure, place: Place, from: number, to: number, signal: AbortSignal): Promise<Values[]> {
    if (measure.kind === "pairs" && place === "links") {
      if (!this.isDirected) return [new BigUint64Array(to - from).fill(1n)];
      const ways = await this.#source.values("adjacency.dir", from, to, signal) as Uint8Array;
      return [1, 2].map((way) => BigUint64Array.from(ways, (code) => BigInt((code & way) / way)));
    }
    return Promise.all(this.#ways.map((way) =>
      this.#source.values(`measures.${measure.name}.${place}${way}`, from, to, signal)));
  }

  /** The names of the arrays with the amounts of the matrix. */
  get ofMatrix(): readonly string[] {
    return [...new Set([this.#pairs, this.main])].flatMap(({ name }) => this.#ways.map((way) => `measures.${name}.matrix${way}`));
  }

  get #ways(): readonly string[] {
    return this.isDirected ? [".out", ".in"] : [""];
  }

  /** The names of the arrays with what crosses the edge of a region. */
  crossingOf({ name }: Measure): readonly string[] {
    return (this.isDirected ? ["out", "in"] : ["external"]).map((way) => `measures.${name}.${way}`);
  }
}
