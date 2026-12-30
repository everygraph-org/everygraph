// SPDX-License-Identifier: Apache-2.0 OR MIT

import { mayPass } from "../source/bytes.ts";

interface Entry<V> {
  readonly stop: AbortController;
  isLoading: boolean;
  value?: V;
  failure?: unknown;
  isUsed: boolean;
}

/**
 * What a picture needs of each region, as far as it is here: who asks gets it or undefined, and
 * is called when it came. It holds what the last picture asked for and nothing else.
 */
export class Known<V, K extends number | string = number> {
  readonly #load: (id: K, stop: AbortSignal) => Promise<V>;
  readonly #changed: () => void;
  readonly #entries = new Map<K, Entry<V>>();

  constructor(load: (id: K, stop: AbortSignal) => Promise<V>, changed: () => void) {
    this.#load = load;
    this.#changed = changed;
  }

  get(id: K): V | undefined {
    let entry = this.#entries.get(id);
    if (entry === undefined) {
      entry = { stop: new AbortController(), isLoading: false, isUsed: true };
      this.#entries.set(id, entry);
      void this.#fill(id, entry);
    }
    entry.isUsed = true;
    return entry.value;
  }

  /** What is here, and nothing is loaded for it. */
  peek(id: K): V | undefined {
    const entry = this.#entries.get(id);
    if (entry?.value !== undefined) entry.isUsed = true;
    return entry?.value;
  }

  /** Loads what is here once more, since more of it is needed now; until that came, `get` gives what there is. */
  renew(id: K): void {
    const entry = this.#entries.get(id);
    if (entry !== undefined && !entry.isLoading) void this.#fill(id, entry);
  }

  /** Counts nothing as asked for since the last `sweep`, so that the next one leaves all that is not asked for again. */
  begin(): void {
    for (const entry of this.#entries.values()) entry.isUsed = false;
  }

  /** Leaves what nobody asked for since the last time, and says whether some of it was loading or had failed: no call comes for that. */
  sweep(): boolean {
    let isOther = false;
    for (const [id, entry] of this.#entries) {
      if (!entry.isUsed) {
        isOther ||= entry.isLoading || entry.failure !== undefined;
        this.#leave(id, entry);
      }
      entry.isUsed = false;
    }
    return isOther;
  }

  stop(): void {
    for (const [id, entry] of this.#entries) this.#leave(id, entry);
  }

  /** What could not be read, and may be now, is read again when it is asked for. */
  retry(): void {
    for (const [id, entry] of this.#entries) if (mayPass(entry.failure)) this.#leave(id, entry);
  }

  get isSettled(): boolean {
    return [...this.#entries.values()].every(({ isLoading }) => !isLoading);
  }
  get failure(): unknown {
    return [...this.#entries.values()].find(({ failure }) => failure !== undefined)?.failure;
  }
  get isMissing(): boolean {
    return [...this.#entries.values()].some(({ failure }) => mayPass(failure));
  }

  #leave(id: K, entry: Entry<V>): void {
    this.#entries.delete(id);
    entry.stop.abort();
  }

  async #fill(id: K, entry: Entry<V>): Promise<void> {
    entry.isLoading = true;
    try {
      entry.value = await this.#load(id, entry.stop.signal);
    } catch (e) {
      entry.failure = e;
    }
    entry.isLoading = false;
    if (!entry.stop.signal.aborted) this.#changed();
  }
}

/** One of any kind, for what is done with all of them. */
export type AnyKnown = Pick<Known<unknown>, "begin" | "sweep" | "stop" | "retry" | "isSettled" | "failure" | "isMissing">;
