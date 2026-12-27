// SPDX-License-Identifier: Apache-2.0 OR MIT
// The tiles that a view needs: which they are, asked for, left again, and what stands in for
// one that is not there yet.

import type { Tile } from "../format/tile.ts";
import type { Source } from "../source/source.ts";
import { toMap, type Camera, type Size } from "../view/view.ts";

export type Place = readonly [z: number, x: number, y: number];

/** The tiles of a view: those of the nearest whole zoom that it meets, the one in the middle first. */
export function tilesOf(camera: Camera, size: Size, { minZoom, maxZoom }: { minZoom: number; maxZoom: number }): Place[] {
  const z = Math.min(Math.max(Math.round(camera.zoom), minZoom), maxZoom);
  const n = 2 ** z;
  const [left, top] = toMap(camera, size, 0, 0);
  const [right, bottom] = toMap(camera, size, size.width, size.height);
  const at = (v: number): number => Math.min(Math.max(Math.floor(v * n), 0), n - 1);
  const places: Place[] = [];
  if (right <= 0 || left >= 1 || bottom <= 0 || top >= 1) return places;
  // An edge of the screen on that of a tile does not meet the tile beyond.
  const last = (v: number): number => Math.min(Math.max(Math.ceil(v * n) - 1, 0), n - 1);
  for (let y = at(top); y <= last(bottom); y++) for (let x = at(left); x <= last(right); x++) places.push([z, x, y]);
  const away = ([, x, y]: Place): number => (x + 0.5 - camera.x * n) ** 2 + (y + 0.5 - camera.y * n) ** 2;
  return places.sort((a, b) => away(a) - away(b));
}

/** What there is to draw. */
export interface Held {
  /** An entity may be in many of them, with one record. */
  readonly tiles: readonly Tile[];
  /** Whether every tile of the view is there, or failed. */
  readonly isSettled: boolean;
  /** Why a tile of the view is not there. */
  readonly failure: unknown;
}

interface Asked {
  readonly place: Place;
  readonly stop: AbortController;
  tile?: Tile | null;
  failure?: unknown;
}

const isDone = ({ tile, failure }: Asked): boolean => tile !== undefined || failure !== undefined;
const nameOf = (place: Place): string => place.join("/");
/** The columns of a tile are views of one buffer; a block that is not there has none of it. */
const bytesOf = ({ regions, nodes }: Tile): number => Math.max(regions.id.buffer.byteLength, nodes.id.buffer.byteLength);

export class Loader {
  readonly #source: Source;
  readonly #keepBytes: number;
  readonly #changed: () => void;
  /** The tiles of the view, by name. */
  #wanted = new Map<string, Asked>();
  /** Tiles that were read, the one used longest ago first: they stand in for those below them. */
  readonly #kept = new Map<string, Tile>();
  #keptBytes = 0;
  /** What was drawn before this view: it stays until the view is whole. */
  #before: readonly Tile[] = [];

  /** `changed` is called when `held` is another one. */
  constructor(source: Source, keepBytes: number, changed: () => void) {
    this.#source = source;
    this.#keepBytes = keepBytes;
    this.#changed = changed;
  }

  /** Asks for the tiles of this view, and leaves those that it does not need any more. */
  want(goal: Camera, size: Size): void {
    const old = this.#wanted;
    const wanted = new Map(tilesOf(goal, size, this.#source.about).map((place) => {
      const asked = old.get(nameOf(place));
      // A tile that failed is asked for again.
      return [nameOf(place), asked === undefined || asked.failure !== undefined ? { place, stop: new AbortController() } : asked];
    }));
    if (wanted.size === old.size && [...wanted].every(([name, asked]) => old.get(name) === asked)) return;
    // Through many views of which none gets whole, no more is held than what is kept.
    this.#before = this.held.tiles.filter((tile) => this.#kept.get(nameOf([tile.z, tile.x, tile.y])) === tile);
    this.#wanted = wanted;
    // The new ones first, so that a request which they share with one that is left goes on.
    for (const [name, asked] of wanted) if (old.get(name) !== asked) void this.#load(asked);
    for (const [name, asked] of old) if (wanted.get(name) !== asked) asked.stop.abort();
    this.#tell();
  }

  get held(): Held {
    const asked = [...this.#wanted.values()];
    const tiles = new Set(this.#before);
    for (const { place, tile } of asked) {
      const shown = tile ?? this.#above(place);
      if (shown !== undefined) tiles.add(shown);
    }
    return { tiles: [...tiles], isSettled: asked.every(isDone), failure: asked.find(({ failure }) => failure !== undefined)?.failure };
  }

  /** Leaves everything. */
  stop(): void {
    for (const { stop } of this.#wanted.values()) stop.abort();
  }

  async #load(asked: Asked): Promise<void> {
    try {
      asked.tile = await this.#nearest(asked.place, asked.stop.signal);
    } catch (e) {
      if (asked.stop.signal.aborted) return;
      asked.failure = e;
    }
    this.#tell();
  }

  /**
   * The tile, or where the map has none, the nearest one above it: the view is then inside the
   * region that covers that one (docs/spec/egmap.md § 3.5).
   */
  async #nearest([z, x, y]: Place, signal: AbortSignal): Promise<Tile | null> {
    for (let up = 0; z - up >= this.#source.about.minZoom; up++) {
      const above: Place = [z - up, x >>> up, y >>> up];
      const tile = this.#kept.get(nameOf(above)) ?? (await this.#source.tile(...above, signal));
      signal.throwIfAborted();
      if (tile !== null) return this.#keep(nameOf(above), tile);
    }
    return null;
  }

  /** The nearest tile above one, of those that are kept. */
  #above([z, x, y]: Place): Tile | undefined {
    for (let up = 1; up <= z; up++) {
      const name = nameOf([z - up, x >>> up, y >>> up]);
      const tile = this.#kept.get(name);
      if (tile !== undefined) return this.#keep(name, tile);
    }
    return undefined;
  }

  #keep(name: string, tile: Tile): Tile {
    if (this.#kept.delete(name)) this.#keptBytes -= bytesOf(tile);
    this.#kept.set(name, tile);
    this.#keptBytes += bytesOf(tile);
    for (const [oldest, old] of this.#kept) {
      if (this.#keptBytes <= this.#keepBytes) break;
      // The top one is above every other, so something always stands in.
      if (old.z === this.#source.about.minZoom) continue;
      this.#kept.delete(oldest);
      this.#keptBytes -= bytesOf(old);
    }
    return tile;
  }

  #tell(): void {
    if ([...this.#wanted.values()].every(isDone)) this.#before = [];
    this.#changed();
  }
}
