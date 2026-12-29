// SPDX-License-Identifier: Apache-2.0 OR MIT
// The tile payload (§ 4). A column is a view of the payload, not a copy.

import { formatAt, hasMagic, isZero, need, needFormat, pad8, text, utf8Length, viewOf } from "./bytes.ts";
import { CLOSER, MAX_ZOOM } from "./directory.ts";

type U8 = Uint8Array<ArrayBuffer>;
type U32 = Uint32Array<ArrayBuffer>;
type U64 = BigUint64Array<ArrayBuffer>;
type F32 = Float32Array<ArrayBuffer>;

/** In the place of a zoom, or of a quarter of one, from which something shows: none. */
export const NEVER = 255;
/** The quarter of the closest view of the deepest map. */
const LAST_QUARTER = 4 * (MAX_ZOOM + CLOSER);
/** The last colour, of what has no hue (§ 3.2). */
const NEUTRAL = 9;

/** Discs, in units of the map's width. */
export interface Discs {
  readonly x: F32;
  readonly y: F32;
  readonly r: F32;
}

export interface Regions extends Discs {
  readonly id: U32;
  /** A place in the tile's strings: the name on its label, empty for none. */
  readonly name: U32;
  /** How many small regions it stands for, or 0. */
  readonly merged: U32;
  readonly nodes: U64;
  readonly kind: U8;
  readonly colour: U8;
  /** How many regions are around it, the root one of them. */
  readonly depth: U8;
  readonly zmin: U8;
  /** The zoom from which the first of its nodes is drawn, at any depth, or `NEVER`. */
  readonly zNodes: U8;
  /** The quarter of a zoom from which its label is there, or `NEVER`. */
  readonly zOn: U8;
  /** That from which it has its long form. */
  readonly zFull: U8;
  /** That from which it is inside at the top. */
  readonly zTop: U8;
  /** That from which it is on the outline. */
  readonly zEdge: U8;
  /** The quarter from which its label is not there any more, or `NEVER`. */
  readonly zOff: U8;
}

export interface Nodes extends Discs {
  readonly id: U32;
  readonly region: U32;
  /** A place in the tile's strings. */
  readonly name: U32;
  readonly degree: U64;
  readonly colour: U8;
  readonly zmin: U8;
  /** The quarter of a zoom from which its name is there, or `NEVER`. */
  readonly zOn: U8;
  /** The quarter from which its name is below it, or `NEVER`. Before, it is on a box over it. */
  readonly zBelow: U8;
}

export interface Tile {
  readonly z: number;
  readonly x: number;
  readonly y: number;
  /** The deepest region drawn at this zoom that covers the tile, one of its regions, or 0. */
  readonly cover: number;
  readonly regions: Regions;
  readonly nodes: Nodes;
  readonly strings: readonly string[];
}

/** What a tile takes beside its columns, about: the least, and for each string. */
const TILE_BYTES = 1024;
const STRING_BYTES = 32;

/** About how much memory a tile holds. None is free, so that a number of bytes is one of tiles too. */
export function bytesOf({ regions, nodes, strings }: Tile): number {
  // The columns are views of one payload; a block that is not there has none of it.
  const buffers = new Set([regions.id, nodes.id].map(({ buffer }) => buffer));
  return [...buffers].reduce((sum, { byteLength }) => sum + byteLength, TILE_BYTES) +
    strings.reduce((sum, { length }) => sum + 2 * length + STRING_BYTES, 0);
}

const HEADER_BYTES = 24;
const BLOCK_HEADER_BYTES = 16;
/** The block numbers of this version. */
const REGIONS = 1;
const NODES = 2;
const STRINGS = 3;
/** The kinds of region that a rule names (§ 3.2). */
const AGGREGATE = 2;
const OTHER = 3;
const ROOT = 5;

/** Takes the columns of a block one after the other. */
class Columns {
  readonly rows: number;
  readonly #what: string;
  readonly #body: U8;
  #at = 0;

  constructor(what: string, block: Block | undefined) {
    this.#what = what;
    this.rows = block?.rows ?? 0;
    this.#body = block?.body ?? new Uint8Array(0);
  }

  #take(width: number): [ArrayBuffer, number, number] {
    const start = this.#at;
    const used = start + this.rows * width;
    this.#at = start + pad8(this.rows * width);
    need(this.#at <= this.#body.length, `${this.#what}: body shorter than its columns`);
    need(isZero(this.#body.subarray(used, this.#at)), `${this.#what}: padding not zero`);
    return [this.#body.buffer, this.#body.byteOffset + start, this.rows];
  }
  u8 = (): U8 => new Uint8Array(...this.#take(1));
  u32 = (): U32 => new Uint32Array(...this.#take(4));
  u64 = (): U64 => new BigUint64Array(...this.#take(8));
  f32 = (): F32 => new Float32Array(...this.#take(4));

  /** The bytes after the columns, whose use is the caller's. */
  rest = (): U8 => this.#body.subarray(this.#at);
  end(): void {
    need(this.rest().length === 0, `${this.#what}: the block is not the length its rows give`);
  }
}

interface Block {
  readonly rows: number;
  readonly body: U8;
}

/** What a tile is checked against: figures of the header and of the section table. */
export interface MapLimits {
  readonly maxZoom: number;
  readonly nodes: number;
  readonly regions: number;
  readonly summary: number;
}

/** What the rest of the file asks of the tile stored at `z`, `x`, `y` (§ 2.4). */
export function checkTile(tile: Tile, z: number, x: number, y: number, map: MapLimits): void {
  const { regions, nodes } = tile;
  need(tile.z === z && tile.x === x && tile.y === y, "it is not stored under its own id");
  need(z <= map.maxZoom, "its zoom is past the header's last");
  need(map.summary === 0 || nodes.id.length === 0, "a summary map holds no nodes");
  // Ids increase, so the last one is the largest.
  need((regions.id.at(-1) ?? 0) < map.regions, "a region that the map does not have");
  need((nodes.id.at(-1) ?? -1) < map.nodes, "a node that the map does not have");
  need(nodes.region.every((region) => region < map.regions), "a node of a region that the map does not have");
  need(map.summary > 0 || !regions.kind.includes(OTHER), "a region of kind other in a full map");
}

function readBlocks(payload: U8): Map<number, Block> {
  const view = viewOf(payload);
  const blocks = new Map<number, Block>();
  let last = 0;
  for (let at = HEADER_BYTES; at < payload.length;) {
    need(at + BLOCK_HEADER_BYTES <= payload.length, "truncated block header");
    const tag = view.getUint32(at, true);
    const rows = view.getUint32(at + 4, true);
    const length = Number(view.getBigUint64(at + 8, true));
    const [number, required] = [tag & 0x7fffffff, tag >>> 31 === 1];
    need(number > last, "block numbers do not increase strictly from 1");
    need(rows >= 1, "a block of 0 rows");
    need(length % 8 === 0, "block length not a multiple of 8");
    at += BLOCK_HEADER_BYTES;
    need(at + length <= payload.length, "block body past the payload");
    if (number <= STRINGS) {
      need(required, `block ${number} without its required bit`);
      blocks.set(number, { rows, body: payload.subarray(at, at + length) });
    } else {
      need(!required, `unknown required block ${number}`);
    }
    last = number;
    at += length;
  }
  return blocks;
}

/** Decodes a payload that is a buffer of its own, and applies the rules of § 4.3. */
export function readTile(payload: U8): Tile {
  const view = viewOf(payload);
  need(hasMagic(payload, 0, "EGMT") && payload.length >= 8, "bad magic");
  needFormat(formatAt(view, 4), "tile");
  need(payload.length >= HEADER_BYTES, "payload shorter than its header");
  const z = view.getUint8(8);
  need(isZero(payload.subarray(9, 12)), "reserved bytes not zero");
  need(z <= MAX_ZOOM, `z above ${MAX_ZOOM}`);
  const [x, y, cover] = [view.getUint32(12, true), view.getUint32(16, true), view.getUint32(20, true)];
  need(x < 2 ** z && y < 2 ** z, "x or y not below 2^z");

  const blocks = readBlocks(payload);
  const strings = readStrings(new Columns("strings", blocks.get(STRINGS)));
  const tile: Tile = {
    z, x, y, cover,
    regions: readRegions(new Columns("regions", blocks.get(REGIONS))),
    nodes: readNodes(new Columns("nodes", blocks.get(NODES))),
    strings,
  };
  checkRegions(tile);
  checkNodes(tile);
  return tile;
}

// The columns are taken in the order of their properties here, which is that of § 4.2.

function readRegions(c: Columns): Regions {
  const out = {
    id: c.u32(), x: c.f32(), y: c.f32(), r: c.f32(), name: c.u32(), merged: c.u32(), nodes: c.u64(),
    kind: c.u8(), colour: c.u8(), depth: c.u8(), zmin: c.u8(), zNodes: c.u8(), zOn: c.u8(), zFull: c.u8(),
    zTop: c.u8(), zEdge: c.u8(), zOff: c.u8(),
  };
  c.end();
  return out;
}

function readNodes(c: Columns): Nodes {
  const out = {
    id: c.u32(), region: c.u32(), x: c.f32(), y: c.f32(), r: c.f32(), name: c.u32(), degree: c.u64(),
    colour: c.u8(), zmin: c.u8(), zOn: c.u8(), zBelow: c.u8(),
  };
  c.end();
  return out;
}

function readStrings(c: Columns): string[] {
  const ends = c.u32();
  const bytes = c.rest();
  const length = ends.at(-1) ?? 0;
  need(bytes.length === pad8(length), "strings: the block is not the length its strings give");
  need(isZero(bytes.subarray(length)), "strings: padding not zero");
  // An end below the one before gives an empty string, which is after no other.
  const strings = Array.from(ends, (end, i) => bytes.subarray(ends[i - 1] ?? 0, end));
  need(strings.every((s, i) => i === 0 || isBefore(strings[i - 1]!, s)),
    "strings: not increasing strictly in byte order");
  return strings.map((s) => text(s, "strings: not UTF-8"));
}

function isBefore(a: Uint8Array, b: Uint8Array): boolean {
  const i = a.findIndex((byte, k) => byte !== b[k]);
  return i < 0 ? a.length < b.length : i < b.length && a[i]! < b[i]!;
}

/** Whether a quarter is one at which something drawn from `zmin` on may begin, or `NEVER`. */
const isQuarter = (quarter: number, zmin: number): boolean =>
  quarter === NEVER || (quarter >= 4 * zmin && quarter <= LAST_QUARTER);

function checkRegions({ z, x, y, cover, regions, strings }: Tile): void {
  const { id, nodes, kind, colour, depth, zmin, zNodes } = regions;
  for (let i = 0; i < id.length; i++) {
    const what = `region ${id[i]}`;
    need(id[i]! > (id[i - 1] ?? 0), "regions: ids do not increase strictly from 1");
    need(kind[i] !== ROOT && colour[i]! <= NEUTRAL, `${what}: kind or colour out of range`);
    need(depth[i]! >= 1, `${what}: depth is 0`);
    need(zmin[i]! <= z, `${what}: zmin above the tile's zoom`);
    need(zNodes[i]! <= MAX_ZOOM || zNodes[i] === NEVER, `${what}: z_nodes past the last zoom`);
    checkLabel(regions, i, strings, what);
    need(nodes[i]! >= 1n, `${what}: nodes is 0`);
    const { meets, covers } = disc(regions, i, z, x, y, what);
    if (id[i] === cover) need(covers, `${what} is the covering region of a tile that it does not cover`);
    else need(meets && !covers, `${what} is not a disc placed in the tile`);
  }
  need(cover === 0 || id.includes(cover), "cover is no region of the tile");
}

function checkNodes({ z, x, y, nodes, strings }: Tile): void {
  const { id, region, name, colour, zmin, zOn, zBelow } = nodes;
  for (let i = 0; i < id.length; i++) {
    const what = `node ${id[i]}`;
    need(id[i]! > (id[i - 1] ?? -1), "nodes: ids do not increase strictly");
    need(region[i]! >= 1, `${what}: region is 0`);
    need(colour[i]! <= NEUTRAL, `${what}: colour out of range`);
    need(zmin[i]! <= z, `${what}: zmin above the tile's zoom`);
    need(isQuarter(zOn[i]!, zmin[i]!), `${what}: its name is on before it is drawn, or past the closest view`);
    need(isQuarter(zBelow[i]!, 0) && zBelow[i]! >= zOn[i]!, `${what}: its name is below it before it is on, or past the closest view`);
    need(name[i]! < strings.length, `${what}: name is not a string of the tile`);
    need(utf8Length(strings[name[i]!]!) <= 120, `${what}: a name of more than 120 bytes`);
    const { meets, covers } = disc(nodes, i, z, x, y, what);
    need(meets && !covers, `${what} is not a disc placed in the tile`);
  }
}

function checkLabel(regions: Regions, i: number, strings: readonly string[], what: string): void {
  const [kind, merged, name] = [regions.kind[i], regions.merged[i]!, strings[regions.name[i]!]];
  const [zOn, zFull, zTop, zEdge, zOff] = [regions.zOn[i]!, regions.zFull[i]!, regions.zTop[i]!, regions.zEdge[i]!, regions.zOff[i]!];
  // Characters as Unicode counts them, which are one or two of a string's.
  need(name !== undefined && [...name].length <= 24, `${what}: its name is not a string of the tile, or has more than 24 characters`);
  need(merged > 0 === (kind === AGGREGATE || kind === OTHER) && (merged === 0 || name === ""),
    `${what}: a count of small regions that its kind does not have, or none, or a name beside it`);
  need([zOn, zFull, zTop, zEdge, zOff].every((quarter) => isQuarter(quarter, 0)), `${what}: its label changes past the closest view`);
  const inside = [zFull, zTop].filter((quarter) => quarter !== NEVER);
  const changes = [...inside, ...(zEdge === NEVER ? [] : [zEdge])];
  if (zOn === NEVER) {
    need(name === "" && changes.length === 0, `${what}: a label that never comes says something`);
    return;
  }
  need(zFull === NEVER || name !== "" || merged > 0, `${what}: a long form of a number of nodes`);
  need(isQuarter(zOn, regions.zmin[i]!) && zOn < zOff, `${what}: its label is on before it is drawn, or after its end`);
  need(changes.every((quarter) => zOn <= quarter && quarter < zOff) && inside.every((quarter) => quarter < zEdge),
    `${what}: its label changes before it is on, after its end, or once it is on the outline`);
}

/** How a disc of the map lies to the tile (§ 3.5), in binary64. */
function disc(
  discs: Discs, i: number, z: number, tx: number, ty: number, what: string,
): { meets: boolean; covers: boolean } {
  const [x, y, r] = [discs.x[i]!, discs.y[i]!, discs.r[i]!];
  need([x, y, r].every((v) => !Object.is(v, -0)), `${what}: f32 is −0.0`);
  // A NaN fails these too.
  need(0 <= x && x <= 1 && 0 <= y && y <= 1, `${what}: centre outside [0, 1]`);
  need(0 < r && r <= 1, `${what}: radius outside (0, 1]`);
  const w = 1 / 2 ** z;
  const [x0, x1, y0, y1] = [tx * w, (tx + 1) * w, ty * w, (ty + 1) * w];
  const [dx, dy] = [Math.max(x0 - x, x - x1, 0), Math.max(y0 - y, y - y1, 0)];
  const [ex, ey] = [Math.max(x - x0, x1 - x), Math.max(y - y0, y1 - y)];
  // A disc that only touches the tile does not meet it.
  return { meets: dx * dx + dy * dy < r * r, covers: ex * ex + ey * ey <= r * r };
}
