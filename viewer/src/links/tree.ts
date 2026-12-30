// SPDX-License-Identifier: Apache-2.0 OR MIT
// The map tree as the lines see it: what is drawn in a region, and from which scale the region
// is open (docs/spec/egmap.md § 3.8). It comes from the arrays of the regions, by whole chunks:
// a view asks for the insides of hundreds of regions, and their rows lie near each other.

import type { Values } from "../format/arrays.ts";
import { need } from "../format/bytes.ts";
import { Cache } from "../source/cache.ts";
import type { Source } from "../source/source.ts";
import { openFrom, type Amount } from "./rule.ts";

export interface Region {
  readonly id: number;
  readonly x: number;
  readonly y: number;
  readonly r: number;
  readonly kind: number;
  /** The map positions of its nodes, `to` not included. A summary has no node, and only how many are in it: there each is from 0 on. */
  readonly from: number;
  readonly to: number;
}

/** A region of which the children, by rank, are those `first` to `last`, `last` not included. */
export interface Holder extends Region {
  readonly first: number;
  readonly last: number;
}

export interface Child extends Region {
  readonly parent: number;
}

/** What is drawn in a region. */
export interface Inside {
  readonly region: Region;
  /** The nearest drawn region around it, 0 for none. */
  readonly around: number;
  readonly regions: readonly Child[];
  /** The nodes that none of these regions holds, as runs of map positions in their order. */
  readonly nodes: readonly (readonly [from: number, to: number])[];
  /** How many regions and nodes these are. */
  readonly members: number;
  /** The region, and those in it that are never drawn, whose children these are: each after the one around it. */
  readonly holders: readonly Holder[];
  /** The scale from which it is open. */
  readonly open: number;
}

/** Kinds of region (docs/spec/egmap.md § 3.2). */
export const AGGREGATE = 2;
export const SUBCOMMUNITY = 1;
/** Of the arrays of the regions, and of what was found in them. */
const KEPT_BYTES = 1 << 24;
const KEPT_REGIONS = 1 << 17;
/** Chunks that a search for the children of a region reads at once. */
const PROBES = 3;
/** So many regions are made together. */
const BLOCK = 64;
/** A region of more children has no lines: a file could name four thousand million. */
const MOST_CHILDREN = 1 << 20;

/** Whether a region is drawn: the two kinds that never are, in § 3.1. */
const isDrawn = (region: Region, kindAround: number, around: Region | null): boolean =>
  !(region.kind === AGGREGATE && kindAround === AGGREGATE) && !(around !== null && 10 * region.r > 9 * around.r);

export class Tree {
  readonly #source: Source;
  readonly #stop: AbortSignal;
  readonly #chunks = new Cache<Values>(KEPT_BYTES, (values) => (Array.isArray(values) ? 32 * values.length : values.byteLength));
  readonly #insides = new Cache<Inside>(KEPT_REGIONS, ({ regions }) => 1 + regions.length);

  constructor(source: Source, stop: AbortSignal) {
    this.#source = source;
    this.#stop = stop;
  }

  inside(id: number): Promise<Inside> {
    return this.#insides.get(String(id), () => this.#read(id));
  }

  /**
   * The outermost drawn region that holds the node at a map position, 0 for none: it is what one
   * sees before any zoom. One that has every node counts only where nothing smaller is inside it.
   */
  async homeOf(position: number): Promise<number> {
    for (let id = 0; ;) {
      const inner = (await this.inside(id)).regions.find(({ from, to }) => from <= position && position < to);
      if (inner === undefined) return id;
      if (inner.to - inner.from < this.#source.about.nodes) return inner.id;
      ({ id } = inner);
    }
  }

  /** The ids of the children of a region, drawn or not: the first one, and the one after the last. */
  children(id: number): Promise<[first: number, last: number]> {
    return Promise.all([this.#firstIn(id), this.#firstIn(id + 1)]);
  }

  /** The regions that hold this one, drawn or not, from the outermost in, and itself; none for the root. */
  async path(id: number): Promise<number[]> {
    const path: number[] = [];
    for (; id > 0; id = await this.#parent(id)) path.push(id);
    return path.reverse();
  }

  /** The same for the innermost region that holds the node at a map position. */
  async pathTo(position: number): Promise<number[]> {
    const path: number[] = [];
    for (let id = 0; ;) {
      let [low, high] = await this.children(id);
      const last = high;
      // The nodes of the children follow each other in their order.
      while (low < high) {
        const middle = (low + high) >>> 1;
        if ((await this.region(middle)).to <= position) low = middle + 1;
        else high = middle;
      }
      if (low === last || (await this.region(low)).from > position) return path;
      path.push(id = low);
    }
  }

  async isDrawn(id: number): Promise<boolean> {
    return (await this.#nearest(id))?.id === id;
  }

  async region(id: number): Promise<Region> {
    return (await this.#regions(id, id + 1))[0]!;
  }

  /** Many of them, by blocks: a row can have hundreds of thousands. */
  async regions(ids: readonly number[]): Promise<Region[]> {
    const blocks = new Map<number, Region[]>();
    await Promise.all([...new Set(ids.map((id) => Math.floor(id / BLOCK)))].map(async (block) => {
      blocks.set(block, await this.#regions(block * BLOCK, Math.min((block + 1) * BLOCK, this.#source.about.regions)));
    }));
    return ids.map((id) => blocks.get(Math.floor(id / BLOCK))![id % BLOCK]!);
  }

  /** The values `from` to `to` of an array, by the whole chunks that are kept. */
  async values(array: string, from: number, to: number): Promise<Amount[]> {
    const { chunk } = this.#source.about.arrays.get(array)!;
    const first = Math.floor(from / chunk);
    const chunks = await Promise.all(
      Array.from({ length: Math.ceil(to / chunk) - first }, (_, i) => this.#chunk(array, first + i)));
    return Array.from({ length: to - from }, (_, i) =>
      chunks[Math.floor((from + i) / chunk) - first]![(from + i) % chunk]!);
  }

  #chunk(array: string, i: number): Promise<Values> {
    const { chunk, count } = this.#source.about.arrays.get(array)!;
    // The signal goes to the loads alone: a view asks thousands of times for what is kept, and
    // with a listener for each, one more costs a look at all of them.
    return this.#chunks.get(`${array} ${i}`, () =>
      this.#source.values(array, i * chunk, Math.min((i + 1) * chunk, count), this.#stop));
  }

  async #read(id: number): Promise<Inside> {
    const [[region], nearest] = (await Promise.all([
      this.#regions(id, id + 1), id === 0 ? null : this.#parent(id).then((parent) => this.#nearest(parent)),
      // Where its children are, which is needed next.
      this.#firstIn(id), this.#firstIn(id + 1),
    ])) as [[Region], Region | null, number, number];
    const inside = { regions: [] as Child[], nodes: [] as [number, number][], holders: [] as Holder[] };
    // The root is not drawn, so nothing fills it.
    await this.#gather(region, id === 0 ? null : region, inside);
    inside.regions.sort((a, b) => a.id - b.id);
    inside.nodes.sort(([a], [b]) => a - b);
    inside.holders.sort((a, b) => a.id - b.id);
    const members = inside.nodes.reduce((sum, [from, to]) => sum + to - from, inside.regions.length);
    const own = openFrom(region.r, members, inside.regions.length === 0);
    const around = nearest?.id ?? 0;
    // Each way up ends: a parent comes before its child.
    const open = id === 0 ? own : Math.max(own, (await this.inside(around)).open);
    return { region, around, ...inside, members, open };
  }

  /** Puts what `holder` holds into `into`, and in the place of a child that is never drawn, what that holds. */
  async #gather(
    holder: Region, drawn: Region | null, into: { regions: Child[]; nodes: [number, number][]; holders: Holder[] },
  ): Promise<void> {
    const [from, to] = await this.children(holder.id);
    need(to - from <= MOST_CHILDREN, `array regions.parent: region ${holder.id} has more than ${MOST_CHILDREN} children`);
    const children = await this.#regions(from, to);
    into.holders.push({ ...holder, first: from, last: to });
    const rest = children.at(-1)?.to ?? holder.from;
    need(rest <= holder.to, `array regions.nodes: the children of region ${holder.id} have more nodes than it`);
    if (rest < holder.to && this.#hasNodes) into.nodes.push([rest, holder.to]);
    await Promise.all(children.map(async (child) => {
      if (isDrawn(child, holder.kind, drawn)) into.regions.push({ ...child, parent: holder.id });
      else await this.#gather(child, drawn, into);
    }));
  }

  /** The nearest drawn region that is this one or around it; null for none. */
  async #nearest(id: number): Promise<Region | null> {
    if (id === 0) return null;
    const parent = await this.#parent(id);
    const [[region], [holder], around] = (await Promise.all([
      this.#regions(id, id + 1), this.#regions(parent, parent + 1), this.#nearest(parent),
    ])) as [[Region], [Region], Region | null];
    return isDrawn(region, holder.kind, around) ? region : around;
  }

  get #hasNodes(): boolean {
    return this.#source.about.arrays.has("regions.first");
  }

  async #parent(id: number): Promise<number> {
    const parent = Number((await this.values("regions.parent", id, id + 1))[0]);
    need(parent < id, `array regions.parent: ${parent}, the parent of ${id}, does not come before it`);
    return parent;
  }

  /** The first region but the root whose parent is `id` or a later one: the parents never decrease. */
  async #firstIn(id: number): Promise<number> {
    const { regions, arrays } = this.#source.about;
    const { chunk } = arrays.get("regions.parent")!;
    // A child comes after its parent.
    let [low, high] = [Math.min(id + 1, regions), regions];
    while (low < high) {
      // Several chunks at once: a server takes longer to answer than to send them.
      const [first, last] = [Math.floor(low / chunk), Math.floor((high - 1) / chunk)];
      const probes = new Set(Array.from({ length: PROBES }, (_, i) => first + Math.floor(((i + 1) * (last - first + 1)) / (PROBES + 1))));
      const read = await Promise.all([...probes].map(async (at) => ({ start: at * chunk, parents: (await this.#chunk("regions.parent", at)) as Uint32Array })));
      for (const { start, parents } of read) {
        let [from, to] = [Math.max(low, start), Math.min(high, start + parents.length)];
        if (from >= to) continue;
        if (parents[to - 1 - start]! < id) low = to;
        else if (parents[from - start]! >= id) high = from;
        else {
          while (from < to) {
            const at = Math.floor((from + to) / 2);
            if (parents[at - start]! < id) from = at + 1;
            else to = at;
          }
          return from;
        }
      }
    }
    return low;
  }

  async #regions(from: number, to: number): Promise<Region[]> {
    const [discs, kinds, firsts, counts] = await Promise.all([
      this.values("regions.disc", 3 * from, 3 * to), this.values("regions.kind", from, to),
      this.#hasNodes ? this.values("regions.first", from, to) : [], this.values("regions.nodes", from, to),
    ]);
    return kinds.map((kind, i) => {
      const [x, y, r] = discs.slice(3 * i, 3 * i + 3).map(Number) as [number, number, number];
      const first = Number(firsts[i] ?? 0);
      const end = first + Number(counts[i]);
      need(r > 0, `array regions.disc: the radius of region ${from + i} is not above 0`);
      need(end > first, `array regions.nodes: region ${from + i} has no node`);
      need(end <= this.#source.about.nodes, `array regions.first: region ${from + i} ends after the last node`);
      return { id: from + i, x, y, r, kind: Number(kind), from: first, to: end };
    });
  }
}
