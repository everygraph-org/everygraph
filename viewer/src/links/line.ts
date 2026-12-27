// SPDX-License-Identifier: Apache-2.0 OR MIT
// The form of a line, a band between two regions or a link between two nodes. Which lines a
// map has is a rule apart: the core takes one, and knows none.

import type { Tile } from "../format/tile.ts";

export interface End {
  readonly kind: "region" | "node";
  readonly id: number;
  /** Its disc, where the line stops. */
  readonly x: number;
  readonly y: number;
  readonly r: number;
}

/** The depth of a line that lies above every disc: a link between nodes of two regions. */
export const ABOVE = 255;

export interface Line {
  readonly ends: readonly [End, End];
  /** How far the control point of its curve is from the middle, a part of its length; to the right of the way. */
  readonly bow: number;
  /** In pixels. */
  readonly width: number;
  /** From 0 to 1. Where two lines cross, the later one is seen: a list goes from the weak to the strong. */
  readonly ink: number;
  /** It lies above the discs of this depth and under those of the next one. */
  readonly depth: number;
  /** It is whole from the first of these zooms, and gone at the last; each takes half a zoom. */
  readonly first: number;
  readonly last: number;
}

/** The lines of what is loaded, those of one depth together from the weak to the strong. */
export type LineRule = (tiles: readonly Tile[]) => readonly Line[];
