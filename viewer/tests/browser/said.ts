// SPDX-License-Identifier: Apache-2.0 OR MIT
// The entities of a fixture, from the tiles that tools/egmap.py reads.

import { dumpOf } from "../unit/expected.ts";

export interface Disc { id: number; x: number; y: number; r: number; zmin: number }
export interface Line { text: string; on: number }
export interface Region extends Disc {
  nodes: number; kind: number; depth: number; parent: number;
  /** The zoom from which it has no outline. */
  end: number;
  lines: Line[];
  /** Quarters of a zoom: from which its label is at the top, and from which it has none. */
  labelTop: number; labelEnd: number;
}
/** The quarters of a zoom from which it has its name, on a box over the disc, and from which this is below it. */
export interface Node extends Disc { region: number; on: number; below: number }
export interface Said { regions: Map<number, Region>; nodes: Map<number, Node>; zooms: Set<number> }

const f32 = (bits: bigint): number => new Float32Array(new Uint32Array([Number(bits)]).buffer)[0]!;

/** The entities of a map, from the dump: a disc has one record, and a label all lines of its deepest tile. */
export async function said(name: string): Promise<Said> {
  type Tile = { z: bigint; regions: bigint[][]; nodes: bigint[][]; lines: bigint[][]; strings: string[] };
  const { info, tiles, arrays } = (await dumpOf(name)) as unknown as { info: { nodes: bigint }; tiles: Tile[]; arrays: { [name: string]: bigint[] } };
  const [regions, nodes] = [new Map<number, Region>(), new Map<number, Node>()];
  for (const tile of tiles.toSorted((a, b) => Number(a.z - b.z))) {
    for (const [row, all] of tile.regions.entries()) {
      const [id, , , , count, kind, , depth, zmin, , labelTop, labelEnd] = all.map(Number) as [number, number, number, number, number, number, number, number, number, number, number, number];
      // The label goes from the deeper tiles, once it has ended.
      const here = tile.lines.filter(([of]) => Number(of) === row).map(([, text, on]) => ({ text: tile.strings[Number(text)]!, on: Number(on) }));
      const old = regions.get(id)?.lines ?? [];
      regions.set(id, {
        id, x: f32(all[1]!), y: f32(all[2]!), r: f32(all[3]!), zmin, nodes: count, kind, depth, labelTop, labelEnd,
        lines: here.length > old.length ? here : old, parent: Number(arrays["regions.parent"]![id]!), end: Infinity,
      });
    }
    for (const all of tile.nodes) {
      nodes.set(Number(all[0]), {
        id: Number(all[0]), region: Number(all[1]), x: f32(all[2]!), y: f32(all[3]!), r: f32(all[4]!), zmin: Number(all[8]),
        on: Number(all[9]) === 255 ? Infinity : Number(all[9]), below: Number(all[10]),
      });
    }
  }
  /** The first zoom at which a node of a region is drawn, from the nodes themselves. */
  const first = new Map<number, number>();
  for (const { region, zmin } of nodes.values()) {
    for (let at = region; at > 0; at = Number(arrays["regions.parent"]![at]!)) first.set(at, Math.min(first.get(at) ?? Infinity, zmin));
  }
  for (const region of regions.values()) {
    const { id, kind, nodes } = region;
    if (nodes === 1 || nodes === Number(info.nodes) || kind === 1) region.end = first.get(id) ?? Infinity;
  }
  return { regions, nodes, zooms: new Set(tiles.map(({ z }) => Number(z))) };
}

const many = (n: number, one: string): string => `${n.toLocaleString("en-US")} ${one}${n === 1 ? "" : "s"}`;
/** What the label of a region may say, the first that has room, from its first line in the file. No node of a fixture has a key as its name. */
export function saysOf(line: string, nodes: number): string[][] {
  const [count, n] = [nodes.toLocaleString("en-US"), Number(line.slice(1))];
  const counts = [many(nodes, "node"), count];
  const names = /^\+\d+$/.test(line) ? [[many(n, "small group")], [many(n, "group")], []] : /^#\d+$/.test(line) ? [[]] : [[line]];
  return names.flatMap((name) => counts.map((count) => [...name, count]));
}
