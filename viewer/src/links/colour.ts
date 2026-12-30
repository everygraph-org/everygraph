// SPDX-License-Identifier: Apache-2.0 OR MIT
// The colours of a map that no tile has: the hues of the groups of a deeper level, and those of the
// values of a layer. They are made for each tile that the view has, as far as the file is read.

import type { Tile } from "../format/tile.ts";
import { Cache } from "../source/cache.ts";
import type { Source } from "../source/source.ts";
import type { Span } from "./contents.ts";
import { COLOURED, huesOf, NEUTRAL } from "./hues.ts";
import { Known, type AnyKnown } from "./known.ts";
import { kindOf } from "./names.ts";
import type { Amount } from "./rule.ts";
import type { Thing } from "./things.ts";
import { partsOf } from "./together.ts";
import type { Tree } from "./tree.ts";
import {
  binsOf, colourOfSummed, colourOfValue, entriesOf, joined, mostIn, positionsIn, scaleOf, summedNodes, summedOf, valuesOf, type Entry, type Scale, type Summed,
} from "./values.ts";

/** The colour of each region and node of a tile, by its row. */
export interface Painted {
  readonly regions: ArrayLike<number>;
  readonly nodes: ArrayLike<number>;
}

/** What the colours of a layer stand for, with how many nodes of some there are in each. */
export interface Key {
  readonly scale: Scale;
  readonly summed: Summed;
  readonly entries: readonly Entry[];
  /** The entry that most of them are in; null where none has a value or the file does not say it. */
  readonly most: Entry | null;
}

/** So many hues of children are kept, of every region whose children were asked for. */
const KEPT_HUES = 1 << 16;
const KEPT_SCALES = 16;

export class Colours {
  readonly #source: Source;
  readonly #tree: Tree;
  readonly #hues = new Cache<{ readonly first: number; readonly hues: ArrayLike<number> }>(KEPT_HUES, ({ hues }) => 1 + hues.length);
  readonly #scales = new Cache<Scale>(KEPT_SCALES, () => 1);
  /** By the choice and the tile. */
  readonly #painted: Known<Painted, string>;
  /** By the layer and the keys of the things; null where the file does not say it of them together. */
  readonly #keys: Known<Key | null, string>;
  /** What the next load is of. */
  #tile: Tile | null = null;
  #asked: { readonly things: readonly Thing[]; readonly spans: readonly Span[] | null } = { things: [], spans: null };

  constructor(source: Source, tree: Tree, changed: () => void) {
    [this.#source, this.#tree] = [source, tree];
    this.#painted = new Known((key, stop) => {
      const [tile, choice] = [this.#tile!, JSON.parse(key) as [number | string]];
      return typeof choice[0] === "number" ? this.byLevel(tile, choice[0]) : this.#byLayer(tile, choice[0], stop);
    }, changed);
    this.#keys = new Known((key, stop) => this.#keyOf((JSON.parse(key) as [string])[0], this.#asked.things, this.#asked.spans, stop), changed);
  }

  /** Those of a tile by a level, 1 for the groups at the top, or by a layer; undefined while they are not known. */
  of(tile: Tile, choice: number | string): Painted | undefined {
    if (choice === 1) return { regions: tile.regions.colour, nodes: tile.nodes.colour };
    this.#tile = tile;
    return this.#painted.get(JSON.stringify([choice, tile.z, tile.x, tile.y]));
  }

  /** What a layer says of the whole map, or of the nodes of these spans, which are those of the things together. */
  key(layer: string, things: readonly Thing[], spans: readonly Span[] | null): Key | null | undefined {
    this.#asked = { things, spans };
    return this.#keys.get(JSON.stringify([layer, things.map(({ key }) => key), spans]));
  }

  /** Asked for when the scene is made. */
  get painted(): AnyKnown {
    return this.#painted;
  }
  /** Asked for by the tools. */
  get keys(): AnyKnown {
    return this.#keys;
  }

  #scaleOf(name: string, stop: AbortSignal): Promise<Scale> {
    return this.#scales.get(name, (stop) => scaleOf(this.#source, name, this.#source.about.metadata.layers.get(name)!, stop), stop);
  }

  /** The hue of a region or of the one of the level that holds it; that of a region that is not split so far is its own. */
  async #hueOf(id: number, level: number): Promise<number> {
    const path = await this.#tree.path(id);
    const kinds = await this.#tree.regions(path);
    if (id === 0 || kinds.some(({ kind }) => kindOf(kind) !== "group")) return NEUTRAL;
    if (path.length < level) {
      const [first, last] = await this.#tree.children(id);
      if (last > first) return NEUTRAL;
    }
    const at = Math.min(level, path.length) - 1;
    const { first, hues } = await this.#huesIn(path[at - 1] ?? 0);
    return hues[path[at]! - first] ?? NEUTRAL;
  }

  #huesIn(parent: number): Promise<{ readonly first: number; readonly hues: ArrayLike<number> }> {
    return this.#hues.get(String(parent), async () => {
      const [first, last] = await this.#tree.children(parent);
      const children = await this.#tree.regions(Array.from({ length: Math.min(last - first, COLOURED) }, (_, i) => first + i));
      return { first, hues: huesOf(children.map(({ x, y, r, from, to, kind }) => ({ x, y, r, nodes: to - from, isNeutral: kindOf(kind) !== "group" }))) };
    });
  }

  /** Also those of the groups at the top, which a tile has already: a test holds the two together. */
  async byLevel({ regions, nodes }: Tile, level: number): Promise<Painted> {
    const ids = [...new Set([...regions.id, ...nodes.region])];
    const hues = new Map(await Promise.all(ids.map(async (id) => [id, await this.#hueOf(id, level)] as const)));
    return { regions: Array.from(regions.id, (id) => hues.get(id)!), nodes: Array.from(nodes.region, (id) => hues.get(id)!) };
  }

  async #byLayer({ regions, nodes }: Tile, name: string, stop: AbortSignal): Promise<Painted> {
    const layer = this.#source.about.metadata.layers.get(name)!;
    const [summed, values, scale] = await Promise.all([
      summedOf(this.#source, name, layer, [...regions.id], false, stop), this.#valuesIn(nodes.region, nodes.id, name, stop), this.#scaleOf(name, stop),
    ]);
    return { regions: summed.map((one) => colourOfSummed(scale, one)), nodes: values.map((value) => colourOfValue(scale, value)) };
  }

  /** The value of each node of a tile, by its row. */
  async #valuesIn(homes: Uint32Array, ids: Uint32Array, name: string, stop: AbortSignal): Promise<(Amount | null)[]> {
    const rows = new Map<number, number[]>();
    for (const [row, home] of homes.entries()) {
      if (!rows.has(home)) rows.set(home, []);
      rows.get(home)!.push(row);
    }
    const positions = new Array<number>(ids.length);
    await Promise.all([...rows].map(async ([home, rows]) => {
      const [region, [first, last]] = await Promise.all([this.#tree.region(home), this.#tree.children(home)]);
      const from = last > first ? (await this.#tree.region(last - 1)).to : region.from;
      rows.sort((a, b) => ids[a]! - ids[b]!);
      const found = await positionsIn(this.#source, rows.map((row) => ids[row]!), from, region.to, stop);
      for (const [i, row] of rows.entries()) positions[row] = found[i]!;
    }));
    return valuesOf(this.#source, name, this.#source.about.metadata.layers.get(name)!, positions, stop);
  }

  async #keyOf(name: string, things: readonly Thing[], spans: readonly Span[] | null, stop: AbortSignal): Promise<Key | null> {
    const layer = this.#source.about.metadata.layers.get(name)!;
    const scale = await this.#scaleOf(name, stop);
    const parts = spans && partsOf(things, spans);
    if (spans !== null && (parts === null || parts.length === 0)) return null;
    const [regions, nodes] = [parts?.filter(({ name: { kind } }) => kind === "region") ?? [], parts?.filter(({ name: { kind } }) => kind === "node") ?? []];
    const all = parts === null ? [scale.whole] : [
      ...(regions.length === 0 ? [] : await summedOf(this.#source, name, layer, regions.map(({ name: { id } }) => id), true, stop)),
      ...(nodes.length === 0 ? [] : [summedNodes(
        layer, await binsOf(this.#source, name, layer, stop), await valuesOf(this.#source, name, layer, nodes.map(({ from }) => from), stop),
      )]),
    ];
    const summed = joined(all);
    const entries = entriesOf(scale, summed);
    const counts = entries.map(({ nodes }) => nodes ?? 0);
    return { scale, summed, entries, most: entries[mostIn(counts)]?.nodes ? entries[mostIn(counts)]! : null };
  }
}
