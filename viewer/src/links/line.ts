// SPDX-License-Identifier: Apache-2.0 OR MIT
// The form of a line, a band between two regions or a link between two nodes. Which lines a
// map has is a rule apart: the core takes one, and knows none.

import type { Measure } from "../format/metadata.ts";
import type { Tile } from "../format/tile.ts";
import type { Source } from "../source/source.ts";
import type { Called } from "./names.ts";
import type { Where } from "./reach.ts";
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

/** From the weakest line of a region to its strongest one, and of those that are lit. */
export const INK = { least: 0.25, most: 0.9 } as const;
export const LIT_INK = { least: 0.35, most: 1 } as const;

/** The depth of a line that lies above every disc: a link between nodes of two regions. */
export const ABOVE = 255;

export interface Line {
  readonly ends: readonly [End, End];
  readonly marks: readonly [Mark, Mark];
  /** Of the whole way it has the first pixels alone: the first end has no other link, and this one has no room. */
  readonly isDash: boolean;
  /** What it stands for, in the main measure. */
  readonly amount: Amount;
  /** How far its curve goes from the straight way, a part of that; to the right of it. The control point is twice as far. */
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

/** A region or a node that links of another one lead to. */
export interface Far {
  readonly name: Name;
  /** Its disc; a node, or a region of one node, is its point. */
  readonly at: Place;
  readonly isNode: boolean;
  readonly where: Where;
  /** In the main measure, all of them together. */
  readonly amount: Amount;
  /** Its part of all links of the other one, in the measure that the lines go by. */
  readonly part: number;
}
type Place = Pick<End, "x" | "y" | "r">;

/** What is lit with something under the pointer, or selected. */
export interface Lit {
  /** Of a node with too many links to read them all here, how many there are: then none is lit. */
  readonly degree: bigint | null;
  /** Itself, also where no tile here has it; null for a line. */
  readonly me: End | null;
  /** Whether it is in the view: outside it, nothing is lit. */
  readonly isHere: boolean;
  /** All its links to what is drawn in the view, also those that have no room at rest, from the weak to the strong. */
  readonly lines: readonly Line[];
  /** How many of them are a dash alone. */
  readonly dashes: number;
  /** What the strongest ones stand for, in their order: at the other end, or for one line in its middle. */
  readonly amounts: readonly { readonly at: Place; readonly isNode: boolean; readonly text: string }[];
  /** All that its links lead to, the strongest first. */
  readonly ends: readonly Far[];
  /** All its links together, and each way in a graph with directions. */
  readonly total: { readonly amount: Amount; readonly ways: readonly [out: Amount, back: Amount] | null } | null;
  /** What `ends` do not have: of a region, its links to single nodes outside the regions around it, and what no row says. */
  readonly unlisted: Amount;
  /** The main one, and whether some of it may be negative: then a part of it is one of the pairs. */
  readonly measure: Measure;
  readonly isSigned: boolean;
}

/** The regions of a map, and what joins them, in the main measure. */
export interface Overview {
  /** How many regions there are at the top, how many nodes beside them, and how many pairs of all these are joined: null when the file does not say it. */
  readonly regions: number;
  readonly nodes: number;
  readonly pairs: number | null;
  readonly inside: Amount;
  readonly between: Amount;
  /** The most tightly coupled pairs, the tightest first: `times` as much as the same degrees would have at random. */
  readonly coupled: readonly { readonly ends: readonly [Name, Name]; readonly amount: Amount; readonly times: number }[];
  readonly measure: Measure;
  readonly isSigned: boolean;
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

/** A node of a graph that kept its loops, with a link from it to itself. */
export interface Loop {
  readonly node: End;
  readonly first: number;
}

/** What the lines of a view are, as far as it is known now. */
export interface Drawn {
  /** Those of one depth together, from the weak to the strong. */
  readonly lines: readonly Line[];
  /** Of each region with a band here, the zoom at which its last one is gone: up to it there is something to see where they end. */
  readonly bandsEnd: ReadonlyMap<number, number>;
  /** The nodes that are linked to themselves, each from this zoom on. */
  readonly loops: readonly Loop[];
}

/** The lines of one map. A tile has none, so what they come from is read from the map's arrays, and is there later. */
export interface LineLayer {
  /** Those of these tiles. What is outside the area has the lines that are known, and nothing is read for it. */
  of(tiles: Tiles): Drawn;
  /** Of the tiles of the last `of`: what is lit with a region, a node or the line between two, in this part of their area and at this zoom; null while it is not known. */
  lit(what: Name | readonly [Name, Name] | null, box: Area, zoom: number): Lit | null;
  /** How much the lines show in a part of the area of the last `of`, at this zoom; null while it is not known, and for a map without links. */
  sums(box: Area, zoom: number): Sums | null;
  /** Undefined while it is not known, and for a map without links. */
  readonly overview: Overview | undefined;
  /** What this is called; undefined while it is not known, and for a map without links. It is forgotten when nobody asked for it between two calls of `of`. */
  called(name: Name): Called | undefined;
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
