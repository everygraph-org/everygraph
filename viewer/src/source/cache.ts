// SPDX-License-Identifier: Apache-2.0 OR MIT

interface Job<V> {
  readonly result: Promise<V>;
  readonly stop: AbortController;
  waiting: number;
}

/**
 * Keeps what was loaded, up to a number of bytes, and drops what was used longest ago. Those
 * who ask for one thing at once share one load, which stops when the last of them has gone.
 */
export class Cache<V> {
  readonly #capacity: number;
  readonly #sizeOf: (value: V) => number;
  /** In the order of their last use: a map gives its keys as they were put in. */
  readonly #held = new Map<string, V>();
  readonly #running = new Map<string, Job<V>>();
  #bytes = 0;

  constructor(capacity: number, sizeOf: (value: V) => number) {
    this.#capacity = capacity;
    this.#sizeOf = sizeOf;
  }

  async get(key: string, load: (signal: AbortSignal) => Promise<V>, signal?: AbortSignal): Promise<V> {
    signal?.throwIfAborted();
    const held = this.#held.get(key);
    if (held !== undefined) {
      this.#held.delete(key);
      this.#held.set(key, held);
      return held;
    }
    const job = this.#running.get(key) ?? this.#start(key, load);
    job.waiting += 1;
    const gone = Promise.withResolvers<never>();
    const leave = (): void => gone.reject(signal?.reason);
    signal?.addEventListener("abort", leave);
    try {
      return await Promise.race([job.result, gone.promise]);
    } finally {
      signal?.removeEventListener("abort", leave);
      job.waiting -= 1;
      if (job.waiting === 0 && this.#running.get(key) === job) {
        this.#running.delete(key);
        job.stop.abort();
      }
    }
  }

  #start(key: string, load: (signal: AbortSignal) => Promise<V>): Job<V> {
    const stop = new AbortController();
    const run = async (): Promise<V> => {
      try {
        const value = await load(stop.signal);
        stop.signal.throwIfAborted();
        this.#keep(key, value);
        return value;
      } finally {
        if (this.#running.get(key) === job) this.#running.delete(key);
      }
    };
    const job: Job<V> = { result: run(), stop, waiting: 0 };
    this.#running.set(key, job);
    return job;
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
