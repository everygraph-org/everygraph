// SPDX-License-Identifier: Apache-2.0 OR MIT
// What a request asks for, by the root directory and the section table of the file.

import { gunzipSync } from "node:zlib";
import { readSectionTable } from "../../src/format/arrays.ts";
import type { Span } from "../../src/format/bytes.ts";
import { readDirectory, readHeader, tileId } from "../../src/format/directory.ts";
import { tilesOf } from "../../src/load/loader.ts";
import type { Camera, Size } from "../../src/view/view.ts";
import { mapBytes } from "../server.ts";

export interface TilesOfFile {
  readonly maxZoom: number;
  /** The names `z/x/y` of the tiles that a range of the file has a part of. */
  within(range: { readonly from: number; readonly to: number }): string[];
  /** Of each place of a view, the tiles that say what is there, the nearest first. */
  under(camera: Camera, size: Size): string[][];
  array(name: string): Span;
}

export function tilesOfFile(name: string): TilesOfFile {
  const file = mapBytes(`${name}.egmap`);
  const { root, tiles, maxZoom, leaves } = readHeader(file.subarray(0, 16384), file.length);
  if (leaves.length > 0) throw new Error(`${name} has leaf directories`);
  const { ids, offsets, lengths } = readDirectory(gunzipSync(file.subarray(root.offset, root.offset + root.length)), "root");
  const names = new Map<number, string>();
  for (let z = 0; z <= maxZoom; z++) {
    for (let i = 0; i < 4 ** z; i++) names.set(tileId(z, i % 2 ** z, Math.floor(i / 2 ** z)), `${z}/${i % 2 ** z}/${Math.floor(i / 2 ** z)}`);
  }
  const all = [...ids].map((id, i) => ({ name: names.get(Number(id))!, from: tiles.offset + offsets[i]!, to: tiles.offset + offsets[i]! + lengths[i]! }));
  const there = new Set(all.map(({ name }) => name));
  const { arrays } = readSectionTable(file.subarray(0, 16384), root.offset + root.length, file.length);
  return {
    maxZoom,
    array: (name) => arrays.find((array) => array.name === name)!,
    within: ({ from, to }) => all.filter((tile) => tile.from < to && from < tile.to).map(({ name }) => name),
    under: (camera, size) => tilesOf(camera, size, { maxZoom }).map(([z, x, y]) =>
      Array.from({ length: z + 1 }, (_, up) => `${z - up}/${x >> up}/${y >> up}`).filter((name) => there.has(name))),
  };
}
