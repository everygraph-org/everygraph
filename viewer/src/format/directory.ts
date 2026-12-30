// SPDX-License-Identifier: Apache-2.0 OR MIT
// The PMTiles container: its header, its directories and the ids of tiles (§ 2.1, § 2.3).

import { needTableFormat, needTableMagic } from "./arrays.ts";
import { hasMagic, need, needInFile, refuse, u64, viewOf, type Span } from "./bytes.ts";

/** The first request holds the header, the root directory and the section table. */
export const HEAD_BYTES = 16384;
const HEADER_BYTES = 127;
const MAGIC = "PMTiles";
export const MAX_ZOOM = 16;
/** How much closer than the deepest tiles of a map one may go (§ 3.1). */
export const CLOSER = 4;

/** The first number that no tile id is. */
const IDS_END = 2n ** 64n;

/** The entries of a directory, by increasing tile id. */
export interface Directory {
  readonly ids: BigUint64Array;
  readonly offsets: Float64Array;
  readonly lengths: Float64Array;
  /** 1 for a tile, 0 for a leaf directory. */
  readonly runs: Float64Array;
}

export interface Header {
  readonly root: Span;
  readonly metadata: Span;
  readonly leaves: Span;
  readonly tiles: Span;
  readonly tileCount: number;
  readonly maxZoom: number;
}

export function readHeader(first: Uint8Array, size: number): Header {
  need(hasMagic(first, 0, MAGIC.slice(0, first.length)), "no PMTiles header", "no-map");
  need(first.length >= HEADER_BYTES, "no PMTiles header: the file is shorter", "cut");
  need(first[7] === 3, "a PMTiles version other than 3", "no-map");
  const view = viewOf(first);
  needTableFormat(first, HEADER_BYTES + u64(view, 16));
  const span = (at: number): Span => ({ offset: u64(view, at), length: u64(view, at + 8) });
  const byte = (at: number): number => view.getUint8(at);
  const header: Header = {
    root: span(8), metadata: span(24), leaves: span(40), tiles: span(56),
    tileCount: u64(view, 72), maxZoom: byte(101),
  };
  const { root } = header;
  need(root.offset === HEADER_BYTES, `header: the root directory must start at ${HEADER_BYTES}`);
  need(root.length >= 1 && root.offset + root.length <= HEAD_BYTES,
    `header: the root directory must end at or before byte ${HEAD_BYTES}`);
  needInFile(root, size, "the root directory");
  // A container of other tiles breaks many of the rules below, and is no damaged map.
  needTableMagic(first, HEADER_BYTES + root.length);
  need(header.metadata.length >= 1, "header: no metadata");
  const counts = [72, 80, 88].map((at) => view.getBigUint64(at, true));
  need(counts.every((n) => n === counts[0]), "header: the counts of tiles, entries and contents differ");
  need(counts[0]! >= 1n, "header: no tile");
  need(byte(96) === 1, "header: the tiles are not in order (clustered)");
  need(byte(97) === 2 && byte(98) === 2, "header: compression is not gzip");
  need(byte(99) === 0, "header: tile type is not 0");
  need(byte(100) === 0 && header.maxZoom <= MAX_ZOOM,
    `header: zooms ${byte(100)} to ${header.maxZoom}, not from 0 to at most ${MAX_ZOOM}`);
  needInFile(header.metadata, size, "metadata");
  needInFile(header.leaves, size, "leaf directories");
  needInFile(header.tiles, size, "tile data");
  return header;
}

export function readDirectory(bytes: Uint8Array, what: string): Directory {
  let at = 0;
  // The number read last, exactly: its lowest 49 bits, those of seven bytes, and the others.
  let [low, high] = [0, 0];
  const read = (): void => {
    [low, high] = [0, 0];
    for (let i = 0; i < 10; i++) {
      need(at < bytes.length, `${what}: it ends inside a number`);
      const byte = bytes[at++]!;
      if (i < 7) low += (byte & 0x7f) * 2 ** (7 * i);
      else high += (byte & 0x7f) * 2 ** (7 * (i - 7));
      if (byte < 0x80) return need(high < 2 ** 15, `${what}: varint above 64 bits`);
    }
    refuse(`${what}: varint too long`);
  };
  // From 2^53 a value is rounded, as in `u64`.
  const varint = (): number => {
    read();
    return high * 2 ** 49 + low;
  };
  const count = varint();
  need(count * 4 <= bytes.length, `${what}: ${bytes.length} bytes cannot hold ${count} entries`);
  const column = (): Float64Array => new Float64Array(count).map(varint);
  let id = 0n;
  const ids = new BigUint64Array(count).map((_, i) => {
    read();
    need(i === 0 || low + high >= 1, `${what}: ids do not increase strictly`);
    id += (BigInt(high) << 49n) + BigInt(low);
    need(id < IDS_END, `${what}: a tile id does not fit in 64 bits`);
    return id;
  });
  const [runs, lengths, offsets] = [column(), column(), column()];
  need(at === bytes.length, `${what}: bytes follow the entries`);
  for (let i = 0; i < count; i++) {
    need(lengths[i]! >= 1, `${what}: an entry of 0 bytes`);
    need(i > 0 || offsets[i]! > 0, `${what}: first entry has no offset`);
    offsets[i] = offsets[i]! > 0 ? offsets[i]! - 1 : offsets[i - 1]! + lengths[i - 1]!;
  }
  return { ids, offsets, lengths, runs };
}

/** A directory, and what its place among the others asks of it. */
export interface Place {
  readonly directory: Directory;
  /** 0 for the root, then 1 and 2. */
  readonly level: number;
  /** The first tile id past it, and where the leaves under it end in the leaf directories. */
  readonly idsEnd: bigint;
  readonly leavesEnd: number;
}

/** The entry at or below a tile's id: the tile, a leaf to go on in, or none. */
export type Found = { readonly tile: Span } | { readonly leaf: number } | null;

/** Reads the decoded root directory. */
export function readRoot(bytes: Uint8Array, header: Header): Place {
  const what = "root directory";
  const directory = readDirectory(bytes, what);
  const { ids, runs, offsets, lengths } = directory;
  // Of a leaf entry it is the first id of the leaf.
  need(ids[0] === 0n, `${what}: a map without the tile of zoom 0`);
  let end = 0;
  for (let i = 0; i < runs.length; i++) {
    need(runs[i]! <= 1, `${what}: an entry repeats a tile`);
    if (runs[i] === 1) {
      need(offsets[i]! + lengths[i]! <= header.tiles.length, `${what}: tile entry outside the tile data`);
    } else {
      need(end > 0 ? offsets[i]! >= end : offsets[i] === 0, `${what}: leaf directories share or skip bytes`);
      end = offsets[i]! + lengths[i]!;
      need(end <= header.leaves.length, `${what}: its leaves do not fill the leaf directories`);
    }
  }
  need(end > 0 || header.leaves.length === 0, `${what}: no leaves, which do not fill the leaf directories`);
  return { directory, level: 0, idsEnd: IDS_END, leavesEnd: header.leaves.length };
}

/** Where the leaf of entry `i` is, among the leaf directories. */
export const leafSpan = ({ directory }: Place, i: number): Span =>
  ({ offset: directory.offsets[i]!, length: directory.lengths[i]! });

/** Reads the decoded leaf that entry `i` of `above` names (§ 2.3). */
export function readLeaf(bytes: Uint8Array, above: Place, i: number, header: Header): Place {
  const { ids, offsets, lengths, runs } = above.directory;
  const what = `leaf directory ${ids[i]}`;
  const directory = readDirectory(bytes, what);
  need(directory.ids[0] === ids[i], `${what} does not start at its entry's id`);
  const next = runs.indexOf(0, i + 1);
  const place: Place = {
    directory,
    level: above.level + 1,
    idsEnd: ids[i + 1] ?? above.idsEnd,
    leavesEnd: next < 0 ? above.leavesEnd : offsets[next]!,
  };
  let end = offsets[i]! + lengths[i]!;
  for (let j = 0; j < directory.ids.length; j++) {
    const [run, offset, length] = [directory.runs[j]!, directory.offsets[j]!, directory.lengths[j]!];
    need(directory.ids[j]! < place.idsEnd, `${what} holds a foreign id, past the next entry above it`);
    need(run === 1 || (run === 0 && place.level === 1), `${what}: a run, or a third level of leaves`);
    if (run === 1) {
      need(offset + length <= header.tiles.length, `${what}: entry outside the tile data`);
      // A leaf entry between two tiles stands for others.
      const isAfterTile = j > 0 && directory.runs[j - 1] === 1;
      need(!isAfterTile || offset === directory.offsets[j - 1]! + directory.lengths[j - 1]!, `${what}: tiles share or skip bytes`);
    } else {
      need(offset === end, `${what}: leaf directories share or skip bytes`);
      end += length;
    }
  }
  need(end === place.leavesEnd, `${what}: the leaves do not fill the leaf directories`);
  return place;
}

/** Looks a tile up in one directory (§ 2.4). */
export function find({ directory }: Place, id: number): Found {
  const { ids, offsets, lengths, runs } = directory;
  const wanted = BigInt(id);
  let low = 0;
  let high = ids.length;
  while (low < high) {
    const middle = (low + high) >>> 1;
    if (ids[middle]! <= wanted) low = middle + 1;
    else high = middle;
  }
  const i = low - 1;
  if (i < 0) return null;
  if (runs[i] === 0) return { leaf: i };
  return ids[i] === wanted ? { tile: { offset: offsets[i]!, length: lengths[i]! } } : null;
}

export const isTile = (z: number, x: number, y: number): boolean =>
  [z, x, y].every((n) => Number.isInteger(n) && n >= 0) && z <= MAX_ZOOM && x < 2 ** z && y < 2 ** z;

/** The PMTiles id: the tiles of the zooms before, then the place on the Hilbert curve. */
export function tileId(z: number, x: number, y: number): number {
  let id = (4 ** z - 1) / 3;
  for (let s = 2 ** z / 2; s >= 1; s /= 2) {
    const right = (x & s) > 0 ? 1 : 0;
    const below = (y & s) > 0 ? 1 : 0;
    id += s * s * ((3 * right) ^ below);
    if (below === 0) {
      if (right === 1) [x, y] = [2 ** z - 1 - x, 2 ** z - 1 - y];
      [x, y] = [y, x];
    }
  }
  return id;
}
