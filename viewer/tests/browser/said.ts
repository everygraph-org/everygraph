// SPDX-License-Identifier: Apache-2.0 OR MIT
// The entities of a fixture, from the tiles that tools/egmap.py reads.

import { expected } from "../unit/expected.ts";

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
/** `on` is the quarter of a zoom from which it has its name. */
export interface Node extends Disc { region: number; on: number }
export interface Said { regions: Map<number, Region>; nodes: Map<number, Node>; zooms: Set<number> }

const f32 = (bits: bigint): number => new Float32Array(new Uint32Array([Number(bits)]).buffer)[0]!;

/** The entities of a map, from the dump: a disc has one record, and a label all lines of its deepest tile. */
export async function said(name: string): Promise<Said> {
  for await (const line of expected()) {
    if (!("map" in line) || line.map !== `${name}.egmap` || !("dump" in line) || line.dump === undefined) continue;
    type Tile = { z: bigint; regions: bigint[][]; nodes: bigint[][]; lines: bigint[][]; strings: string[] };
    const { info, tiles, arrays } = line.dump as unknown as { info: { nodes: bigint }; tiles: Tile[]; arrays: { [name: string]: bigint[] } };
    const [regions, nodes] = [new Map<number, Region>(), new Map<number, Node>()];
    for (const tile of tiles.toSorted((a, b) => Number(a.z - b.z))) {
      for (const [row, all] of tile.regions.entries()) {
        const [id, , , , count, kind, , depth, zmin, , labelTop] = all.map(Number) as [number, number, number, number, number, number, number, number, number, number, number];
        // The label goes from the deeper tiles, once it has ended.
        const here = tile.lines.filter(([of]) => Number(of) === row).map(([, text, on]) => ({ text: tile.strings[Number(text)]!, on: Number(on) }));
        const old = regions.get(id)?.lines ?? [];
        regions.set(id, {
          id, x: f32(all[1]!), y: f32(all[2]!), r: f32(all[3]!), zmin, nodes: count, kind, depth, labelTop,
          lines: here.length > old.length ? here : old, parent: Number(arrays["regions.parent"]![id]!), end: Infinity, labelEnd: 0,
        });
      }
      for (const all of tile.nodes) {
        nodes.set(Number(all[0]), {
          id: Number(all[0]), region: Number(all[1]), x: f32(all[2]!), y: f32(all[3]!), r: f32(all[4]!), zmin: Number(all[8]), on: Number(all[9]),
        });
      }
    }
    /** The first zoom at which a node of a region is drawn, from the nodes themselves. */
    const first = new Map<number, number>();
    for (const { region, zmin } of nodes.values()) {
      for (let at = region; at > 0; at = Number(arrays["regions.parent"]![at]!)) first.set(at, Math.min(first.get(at) ?? Infinity, zmin));
    }
    const from = (r: number, px: number): number => Math.max(Math.log2(px / 256 / r), 0);
    for (const region of regions.values()) {
      const { id, r, kind, zmin, nodes } = region;
      const node = first.get(id);
      if (node !== undefined && (nodes === 1 || kind === 1)) region.end = node;
      if (node !== undefined && nodes === Number(info.nodes)) region.end = Math.min(region.end, Math.max(zmin, Math.ceil(from(r, 12))));
      region.labelEnd = Math.min(4 * region.end, Math.ceil(4 * from(r, 330)));
    }
    return { regions, nodes, zooms: new Set(tiles.map(({ z }) => Number(z))) };
  }
  throw new Error(`no dump of ${name}`);
}
