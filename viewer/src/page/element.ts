// SPDX-License-Identifier: Apache-2.0 OR MIT
// `<everygraph-map src="graph.egmap">`: a map in a page of somebody else. What it shows is in its
// attributes, by the names of an address (view/address.ts).

import type { MapHandle } from "../core/map.ts";
import { ADDRESS_NAMES, readAddress, type Address } from "../view/address.ts";
import { show, type Showing } from "./show.ts";
import { follow } from "./state.ts";

export class EverygraphMap extends HTMLElement {
  static readonly observedAttributes = ["src", "theme", ...ADDRESS_NAMES];
  #showing: Showing | null = null;
  #stop: AbortController | null = null;
  /** Whether another change of this turn starts it, or takes it there. */
  #isWaiting = false;
  #isStarting = false;

  /** Null until there is a map to draw. */
  get map(): MapHandle | null {
    return this.#showing?.map ?? null;
  }

  connectedCallback(): void {
    this.#change(true);
  }

  disconnectedCallback(): void {
    this.#end();
  }

  attributeChangedCallback(name: string, before: string | null, now: string | null): void {
    if (this.isConnected && before !== now) this.#change(name === "src" || name === "theme");
  }

  /** Once for all attributes that are set together. */
  #change(isStart: boolean): void {
    this.#isStarting ||= isStart;
    if (this.#isWaiting) return;
    this.#isWaiting = true;
    queueMicrotask(() => {
      const isStart = this.#isStarting;
      [this.#isWaiting, this.#isStarting] = [false, false];
      if (!this.isConnected) return;
      if (isStart) void this.#start();
      else if (this.map !== null) void follow(this.map, this.#address, "goal");
    });
  }

  /** The clauses resolve in the order in which the attributes stand. */
  get #address(): Address {
    const names: readonly string[] = ADDRESS_NAMES;
    return readAddress(new URLSearchParams([...this.attributes].filter(({ name }) => names.includes(name)).map(({ name, value }) => [name, value])).toString());
  }

  async #start(): Promise<void> {
    this.#end();
    const src = this.getAttribute("src");
    if (src === null) return;
    const stop = this.#stop = new AbortController();
    try {
      const showing = await show(this, src, { theme: this.getAttribute("theme") === "light" ? "light" : "dark", signal: stop.signal });
      // It may have ended after the last thing that the signal ends.
      if (stop.signal.aborted) return showing.stop();
      this.#showing = showing;
    } catch (e) {
      if (!stop.signal.aborted) throw e;
      return;
    }
    if (this.map !== null) await follow(this.map, this.#address, "camera");
  }

  #end(): void {
    this.#stop?.abort();
    this.#showing?.stop();
    this.#stop = this.#showing = null;
  }
}

const NAME = "everygraph-map";
// Two copies of the module in one page are one element.
if (customElements.get(NAME) === undefined) customElements.define(NAME, EverygraphMap);
