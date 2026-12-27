// SPDX-License-Identifier: Apache-2.0 OR MIT
// The lines of the tiles that a view has: the rule of docs/spec/egmap.md § 3.8 on what the
// arrays say of the regions there. A line is in the list when both of its ends are in the
// tiles; what it is, and from which zoom, does not depend on them.

import { CLOSER } from "../format/directory.ts";
import { NEVER, type Tile } from "../format/tile.ts";
import type { Source } from "../source/source.ts";
import { Amounts, type Joint } from "./amounts.ts";
import { contentsOf, type Contents, type Joined } from "./contents.ts";
import { Known } from "./known.ts";
import { ABOVE, type End, type Line, type LineLayer, type LineRule } from "./line.ts";
import { bowOf, LINK_BOW, rank, type Amount } from "./rule.ts";
import { Tree, type Inside } from "./tree.ts";

/** An end that the tiles have. */
interface Present {
  readonly end: End;
  /** The scale from which it is drawn. */
  readonly from: number;
  readonly depth: number;
}

interface Ordered {
  readonly pair: Joined;
  readonly room: number;
  readonly linksRoom: number;
  readonly bow: number;
  readonly ink: number;
}
interface Group extends Contents {
  readonly order: readonly Ordered[];
}

/** Two regions of more nodes together keep their band. */
const MOST_NODES = 16_384;
/** A region is open when its members are large enough, and it has two of them at least. */
const LEAST_OPEN_PX = 12;
const WIDTH = { least: 1.5, tenfold: 0.8, most: 4.5 } as const;
const INK = { least: 0.25, most: 0.9, equal: 0.55 } as const;

const scaleAt = (zoom: number): number => 256 * 2 ** zoom;
const zoomAt = (scale: number): number => (scale === Infinity ? NEVER : Math.log2(scale / 256));

/** The ink of an amount among those from `least` to `most`. */
const inkOf = (amount: Amount, least: Amount, most: Amount): number => {
  const [w, low, high] = [amount, least, most].map((v) => Math.sqrt(Number(v))) as [number, number, number];
  return low < high ? INK.least + ((INK.most - INK.least) * (w - low)) / (high - low) : INK.equal;
};

/** The lines of every open region of a map. */
export const everyLine: LineRule = (source, changed) => {
  const amounts = Amounts.of(source);
  return amounts === null
    ? { of: () => [], isSettled: true, isMissing: false, failure: undefined, retry() {}, stop() {} }
    : new Layer(source, amounts, changed);
};

class Layer implements LineLayer {
  readonly #maxZoom: number;
  readonly #stop = new AbortController();
  readonly #insides: Known<Inside>;
  readonly #groups: Known<Group>;
  /** Of a region, the scale from which all in it is open. */
  readonly #allOpen: Known<number>;
  readonly #least: number;
  readonly #most: number;
  /** The amounts of the links of the map. */
  readonly #links: { readonly least: Amount; readonly most: Amount };

  constructor(source: Source, amounts: Amounts, changed: () => void) {
    this.#maxZoom = source.about.maxZoom;
    const tree = new Tree(source, this.#stop.signal);
    this.#insides = new Known((id) => tree.inside(id), changed);
    this.#allOpen = new Known((id) => tree.allOpen(id), changed);
    this.#groups = new Known(async (id, stop) =>
      ordered(await contentsOf(source, tree, amounts, await tree.inside(id), stop)), changed);
    const { between_nodes: links, between_regions: bands } = amounts.counted;
    const extents = [links, bands].filter((extent) => extent !== null);
    this.#least = Math.min(...extents.map(({ least }) => Number(least)));
    this.#most = Math.max(...extents.map(({ most }) => Number(most)));
    this.#links = links ?? { least: 0, most: 0 };
  }

  of(tiles: readonly Tile[], zoom: number): readonly Line[] {
    // A line starts to come half a zoom before it is whole.
    const limit = scaleAt(zoom === this.#maxZoom ? zoom + CLOSER : zoom + 1);
    const here = presentIn(tiles);
    const insides = this.#open(here, limit);
    const lines: Line[] = [];
    const [nodes, untilOf] = [new Map<number, { at: Present; home: Inside }>(), new Map<string, number>()];
    const groups: Group[] = [];
    for (const inside of insides.values()) {
      const { regions, holders, region: { id }, open } = inside;
      const members = regions.filter((region) => here.regions.has(region.id)).length
        + holders.reduce((sum, holder) => sum + (here.nodesIn.get(holder.id) ?? 0), 0);
      // Nothing joins one thing in the view.
      if (open > limit || members < 2) continue;
      const group = this.#groups.get(id);
      if (group === undefined) continue;
      groups.push(group);
      const ends = [...regions.map((region) => here.regions.get(region.id)), ...group.ids.map((node) => here.nodes.get(node))];
      const keys = [...regions.map((region) => `r${region.id}`), ...group.nodes.map((position) => `n${position}`)];
      for (const [i, position] of group.nodes.entries()) {
        const at = ends[regions.length + i];
        if (at !== undefined) nodes.set(position, { at, home: inside });
      }
      const depth = id === 0 ? 0 : here.regions.get(id)?.depth ?? Math.min(...ends.map((end) => end?.depth ?? ABOVE)) - 1;
      for (const { pair, room, linksRoom, bow, ink } of group.order) {
        const [a, b] = [ends[pair.a], ends[pair.b]];
        if (a === undefined || b === undefined) continue;
        const first = Math.max(room, open, a.from, b.from);
        let until = Infinity;
        if (pair.a < regions.length && linksRoom <= limit) {
          until = Math.max(first, linksRoom, this.#allOpenIn(inside, pair));
          if (until <= limit) untilOf.set(`${keys[pair.a]} ${keys[pair.b]}`, until);
        }
        if (first <= limit && first < until) lines.push(this.#line(a, b, pair, { first, until, bow, ink, depth }));
      }
    }
    this.#linksOfBands(groups, insides, nodes, untilOf, lines);
    for (const known of [this.#insides, this.#groups, this.#allOpen]) known.sweep();
    return lines.sort((a, b) => a.depth - b.depth || a.ink - b.ink || a.width - b.width);
  }

  get isSettled(): boolean {
    return [this.#insides, this.#groups, this.#allOpen].every((known) => known.isSettled);
  }
  get isMissing(): boolean {
    return [this.#insides, this.#groups, this.#allOpen].some((known) => known.isMissing);
  }
  get failure(): unknown {
    return this.#insides.failure ?? this.#groups.failure ?? this.#allOpen.failure;
  }
  retry(): void {
    for (const known of [this.#insides, this.#groups, this.#allOpen]) known.retry();
  }
  stop(): void {
    this.#stop.abort();
    // Twice, since the first one says that nobody has asked since.
    for (const known of [this.#insides, this.#groups, this.#allOpen, this.#insides, this.#groups, this.#allOpen]) known.sweep();
  }

  /** The regions of the tiles that can be open by `limit`, and all that are around them. */
  #open({ regions }: Here, limit: number): Map<number, Inside> {
    const found = new Map<number, Inside>();
    const ways = [0, ...[...regions.values()].filter(({ end, count }) => end.r * limit >= LEAST_OPEN_PX && count > 1).map(({ end }) => end.id)];
    for (let id of ways) {
      while (!found.has(id)) {
        const inside = this.#insides.get(id);
        if (inside === undefined) break;
        found.set(id, inside);
        id = inside.around;
      }
    }
    return found;
  }

  /** The scale from which all in the two members of a band is open; never while it is not known. */
  #allOpenIn({ regions }: Inside, { a, b }: Joined): number {
    const ends = [a, b].flatMap((i) => regions[i] ?? []);
    if (ends.reduce((sum, { from, to }) => sum + to - from, 0) > MOST_NODES) return Infinity;
    return Math.max(...ends.map(({ id }) => this.#allOpen.get(id) ?? Infinity));
  }

  /** The links of the bands that give way, from the rows of the nodes that are here. */
  #linksOfBands(
    groups: readonly Group[], insides: ReadonlyMap<number, Inside>, nodes: ReadonlyMap<number, { at: Present; home: Inside }>,
    untilOf: ReadonlyMap<string, number>, into: Line[],
  ): void {
    if (untilOf.size === 0) return;
    for (const { from, starts, targets, joint } of groups.flatMap(({ rows }) => rows)) {
      for (let row = 0; row + 1 < starts.length; row++) {
        const one = nodes.get(from + row);
        if (one === undefined) continue;
        for (let link = starts[row]!; link < starts[row + 1]!; link++) {
          const target = targets[link]!;
          const other = nodes.get(target);
          // Each link from its first node; one of one region is a pair of that.
          if (target <= from + row || other === undefined || other.home === one.home) continue;
          const until = untilOf.get(bandOf(insides, [from + row, one.home], [target, other.home]));
          if (until === undefined) continue;
          const pair = joint(link);
          into.push(this.#line(one.at, other.at, pair, {
            first: Math.max(until, one.at.from, other.at.from), until: Infinity, bow: LINK_BOW,
            ink: inkOf(pair.amount, this.#links.least, this.#links.most), depth: ABOVE,
          }));
        }
      }
    }
  }

  #line(
    a: Present, b: Present, { amount }: Joint,
    { first, until, bow, ink, depth }: { first: number; until: number; bow: number; ink: number; depth: number },
  ): Line {
    const [least, most] = [this.#least, this.#most];
    const top = least > 0 ? Math.min(WIDTH.tenfold * Math.log10(most / least), WIDTH.most) : WIDTH.most;
    const part = least < most ? (Number(amount) - least) / (most - least) : 0;
    return {
      ends: [a.end, b.end], bow, width: WIDTH.least + top * Math.sqrt(Math.sqrt(part)), ink, depth,
      first: zoomAt(first), last: zoomAt(until),
    };
  }
}

/** The key of the band that stands for a link between two nodes, each with the region that it is drawn in. */
function bandOf(insides: ReadonlyMap<number, Inside>, ...ends: readonly (readonly [position: number, home: Inside])[]): string {
  const ways = ends.map(([position, home]) => {
    const way = [`n${position}`];
    for (let inside: Inside | undefined = home; inside !== undefined; inside = insides.get(inside.around)) {
      way.push(`r${inside.region.id}`);
      if (inside.region.id === 0) break;
    }
    return way.reverse();
  }) as [string[], string[]];
  // From the root on, the two are in the same regions as far as the one that has the band.
  const at = ways[0].findIndex((key, i) => key !== ways[1][i]);
  const [a, b] = [ways[0][at]!, ways[1][at]!];
  // The regions come before the nodes, and each by its number.
  const isTurned = a[0] === b[0] ? Number(a.slice(1)) > Number(b.slice(1)) : a[0] === "n";
  return isTurned ? `${b} ${a}` : `${a} ${b}`;
}

function ordered(contents: Contents): Group {
  const { r, members, pairs } = contents;
  if (pairs === null || pairs.length === 0) return { ...contents, order: [] };
  let [least, most] = [pairs[0]!.amount, pairs[0]!.amount];
  for (const { amount } of pairs) {
    if (amount < least) least = amount;
    if (amount > most) most = amount;
  }
  return {
    ...contents,
    order: rank({ r, members, pairs }).map(({ pair, ...rooms }) => ({
      ...rooms, pair: pair as Joined, ink: inkOf(pair.amount, least, most),
      bow: members[pair.a]!.r === null ? LINK_BOW : bowOf(pair, members),
    })),
  };
}

/** What the tiles have. */
interface Here {
  readonly regions: ReadonlyMap<number, Present & { readonly count: number }>;
  /** By the id of the graph. */
  readonly nodes: ReadonlyMap<number, Present>;
  /** How many nodes of each region, by the region of their record. */
  readonly nodesIn: ReadonlyMap<number, number>;
}

function presentIn(tiles: readonly Tile[]): Here {
  const regions = new Map<number, Present & { count: number }>();
  const [nodes, nodesIn] = [new Map<number, Present>(), new Map<number, number>()];
  for (const { regions: there, nodes: dots } of tiles) {
    for (const [i, id] of there.id.entries()) {
      regions.set(id, {
        end: { kind: "region", id, x: there.x[i]!, y: there.y[i]!, r: there.r[i]! },
        from: scaleAt(there.zmin[i]!), depth: there.depth[i]!, count: Number(there.nodes[i]),
      });
    }
    for (const [i, id] of dots.id.entries()) {
      if (nodes.has(id)) continue;
      const home = dots.region[i]!;
      nodes.set(id, {
        end: { kind: "node", id, x: dots.x[i]!, y: dots.y[i]!, r: dots.r[i]! }, from: scaleAt(dots.zmin[i]!), depth: ABOVE,
      });
      nodesIn.set(home, (nodesIn.get(home) ?? 0) + 1);
    }
  }
  return { regions, nodes, nodesIn };
}
