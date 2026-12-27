// SPDX-License-Identifier: Apache-2.0 OR MIT

import { Shared } from "./shared.ts";

/**
 * Keeps what was loaded, up to a number of bytes, and drops what was used longest ago. Those
 * who ask for one thing at once share one load.
 */
export class Cache<V> {
  readonly #capacity: number;
  readonly #sizeOf: (value: V) => number;
  /** In the order of their last use: a map gives its keys as they were put in. */
  readonly #held = new Map<string, V>();
  readonly #running = new Map<string, Shared<V>>();
  #bytes = 0;

  constructor(capacity: number, sizeOf: (value: V) => number) {
    this.#capacity = capacity;
    this.#sizeOf = sizeOf;
  }

  async get(key: string, load: (stop: AbortSignal) => Promise<V>, signal?: AbortSignal): Promise<V> {
    signal?.throwIfAborted();
    const held = this.#held.get(key);
    if (held !== undefined) {
      this.#held.delete(key);
      this.#held.set(key, held);
      return held;
    }
    let running = this.#running.get(key);
    if (running === undefined) {
      running = new Shared(async (stop) => {
        const value = await load(stop);
        // Another load of the same key may run by now, and it will keep its own.
        stop.throwIfAborted();
        this.#keep(key, value);
        return value;
      }, () => this.#running.delete(key));
      this.#running.set(key, running);
    }
    return running.join(signal);
  }

  #keep(key: string, value: V): void {
    this.#held.set(key, value);
    this.#bytes += this.#sizeOf(value);
    for (const [oldest, dropped] of this.#held) {
      if (this.#bytes <= this.#capacity) break;
      this.#held.delete(oldest);
      this.#bytes -= this.#sizeOf(dropped);
    }
  }
}
