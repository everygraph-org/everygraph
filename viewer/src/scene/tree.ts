// SPDX-License-Identifier: Apache-2.0 OR MIT
// Which regions of the view lie in which: a tile gives the depth of a region and not its parent.

import type { Disc } from "../view/view.ts";

/**
 * For each disc, the smallest one before it that its centre is in, or −1. Those of regions
 * that come by depth are nested (docs/spec/egmap.md § 3.5).
 */
export class Tree {
  readonly parent: number[] = [];
  readonly #discs: readonly Disc[];
  /** The discs directly in each; those in none are at −1. */
  readonly #inside = new Map<number, number[]>([[-1, []]]);

  constructor(discs: readonly Disc[]) {
    this.#discs = discs;
    for (const [i, { x, y }] of discs.entries()) {
      const parent = this.around(x, y);
      this.parent.push(parent);
      this.#inside.get(parent)!.push(i);
      this.#inside.set(i, []);
    }
  }

  /** The innermost disc that a point is in, or −1. */
  around(x: number, y: number): number {
    for (let at = -1; ;) {
      const next = this.#inside.get(at)!.find((i) => {
        const disc = this.#discs[i]!;
        return (disc.x - x) ** 2 + (disc.y - y) ** 2 < disc.r ** 2;
      });
      if (next === undefined) return at;
      at = next;
    }
  }
}
