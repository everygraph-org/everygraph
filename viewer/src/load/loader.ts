// SPDX-License-Identifier: Apache-2.0 OR MIT
// The tiles that a view needs: which they are, asked for, left again, and what stands in for
// one that is not there yet.

import { bytesOf, type Tile } from "../format/tile.ts";
import { mayPass } from "../source/bytes.ts";
import { Shared } from "../source/shared.ts";
import type { Source } from "../source/source.ts";
import { toMap, type Camera, type Size } from "../view/view.ts";

export type Place = readonly [z: number, x: number, y: number];

/** The nearest whole zoom that the map has. */
const zoomOf = ({ zoom }: Camera, maxZoom: number): number => Math.min(Math.max(Math.round(zoom), 0), maxZoom);

/** The tiles of a view: those of the nearest whole zoom that it meets, the one in the middle first. */
export function tilesOf(camera: Camera, size: Size, { maxZoom }: { maxZoom: number }): Place[] {
  const z = zoomOf(camera, maxZoom);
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
  /** The whole zoom of the view that they are for, and what of the map its tiles are, from the top left to the bottom right. */
  readonly zoom: number;
  readonly area: readonly [left: number, top: number, right: number, bottom: number];
  /** Whether every tile of the view is there, or failed. */
  readonly isSettled: boolean;
  /** Why a tile of the view is not there, also while it is asked for again. */
  readonly failure: unknown;
  /** Whether a tile failed that may come if it is asked for again. */
  readonly isMissing: boolean;
}

interface Asked {
  readonly place: Place;
  readonly stop: AbortController;
  tile?: Tile;
  failure?: unknown;
  /** Why it did not come the last time. */
  readonly before?: unknown;
}

const isDone = ({ tile, failure }: Asked): boolean => tile !== undefined || failure !== undefined;
const nameOf = (place: Place): string => place.join("/");

export class Loader {
  readonly #source: Source;
  readonly #top: Tile;
  readonly #keepBytes: number;
  readonly #changed: () => void;
  #zoom = 0;
  /** The tiles of the view, by name. */
  #wanted = new Map<string, Asked>();
  /** Those who wait for one tile share it: an answer of the source is a copy of its own. */
  readonly #reading = new Map<string, Shared<Tile | null>>();
  /** Tiles that were read, the one used longest ago first: they stand in for those below them. */
  readonly #kept = new Map<string, Tile>();
  #keptBytes = 0;
  /** What was drawn before this view: it stays until the view is whole. */
  #before: readonly Tile[] = [];

  /** `top` is the tile of zoom 0, above every other. `changed` is called when `held` is another one. */
  constructor(source: Source, top: Tile, keepBytes: number, changed: () => void) {
    this.#source = source;
    this.#top = top;
    this.#keepBytes = keepBytes;
    this.#changed = changed;
  }

  /** Asks for the tiles of this view, again for those that failed and may come, and leaves those that it does not need any more. Says whether it has another tile than the view before. */
  want(goal: Camera, size: Size): boolean {
    const old = this.#wanted;
    const wanted = new Map(tilesOf(goal, size, this.#source.about).map((place) => {
      const asked = old.get(nameOf(place));
      const isKept = asked !== undefined && !mayPass(asked.failure);
      return [nameOf(place), isKept ? asked : { place, stop: new AbortController(), before: asked?.failure }];
    }));
    if (wanted.size === old.size && [...wanted].every(([name, asked]) => old.get(name) === asked)) return false;
    // Through many views of which none gets whole, no more is held than what is kept.
    this.#before = this.held.tiles.filter((tile) => this.#kept.get(nameOf([tile.z, tile.x, tile.y])) === tile);
    this.#wanted = wanted;
    this.#zoom = zoomOf(goal, this.#source.about.maxZoom);
    // The new ones first, so that a tile which they share with one that is left is still read.
    for (const [name, asked] of wanted) if (old.get(name) !== asked) void this.#load(asked);
    for (const [name, asked] of old) if (wanted.get(name) !== asked) asked.stop.abort();
    this.#tell();
    return [...wanted.keys()].some((name) => !old.has(name));
  }

  get held(): Held {
    const asked = [...this.#wanted.values()];
    const tiles = new Set(this.#before);
    for (const { place, tile } of asked) tiles.add(tile ?? this.#above(place));
    return {
      tiles: [...tiles], zoom: this.#zoom, area: this.#area(), isSettled: asked.every(isDone), isMissing: asked.some(({ failure }) => mayPass(failure)),
      failure: asked.filter(({ tile }) => tile === undefined).map(({ failure, before }) => failure ?? before).find((e) => e !== undefined),
    };
  }

  #area(): Held["area"] {
    const places = [...this.#wanted.values()].map(({ place }) => place);
    const [xs, ys, n] = [places.map(([, x]) => x), places.map(([, , y]) => y), 2 ** this.#zoom];
    return [Math.min(...xs) / n, Math.min(...ys) / n, (Math.max(...xs) + 1) / n, (Math.max(...ys) + 1) / n];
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
   * The tile, or where the map has none, the nearest one above it, which has all that would be
   * in it (docs/spec/egmap.md § 3.5).
   */
  async #nearest([z, x, y]: Place, signal: AbortSignal): Promise<Tile> {
    for (let up = 0; up < z; up++) {
      const above: Place = [z - up, x >>> up, y >>> up];
      const tile = this.#kept.get(nameOf(above)) ?? (await this.#read(above, signal));
      signal.throwIfAborted();
      if (tile !== null) return this.#keep(nameOf(above), tile);
    }
    return this.#top;
  }

  #read(place: Place, signal: AbortSignal): Promise<Tile | null> {
    const name = nameOf(place);
    let reading = this.#reading.get(name);
    if (reading === undefined) {
      reading = new Shared((stop) => this.#source.tile(...place, stop), () => this.#reading.delete(name));
      this.#reading.set(name, reading);
    }
    return reading.join(signal);
  }

  /** The nearest tile above one, of those that are here. */
  #above([z, x, y]: Place): Tile {
    for (let up = 1; up < z; up++) {
      const name = nameOf([z - up, x >>> up, y >>> up]);
      const tile = this.#kept.get(name);
      if (tile !== undefined) return this.#keep(name, tile);
    }
    return this.#top;
  }

  /** Puts a tile last of those that will be dropped. */
  #keep(name: string, tile: Tile): Tile {
    if (!this.#kept.delete(name)) this.#keptBytes += bytesOf(tile);
    this.#kept.set(name, tile);
    return tile;
  }

  /** Drops what was used longest ago, but none of the view's own: one that is dropped may be read again. */
  #trim(): void {
    const used = new Set([...this.#wanted.values()].map(({ tile }) => tile));
    for (const [name, tile] of this.#kept) {
      if (this.#keptBytes <= this.#keepBytes) break;
      if (used.has(tile)) continue;
      this.#kept.delete(name);
      this.#keptBytes -= bytesOf(tile);
    }
  }

  #tell(): void {
    this.#trim();
    if ([...this.#wanted.values()].every(isDone)) this.#before = [];
    this.#changed();
  }
}
