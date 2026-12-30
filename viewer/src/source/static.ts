// SPDX-License-Identifier: Apache-2.0 OR MIT
// The source of a map that is a file: it reads the head once, then one tile, leaf or chunk
// for each request.

import {
  checkChunk, chunksOf, indexSpan, needApart, readEntries, readIndex, readSectionTable, readValues,
  type ArrayEntry, type Entries, type Values,
} from "../format/arrays.ts";
import { EgmapError, inflate, need, needPackedFits, VersionError, type Span } from "../format/bytes.ts";
import {
  find, HEAD_BYTES, isTile, leafSpan, readHeader, readLeaf, readRoot, tileId, type Header, type Place,
} from "../format/directory.ts";
import { parseJson } from "../format/json.ts";
import { checkArrays, searchLevels, undescribed } from "../format/known.ts";
import { readMetadata } from "../format/metadata.ts";
import { NodeSearch } from "../format/search.ts";
import { bytesOf, checkTile, readTile, type Tile } from "../format/tile.ts";
import { LocalFile, RemoteFile, type FileBytes } from "./bytes.ts";
import { Cache } from "./cache.ts";
import { Shared } from "./shared.ts";
import type { About, Source } from "./source.ts";
import { Turns } from "./turns.ts";

/** Index entries read at once: their request costs about what one of a single entry does. */
const INDEX_PIECE = 1024;
/**
 * Chunks that are read and decoded at once, and as many leaves. The file says in how many of them the
 * answer to one view is, and a file of 2 MiB may have 1,500, of 1 MiB each when decoded.
 */
const MOST_AT_ONCE = 8;

/** What is kept beside the tiles: a leaf directory, where some chunks are, or a decoded chunk. */
type Kept = Place | readonly Span[] | Bytes;
type Bytes = Uint8Array<ArrayBuffer>;

function sizeOf(kept: Kept): number {
  if (kept instanceof Uint8Array) return kept.length;
  // Four numbers of a directory's entry; an object of two numbers.
  return "directory" in kept ? 32 * kept.directory.ids.length : 32 * kept.length;
}

/**
 * Opens a map at a URL or from a file of the user, and checks its head (§ 2.4). The source
 * keeps at most `cacheBytes` of what it decoded, three quarters of it for tiles.
 */
export const openMap = (from: string | Blob, cacheBytes: number, signal?: AbortSignal): Promise<Source> =>
  new Shared((stop) => open(from, cacheBytes, stop)).join(signal);

async function open(from: string | Blob, cacheBytes: number, signal: AbortSignal): Promise<Source> {
  const file = typeof from === "string" ? new RemoteFile(from) : new LocalFile(from);
  const { bytes: first, size } = await file.first(HEAD_BYTES, signal);
  const header = readHeader(first, size);
  const rootEnd = header.root.offset + header.root.length;
  const table = readSectionTable(first, rootEnd, size);
  const rootBytes = await inflate(first.subarray(header.root.offset, rootEnd), "root directory");
  const root = readRoot(rootBytes, header);
  const read = async (span: Span, what: string): Promise<Bytes> => {
    needPackedFits(span.length, what);
    return inflate(await file.read(span, signal), what);
  };
  const [metadata, ...families] = await Promise.all([
    read(header.metadata, "metadata").then((json) => readMetadata(parseJson(json), table)),
    ...table.tables.map((array) => readFamily(array, file, size, signal)),
  ]);

  const arrays = [...table.arrays, ...families.flatMap((family) => family.arrays)];
  const skipped = [...table.skipped, ...families.flatMap((family) => family.skipped)];
  needApart([
    ["header, root directory and section table", { offset: 0, length: table.end }],
    ["metadata", header.metadata], ["leaf directories", header.leaves], ["tile data", header.tiles],
    ...[...table.tables, ...arrays, ...skipped].map((array) => [`array ${array.name}`, array] as const),
  ]);
  const byName = new Map(arrays.map((array) => [array.name, array]));
  checkArrays(table, metadata, byName, skipped);
  const names = [...arrays, ...skipped].map(({ name }) => name);
  const about: About = {
    nodes: table.nodes, regions: table.regions, edges: table.edges, summary: table.summary,
    maxZoom: header.maxZoom, tileCount: header.tileCount,
    metadata, arrays: byName,
    unknown: [...metadata.unknown, ...undescribed(names, metadata.described)],
  };
  return new StaticMap(file, header, root, about, cacheBytes);
}

/** Reads the second-level table of a family, which is one chunk (§ 5.4). */
async function readFamily(
  array: ArrayEntry, file: FileBytes, size: number, signal: AbortSignal,
): Promise<Entries> {
  const what = `table ${array.name}`;
  need(chunksOf(array) === 1, `${what}: not one chunk`);
  const index = indexSpan(array, 0, 1);
  needPackedFits(array.length - index.length, what);
  const bytes = await file.read(array, signal);
  const [chunk] = readIndex(array, 0, 1, bytes.subarray(-index.length));
  const entries = await inflate(bytes.subarray(0, chunk!.length), what);
  checkChunk(array, 0, entries);
  return readEntries(entries, array.name, size);
}

class StaticMap implements Source {
  readonly about: About;
  readonly find?: NonNullable<Source["find"]>;
  readonly #file: FileBytes;
  readonly #header: Header;
  readonly #root: Place;
  readonly #tiles: Cache<Tile>;
  readonly #cache: Cache<Kept>;
  readonly #chunkTurns = new Turns(MOST_AT_ONCE);
  /** Apart, so that no tile waits for a chunk. */
  readonly #leafTurns = new Turns(MOST_AT_ONCE);

  constructor(file: FileBytes, header: Header, root: Place, about: About, cacheBytes: number) {
    this.about = about;
    this.#file = file;
    this.#header = header;
    this.#root = root;
    this.#tiles = new Cache(cacheBytes * 0.75, bytesOf);
    this.#cache = new Cache(cacheBytes * 0.25, sizeOf);
    const levels = searchLevels(about.arrays);
    if (levels.length > 0) {
      this.find = (text, most, signal) => new NodeSearch(levels, about.nodes, about.metadata,
        (level, i, at) => this.#chunk(level, i, signal, at), signal).find(text, most);
    }
  }

  async tile(z: number, x: number, y: number, signal?: AbortSignal): Promise<Tile | null> {
    if (!isTile(z, x, y)) return null;
    const id = tileId(z, x, y);
    let found = find(this.#root, id);
    let place = this.#root;
    while (found !== null && "leaf" in found) {
      place = await this.#leaf(place, found.leaf, signal);
      found = find(place, id);
    }
    if (found === null) return null;
    const what = `tile ${z}/${x}/${y}`;
    const span = found.tile;
    return this.#tiles.get(what, async (stop) => {
      const payload = await this.#item(this.#header.tiles, span, what, stop);
      try {
        const tile = readTile(payload);
        checkTile(tile, z, x, y, this.about);
        return tile;
      } catch (e) {
        throw e instanceof EgmapError && !(e instanceof VersionError) ? new EgmapError(`${what}: ${e.message}`) : e;
      }
    }, signal);
  }

  async values(name: string, from: number, to: number, signal?: AbortSignal): Promise<Values> {
    const array = this.about.arrays.get(name);
    if (array === undefined || ![from, to].every(Number.isInteger) || !(0 <= from && from <= to && to <= array.count)) {
      throw new RangeError(`no values ${from} to ${to} of an array ${name}`);
    }
    // It has no chunk to read; its index says so, and that nothing else is there (§ 5.2).
    if (array.count === 0) await this.#index(array, 0, signal);
    const { chunk } = array;
    const first = Math.floor(from / chunk);
    const end = from === to ? first : Math.ceil(to / chunk);
    const chunks = await Promise.all(
      Array.from({ length: end - first }, (_, i) => this.#chunk(array, first + i, signal)));
    return readValues(array, chunks, from - first * chunk, to - from);
  }

  /** `at` is where it is in its array, when another part of the file than the chunk index says so. */
  #chunk(array: ArrayEntry, i: number, signal: AbortSignal | undefined, at?: Span): Promise<Bytes> {
    const what = `array ${array.name}`;
    return this.#kept(`${what} chunk ${i}${at ? ` at ${at.offset} to ${at.offset + at.length}` : ""}`, (stop) => this.#chunkTurns.take(async () => {
      const span = at ?? (await this.#index(array, Math.floor(i / INDEX_PIECE), stop))[i % INDEX_PIECE]!;
      const bytes = await this.#item(array, span, `${what} chunk ${i}`, stop);
      checkChunk(array, i, bytes);
      return bytes;
    }, stop), signal);
  }

  /** Where the chunks of one piece of the index are. */
  #index(array: ArrayEntry, piece: number, signal: AbortSignal | undefined): Promise<readonly Span[]> {
    return this.#kept(`array ${array.name} index ${piece}`, async (stop) => {
      const from = piece * INDEX_PIECE;
      const to = Math.min(from + INDEX_PIECE, chunksOf(array));
      return readIndex(array, from, to, await this.#file.read(indexSpan(array, from, to), stop));
    }, signal);
  }

  /** The leaf that entry `i` of `above` names. */
  #leaf(above: Place, i: number, signal: AbortSignal | undefined): Promise<Place> {
    const span = leafSpan(above, i);
    const what = `leaf directory at ${span.offset}`;
    return this.#kept(what, (stop) => this.#leafTurns.take(async () =>
      readLeaf(await this.#item(this.#header.leaves, span, what, stop), above, i, this.#header), stop), signal);
  }

  /** Reads and decodes an item at `at` from the start of `part`. */
  async #item(part: Span, at: Span, what: string, signal: AbortSignal): Promise<Bytes> {
    needPackedFits(at.length, what);
    return inflate(await this.#file.read({ offset: part.offset + at.offset, length: at.length }, signal), what);
  }

  /** Each key is asked for with one kind of load, so what is kept there is of its type. */
  #kept<T extends Kept>(
    key: string, load: (stop: AbortSignal) => Promise<T>, signal: AbortSignal | undefined,
  ): Promise<T> {
    return this.#cache.get(key, load, signal) as Promise<T>;
  }
}
