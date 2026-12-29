// SPDX-License-Identifier: Apache-2.0 OR MIT
// The entities of a fixture, from the tiles that tools/egmap.py reads.

import { dumpOf } from "../unit/expected.ts";

export interface Disc { id: number; x: number; y: number; r: number; zmin: number }
export interface Region extends Disc {
  nodes: number; kind: number; depth: number; parent: number;
  /** The zoom from which it has no outline. */
  end: number;
  /** The name on its label, and how many small regions it stands for. */
  name: string; merged: number;
  /** Quarters of a zoom, 255 for never: from which its label is there, has its long form, is at the top, is on the outline, and is gone. */
  on: number; full: number; top: number; edge: number; off: number;
}
/** The quarters of a zoom from which it has its name, on a box over the disc, and from which this is below it. */
export interface Node extends Disc { region: number; on: number; below: number }
export interface Said { regions: Map<number, Region>; nodes: Map<number, Node>; zooms: Set<number> }

const f32 = (bits: bigint): number => new Float32Array(new Uint32Array([Number(bits)]).buffer)[0]!;

/** The entities of a map, from the dump: each has one record in every tile. */
export async function said(name: string): Promise<Said> {
  type Tile = { z: bigint; regions: bigint[][]; nodes: bigint[][]; strings: string[] };
  const { info, tiles, arrays } = (await dumpOf(name)) as unknown as { info: { nodes: bigint }; tiles: Tile[]; arrays: { [name: string]: bigint[] } };
  const [regions, nodes] = [new Map<number, Region>(), new Map<number, Node>()];
  for (const tile of tiles.toSorted((a, b) => Number(a.z - b.z))) {
    for (const all of tile.regions) {
      const [id, , , , name, merged, nodes, kind, , depth, zmin, , on, full, top, edge, off] = all.map(Number) as number[] & { length: 17 };
      regions.set(id!, {
        id: id!, x: f32(all[1]!), y: f32(all[2]!), r: f32(all[3]!), name: tile.strings[name!]!, merged: merged!, nodes: nodes!, kind: kind!,
        depth: depth!, zmin: zmin!, on: on!, full: full!, top: top!, edge: edge!, off: off!,
        parent: Number(arrays["regions.parent"]![id!]!), end: Infinity,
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
/** Where the label of a region is at a quarter of a zoom, and what it says (docs/spec/egmap.md § 3.4); null where it has none. */
export function labelAt({ name, merged, nodes, on, full, top, edge, off }: Region, q: number): { stand: string; says: string[] } | null {
  if (on > q || off <= q) return null;
  const stand = edge <= q ? "outline" : top <= q ? "top" : "middle";
  if (merged === 0 && name === "") return { stand, says: [many(nodes, "node")] };
  const isLong = full <= q && edge > q;
  if (merged > 0 && !isLong && stand !== "outline") return { stand, says: many(merged, "group").split(" ") };
  const of = merged > 0 ? many(merged, isLong ? "small group" : "group") : name;
  return { stand, says: [of, isLong ? many(nodes, "node") : nodes.toLocaleString("en-US")] };
}
