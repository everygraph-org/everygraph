// SPDX-License-Identifier: Apache-2.0 OR MIT
// Which region is in which: the array `regions.parent` (docs/spec/egmap.md § 5.3), since a
// tile gives the depth of a region and not its parent.

import type { Source } from "../source/source.ts";

const ARRAY = "regions.parent";
/** Ids so near to each other are one question: those of siblings follow each other. */
const NEAR = 16;
/** So many are known before the ones that no scene asked for since are forgotten. */
const KEPT = 1 << 16;

/** Has the source read the first parents, those of the regions of the top tile, beside that tile. */
export function readAhead(source: Source, signal?: AbortSignal): void {
  // Who needs them asks for them again, and says why they are not there.
  if (source.about.regions > 1) source.values(ARRAY, 1, 2, signal).catch(() => {});
}

/** The parents of the regions that were asked for, read when they are. */
export class Parents {
  readonly #source: Source;
  readonly #changed: () => void;
  readonly #stop = new AbortController();
  /** What was asked for since the last time that some were forgotten, and what was before. */
  #known = new Map<number, number>();
  #before = new Map<number, number>();
  /** What the scene of this turn did not find. */
  #missing = new Set<number>();
  readonly #failed = new Set<number>();
  #reading = 0;
  /** Why some of them are not there. */
  failure: unknown;

  /** `changed` is called when more of them are known, or could not be read. */
  constructor(source: Source, changed: () => void) {
    this.#source = source;
    this.#changed = changed;
  }

  /** The parent of a region, 0 for none; undefined until it was read, and it is asked for. */
  readonly of = (id: number): number | undefined => {
    const parent = this.#known.get(id) ?? this.#before.get(id);
    if (parent !== undefined) this.#known.set(id, parent);
    else if (!this.#failed.has(id) && this.#missing.add(id).size === 1) queueMicrotask(() => void this.#read());
    return parent;
  };

  /** What could not be read is asked for again with the next scene. */
  retry(): void {
    this.#failed.clear();
    this.failure = undefined;
  }

  /** Whether nothing is being read. */
  get isSettled(): boolean {
    return this.#reading === 0 && this.#missing.size === 0;
  }

  stop(): void {
    this.#stop.abort();
  }

  async #read(): Promise<void> {
    const ids = [...this.#missing].sort((a, b) => a - b);
    this.#missing = new Set();
    const runs: [from: number, to: number][] = [];
    for (const id of ids) {
      const last = runs.at(-1);
      if (last !== undefined && id - last[1] < NEAR) last[1] = id + 1;
      else runs.push([id, id + 1]);
    }
    this.#reading++;
    const read = await Promise.allSettled(runs.map(([from, to]) => this.#source.values(ARRAY, from, to, this.#stop.signal)));
    this.#reading--;
    if (this.#stop.signal.aborted) return;
    if (this.#known.size > KEPT) [this.#before, this.#known] = [this.#known, new Map()];
    for (const [i, answer] of read.entries()) {
      const [from, to] = runs[i]!;
      if (answer.status === "rejected") {
        for (let id = from; id < to; id++) this.#failed.add(id);
        this.failure = answer.reason;
        continue;
      }
      // Every parent is before its children, so that the way up has an end, whatever the file says.
      for (const [j, parent] of [...answer.value].entries()) this.#known.set(from + j, Number(parent) < from + j ? Number(parent) : 0);
    }
    this.#changed();
  }
}
