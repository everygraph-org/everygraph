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
  /** The map positions of its nodes, `to` not included. */
  readonly from: number;
  readonly to: number;
}

/** A region of which the children, by rank, are those `from` to `to`, `to` not included. */
export interface Holder {
  readonly id: number;
  readonly from: number;
  readonly to: number;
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
  /** The region, and those in it that are never drawn, whose children these are. */
  readonly holders: readonly Holder[];
  /** The scale from which it is open. */
  readonly open: number;
}

/** A kind of region (docs/spec/egmap.md § 3.2). */
const AGGREGATE = 2;
/** Of the arrays of the regions, and of what was found in them. */
const KEPT_BYTES = 1 << 24;
const KEPT_REGIONS = 1 << 17;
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
    return this.#insides.get(String(id), () => this.#read(id), this.#stop);
  }

  /** The nearest drawn region that is this one or around it, 0 for none. */
  async drawnAt(id: number): Promise<number> {
    return (await this.#nearest(id))?.id ?? 0;
  }

  /** The largest scale from which this region, or a drawn one in it, is open. */
  async allOpen(id: number): Promise<number> {
    const { open, regions } = await this.inside(id);
    return Math.max(open, ...(await Promise.all(regions.map((region) => this.allOpen(region.id)))));
  }

  /** The values `from` to `to` of an array of the regions. */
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
    return this.#chunks.get(`${array} ${i}`, (stop) =>
      this.#source.values(array, i * chunk, Math.min((i + 1) * chunk, count), stop), this.#stop);
  }

  async #read(id: number): Promise<Inside> {
    const [region] = (await this.#regions(id, id + 1)) as [Region];
    const nearest = id === 0 ? null : await this.#nearest(await this.#parent(id));
    const inside = { regions: [] as Child[], nodes: [] as [number, number][], holders: [] as Holder[] };
    // The root is not drawn, so nothing fills it.
    await this.#gather(region, id === 0 ? null : region, inside);
    inside.regions.sort((a, b) => a.id - b.id);
    inside.nodes.sort(([a], [b]) => a - b);
    const members = inside.nodes.reduce((sum, [from, to]) => sum + to - from, inside.regions.length);
    const own = openFrom(region.r, members, inside.regions.length === 0);
    const around = nearest?.id ?? 0;
    // Each way up ends: a parent comes before its child.
    const open = id === 0 ? own : Math.max(own, (await this.inside(around)).open);
    return { region, around, ...inside, open };
  }

  /** Puts what `holder` holds into `into`, and in the place of a child that is never drawn, what that holds. */
  async #gather(
    holder: Region, drawn: Region | null, into: { regions: Child[]; nodes: [number, number][]; holders: Holder[] },
  ): Promise<void> {
    const from = await this.#firstIn(holder.id);
    const to = await this.#firstIn(holder.id + 1);
    need(to - from <= MOST_CHILDREN, `array regions.parent: region ${holder.id} has more than ${MOST_CHILDREN} children`);
    const children = await this.#regions(from, to);
    into.holders.push({ id: holder.id, from, to });
    const rest = children.at(-1)?.to ?? holder.from;
    need(rest <= holder.to, `array regions.nodes: the children of region ${holder.id} have more nodes than it`);
    if (rest < holder.to) into.nodes.push([rest, holder.to]);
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
      const middle = Math.floor((low + high) / 2);
      const start = middle - (middle % chunk);
      const parents = (await this.#chunk("regions.parent", start / chunk)) as Uint32Array;
      const [from, to] = [Math.max(low, start), Math.min(high, start + parents.length)];
      if (parents[to - 1 - start]! < id) low = to;
      else if (parents[from - start]! >= id) high = from;
      else {
        [low, high] = [from, to];
        while (low < high) {
          const at = Math.floor((low + high) / 2);
          if (parents[at - start]! < id) low = at + 1;
          else high = at;
        }
      }
    }
    return low;
  }

  async #regions(from: number, to: number): Promise<Region[]> {
    const [discs, kinds, firsts, counts] = await Promise.all([
      this.values("regions.disc", 3 * from, 3 * to), this.values("regions.kind", from, to),
      this.values("regions.first", from, to), this.values("regions.nodes", from, to),
    ]);
    return kinds.map((kind, i) => {
      const [x, y, r] = discs.slice(3 * i, 3 * i + 3).map(Number) as [number, number, number];
      const first = Number(firsts[i]);
      const end = first + Number(counts[i]);
      need(r > 0, `array regions.disc: the radius of region ${from + i} is not above 0`);
      need(end > first, `array regions.nodes: region ${from + i} has no node`);
      need(end <= this.#source.about.nodes, `array regions.first: region ${from + i} ends after the last node`);
      return { id: from + i, x, y, r, kind: Number(kind), from: first, to: end };
    });
  }
}
