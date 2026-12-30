// SPDX-License-Identifier: Apache-2.0 OR MIT
// What the viewer asks of a map, whatever holds it: a file here, later the live engine.

import type { ArrayEntry, Values } from "../format/arrays.ts";
import type { Metadata } from "../format/metadata.ts";
import type { NodeHits } from "../format/search.ts";
import type { Tile } from "../format/tile.ts";

/** What is known once a map is open, all of it checked. */
export interface About {
  readonly nodes: number;
  readonly regions: number;
  readonly edges: bigint;
  /** 0 for a full map, else the `k` of a summary map. */
  readonly summary: number;
  /** The zoom of the deepest tile; the least is 0, and that tile is always there. */
  readonly maxZoom: number;
  readonly tileCount: number;
  readonly metadata: Metadata;
  readonly arrays: ReadonlyMap<string, ArrayEntry>;
  /** What the map has and this reader does not know, each in a few words. */
  readonly unknown: readonly string[];
}

/**
 * A signal ends the question that it comes with, and the reading too when nobody else asked
 * for the same thing. Without one, a question waits as long as the browser does for a server
 * that does not answer, and so does `openMap`.
 */
export interface Source {
  readonly about: About;
  /** The tile, or null when the map has none there: it shows nothing that the nearest one above it does not (§ 3.5). */
  tile(z: number, x: number, y: number, signal?: AbortSignal): Promise<Tile | null>;
  /**
   * The values `from` to `to`, `to` not included, of an array that `about` lists; those of a
   * decimal type and the integers of 64 bits are exact, as bigints. Nothing is
   * said of what they mean: the caller tests one before it is an index, a length or a step
   * of a loop (docs/spec/egmap.md § 9).
   */
  values(array: string, from: number, to: number, signal?: AbortSignal): Promise<Values>;
  /** The nodes that a text finds by their identifiers, `most` at the most; not there for a map without a search of its nodes (§ 5.7). */
  find?(text: string, most: number, signal?: AbortSignal): Promise<NodeHits>;
}
