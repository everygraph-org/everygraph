// SPDX-License-Identifier: Apache-2.0 OR MIT
// The hues of the children of one region: no two that touch have one. The steps are those of
// docs/spec/egmap.md § 3.2, which the writer of a map takes for the children of the root.

/** The hues are 0 to 8, and this is the colour of what has none. */
export const NEUTRAL = 9;
const HUES = NEUTRAL;
/** So many children have a hue, the largest first. */
export const COLOURED = 256;

/** How far apart two colours are for the reader and the theme that part them worst, in ten-thousandths of what is enough. */
const MARGINS: readonly (readonly number[])[] = [
  [0, 19069, 9667, 10636, 10232, 9453, 14006, 9069, 12429, 7740],
  [19069, 0, 16391, 11666, 17510, 16273, 9220, 10225, 7688, 10061],
  [9667, 16391, 0, 23148, 12176, 11155, 10184, 11006, 20128, 10034],
  [10636, 11666, 23148, 0, 18655, 9987, 10146, 9396, 10012, 13782],
  [10232, 17510, 12176, 18655, 0, 9571, 18356, 9448, 11203, 9649],
  [9453, 16273, 11155, 9987, 9571, 0, 12822, 11385, 9867, 10454],
  [14006, 9220, 10184, 10146, 18356, 12822, 0, 8174, 9821, 9685],
  [9069, 10225, 11006, 9396, 9448, 11385, 8174, 0, 9116, 10732],
  [12429, 7688, 20128, 10012, 11203, 9867, 9821, 9116, 0, 9140],
  [7740, 10061, 10034, 13782, 9649, 10454, 9685, 10732, 9140, 0],
];
const ENOUGH = 10_000;
/** Two colours of which one is a hue, by their margin from the least up: first a hue with itself. */
const PAIRS = MARGINS.flatMap((row, b) => row.slice(0, b + 1).map((margin, a) => ({ a, b, margin })))
  .filter(({ a }) => a !== NEUTRAL).sort((p, q) => p.margin - q.margin);
const RUNS = 16;
const ROUNDS = 20;

/** A child of a region, by its size. */
export interface Sibling {
  readonly x: number;
  readonly y: number;
  readonly r: number;
  readonly nodes: number;
  /** It stands for what is left over. */
  readonly isNeutral: boolean;
}

/** Less is between the two than the radius of the smaller one. */
export function touch(a: Pick<Sibling, "x" | "y" | "r">, b: Pick<Sibling, "x" | "y" | "r">): boolean {
  const [dx, dy, near] = [a.x - b.x, a.y - b.y, a.r + b.r + Math.min(a.r, b.r)];
  return dx * dx + dy * dy < near * near;
}

/** The hue of each, `NEUTRAL` for none: of the best of several colourings, of equals the first. */
export function huesOf(siblings: readonly Sibling[]): Uint8Array<ArrayBuffer> {
  const near = siblings.map((a, i) => siblings.flatMap((b, j) => (i !== j && touch(a, b) ? [j] : [])));
  let best: Colouring | undefined;
  for (let run = 0; run < RUNS; run++) {
    let seed = Math.imul(run + 1, 2654435769);
    const next = (): number => (seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0);
    const made = new Colouring(siblings, near, siblings.map(({ nodes }) => (run === 0 ? nodes : next())));
    if (best === undefined || isBetter(made.score, best.score)) best = made;
  }
  return Uint8Array.from(best!.slots);
}

/** The first number in which two scores differ says which is the better one. */
function isBetter(a: readonly number[], b: readonly number[]): boolean {
  const at = a.findIndex((value, i) => value !== b[i]);
  return at >= 0 && a[at]! > b[at]!;
}

const OPEN = -1;

class Colouring {
  readonly slots: number[];
  score: readonly number[];
  readonly #near: readonly (readonly number[])[];
  /** How many have each hue. */
  readonly #used = new Array<number>(HUES).fill(0);
  /** How many of those that touch have each two colours, the lower one first. */
  readonly #pairs = MARGINS.map(() => new Array<number>(HUES + 1).fill(0));

  constructor(siblings: readonly Sibling[], near: readonly (readonly number[])[], keys: readonly number[]) {
    this.#near = near;
    this.slots = siblings.map(({ isNeutral }) => (isNeutral ? NEUTRAL : OPEN));
    const live = siblings.flatMap(({ isNeutral }, i) => (isNeutral ? [] : [i]));
    const open = new Set(live);
    while (open.size > 0) this.#colourNext(open, keys);
    this.score = this.#scoreNow();
    let isMoved = true;
    for (let round = 0; isMoved && round < ROUNDS; round++) {
      isMoved = false;
      for (const i of live) {
        for (let hue = 0; hue < HUES; hue++) {
          const before = this.slots[i]!;
          if (hue === before) continue;
          this.#set(i, hue);
          const score = this.#scoreNow();
          if (isBetter(score, this.score)) [this.score, isMoved] = [score, true];
          else this.#set(i, before);
        }
      }
    }
  }

  /** The one with the most colours around it, which takes the hue that is furthest from them, then the one used least. */
  #colourNext(open: Set<number>, keys: readonly number[]): void {
    let [next, most] = [OPEN, OPEN];
    for (const i of open) {
      const colours = this.#around(i).filter((count) => count > 0).length;
      if (colours > most || (colours === most && keys[i]! > keys[next]!)) [next, most] = [i, colours];
    }
    open.delete(next);
    const around = this.#around(next);
    const hues = Array.from(this.#used.keys());
    const free = hues.filter((hue) => around[hue] === 0);
    const margin = (hue: number): number => around.reduce((least, count, colour) => (count > 0 ? Math.min(least, MARGINS[hue]![colour]!) : least), ENOUGH);
    this.#set(next, (free.length > 0 ? free : hues).reduce((best, hue) => {
      const further = free.length > 0 ? margin(hue) - margin(best) : 0;
      return further > 0 || (further === 0 && this.#used[hue]! < this.#used[best]!) ? hue : best;
    }));
  }

  /** How many of those that touch it have each colour. */
  #around(i: number): number[] {
    const around = new Array<number>(HUES + 1).fill(0);
    for (const j of this.#near[i]!) if (this.slots[j] !== OPEN) around[this.slots[j]!]!++;
    return around;
  }

  #set(i: number, hue: number): void {
    const before = this.slots[i]!;
    for (const j of this.#near[i]!) {
      const colour = this.slots[j]!;
      if (colour === OPEN) continue;
      this.#pairs[Math.min(hue, colour)]![Math.max(hue, colour)]!++;
      if (before !== OPEN) this.#pairs[Math.min(before, colour)]![Math.max(before, colour)]!--;
    }
    if (before !== OPEN) this.#used[before]!--;
    this.#used[hue]!++;
    this.slots[i] = hue;
  }

  /** The least margin of two that touch, the hues in use, the least margin of two of those, and how many pairs have each margin from the least up: fewer are better. */
  #scoreNow(): number[] {
    const isUsed = ({ a, b }: (typeof PAIRS)[number]): boolean => a !== b && b !== NEUTRAL && this.#used[a]! > 0 && this.#used[b]! > 0;
    const counts = PAIRS.map(({ a, b }) => -this.#pairs[a]![b]!);
    const [same, others] = [counts.slice(0, HUES), counts.slice(HUES)];
    return [
      Math.min(PAIRS[counts.findIndex((count) => count < 0)]?.margin ?? ENOUGH, ENOUGH), this.#used.filter((count) => count > 0).length,
      PAIRS.find(isUsed)?.margin ?? Infinity, same.reduce((sum, count) => sum + count), ...others,
    ];
  }
}
