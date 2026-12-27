// SPDX-License-Identifier: Apache-2.0 OR MIT

/**
 * The waits before what could not be fetched is asked for again. The first is for a network that
 * has just come back: the page may hear of it before a request can go out. The last is for a
 * server that starts again. After them only a move or the return of the page asks.
 */
const WAITS_MS = [1_000, 4_000, 16_000] as const;

/** Asks again for what is missing, a few times, with one timer. */
export class Tries {
  readonly #ask: () => void;
  #made = 0;
  #timer: ReturnType<typeof setTimeout> | undefined;

  constructor(ask: () => void) {
    this.#ask = ask;
  }

  /** To be called when this may have changed: whether something is missing that nobody asks for now. */
  see(isMissing: boolean): void {
    if (!isMissing) this.#end();
    else if (this.#timer === undefined && this.#made < WAITS_MS.length) {
      this.#timer = setTimeout(() => {
        this.#timer = undefined;
        this.#made += 1;
        this.#ask();
      }, WAITS_MS[this.#made]);
    }
  }

  /** The count begins again, with the first wait. */
  restart(isMissing: boolean): void {
    this.#end();
    this.#made = 0;
    this.see(isMissing);
  }

  stop(): void {
    this.#end();
    this.#made = WAITS_MS.length;
  }

  #end(): void {
    clearTimeout(this.#timer);
    this.#timer = undefined;
  }
}
