// SPDX-License-Identifier: Apache-2.0 OR MIT
// The entities of a fixture, from the tiles that tools/egmap.py reads.

import { expected } from "../unit/expected.ts";

export interface Disc { id: number; x: number; y: number; r: number; zmin: number }
export interface Region extends Disc { nodes: number; kind: number; depth: number; label: string[]; labelOn: number; labelTop: number; parent: number }
export interface Node extends Disc { region: number; on: number }
export interface Said { regions: Map<number, Region>; nodes: Map<number, Node>; zooms: Set<number>; count: number }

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
        const [id, , , , count, kind, , depth, zmin, labelTop] = all.map(Number) as [number, number, number, number, number, number, number, number, number, number];
        // The label goes from the deeper tiles, once its region is large.
        const lines = tile.lines.filter(([of]) => Number(of) === row).map(([, text, on]) => `${tile.strings[Number(text)]} ${on}`);
        const old = regions.get(id)?.label ?? [];
        const label = lines.length > old.length ? lines : old;
        regions.set(id, {
          id, x: f32(all[1]!), y: f32(all[2]!), r: f32(all[3]!), zmin, nodes: count, kind, depth,
          label, labelTop, labelOn: Number(label[0]?.split(" ").at(-1) ?? 255),
          parent: Number(arrays["regions.parent"]![id]!),
        });
      }
      for (const all of tile.nodes) {
        nodes.set(Number(all[0]), {
          id: Number(all[0]), region: Number(all[1]), x: f32(all[2]!), y: f32(all[3]!), r: f32(all[4]!), zmin: Number(all[8]), on: Number(all[9]),
        });
      }
    }
    return { regions, nodes, zooms: new Set(tiles.map(({ z }) => Number(z))), count: Number(info.nodes) };
  }
  throw new Error(`no dump of ${name}`);
}
