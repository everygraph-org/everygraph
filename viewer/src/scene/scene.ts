// SPDX-License-Identifier: Apache-2.0 OR MIT
// What is drawn, as lists: a pure function of the tiles that are held. The view is no part of
// it, so a pan or a zoom changes no list; what comes and goes with the zoom has its zooms here,
// and the GPU does the rest.

import type { Metadata } from "../format/metadata.ts";
import { NEVER, type Tile } from "../format/tile.ts";
import { ABOVE, type End, type Line } from "../links/line.ts";
import { size, type Disc, type Entity } from "../view/view.ts";
import { written } from "../words.ts";
import { Tree } from "./tree.ts";

/** The figures of a map that its drawing needs. */
export interface MapFigures {
  readonly nodes: number;
  readonly metadata: Pick<Metadata, "zoom" | "source">;
}

/** The place of the grey one after the five colours of regions (`--d1` to `--d5`, `--d10`). */
export const GREY = 5;
/** Looks of a region's disc. */
export const DASHED = 1;
export const HATCHED = 2;
/** The width of an outline: 2 px, 1.5 px, 1 px once its nodes are there, 1 px. */
export const OUTLINE = { top: 0, below: 1, leaf: 2, thin: 3 } as const;

/** One array for each channel, in the order in which they are drawn. */
export interface Discs {
  readonly count: number;
  readonly id: Uint32Array<ArrayBuffer>;
  /** `x`, `y`, `r`. */
  readonly place: Float32Array<ArrayBuffer>;
  /** The first zoom, the one from which its contents are there, the one from which it is not. */
  readonly zooms: Uint8Array<ArrayBuffer>;
  /** Colour, look, depth, outline. */
  readonly look: Uint8Array<ArrayBuffer>;
}

export interface Lines {
  readonly list: readonly Line[];
  /** `x`, `y`, `r` of the one end, then of the other. */
  readonly ends: Float32Array<ArrayBuffer>;
  /** Bow, width, ink. */
  readonly form: Float32Array<ArrayBuffer>;
  readonly zooms: Float32Array<ArrayBuffer>;
  /** Whether each end is a node, whose disc has a largest size on the screen. */
  readonly isNode: Uint8Array<ArrayBuffer>;
}

export interface LabelLine {
  readonly text: string;
  readonly on: number;
}

/** The first quarter of a zoom at which a tile has something of a label: tiles still count whole zooms. */
const quarters = (zoom: number): number => (zoom === NEVER ? NEVER : 4 * zoom);
/** The quarter from which a region is too large for a label: the tile of that whole zoom has none, from half a zoom before. */
const tooLarge = (r: number, px: number): number => quarters(size(r, px)) - 2;

/** Its zooms are in quarters, but for the last one. */
export interface Label extends Entity, Disc {
  readonly lines: readonly LabelLine[];
  /** The number of nodes of a region, written out. */
  readonly count: string | null;
  /** From this zoom a region's label is at the top of its disc. */
  readonly top: number;
  /** From this zoom on it is not there. */
  readonly off: number;
  /** Up to this zoom its disc is hatched. */
  readonly hatched: number;
}

/** One draw call for each kind of thing: the discs of a depth, then the lines above them. */
export interface Layer {
  readonly discs: readonly [from: number, to: number];
  readonly lines: readonly [from: number, to: number];
}

export interface Scene {
  readonly regions: Discs;
  /** The most important first; from `mostNodes` on they are not drawn. */
  readonly nodes: Discs;
  readonly lines: Lines;
  readonly layers: readonly Layer[];
  readonly labels: readonly Label[];
}

/** Kinds of region (docs/spec/egmap.md § 3.2). */
const SUBCOMMUNITY = 1;
const AGGREGATE = 2;
const OTHER = 3;
const UNGROUPED = 7;

interface Region extends Disc {
  readonly tile: Tile;
  readonly row: number;
  readonly id: number;
  readonly nodes: bigint;
  readonly kind: number;
  readonly depth: number;
  readonly zmin: number;
}

/** What is seen in a region: from which zoom anything, from which its nodes, and which these are. */
interface Contents {
  any: number;
  nodes: number;
  holdsNodes: boolean;
  /** Whether a node in it has an edge. */
  hasEdges: boolean;
}

/** @param mostNodes how many nodes are drawn at most: the first by zoom, degree and id. */
export function sceneOf(tiles: readonly Tile[], map: MapFigures, lines: readonly Line[], mostNodes: number): Scene {
  // An entity has one record in every tile that holds it.
  const byZoom = tiles.toSorted((a, b) => a.z - b.z);
  const regions = joinRegions(byZoom);
  // Only discs that are nested say by their places what is in what (§ 3.5).
  const { layout } = map.metadata.source;
  const tree = "kind" in layout && layout.kind === "nested-discs" ? new Tree(regions) : null;
  const parents = tree?.parent ?? regions.map(() => -1);
  const nodes = joinNodes(byZoom);
  const rowOf = new Map(regions.map(({ id }, i) => [id, i]));
  const homes = nodes.map(({ tile: { nodes }, row }) => {
    const [region, x, y] = [nodes.region[row]!, nodes.x[row]!, nodes.y[row]!];
    // A region that covers every tile here is in none of them.
    return rowOf.get(region) ?? tree?.around(x, y) ?? -1;
  });
  const contents = contentsOf(regions, parents, nodes, homes);
  const isGrey: boolean[] = [];
  for (const [i, { kind }] of regions.entries()) {
    isGrey.push([AGGREGATE, OTHER, UNGROUPED].includes(kind) || isGrey[parents[i]!] === true);
  }

  const discs = emptyDiscs(regions.length);
  const labels: Label[] = [];
  const said = linesOf(tiles);
  for (const [i, region] of regions.entries()) {
    const { tile, row, id, x, y, r, kind, depth, zmin } = region;
    const { any, nodes, holdsNodes, hasEdges } = contents[i]!;
    const isAll = region.nodes === BigInt(map.nodes);
    // A ring around one node, or around everything, says nothing once that is there.
    const isBare = region.nodes === 1n || isAll;
    const gone = isAll ? any : isBare || kind === SUBCOMMUNITY ? nodes : NEVER;
    const isHatched = kind === AGGREGATE || kind === OTHER || kind === UNGROUPED;
    const outline = isHatched ? OUTLINE.thin : depth === 1 ? OUTLINE.top : holdsNodes ? OUTLINE.leaf : OUTLINE.below;
    // Nodes without an edge stay on their hatched area; anything else opens.
    const open = isHatched && holdsNodes && !hasEdges ? NEVER : any;
    discs.id[i] = id;
    discs.place.set([x, y, r], 3 * i);
    discs.zooms.set([zmin, open, gone], 4 * i);
    discs.look.set([
      isGrey[i] ? GREY : tile.regions.colour[row]!,
      (kind === SUBCOMMUNITY ? DASHED : 0) | (isHatched ? HATCHED : 0), depth, outline,
    ], 4 * i);
    const lines = said.get(id);
    if (lines === undefined) continue;
    labels.push({
      kind: "region", id, x, y, r, lines, count: written(region.nodes), top: quarters(tile.regions.zTop[row]!),
      // The name of a subdivision without its outline would stand among its nodes and say nothing.
      off: Math.min(tooLarge(r, map.metadata.zoom.label_off_px), quarters(gone)), hatched: isHatched ? open : 0,
    });
  }

  const order = nodes.map((_, i) => i).sort((a, b) => {
    const [{ tile: s, row: i }, { tile: t, row: j }] = [nodes[a]!, nodes[b]!];
    const [d, e] = [s.nodes.degree[i]!, t.nodes.degree[j]!];
    return s.nodes.zmin[i]! - t.nodes.zmin[j]! || (d > e ? -1 : d < e ? 1 : s.nodes.id[i]! - t.nodes.id[j]!);
  });
  const dots = emptyDiscs(nodes.length);
  for (const [at, i] of order.entries()) {
    const { tile, row } = nodes[i]!;
    const from = tile.nodes;
    const [id, x, y, r, zmin, on] = [from.id[row]!, from.x[row]!, from.y[row]!, from.r[row]!, from.zmin[row]!, quarters(from.zOn[row]!)];
    const home = homes[i]!;
    dots.id[at] = id;
    dots.place.set([x, y, r], 3 * at);
    dots.zooms.set([zmin, NEVER, NEVER], 4 * at);
    dots.look.set([isGrey[home] ? GREY : from.colour[row]!, 0, regions[home]?.depth ?? 1, 0], 4 * at);
    if (at < mostNodes && on !== NEVER) {
      labels.push({
        kind: "node", id, x, y, r, lines: [{ text: short(tile.strings[from.name[row]!]!), on }], count: null,
        top: NEVER, off: NEVER, hatched: 0,
      });
    }
  }
  const drawn = { ...dots, count: Math.min(dots.count, mostNodes) };
  return { regions: discs, nodes: drawn, lines: linesFor(lines), layers: layersOf(discs, lines), labels };
}

/** A name of at most 24 characters (docs/spec/egmap.md § 3.4). */
export function short(name: string): string {
  const letters = [...name];
  if (letters.length <= 24) return name;
  if (letters.includes(" ")) return `${letters.slice(0, 23).join("").replace(/ +$/, "")}…`;
  return `${letters.slice(0, 6).join("")}…${letters.slice(-4).join("")}`;
}

const emptyDiscs = (count: number): Discs => ({
  count, id: new Uint32Array(count), place: new Float32Array(3 * count), zooms: new Uint8Array(4 * count),
  look: new Uint8Array(4 * count),
});

/** Each region once, from the deepest tile that has it, by depth and then by id. */
function joinRegions(byZoom: readonly Tile[]): Region[] {
  const found = new Map<number, Region>();
  for (const tile of byZoom) {
    const { id, x, y, r, nodes, kind, depth, zmin } = tile.regions;
    for (let row = 0; row < id.length; row++) {
      found.set(id[row]!, {
        tile, row, id: id[row]!, x: x[row]!, y: y[row]!, r: r[row]!, nodes: nodes[row]!, kind: kind[row]!,
        depth: depth[row]!, zmin: zmin[row]!,
      });
    }
  }
  return [...found.values()].sort((a, b) => a.depth - b.depth || a.id - b.id);
}

function joinNodes(tiles: readonly Tile[]): { tile: Tile; row: number }[] {
  const found = new Map<number, { tile: Tile; row: number }>();
  for (const tile of tiles) for (const [row, id] of tile.nodes.id.entries()) found.set(id, { tile, row });
  return [...found.values()];
}

function contentsOf(
  regions: readonly Region[], parents: readonly number[], nodes: readonly { tile: Tile; row: number }[],
  homes: readonly number[],
): Contents[] {
  const all = regions.map((): Contents => ({ any: NEVER, nodes: NEVER, holdsNodes: false, hasEdges: false }));
  for (const [i, { tile, row }] of nodes.entries()) {
    const zmin = tile.nodes.zmin[row]!;
    const home = all[homes[i]!];
    if (home !== undefined) home.holdsNodes = true;
    for (let at = homes[i]!; at >= 0; at = parents[at]!) {
      const it = all[at]!;
      it.any = Math.min(it.any, zmin);
      it.nodes = Math.min(it.nodes, zmin);
      it.hasEdges ||= tile.nodes.degree[row]! > 0n;
    }
  }
  for (const [i, { zmin }] of regions.entries()) {
    const parent = all[parents[i]!];
    if (parent !== undefined) parent.any = Math.min(parent.any, zmin);
  }
  return all;
}

/** The lines of each region that has a label, from the tile that has most of them: they grow
 * with the zoom, and from the one at which the label is gone a tile has none. */
function linesOf(tiles: readonly Tile[]): Map<number, LabelLine[]> {
  const all = new Map<number, LabelLine[]>();
  for (const { regions, lines, strings } of tiles) {
    const here = new Map<number, LabelLine[]>();
    for (const [i, row] of lines.region.entries()) {
      const id = regions.id[row]!;
      if (!here.has(id)) here.set(id, []);
      here.get(id)!.push({ text: strings[lines.text[i]!]!, on: quarters(lines.zOn[i]!) });
    }
    for (const [id, said] of here) if (said.length > (all.get(id)?.length ?? 0)) all.set(id, said);
  }
  return all;
}

function linesFor(list: readonly Line[]): Lines {
  const disc = ({ x, y, r }: End): number[] => [x, y, r];
  return {
    list,
    ends: new Float32Array(list.flatMap(({ ends: [a, b] }) => [...disc(a), ...disc(b)])),
    form: new Float32Array(list.flatMap(({ bow, width, ink }) => [bow, width, ink])),
    zooms: new Float32Array(list.flatMap(({ first, last }) => [first, last])),
    isNode: new Uint8Array(list.flatMap(({ ends }) => ends.map(({ kind }) => Number(kind === "node")))),
  };
}

/** Discs of a depth, then the lines above them; depths without a line go together. */
function layersOf({ count, look }: Discs, lines: readonly Line[]): Layer[] {
  const layers: Layer[] = [];
  let disc = 0;
  for (let line = 0; line < lines.length;) {
    const { depth } = lines[line]!;
    const [fromDisc, fromLine] = [disc, line];
    while (disc < count && (depth === ABOVE || look[4 * disc + 2]! <= depth)) disc++;
    while (line < lines.length && lines[line]!.depth === depth) line++;
    layers.push({ discs: [fromDisc, disc], lines: [fromLine, line] });
  }
  if (disc < count) layers.push({ discs: [disc, count], lines: [lines.length, lines.length] });
  return layers;
}
