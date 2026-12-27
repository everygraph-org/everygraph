// SPDX-License-Identifier: Apache-2.0 OR MIT
// Which region is in which: the array `regions.parent` (docs/spec/egmap.md § 5.3), since a
// tile gives the depth of a region and not its parent.

import type { Values } from "../format/arrays.ts";
import { EgmapError } from "../format/bytes.ts";
import { mayPass, SourceError } from "../source/bytes.ts";
import type { Source } from "../source/source.ts";

const ARRAY = "regions.parent";
/** Ids so near to each other are one question: those of siblings follow each other. */
const NEAR = 16;
/** When more are known, those that the last scenes did not use are forgotten. */
const KEPT = 1 << 16;
/** No region is deeper below the root (docs/spec/egmap.md § 5.3). */
const DEEPEST = 255;
/** A map whose scenes need more than that is drawn without its tree. */
const MOST = 1 << 20;

/** Has the source read the first parents, those of the regions of the top tile, beside that tile. */
export function readAhead(source: Source, signal?: AbortSignal): void {
  // Who needs them asks for them again, and says why they are not there.
  if (source.about.regions > 1) source.values(ARRAY, 1, 2, signal).catch(() => {});
}

/**
 * The way up from the regions of a scene. The file says how long and how many the ways are, so
 * what is held has a bound for the whole life of a map, however the view moves:
 * - `#known` and `#before`: `MOST` regions each. After a scene that leaves more than `KEPT`
 *   known, those that neither it nor its readings used go. One more than `MOST` ends the tree
 *   for good: nothing is held or read after it.
 * - `#missing`: regions of one scene, whose tiles the loader bounds.
 * - `#failed`: one region for each way of the scenes between two changes of the tiles, which
 *   are scenes of the same tiles, and of what no new request can change, between two views.
 * - `#climbing`: one, that of the last scene. What only the scene before it needed is taken back.
 */
export class Parents {
  readonly #source: Source;
  readonly #changed: () => void;
  #known = new Map<number, number>();
  #before = new Map<number, number>();
  #missing = new Set<number>();
  /** Why these could not be read. */
  readonly #failed = new Map<number, unknown>();
  #climbing: AbortController | undefined;
  #isGivenUp = false;
  /** Why some could not be read, until all are. */
  #unread: unknown;
  /** What no other reading mends. */
  #damage: Error | undefined;

  /** `changed` is called when more of them are known, or could not be read. */
  constructor(source: Source, changed: () => void) {
    this.#source = source;
    this.#changed = changed;
  }

  /** The parent of a region, 0 for none; undefined until it was read, which `read` does. */
  readonly of = (id: number): number | undefined => {
    if (this.#isGivenUp) return 0;
    const parent = this.#find(id);
    if (parent === undefined && !this.#failed.has(id)) this.#missing.add(id);
    return parent;
  };

  /**
   * Reads the whole way up from what the scene did not find: a scene for each step would be
   * hundreds. To be called after each scene.
   */
  read(): void {
    const [missing, before] = [this.#missing, this.#climbing];
    this.#missing = new Set();
    this.#climbing = undefined;
    if (this.#known.size > KEPT) [this.#before, this.#known] = [this.#known, new Map()];
    if (missing.size === 0) this.#allRead();
    else {
      this.#climbing = new AbortController();
      void this.#climb(missing, this.#climbing.signal);
    }
    // The new one has asked by now, so that a chunk which both need is still read.
    before?.abort();
  }

  /** Why some of them are not there, or not right. */
  get failure(): unknown {
    return this.#damage ?? this.#unread;
  }

  /** What could not be read, and may be now, is asked for again with the next scene. */
  retry(): void {
    for (const [id, why] of this.#failed) if (mayPass(why)) this.#failed.delete(id);
  }

  /** A view of other tiles asks for all that could not be read, as it asks for its tiles. */
  renew(): void {
    this.#failed.clear();
  }

  /** Whether some could not be read that may be if they are asked for again. */
  get isMissing(): boolean {
    return [...this.#failed.values()].some(mayPass);
  }

  /** Whether nothing is being read. */
  get isSettled(): boolean {
    return this.#climbing === undefined;
  }

  stop(): void {
    this.#climbing?.abort();
  }

  #allRead(): void {
    if (this.#failed.size === 0) this.#unread = undefined;
  }

  #find(id: number): number | undefined {
    const known = this.#known.get(id);
    if (known !== undefined) return known;
    const parent = this.#before.get(id);
    if (parent !== undefined) this.#keep(id, parent);
    return parent;
  }

  #keep(id: number, parent: number): void {
    if (this.#isGivenUp) return;
    if (this.#known.size < MOST) {
      this.#known.set(id, parent);
      return;
    }
    this.#isGivenUp = true;
    this.#damage = new Error(`array ${ARRAY}: the ways up from the regions of a view have more than ${MOST} regions`);
    for (const held of [this.#known, this.#before, this.#missing]) held.clear();
  }

  async #climb(ids: Set<number>, stop: AbortSignal): Promise<void> {
    for (let step = 0; ids.size > 0; step++) {
      if (step === DEEPEST) {
        const [id] = ids;
        this.#damage = new EgmapError(`array ${ARRAY}: a way up from region ${id} is not at the root after ${DEEPEST} steps`);
        for (const id of ids) this.#keep(id, 0);
        break;
      }
      const unread = [...ids].filter((id) => this.#find(id) === undefined && !this.#failed.has(id));
      if (unread.length > 0) await this.#ask(unread, stop);
      if (stop.aborted) return;
      if (this.#isGivenUp) break;
      ids = new Set([...ids].map((id) => this.#find(id) ?? 0).filter((id) => id > 0));
    }
    this.#climbing = undefined;
    this.#allRead();
    this.#changed();
  }

  async #ask(ids: number[], stop: AbortSignal): Promise<void> {
    const runs: number[][] = [];
    for (const id of ids.sort((a, b) => a - b)) {
      const last = runs.at(-1);
      if (last !== undefined && id - last.at(-1)! <= NEAR) last.push(id);
      else runs.push([id]);
    }
    await Promise.all(runs.map(async (run) => {
      const first = run[0]!;
      let parents: Values;
      try {
        parents = await this.#source.values(ARRAY, first, run.at(-1)! + 1, stop);
      } catch (e) {
        if (stop.aborted) return;
        if (e instanceof SourceError) {
          for (const id of run) this.#failed.set(id, e);
          this.#unread = e;
        } else {
          for (const id of run) this.#keep(id, 0);
          this.#damage = e as Error;
        }
        return;
      }
      for (const id of run) {
        const parent = Number(parents[id - first]);
        if (parent >= id) this.#damage = new EgmapError(`array ${ARRAY}: ${parent}, the parent of ${id}, does not come before it`);
        // So every way up ends, whatever the file says.
        this.#keep(id, parent < id ? parent : 0);
      }
    }));
  }
}
