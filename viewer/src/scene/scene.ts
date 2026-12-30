// SPDX-License-Identifier: Apache-2.0 OR MIT
// What is drawn, as lists: a pure function of the tiles that are held. The view is no part of
// it, so a pan or a zoom changes no list; what comes and goes with the zoom has its zooms here,
// and the GPU does the rest.

import { NEVER, type Regions, type Tile } from "../format/tile.ts";
import type { Painted } from "../links/colour.ts";
import { ABOVE, type Drawn, type End, type Line, type Mark } from "../links/line.ts";
import type { Disc, Entity } from "../view/view.ts";
import { GROUPS, NODES, short, SMALL, written } from "../words.ts";

/** The figures of a map that its drawing needs. */
export interface MapFigures {
  readonly nodes: number;
}

/** The parent of a region, which has a lower id, or 0 for none; undefined while it is not known. */
export type ParentOf = (id: number) => number | undefined;

/** The colour of what has no value, which is hollow. */
export { NO_VALUE } from "../links/values.ts";

/** Looks of a region's disc. */
export const DASHED = 1;
export const HATCHED = 2;
/** The marks at the ends of a line. */
export const MARKS: Readonly<Record<Mark, number>> = { none: 0, dot: 1, head: 2 };
/** More than every mark: a line that is a dash. */
export const DASH = 4;
/** The width of an outline: 2 px, 1.5 px, 1 px once its nodes are there, 1 px. */
export const OUTLINE = { top: 0, below: 1, leaf: 2, thin: 3 } as const;

/** One array for each channel, in the order in which they are drawn. */
export interface Discs {
  readonly count: number;
  readonly id: Uint32Array<ArrayBuffer>;
  /** `x`, `y`, `r`. */
  readonly place: Float32Array<ArrayBuffer>;
  /** The first zoom, the one from which its contents are there, the one from which it is not. */
  readonly zooms: Float32Array<ArrayBuffer>;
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
  /** Whether each end is drawn as a node, whose disc has a largest size on the screen; the mark of each, with `DASH` on the first. */
  readonly look: Uint8Array<ArrayBuffer>;
}

/** Rings over the discs: beside a node with a kept loop, around what is under the pointer, two around what is selected, and where a line lit with it ends at a region without an outline. */
export interface Rings {
  readonly count: number;
  /** `x`, `y`, `r`. */
  readonly place: Float32Array<ArrayBuffer>;
  /** Whether it is drawn as a node, whether it is dashed, from which zoom it is there, and for one of the two around the selection how many pixels it is outside; 0 for the others, and −1 for a loop. */
  readonly form: Float32Array<ArrayBuffer>;
}

/** Where a label stands: over the middle of its disc, inside it at the top, on its highest point, or below it. */
export type Stand = "middle" | "top" | "outline" | "below";

/** What a label is from a quarter of a zoom on, up to the next one. */
export interface Look {
  readonly from: number;
  readonly stand: Stand;
  readonly name: string;
  /** The number of nodes of a region: below the name, or beside it on the outline. */
  readonly count: string | null;
}

export interface Label extends Entity, Disc {
  /** In the order of their quarters, one at least. */
  readonly looks: readonly Look[];
  /** From this quarter on it is not there. */
  readonly off: number;
  /** Whether it has a name, and not only how many nodes or groups it stands for. */
  readonly hasName: boolean;
}

/** One draw call for each kind of thing: the discs of a depth, then the lines above them. */
export interface Layer {
  readonly discs: readonly [from: number, to: number];
  readonly lines: readonly [from: number, to: number];
}

export interface Scene {
  readonly regions: Discs;
  /** The most important first: by zoom, degree and id. */
  readonly nodes: Discs;
  readonly lines: Lines;
  /** Beside their nodes, from their zooms on. */
  readonly loops: Drawn["loops"];
  readonly layers: readonly Layer[];
  readonly labels: readonly Label[];
}

/** Kinds of region (docs/spec/egmap.md § 3.2). */
const SUBCOMMUNITY = 1;
const AGGREGATE = 2;
const OTHER = 3;
const UNGROUPED = 7;

/** The colours of the entities of a tile, or undefined while they are not known. */
export type Paint = (tile: Tile) => Painted | undefined;
const ownColours: Paint = (tile) => ({ regions: tile.regions.colour, nodes: tile.nodes.colour });
/** In the place of a colour that is not known. */
const UNKNOWN = 9;

interface Placed extends Disc {
  readonly tile: Tile;
  readonly row: number;
  readonly id: number;
  readonly nodes: bigint;
  readonly kind: number;
  readonly depth: number;
  readonly zmin: number;
}

/** What is seen in a region: from which zoom, and which nodes these are. */
interface Contents {
  from: number;
  holdsNodes: boolean;
  /** Whether a node in it, at any depth, has an edge. */
  hasEdges: boolean;
}

export function sceneOf(
  tiles: readonly Tile[], map: MapFigures, parentOf: ParentOf, { lines, bandsEnd, loops }: Drawn, inkOf?: InkOf,
  paint: Paint = ownColours, before: Pick<Scene, "regions" | "nodes"> | null = null,
): Scene {
  const painted = new Map(tiles.map((tile) => [tile, paint(tile)]));
  // Until those of a new tile come, a thing keeps the colour that it had.
  const isWhole = [...painted.values()].every((all) => all !== undefined);
  const [regionsBefore, nodesBefore] = [before?.regions, before?.nodes].map((discs) =>
    new Map(isWhole || discs === undefined ? [] : Array.from(discs.id, (id, i) => [id, discs.look[4 * i]!] as const))) as [Map<number, number>, Map<number, number>];

  // An entity has one record in every tile that holds it.
  const byZoom = tiles.toSorted((a, b) => a.z - b.z);
  const regions = joinRegions(byZoom);
  const nodes = joinNodes(byZoom);
  const innermost = innermostOf(regions.map(({ id }) => id), parentOf);
  const homes = nodes.map(({ tile, row }) => innermost(tile.nodes.region[row]!));
  const contents = contentsOf(regions, regions.map(({ id }) => innermost(parentOf(id) ?? 0)), nodes, homes);

  const discs = emptyDiscs(regions.length);
  const labels: Label[] = [];
  for (const [i, region] of regions.entries()) {
    const { tile, row, id, x, y, r, kind, depth, zmin } = region;
    const { from, holdsNodes, hasEdges } = contents[i]!;
    const isHatched = kind === AGGREGATE || kind === OTHER || kind === UNGROUPED;
    const outline = isHatched ? OUTLINE.thin : depth === 1 ? OUTLINE.top : holdsNodes ? OUTLINE.leaf : OUTLINE.below;
    // Nodes without an edge stay on their hatched area; anything else opens.
    const open = isHatched && holdsNodes && !hasEdges ? NEVER : from;
    discs.id[i] = id;
    discs.place.set([x, y, r], 3 * i);
    discs.zooms.set([zmin, open, endOf(region, map, bandsEnd.get(id) ?? 0)], 4 * i);
    discs.look.set([
      painted.get(tile)?.regions[row] ?? regionsBefore.get(id) ?? UNKNOWN,
      (kind === SUBCOMMUNITY ? DASHED : 0) | (isHatched ? HATCHED : 0), depth, outline,
    ], 4 * i);
    if (tile.regions.zOn[row] === NEVER) continue;
    const name = tile.strings[tile.regions.name[row]!]!;
    labels.push({ kind: "region", id, x, y, r, looks: looksOf(tile.regions, row, name), off: tile.regions.zOff[row]!, hasName: name !== "" && tile.regions.merged[row] === 0 });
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
    dots.look.set([painted.get(tile)?.nodes[row] ?? nodesBefore.get(id) ?? UNKNOWN, 0, regions[home]?.depth ?? 1, 0], 4 * at);
    if (on !== NEVER) {
      const [name, below] = [short(tile.strings[from.name[row]!]!), from.zBelow[row]!];
      const looks: Look[] = [{ from: on, stand: below <= on ? "below" : "middle", name, count: null }];
      if (below > on && below !== NEVER) looks.push({ from: below, stand: "below", name, count: null });
      labels.push({ kind: "node", id, x, y, r, looks, off: NEVER, hasName: true });
    }
  }
  return { regions: discs, nodes: dots, lines: linesFor(lines, inkOf), loops, layers: layersOf(discs, lines), labels };
}

/**
 * The zoom from which a region has no outline, or `NEVER` (docs/spec/egmap.md § 3.4).
 * It is never before the first node, which then says what is there; nor before `bandsEnd`,
 * where a line would end at nothing. One node is there itself.
 */
function endOf({ tile, row, nodes, kind }: Placed, map: MapFigures, bandsEnd: number): number {
  const from = tile.regions.zNodes[row]!;
  if (nodes === 1n || nodes === BigInt(map.nodes)) return from;
  return kind === SUBCOMMUNITY ? Math.max(from, bandsEnd) : NEVER;
}

const emptyDiscs = (count: number): Discs => ({
  count, id: new Uint32Array(count), place: new Float32Array(3 * count), zooms: new Float32Array(4 * count),
  look: new Uint8Array(4 * count),
});

/** Each region once, from the deepest tile that has it, by id: so by depth too, and after what is around it (§ 3.2). */
function joinRegions(byZoom: readonly Tile[]): Placed[] {
  const found = new Map<number, Placed>();
  for (const tile of byZoom) {
    const { id, x, y, r, nodes, kind, depth, zmin } = tile.regions;
    for (let row = 0; row < id.length; row++) {
      found.set(id[row]!, {
        tile, row, id: id[row]!, x: x[row]!, y: y[row]!, r: r[row]!, nodes: nodes[row]!, kind: kind[row]!,
        depth: depth[row]!, zmin: zmin[row]!,
      });
    }
  }
  return [...found.values()].sort((a, b) => a.id - b.id);
}

/**
 * Says of the id of a region its place in the list, or that of the nearest region around it
 * which is there, or −1: a tile lacks those that are never drawn, and most that cover it (§ 3.5).
 */
function innermostOf(ids: readonly number[], parentOf: ParentOf): (id: number) => number {
  const places = new Map([[0, -1], ...ids.map((id, i) => [id, i] as const)]);
  return (id) => {
    const passed: number[] = [];
    let place = places.get(id);
    for (; place === undefined; place = places.get(id)) {
      passed.push(id);
      id = parentOf(id) ?? 0;
    }
    // No way is gone twice.
    for (const one of passed) places.set(one, place);
    return place;
  };
}

function joinNodes(tiles: readonly Tile[]): { tile: Tile; row: number }[] {
  const found = new Map<number, { tile: Tile; row: number }>();
  for (const tile of tiles) for (const [row, id] of tile.nodes.id.entries()) found.set(id, { tile, row });
  return [...found.values()];
}

function contentsOf(
  regions: readonly Placed[], parents: readonly number[], nodes: readonly { tile: Tile; row: number }[],
  homes: readonly number[],
): Contents[] {
  const all = regions.map(({ tile, row }): Contents => ({ from: tile.regions.zNodes[row]!, holdsNodes: false, hasEdges: false }));
  for (const [i, { tile, row }] of nodes.entries()) {
    const home = all[homes[i]!];
    if (home === undefined) continue;
    home.holdsNodes = true;
    home.hasEdges ||= tile.nodes.degree[row]! > 0n;
  }
  // From the last, so that each has all of its own before it is part of the one around it.
  for (let i = regions.length - 1; i >= 0; i--) {
    const parent = all[parents[i]!];
    if (parent === undefined) continue;
    parent.from = Math.min(parent.from, regions[i]!.zmin);
    parent.hasEdges ||= all[i]!.hasEdges;
  }
  return all;
}

/** The looks of the label of a region, in the words of docs/spec/egmap.md § 3.4. */
function looksOf(regions: Regions, row: number, name: string): Look[] {
  const [merged, all] = [regions.merged[row]!, regions.nodes[row]!];
  const [full, top, edge] = [regions.zFull[row]!, regions.zTop[row]!, regions.zEdge[row]!];
  const quarters = [regions.zOn[row]!, full, top, edge].filter((quarter) => quarter !== NEVER);
  return [...new Set(quarters)].sort((a, b) => a - b).map((from) => {
    const stand = edge <= from ? "outline" : top <= from ? "top" : "middle";
    if (merged === 0 && name === "") return { from, stand, name: NODES(all), count: null };
    const isLong = full <= from && stand !== "outline";
    if (merged > 0 && !isLong && stand !== "outline") {
      const [number, word] = GROUPS(merged).split(" ") as [string, string];
      return { from, stand, name: number, count: word };
    }
    return { from, stand, name: merged === 0 ? name : isLong ? SMALL(merged) : GROUPS(merged), count: isLong ? NODES(all) : written(all) };
  });
}

/** The ink that a line has here, by the one that it says. */
export type InkOf = (ink: number) => number;

/**
 * Those of the zoom, or with `isLit` those of what is under the pointer or selected. At rest a line
 * has something at its ends only between two nodes: with a hundred bands the ends are all one sees.
 */
export function linesFor(list: readonly Line[], inkOf: InkOf = (ink) => ink, isLit = false): Lines {
  const disc = ({ x, y, r }: End): number[] => [x, y, r];
  return {
    list,
    ends: new Float32Array(list.flatMap(({ ends: [a, b] }) => [...disc(a), ...disc(b)])),
    form: new Float32Array(list.flatMap(({ bow, width, ink }) => [bow, width, inkOf(ink)])),
    zooms: new Float32Array(list.flatMap(({ first, last }) => [first, last])),
    look: new Uint8Array(list.flatMap(({ ends, marks, isDash }) => {
      const [a, b] = isLit || ends.every(({ isNode }) => isNode) ? marks : (["none", "none"] as const);
      return [...ends.map(({ isNode }) => Number(isNode)), MARKS[a] + (isDash ? DASH : 0), MARKS[b]];
    })),
  };
}

/** From the edge of what is selected to the middle of each ring. */
const SELECTED_PX = [3, 7] as const;

/** What has a ring, also when no tile has it. */
export type Ringed = Entity & Disc & { readonly isNode: boolean; readonly isDashed: boolean };

export function ringsFor({ regions, loops }: Scene, pointer: Ringed | null, lit: readonly Line[], selected: readonly Ringed[]): Rings {
  const [place, form]: [number[], number[]] = [[], []];
  for (const { node: { x, y, r }, first } of loops) {
    place.push(x, y, r);
    form.push(1, 0, first, -1);
  }
  const isDashed = (i: number): number => regions.look[4 * i + 1]! & DASHED;
  if (pointer !== null && !selected.some(({ kind, id }) => kind === pointer.kind && id === pointer.id)) {
    const at = pointer.kind === "node" ? -1 : regions.id.indexOf(pointer.id);
    place.push(pointer.x, pointer.y, pointer.r);
    form.push(Number(pointer.isNode), at < 0 ? 0 : isDashed(at), 0, 0);
  }
  for (const { x, y, r, isNode, isDashed } of selected) {
    for (const aside of SELECTED_PX) {
      place.push(x, y, r);
      form.push(Number(isNode), Number(isDashed), 0, aside);
    }
  }
  const ends = new Set(lit.flatMap((line) => line.ends.filter(({ isNode }) => !isNode).map(({ id }) => id)));
  for (const [i, id] of regions.id.entries()) {
    const gone = regions.zooms[4 * i + 2]!;
    if (gone < NEVER && ends.has(id) && !(pointer?.kind === "region" && pointer.id === id)) {
      place.push(...regions.place.subarray(3 * i, 3 * i + 3));
      form.push(0, isDashed(i), gone, 0);
    }
  }
  return { count: form.length / 4, place: new Float32Array(place), form: new Float32Array(form) };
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
