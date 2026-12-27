// SPDX-License-Identifier: Apache-2.0 OR MIT
// Which region is in which: the array `regions.parent` (docs/spec/egmap.md § 5.3), since a
// tile gives the depth of a region and not its parent.

import { EgmapError } from "../format/bytes.ts";
import type { Source } from "../source/source.ts";

const ARRAY = "regions.parent";
/** Ids so near to each other are one question: those of siblings follow each other. */
const NEAR = 16;
/** So many are known before the ones that no scene asked for since are forgotten. */
const KEPT = 1 << 16;
/** No region is deeper below the root (docs/spec/egmap.md § 5.3). */
const DEEPEST = 255;
/** Where the ways of one scene have more regions than that, those further up are not read. */
const MOST = 1 << 20;

/** Has the source read the first parents, those of the regions of the top tile, beside that tile. */
export function readAhead(source: Source, signal?: AbortSignal): void {
  // Who needs them asks for them again, and says why they are not there.
  if (source.about.regions > 1) source.values(ARRAY, 1, 2, signal).catch(() => {});
}

/** The way up from the regions that were asked for, read when they are. */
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
  #unread: unknown;
  /** What is wrong in the file, which no other reading mends. */
  #damage: EgmapError | undefined;

  /** `changed` is called when more of them are known, or could not be read. */
  constructor(source: Source, changed: () => void) {
    this.#source = source;
    this.#changed = changed;
  }

  /** The parent of a region, 0 for none; undefined until it was read, and it is asked for. */
  readonly of = (id: number): number | undefined => {
    const parent = this.#find(id);
    if (parent === undefined && !this.#failed.has(id) && this.#missing.add(id).size === 1) {
      queueMicrotask(() => void this.#climb());
    }
    return parent;
  };

  /** Why some of them are not there, or not right. */
  get failure(): unknown {
    return this.#damage ?? this.#unread;
  }

  /** What could not be read is asked for again with the next scene. */
  retry(): void {
    this.#failed.clear();
    this.#unread = undefined;
  }

  /** Whether nothing is being read. */
  get isSettled(): boolean {
    return this.#reading === 0 && this.#missing.size === 0;
  }

  stop(): void {
    this.#stop.abort();
  }

  #find(id: number): number | undefined {
    const parent = this.#known.get(id) ?? this.#before.get(id);
    if (parent !== undefined) this.#known.set(id, parent);
    return parent;
  }

  /** Reads the whole way up from what is missing: a scene for each step would be hundreds. */
  async #climb(): Promise<void> {
    let ids = this.#missing;
    this.#missing = new Set();
    this.#reading++;
    if (this.#known.size > KEPT) [this.#before, this.#known] = [this.#known, new Map()];
    const most = this.#known.size + ids.size + MOST;
    for (let step = 0; ids.size > 0; step++) {
      if (step === DEEPEST) {
        const [id] = ids;
        this.#damage = new EgmapError(`array ${ARRAY}: a way up from region ${id} is not at the root after ${DEEPEST} steps`);
        for (const id of ids) this.#known.set(id, 0);
        break;
      }
      if (this.#known.size > most) {
        this.#unread = new Error(`more than ${MOST} regions are around those of the view`);
        for (const id of ids) this.#failed.add(id);
        break;
      }
      await this.#read([...ids].filter((id) => this.#find(id) === undefined && !this.#failed.has(id)));
      if (this.#stop.signal.aborted) return;
      ids = new Set([...ids].map((id) => this.#find(id) ?? 0).filter((id) => id > 0));
    }
    this.#reading--;
    this.#changed();
  }

  async #read(ids: number[]): Promise<void> {
    const runs: number[][] = [];
    for (const id of ids.sort((a, b) => a - b)) {
      const last = runs.at(-1);
      if (last !== undefined && id - last.at(-1)! <= NEAR) last.push(id);
      else runs.push([id]);
    }
    const read = await Promise.allSettled(runs.map((run) =>
      this.#source.values(ARRAY, run[0]!, run.at(-1)! + 1, this.#stop.signal)));
    if (this.#stop.signal.aborted) return;
    for (const [i, answer] of read.entries()) {
      const run = runs[i]!;
      if (answer.status === "rejected") {
        for (const id of run) this.#failed.add(id);
        this.#unread = answer.reason;
        continue;
      }
      for (const id of run) {
        const parent = Number(answer.value[id - run[0]!]);
        if (parent >= id) this.#damage = new EgmapError(`array ${ARRAY}: ${parent}, the parent of ${id}, does not come before it`);
        // So every way up ends, whatever the file says.
        this.#known.set(id, parent < id ? parent : 0);
      }
    }
  }
}
