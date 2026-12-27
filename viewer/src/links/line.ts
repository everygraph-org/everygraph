// SPDX-License-Identifier: Apache-2.0 OR MIT
// The form of a line, a band between two regions or a link between two nodes. Which lines a
// map has is a rule apart: the core takes one, and knows none.

import type { Tile } from "../format/tile.ts";
import type { Source } from "../source/source.ts";
import type { Amount } from "./rule.ts";
import type { Sums } from "./sums.ts";

export interface End {
  readonly kind: "region" | "node";
  readonly id: number;
  /** Its disc, where the line stops. */
  readonly x: number;
  readonly y: number;
  readonly r: number;
  /** A node, or a region of one node, of which that node is what one sees: at most `NODE_PX` large. */
  readonly isNode: boolean;
}

/** What a line has at an end: the head is that of an arrow, where more goes in than out. */
export type Mark = "none" | "dot" | "head";

/** The depth of a line that lies above every disc: a link between nodes of two regions. */
export const ABOVE = 255;

export interface Line {
  readonly ends: readonly [End, End];
  readonly marks: readonly [Mark, Mark];
  /** Of the whole way it has the first pixels alone: the first end has no other link, and this one has no room. */
  readonly isDash: boolean;
  /** What it stands for, in the main measure. */
  readonly amount: Amount;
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

/** A region or a node, by its id. */
export type Name = Pick<End, "kind" | "id">;

/** What is lit with something under the pointer. */
export interface Lit {
  /** Of a node with too many links to read them all here, how many there are: then none is lit. */
  readonly degree: bigint | null;
  /** All its links to what the tiles have, also those that have no room at rest, from the weak to the strong. */
  readonly lines: readonly Line[];
  /** What each of them stands for, the strongest first: at its other end, or for one line in its middle. */
  readonly amounts: readonly { readonly at: { readonly x: number; readonly y: number; readonly r: number }; readonly isNode: boolean; readonly text: string }[];
}

/** The tiles that there are for a view: also those of the view before, until all of its own came. */
export interface Tiles {
  readonly tiles: readonly Tile[];
  /** The whole zoom of its own tiles, and the square of the map that they are, or a part of it. */
  readonly zoom: number;
  readonly area: Area;
}
/** From the top left to the bottom right, on the map. */
export type Area = readonly [left: number, top: number, right: number, bottom: number];

/** What the lines of a view are, as far as it is known now. */
export interface Drawn {
  /** Those of one depth together, from the weak to the strong. */
  readonly lines: readonly Line[];
  /** Of each region with a band here, the zoom at which its last one is gone: up to it there is something to see where they end. */
  readonly bandsEnd: ReadonlyMap<number, number>;
}

/** The lines of one map. A tile has none, so what they come from is read from the map's arrays, and is there later. */
export interface LineLayer {
  /** Those of these tiles. What is outside the area has the lines that are known, and nothing is read for it. */
  of(tiles: Tiles): Drawn;
  /** Of the tiles of the last `of`: what is lit with a region, a node or the line between two; null while it is not known. */
  lit(what: Name | readonly [Name, Name] | null): Lit | null;
  /** How much the lines show in a part of the area of the last `of`, at this zoom; null while it is not known, and for a map without links. */
  sums(box: Area, zoom: number): Sums | null;
  /** Whether nothing more comes for the tiles that it was asked for last. */
  readonly isSettled: boolean;
  /** Why something will not come. */
  readonly failure: unknown;
  /** Whether something failed that may come if it is asked for again, which `retry` lets the next `of` do. */
  readonly isMissing: boolean;
  retry(): void;
  stop(): void;
}

/** Starts the lines of a map; `changed` is to be called when others are known, or none will come. */
export type LineRule = (source: Source, changed: () => void) => LineLayer;
