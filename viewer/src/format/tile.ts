// SPDX-License-Identifier: Apache-2.0 OR MIT
// The tile payload (§ 4). A column is a view of the payload, not a copy.

import { isZero, need, pad8, text, viewOf } from "./bytes.ts";
import { MAX_ZOOM } from "./directory.ts";

type U8 = Uint8Array<ArrayBuffer>;
type U32 = Uint32Array<ArrayBuffer>;
type U64 = BigUint64Array<ArrayBuffer>;
type F32 = Float32Array<ArrayBuffer>;

/** Discs, in units of the map's width. */
export interface Discs {
  readonly x: F32;
  readonly y: F32;
  readonly r: F32;
}

export interface Regions extends Discs {
  readonly id: U32;
  readonly nodes: U64;
  readonly kind: U8;
  readonly colour: U8;
  readonly zmin: U8;
}

export interface Nodes extends Discs {
  readonly id: U32;
  readonly region: U32;
  /** A place in the tile's strings. */
  readonly name: U32;
  readonly degree: U64;
  readonly colour: U8;
  readonly zmin: U8;
}

export interface Labels {
  /** A region of the tile, then its nodes, then its covering region. */
  readonly entity: U32;
  /** A place in the tile's strings. */
  readonly text: U32;
  readonly zOn: U8;
  readonly zOff: U8;
  /** 0 for centre, 1 for below. */
  readonly anchor: U8;
}

export interface Tile {
  readonly z: number;
  readonly x: number;
  readonly y: number;
  /** The deepest region drawn at this zoom that covers the tile, or 0. */
  readonly cover: number;
  /** What the builder's budget left out. */
  readonly omitted: { readonly regions: bigint; readonly regionNodes: bigint; readonly nodes: bigint };
  readonly regions: Regions;
  readonly nodes: Nodes;
  readonly labels: Labels;
  readonly strings: readonly string[];
}

const HEADER_BYTES = 48;
const BLOCK_HEADER_BYTES = 16;
/** The block numbers of this version. */
const REGIONS = 1;
const NODES = 2;
const LABELS = 3;
const STRINGS = 4;
/** The kinds of region that a rule names (§ 3.2). */
const ROOT = 5;
const OTHER = 3;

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
  readonly minZoom: number;
  readonly maxZoom: number;
  readonly nodes: number;
  readonly regions: number;
  readonly summary: number;
}

/** What the rest of the file asks of the tile stored at `z`, `x`, `y` (§ 2.4). */
export function checkTile(tile: Tile, z: number, x: number, y: number, map: MapLimits): void {
  const { regions, nodes, labels } = tile;
  need(tile.z === z && tile.x === x && tile.y === y, "it is not stored under its own id");
  need(map.minZoom <= z && z <= map.maxZoom, "its zoom is outside the header's zooms");
  need(labels.zOff.every((zoom) => zoom <= map.maxZoom + 1), "a label is drawn past the deepest zoom");
  need(map.summary === 0 || nodes.id.length === 0, "a summary map holds no nodes");
  need(tile.cover < map.regions, "a covering region that the map does not have");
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
    need(number >= 1, "block number 0");
    need(number > last, "block numbers do not increase strictly");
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
  need(payload.length >= HEADER_BYTES, "payload shorter than its header");
  const view = viewOf(payload);
  need("EGMT".split("").every((c, i) => payload[i] === c.charCodeAt(0)), "bad magic");
  const major = view.getUint16(4, true);
  need(major === 1, `later format (version ${major})`);
  const z = view.getUint8(8);
  need(isZero(payload.subarray(9, 12)), "reserved bytes not zero");
  need(z <= MAX_ZOOM, `z above ${MAX_ZOOM}`);
  const [x, y, cover] = [view.getUint32(12, true), view.getUint32(16, true), view.getUint32(20, true)];
  need(x < 2 ** z && y < 2 ** z, "x or y not below 2^z");
  const [regions, regionNodes, nodes] = [24, 32, 40].map((at) => view.getBigUint64(at, true)) as [bigint, bigint, bigint];

  const blocks = readBlocks(payload);
  const strings = readStrings(new Columns("strings", blocks.get(STRINGS)));
  const tile: Tile = {
    z, x, y, cover, omitted: { regions, regionNodes, nodes },
    regions: readRegions(new Columns("regions", blocks.get(REGIONS))),
    nodes: readNodes(new Columns("nodes", blocks.get(NODES))),
    labels: readLabels(new Columns("labels", blocks.get(LABELS))),
    strings,
  };
  checkRegions(tile);
  checkNodes(tile);
  checkLabels(tile);
  return tile;
}

// The columns are taken in the order of their properties here, which is that of § 4.2.

function readRegions(c: Columns): Regions {
  const out = {
    id: c.u32(), x: c.f32(), y: c.f32(), r: c.f32(), nodes: c.u64(), kind: c.u8(), colour: c.u8(), zmin: c.u8(),
  };
  c.end();
  return out;
}

function readNodes(c: Columns): Nodes {
  const out = {
    id: c.u32(), region: c.u32(), x: c.f32(), y: c.f32(), r: c.f32(), name: c.u32(), degree: c.u64(),
    colour: c.u8(), zmin: c.u8(),
  };
  c.end();
  return out;
}

function readLabels(c: Columns): Labels {
  const out = { entity: c.u32(), text: c.u32(), zOn: c.u8(), zOff: c.u8(), anchor: c.u8() };
  c.end();
  return out;
}

function readStrings(c: Columns): string[] {
  const ends = c.u32();
  const bytes = c.rest();
  const length = ends.at(-1) ?? 0;
  need(ends.every((end, i) => i === 0 || ends[i - 1]! <= end), "strings: ends decrease");
  need(bytes.length === pad8(length), "strings: the block is not the length its strings give");
  need(isZero(bytes.subarray(length)), "strings: padding not zero");
  const strings = Array.from(ends, (end, i) => bytes.subarray(ends[i - 1] ?? 0, end));
  need(strings.every((s, i) => i === 0 || isBefore(strings[i - 1]!, s)),
    "strings: not increasing strictly in byte order");
  return strings.map((s) => text(s, "strings: not UTF-8"));
}

function isBefore(a: Uint8Array, b: Uint8Array): boolean {
  const i = a.findIndex((byte, k) => byte !== b[k]);
  return i < 0 ? a.length < b.length : i < b.length && a[i]! < b[i]!;
}

function checkRegions({ z, x, y, cover, regions }: Tile): void {
  const { id, nodes, kind, colour, zmin } = regions;
  for (let i = 0; i < id.length; i++) {
    const what = `region ${id[i]}`;
    need(id[i]! > (id[i - 1] ?? 0), "regions: ids do not increase strictly from 1");
    need(id[i] !== cover, "cover is a region of the tile");
    need(kind[i] !== ROOT && colour[i]! <= 4, `${what}: kind or colour out of range`);
    need(zmin[i]! <= z, `${what}: zmin above the tile's zoom`);
    need(nodes[i]! >= 1n, `${what}: nodes is 0`);
    needPlaced(regions, i, z, x, y, what);
  }
}

function checkNodes({ z, x, y, nodes, strings }: Tile): void {
  const { id, region, name, colour, zmin } = nodes;
  for (let i = 0; i < id.length; i++) {
    const what = `node ${id[i]}`;
    need(id[i]! > (id[i - 1] ?? -1), "nodes: ids do not increase strictly");
    need(region[i]! >= 1, `${what}: region is 0`);
    need(colour[i]! <= 4, `${what}: colour out of range`);
    need(zmin[i]! <= z, `${what}: zmin above the tile's zoom`);
    need(name[i]! < strings.length, `${what}: name is not a string of the tile`);
    needPlaced(nodes, i, z, x, y, what);
  }
}

function checkLabels({ z, cover, regions, nodes, labels, strings }: Tile): void {
  const { entity, zOn, zOff, anchor } = labels;
  const entities = regions.id.length + nodes.id.length;
  for (let i = 0; i < entity.length; i++) {
    const e = entity[i]!;
    need(e > (entity[i - 1] ?? -1), "labels: entities do not increase strictly");
    need(e < entities || (e === entities && cover > 0), "label: entity not in the tile, nor a covering region");
    need(labels.text[i]! < strings.length, "label: text is not a string of the tile");
    // The covering region's record is in no tile that it covers, so its `zmin` is not known here.
    const zmin = regions.zmin[e] ?? nodes.zmin[e - regions.id.length] ?? 0;
    need(zmin <= zOn[i]! && zOn[i]! <= z && z < zOff[i]! && zOff[i]! <= MAX_ZOOM + 1,
      `label: zoom interval breaks zmin <= z_on <= z < z_off <= ${MAX_ZOOM + 1}`);
    need(anchor[i]! <= 1, "label: anchor above 1");
  }
}

/** The disc is in the map, meets the tile and does not cover it (§ 3.5), in binary64. */
function needPlaced(discs: Discs, i: number, z: number, tx: number, ty: number, what: string): void {
  const [x, y, r] = [discs.x[i]!, discs.y[i]!, discs.r[i]!];
  need([x, y, r].every((v) => !Object.is(v, -0)), `${what}: f32 is −0.0`);
  // A NaN fails these too.
  need(0 <= x && x <= 1 && 0 <= y && y <= 1, `${what}: centre outside [0, 1]`);
  need(0 < r && r <= 1, `${what}: radius outside (0, 1]`);
  const w = 1 / 2 ** z;
  const [x0, x1, y0, y1] = [tx * w, (tx + 1) * w, ty * w, (ty + 1) * w];
  const [dx, dy] = [Math.max(x0 - x, x - x1, 0), Math.max(y0 - y, y - y1, 0)];
  const [ex, ey] = [Math.max(x - x0, x1 - x), Math.max(y - y0, y1 - y)];
  need(dx * dx + dy * dy <= r * r && ex * ex + ey * ey > r * r,
    `${what}: disc does not meet the tile or covers it`);
}
