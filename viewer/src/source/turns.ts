// SPDX-License-Identifier: Apache-2.0 OR MIT

/** Does at most so many things at once. The others wait for their turn, the first to come first. */
export class Turns {
  #free: number;
  readonly #waiting: (() => void)[] = [];

  constructor(most: number) {
    this.#free = most;
  }

  /** One that is stopped while it waits does nothing when its turn comes. */
  async take<T>(work: () => Promise<T>, stop: AbortSignal): Promise<T> {
    if (this.#free > 0) this.#free -= 1;
    else await new Promise<void>((resolve) => this.#waiting.push(resolve));
    try {
      stop.throwIfAborted();
      return await work();
    } finally {
      const next = this.#waiting.shift();
      if (next === undefined) this.#free += 1;
      else next();
    }
  }
}
