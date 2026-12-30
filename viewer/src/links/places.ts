// SPDX-License-Identifier: Apache-2.0 OR MIT
// What a map says of its regions and nodes, whatever joins them: what they are called, which are
// around a place, and what is at the top. A summary has this and no line.

import type { Tile } from "../format/tile.ts";
import type { Source } from "../source/source.ts";
import type { Called } from "../words.ts";
import type { Amounts } from "./amounts.ts";
import { Colours, type Key, type Painted } from "./colour.ts";
import type { Span } from "./contents.ts";
import { positionOf } from "./ids.ts";
import { Known, type AnyKnown } from "./known.ts";
import type { Area, Drawn, LineLayer, Lit, Name, Overview, Placed, Tiles } from "./line.ts";
import { calledNode, calledRegion, mainsOf, splitOf, type Main, type Split } from "./names.ts";
import { overviewOf, placed } from "./overview.ts";
import { findersOf, type Finder } from "./search.ts";
import type { Sums } from "./sums.ts";
import { besideOf, findThing, nextTo, thingOf, type Thing, type Way } from "./things.ts";
import { togetherOf, type Together } from "./together.ts";
import { Tree, type Inside } from "./tree.ts";

export class Places implements LineLayer {
  protected readonly ended = new AbortController();
  protected readonly tree: Tree;
  protected readonly insides: Known<Inside>;
  readonly #nodes: number;
  /** For what is said of them outside their tiles. */
  readonly #called: Readonly<Record<Name["kind"], Known<Called>>>;
  readonly #homes: Known<number>;
  readonly #mains: Known<readonly Main[]>;
  readonly #splits: Known<Split | null>;
  readonly #things: Readonly<Record<Name["kind"], Known<Thing>>>;
  /** Of the last selection, by its keys and its nodes. */
  readonly #together: Known<Together, string>;
  #asked: { readonly things: readonly Thing[]; readonly spans: readonly Span[] } = { things: [], spans: [] };
  readonly #source: Source;
  readonly #colours: Colours;
  readonly finders: readonly Finder[];
  /** Under the number 0. */
  readonly #overview: Known<Overview>;

  /** `amounts` is null for a map without links. */
  constructor(source: Source, amounts: Amounts | null, changed: () => void) {
    const tree = this.tree = new Tree(source, this.ended.signal);
    this.#nodes = source.about.nodes;
    this.#source = source;
    this.insides = new Known((id) => tree.inside(id), changed);
    this.#colours = new Colours(source, tree, changed);
    this.finders = findersOf(source);
    this.#called = {
      region: new Known((id, stop) => calledRegion(source, tree, id, stop), changed),
      node: new Known((id, stop) => calledNode(source, id, stop), changed),
    };
    this.#homes = new Known(async (id, stop) => tree.homeOf(await positionOf(source, id, stop)), changed);
    this.#mains = new Known((id, stop) => mainsOf(source, tree, id, stop), changed);
    this.#splits = new Known((id) => splitOf(source, tree, id), changed);
    const thing = (kind: Name["kind"]): Known<Thing> => new Known((id, stop) => thingOf(source, tree, { kind, id }, stop), changed);
    this.#things = { region: thing("region"), node: thing("node") };
    this.#together = new Known((_, stop) => togetherOf(source, tree, amounts, this.#asked.things, this.#asked.spans, stop), changed);
    this.#overview = new Known((_, stop) => overviewOf(source, tree, amounts, stop), changed);
  }

  of(_: Tiles): Drawn {
    return { lines: [], bandsEnd: new Map(), loops: [] };
  }
  lit(_what: Name | readonly [Name, Name] | null, _box: Area, _zoom: number): Lit | null {
    return null;
  }
  sums(_box: Area, _zoom: number): Sums | null {
    return null;
  }

  get overview(): Overview | null | undefined {
    return this.#nodes === 0 ? null : this.#overview.get(0);
  }

  called({ kind, id }: Name): Called | undefined {
    return this.#called[kind].get(id);
  }

  homeOf(node: number): number | undefined {
    return this.#homes.get(node);
  }

  mains(id: number): readonly Main[] | undefined {
    return this.#mains.get(id);
  }

  split(id: number): Split | null | undefined {
    return this.#splits.get(id);
  }

  thing({ kind, id }: Name): Thing | undefined {
    return this.#things[kind].get(id);
  }

  together(things: readonly Thing[], spans: readonly Span[]): Together | undefined {
    this.#asked = { things, spans };
    return this.#together.get(`${things.map(({ key }) => key).join()} ${spans.join()}`);
  }

  painted(tile: Tile, choice: number | string): Painted | undefined {
    return this.#colours.of(tile, choice);
  }

  key(layer: string, things: readonly Thing[], spans: readonly Span[] | null): Key | null | undefined {
    return this.#colours.key(layer, things, spans);
  }

  next(name: Name, way: Way): Promise<Thing | null> {
    return nextTo(this.#source, this.tree, name, way, this.ended.signal);
  }

  beside(name: Name): Promise<readonly Placed["at"][]> {
    return besideOf(this.#source, this.tree, name, this.ended.signal);
  }

  find(key: string): Promise<Thing | null> {
    return findThing(this.#source, this.tree, key, this.ended.signal);
  }

  way({ x, y }: { readonly x: number; readonly y: number }, least: number, shown: readonly number[]): readonly Placed[] | undefined {
    const way: Placed[] = [];
    for (let id = 0; this.#nodes > 0;) {
      const inside = this.insides.get(id);
      if (inside === undefined) return undefined;
      // The first holder is the region itself.
      way.push(...inside.holders.slice(1).filter((one) => shown.includes(one.id) && one.r >= least && Math.hypot(one.x - x, one.y - y) <= one.r).map(placed));
      const next = inside.regions.find((region) => region.r >= least && Math.hypot(region.x - x, region.y - y) <= region.r);
      if (next === undefined || next.to - next.from === 1) break;
      // One that has every node is the whole map.
      if (next.to - next.from < this.#nodes) way.push(placed(next));
      ({ id } = next);
    }
    return way;
  }

  begin(): void {
    for (const known of this.#asides) known.begin();
  }
  sweep(isSceneNew: boolean): boolean {
    return [...this.#asides, ...(isSceneNew ? [this.#colours.painted] : [])].map((known) => known.sweep()).includes(true);
  }

  protected get all(): readonly AnyKnown[] {
    return [this.#overview, this.#colours.painted, ...this.#asides];
  }
  /** All that the tools ask for after each picture, and the pointer: it is forgotten when they do not. */
  get #asides(): readonly AnyKnown[] {
    return [this.insides, this.#homes, this.#mains, this.#splits, this.#together, ...Object.values(this.#called), ...Object.values(this.#things), this.#colours.keys];
  }
  get isSettled(): boolean {
    return this.all.every((known) => known.isSettled);
  }
  get isMissing(): boolean {
    return this.all.some((known) => known.isMissing);
  }
  get failure(): unknown {
    return this.all.find(({ failure }) => failure !== undefined)?.failure;
  }
  retry(): void {
    for (const known of this.all) known.retry();
  }
  stop(): void {
    this.ended.abort();
    for (const known of this.all) known.stop();
  }
}
