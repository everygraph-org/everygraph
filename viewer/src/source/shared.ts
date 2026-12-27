// SPDX-License-Identifier: Apache-2.0 OR MIT

/**
 * One load for all who ask for it. Each of them gets its value or its failure, or leaves by
 * its own signal; the load stops when the last of them has left.
 */
export class Shared<V> {
  readonly #load: (stop: AbortSignal) => Promise<V>;
  readonly #ended: () => void;
  readonly #stop = new AbortController();
  #value: Promise<V> | undefined;
  #waiting = 0;

  /** The first to join starts `load`. `ended` is called when the last has left: nobody may join then. */
  constructor(load: (stop: AbortSignal) => Promise<V>, ended: () => void = () => {}) {
    this.#load = load;
    this.#ended = ended;
  }

  async join(signal?: AbortSignal): Promise<V> {
    signal?.throwIfAborted();
    this.#value ??= this.#load(this.#stop.signal);
    this.#waiting += 1;
    const left = Promise.withResolvers<never>();
    const leave = (): void => left.reject(signal?.reason);
    signal?.addEventListener("abort", leave);
    try {
      return await Promise.race([left.promise, this.#value]);
    } finally {
      signal?.removeEventListener("abort", leave);
      this.#waiting -= 1;
      if (this.#waiting === 0) {
        this.#ended();
        this.#stop.abort();
      }
    }
  }
}
