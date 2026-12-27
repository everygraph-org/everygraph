// SPDX-License-Identifier: Apache-2.0 OR MIT

/** Does at most so many things at once. The others wait for their turn, the first to come first. */
export class Turns {
  #free: number;
  /** What gives a turn to each that waits, in the order in which they came. */
  readonly #waiting = new Set<() => void>();

  constructor(most: number) {
    this.#free = most;
  }

  /** One that is stopped while it waits leaves the line; `work` ends by the same signal. */
  async take<T>(work: () => Promise<T>, stop: AbortSignal): Promise<T> {
    if (this.#free > 0) this.#free -= 1;
    else await this.#turn(stop);
    try {
      return await work();
    } finally {
      const [next] = this.#waiting;
      if (next === undefined) this.#free += 1;
      else next();
    }
  }

  #turn(stop: AbortSignal): Promise<void> {
    const { promise, resolve, reject } = Promise.withResolvers<void>();
    const leave = (): void => {
      this.#waiting.delete(go);
      reject(stop.reason);
    };
    const go = (): void => {
      this.#waiting.delete(go);
      stop.removeEventListener("abort", leave);
      resolve();
    };
    this.#waiting.add(go);
    stop.addEventListener("abort", leave);
    return promise;
  }
}
