// SPDX-License-Identifier: Apache-2.0 OR MIT
// What is drawn, as lists: a pure function of the tiles that are held. The view is no part of
// it, so a pan or a zoom changes no list; what comes and goes with the zoom has its zooms here,
// and the GPU does the rest.

import { NEVER, type Tile } from "../format/tile.ts";
import { ABOVE, type End, type Line } from "../links/line.ts";
import { size, type Disc, type Entity } from "../view/view.ts";
import { Tree } from "./tree.ts";

/** The figures of a map that its drawing needs. */
export interface MapFigures {
  readonly nodes: number;
  readonly metadata: { readonly zoom: { readonly open_px: number; readonly label_off_px: number } };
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

export interface Label extends Entity, Disc {
  readonly lines: readonly LabelLine[];
  /** The number of nodes of a region, written out. */
  readonly count: string | null;
  /** From this zoom a region's label is at the top of its disc. */
  readonly top: number;
  /** From this zoom it is not there any more. */
  readonly off: number;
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
  // The same entity has one record in every tile, but the lines of its label grow with the zoom.
  const byZoom = tiles.toSorted((a, b) => a.z - b.z);
  const regions = joinRegions(byZoom);
  const tree = new Tree(regions);
  const nodes = joinNodes(byZoom);
  const rowOf = new Map(regions.map(({ id }, i) => [id, i]));
  const homes = nodes.map(({ tile: { nodes }, row }) => {
    const [region, x, y] = [nodes.region[row]!, nodes.x[row]!, nodes.y[row]!];
    // A region that covers every tile here is in none of them.
    return rowOf.get(region) ?? tree.around(x, y);
  });
  const contents = contentsOf(regions, tree, nodes, homes, whole(byZoom), map);
  const isGrey: boolean[] = [];
  for (const [i, { kind }] of regions.entries()) {
    isGrey.push([AGGREGATE, OTHER, UNGROUPED].includes(kind) || isGrey[tree.parent[i]!] === true);
  }

  const discs = emptyDiscs(regions.length);
  const labels: Label[] = [];
  const linesOf = new Map<Tile, LabelLine[][]>();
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
    if (!linesOf.has(tile)) linesOf.set(tile, linesOfRows(tile));
    const said = linesOf.get(tile)![row]!;
    if (said.length === 0) continue;
    labels.push({
      kind: "region", id, x, y, r, lines: said, count: written(region.nodes), top: tile.regions.zTop[row]!,
      off: Math.min(size(r, map.metadata.zoom.label_off_px), isBare ? gone : NEVER),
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
    const [id, x, y, r, zmin, on] = [from.id[row]!, from.x[row]!, from.y[row]!, from.r[row]!, from.zmin[row]!, from.zOn[row]!];
    const home = homes[i]!;
    dots.id[at] = id;
    dots.place.set([x, y, r], 3 * at);
    dots.zooms.set([zmin, NEVER, NEVER], 4 * at);
    dots.look.set([isGrey[home] ? GREY : from.colour[row]!, 0, regions[home]?.depth ?? 1, 0], 4 * at);
    if (at < mostNodes && on !== NEVER) {
      labels.push({
        kind: "node", id, x, y, r, lines: [{ text: short(tile.strings[from.name[row]!]!), on }], count: null,
        top: NEVER, off: NEVER,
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

/** A whole number with a comma before each group of three digits. */
export const written = (n: bigint | number): string => String(n).replace(/\B(?=(?:\d{3})+$)/g, ",");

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

/** The rectangle around the deepest tiles: what is in it is known. */
function whole(byZoom: readonly Tile[]): (disc: Disc) => boolean {
  const z = byZoom.at(-1)?.z ?? 0;
  const deepest = byZoom.filter((tile) => tile.z === z);
  const n = 2 ** z;
  const [x0, x1] = [Math.min(...deepest.map(({ x }) => x)) / n, (Math.max(...deepest.map(({ x }) => x)) + 1) / n];
  const [y0, y1] = [Math.min(...deepest.map(({ y }) => y)) / n, (Math.max(...deepest.map(({ y }) => y)) + 1) / n];
  // Nothing of a map is outside it.
  const isPast = (low: number, high: number, from: number, to: number): boolean =>
    (low < from && from > 0) || (high > to && to < 1);
  return ({ x, y, r }) => !isPast(x - r, x + r, x0, x1) && !isPast(y - r, y + r, y0, y1);
}

function contentsOf(
  regions: readonly Region[], tree: Tree, nodes: readonly { tile: Tile; row: number }[], homes: readonly number[],
  isWhole: (disc: Disc) => boolean, map: MapFigures,
): Contents[] {
  const all = regions.map((): Contents => ({ any: NEVER, nodes: NEVER, holdsNodes: false, hasEdges: false }));
  for (const [i, { tile, row }] of nodes.entries()) {
    const zmin = tile.nodes.zmin[row]!;
    const home = all[homes[i]!];
    if (home !== undefined) home.holdsNodes = true;
    for (let at = homes[i]!; at >= 0; at = tree.parent[at]!) {
      const it = all[at]!;
      it.any = Math.min(it.any, zmin);
      it.nodes = Math.min(it.nodes, zmin);
      it.hasEdges ||= tile.nodes.degree[row]! > 0n;
    }
  }
  for (const [i, { zmin }] of regions.entries()) {
    const parent = all[tree.parent[i]!];
    if (parent !== undefined) parent.any = Math.min(parent.any, zmin);
  }
  // Of a region that goes on outside, what it holds may be there: it is then as large as an open one.
  for (const [i, region] of regions.entries()) {
    if (isWhole(region)) continue;
    const it = all[i]!;
    const open = Math.max(region.zmin, size(region.r, map.metadata.zoom.open_px));
    if (it.any === NEVER) it.any = open;
    if (it.nodes === NEVER) it.nodes = open;
  }
  return all;
}

/** The lines of the labels of a tile, for each row of its regions. */
function linesOfRows({ regions, lines, strings }: Tile): LabelLine[][] {
  const all = Array.from(regions.id, (): LabelLine[] => []);
  for (const [i, row] of lines.region.entries()) all[row]!.push({ text: strings[lines.text[i]!]!, on: lines.zOn[i]! });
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
