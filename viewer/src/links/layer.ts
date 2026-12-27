// SPDX-License-Identifier: Apache-2.0 OR MIT
// The lines of the tiles that a view has: the rule of docs/spec/egmap.md § 3.8 on what the
// arrays say of the regions there. A line is in the list when both of its ends are in the
// tiles; what it is, and from which zoom, does not depend on them.

import { CLOSER } from "../format/directory.ts";
import { NEVER, type Tile } from "../format/tile.ts";
import type { Source } from "../source/source.ts";
import { writtenAmount } from "../words.ts";
import { Amounts, plus, turned, type Joint, type Ways } from "./amounts.ts";
import { allOpen, contentsOf, linksOf, outerOf, readAhead, type AllOpen, type Contents, type Joined, type Rows } from "./contents.ts";
import { Known } from "./known.ts";
import { ABOVE, type Area, type Drawn, type End, type Line, type LineLayer, type LineRule, type Lit, type Mark, type Name, type Tiles } from "./line.ts";
import { bowOf, LEAST_BOW, LINK_BOW, rank, type Amount } from "./rule.ts";
import { Tree, type Inside } from "./tree.ts";

/** An end that the tiles have. */
interface Present {
  readonly end: End;
  /** The scale from which it is drawn. */
  readonly from: number;
  readonly depth: number;
  /** Whether it is in the area of the view: only for that something is read. */
  readonly isNear: boolean;
}
interface Dot extends Present {
  /** The deepest region that holds it. */
  readonly home: number;
  readonly degree: bigint;
}
/** What a line is, beside its two ends and what joins them. */
interface Form {
  readonly first: number;
  readonly until: number;
  readonly bow: number;
  readonly ink: number;
  readonly depth: number;
  readonly isDash?: boolean;
}
/** A node that is here, and the region that it is drawn in. */
interface Placed {
  readonly at: Present;
  readonly home: Inside;
}
/** What the last lines were made of, which those that are lit are made of too. */
interface View {
  readonly here: Here;
  readonly insides: ReadonlyMap<number, Inside>;
  /** By map position, those in an open region. */
  readonly nodes: ReadonlyMap<number, Placed>;
  readonly lines: readonly Line[];
  readonly scale: number;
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
/** From so many pixels on a band has a dot at its ends. */
const DOT_FROM = 2.5;
/** Of a line that is lit, by its part of the strongest one. */
const LIT_INK = { least: 0.35, more: 0.65 } as const;

const scaleAt = (zoom: number): number => 256 * 2 ** zoom;
const zoomAt = (scale: number): number => (scale === Infinity ? NEVER : Math.log2(scale / 256));

/** The ink of an amount among those from `least` to `most`. */
const inkOf = (amount: Amount, least: Amount, most: Amount): number => {
  const [w, low, high] = [amount, least, most].map((v) => Math.sqrt(Number(v))) as [number, number, number];
  return low < high ? INK.least + ((INK.most - INK.least) * (w - low)) / (high - low) : INK.equal;
};

/** An arrow has its head where more goes in than out, and two when the smaller amount is at least half of the larger. */
function headsOf([there, back]: Ways): readonly [Mark, Mark] {
  const head = (into: Amount, out: Amount): Mark => (into >= out || Number(into) * 2 >= Number(out) ? "head" : "none");
  return [head(back, there), head(there, back)];
}

/** The lines of every open region of a map. */
export const everyLine: LineRule = (source, changed) => {
  const amounts = Amounts.of(source);
  return amounts === null
    ? { of: () => ({ lines: [], bandsEnd: new Map() }), isSettled: true, isMissing: false, failure: undefined, lit: () => null, retry() {}, stop() {} }
    : new Layer(source, amounts, changed);
};

class Layer implements LineLayer {
  readonly #maxZoom: number;
  readonly #stop = new AbortController();
  readonly #insides: Known<Inside>;
  readonly #groups: Known<Group>;
  /** Of a region, the scale from which all in it is open, as far as `#limit`. */
  readonly #allOpen: Known<AllOpen>;
  /** The scale up to which the last lines were asked for. */
  #limit = 0;
  /** For what is under the pointer: what joins a region to those outside its parent, and all the links of a node. */
  readonly #outer: Known<{ id: number; joint: Joint }[]>;
  readonly #rows: Known<Rows | null>;
  /** The region that the nodes of a region are drawn in. */
  readonly #homes: Known<number>;
  readonly #scale: number;
  #view: View | null = null;
  readonly #least: number;
  readonly #most: number;
  /** The amounts of the links of the map. */
  readonly #links: { readonly least: Amount; readonly most: Amount };

  constructor(source: Source, amounts: Amounts, changed: () => void) {
    this.#maxZoom = source.about.maxZoom;
    readAhead(source, amounts, this.#stop.signal);
    const tree = new Tree(source, this.#stop.signal);
    this.#outer = new Known((id, stop) => outerOf(source, tree, amounts, id, stop), changed);
    this.#rows = new Known((id, stop) => linksOf(source, amounts, id, stop), changed);
    this.#homes = new Known((id) => tree.drawnAt(id), changed);
    this.#scale = amounts.main.scale ?? 0;
    this.#insides = new Known((id) => tree.inside(id), changed);
    this.#allOpen = new Known((id) => allOpen(source, tree, id, this.#limit), changed);
    this.#groups = new Known(async (id, stop) =>
      ordered(await contentsOf(source, tree, amounts, await tree.inside(id), stop)), changed);
    const { between_nodes: links, between_regions: bands } = amounts.counted;
    const extents = [links, bands].filter((extent) => extent !== null);
    this.#least = Math.min(...extents.map(({ least }) => Number(least)));
    this.#most = Math.max(...extents.map(({ most }) => Number(most)));
    this.#links = links ?? { least: 0, most: 0 };
  }

  of({ tiles, zoom, area }: Tiles): Drawn {
    // A line starts to come half a zoom before it is whole.
    const limit = scaleAt(zoom === this.#maxZoom ? zoom + CLOSER : zoom + 1);
    this.#limit = limit;
    const here = presentIn(tiles, area);
    const insides = this.#open(here, limit);
    const lines: Line[] = [];
    const [nodes, untilOf, bandsEnd] = [new Map<number, Placed>(), new Map<string, number>(), new Map<number, number>()];
    const groups: Group[] = [];
    for (const inside of insides.values()) {
      const { regions, holders, region: { id }, open } = inside;
      // Nothing joins one region in the view; one node can have a link to a node of another region.
      const isNeeded = holders.some((holder) => here.nodesIn.has(holder.id))
        || regions.filter((region) => here.regions.get(region.id)?.isNear).length > 1;
      if (open > limit) continue;
      const group = isNeeded ? this.#groups.get(id) : this.#groups.peek(id);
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
          until = Math.max(first, linksRoom, this.#allOpenIn(inside, pair, a.isNear && b.isNear));
          if (until <= limit) untilOf.set(`${keys[pair.a]} ${keys[pair.b]}`, until);
        }
        // At rest nothing outside the area is seen, and this does not depend on what was seen before.
        if (first < until && a.isNear === b.isNear) {
          for (const { end: { kind, id } } of [a, b]) if (kind === "region") bandsEnd.set(id, Math.max(bandsEnd.get(id) ?? 0, zoomAt(until)));
        }
        if (first <= limit && first < until) lines.push(this.#line(a, b, pair, { first, until, bow, ink, depth }));
        if (room < Infinity) continue;
        // One end has all its lines. The other one, if it has this link alone, has a dash, from its own side.
        const dash = { first: Math.max(open, a.from, b.from), until: Infinity, ink, depth, isDash: true };
        if (group.areSingle[pair.a]) lines.push(this.#line(a, b, pair, { ...dash, bow }));
        else if (group.areSingle[pair.b]) lines.push(this.#line(b, a, turned(pair), { ...dash, bow: -bow }));
      }
    }
    this.#linksOfBands(groups, insides, nodes, untilOf, lines);
    for (const known of [this.#insides, this.#groups, this.#allOpen]) known.sweep();
    lines.sort((a, b) => a.depth - b.depth || a.ink - b.ink || a.width - b.width);
    this.#view = { here, insides, nodes, lines, scale: scaleAt(zoom) };
    return { lines, bandsEnd };
  }

  lit(what: Name | readonly [Name, Name] | null): Lit | null {
    const view = this.#view;
    const found = what === null || view === null ? null
      : "kind" in what ? (what.kind === "region" ? this.#ofRegion(what.id, view) : this.#ofNode(what.id, view)) : this.#between(what, view);
    for (const known of [this.#outer, this.#rows, this.#homes]) known.sweep();
    return found;
  }

  get #all(): readonly Known<unknown>[] {
    return [this.#insides, this.#groups, this.#allOpen, this.#outer, this.#rows, this.#homes];
  }
  get isSettled(): boolean {
    return this.#all.every((known) => known.isSettled);
  }
  get isMissing(): boolean {
    return this.#all.some((known) => known.isMissing);
  }
  get failure(): unknown {
    return this.#all.find(({ failure }) => failure !== undefined)?.failure;
  }
  retry(): void {
    for (const known of this.#all) known.retry();
  }
  stop(): void {
    this.#stop.abort();
    for (const known of this.#all) known.stop();
  }

  /** The one line between two ends, stronger. */
  #between([a, b]: readonly [Name, Name], { lines }: View): Lit | null {
    const line = lines.find(({ ends }) => isNamed(ends[0], a) && isNamed(ends[1], b));
    if (line === undefined) return null;
    const { ends: [from, to], bow, amount } = line;
    const at = { x: (from.x + to.x) / 2 - bow * (to.y - from.y), y: (from.y + to.y) / 2 + bow * (to.x - from.x), r: 0 };
    return {
      degree: null, lines: [{ ...line, depth: ABOVE, ink: LIT_INK.least + LIT_INK.more }],
      amounts: [{ at, isNode: false, text: writtenAmount(amount, this.#scale) }],
    };
  }

  #said(at: End, amount: Amount): Lit["amounts"][number] {
    return { at, isNode: at.kind === "node", text: writtenAmount(amount, this.#scale) };
  }

  /** What joins a region to its siblings, each where it is at rest, and to those of the regions around it. */
  #ofRegion(id: number, { here }: View): Lit | null {
    const [me, around] = [here.regions.get(id), this.#insides.get(id)?.around];
    if (me === undefined || around === undefined) return null;
    const [group, outer] = [this.#groups.get(around), this.#outer.get(id)];
    if (group === undefined || outer === undefined) return null;
    const { inside: { regions }, ids, order } = group;
    const own = regions.findIndex((region) => region.id === id);
    const links: LitLink[] = [];
    for (const { pair, bow } of order) {
      if (pair.a !== own && pair.b !== own) continue;
      const far = pair.a === own ? pair.b : pair.a;
      const end = far < regions.length ? here.regions.get(regions[far]!.id) : here.nodes.get(ids[far - regions.length]!);
      if (end !== undefined) links.push(pair.a === own ? { from: me, to: end, joint: pair, bow, far: end } : { from: end, to: me, joint: pair, bow, far: end });
    }
    const near = new Set(regions.map((region) => region.id));
    for (const { id: other, joint } of outer) {
      const end = here.regions.get(other);
      if (end !== undefined && !near.has(other)) links.push({ from: me, to: end, joint, bow: LEAST_BOW, far: end });
    }
    return this.#litOf(links);
  }

  /** The links of a node: to each node that is here, and to the closed region that holds the others, all to one region together. */
  #ofNode(id: number, view: View): Lit | null {
    const me = view.here.nodes.get(id);
    const home = me && this.#homes.get(me.home);
    const [rows, group] = [me && this.#rows.get(id), home === undefined ? undefined : this.#groups.get(home)];
    if (me === undefined || rows === undefined || group === undefined) return null;
    // Its region has no line either, and no band over it gives way: nothing of it is drawn.
    if (rows === null) return { degree: me.degree, lines: [], amounts: [] };
    // The nodes of its own region are here also while that is closed.
    const beside = new Map(group.nodes.map((position, i) => [position, view.here.nodes.get(group.ids[i]!)]));
    const [links, closed] = [[] as LitLink[], new Map<number, Joint>()];
    for (const [link, target] of rows.targets.entries()) {
      const joint = rows.joint(link);
      const far = view.nodes.get(target);
      const end = beside.get(target) ?? (far !== undefined && far.home.open <= view.scale ? far.at : undefined);
      if (end !== undefined) {
        links.push(rows.from < target ? { from: me, to: end, joint, bow: LINK_BOW, far: end }
          : { from: end, to: me, joint: turned(joint), bow: LINK_BOW, far: end });
        continue;
      }
      const region = closedAround(view, target, rows.from);
      if (region === undefined) continue;
      const before = closed.get(region);
      closed.set(region, before === undefined ? joint : plus(before, joint));
    }
    for (const [region, joint] of closed) {
      const end = view.here.regions.get(region)!;
      links.push({ from: me, to: end, joint, bow: LEAST_BOW, far: end });
    }
    return this.#litOf(links);
  }

  #litOf(links: LitLink[]): Lit {
    links.sort(({ joint: { amount: v } }, { joint: { amount: w } }) => (v > w ? -1 : v < w ? 1 : 0));
    const most = Number(links[0]?.joint.amount ?? 0);
    return {
      degree: null,
      lines: links.map(({ from, to, joint, bow }) => this.#line(from, to, joint, {
        first: Math.max(from.from, to.from), until: Infinity, bow, depth: ABOVE,
        ink: LIT_INK.least + LIT_INK.more * (most > 0 ? Math.sqrt(Number(joint.amount) / most) : 1),
      })).reverse(),
      amounts: links.map(({ joint, far: { end } }) => this.#said(end, joint.main)),
    };
  }

  /** The regions of the tiles that can be open by `limit`, and all that are around them. */
  #open({ regions }: Here, limit: number): Map<number, Inside> {
    const found = new Map<number, Inside>();
    const ways = [...regions.values()].filter(({ end, count }) => end.r * limit >= LEAST_OPEN_PX && count > 1);
    for (let [id, isNear] of [[0, true] as const, ...ways.map(({ end, isNear }) => [end.id, isNear] as const)]) {
      while (!found.has(id)) {
        const inside = isNear ? this.#insides.get(id) : this.#insides.peek(id);
        if (inside === undefined) break;
        found.set(id, inside);
        id = inside.around;
      }
    }
    return found;
  }

  /** The scale from which all in the two members of a band is open; never while it is not known, or past `#limit`. */
  #allOpenIn({ regions }: Inside, { a, b }: Joined, isNear: boolean): number {
    const ends = [a, b].flatMap((i) => regions[i] ?? []);
    if (ends.reduce((sum, { from, to }) => sum + to - from, 0) > MOST_NODES) return Infinity;
    return Math.max(...ends.map(({ id }) => {
      const open = isNear ? this.#allOpen.get(id) : this.#allOpen.peek(id);
      if (open === undefined) return Infinity;
      if (!open.isLeast) return open.from;
      if (isNear && open.from <= this.#limit) this.#allOpen.renew(id);
      return Infinity;
    }));
  }

  /** The links of the bands that give way, from the rows of the nodes that are here. */
  #linksOfBands(
    groups: readonly Group[], insides: ReadonlyMap<number, Inside>, nodes: ReadonlyMap<number, Placed>,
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

  #line(a: Present, b: Present, { amount, ways, main }: Joint, { first, until, bow, ink, depth, isDash = false }: Form): Line {
    const [least, most] = [this.#least, this.#most];
    const top = least > 0 ? Math.min(WIDTH.tenfold * Math.log10(most / least), WIDTH.most) : WIDTH.most;
    const part = least < most ? (Number(amount) - least) / (most - least) : 0;
    const width = WIDTH.least + top * Math.sqrt(Math.sqrt(part));
    const isBand = a.end.kind === "region" || b.end.kind === "region";
    const plain: Mark = isBand && width >= DOT_FROM ? "dot" : "none";
    return {
      ends: [a.end, b.end], bow, width, ink, depth, isDash, amount: main,
      marks: isDash ? ["none", "none"] : ways === null ? [plain, plain] : headsOf(ways),
      first: zoomAt(first), last: zoomAt(until),
    };
  }
}

const isNamed = (end: End, { kind, id }: Name): boolean => end.kind === kind && end.id === id;

interface LitLink {
  readonly from: Present;
  readonly to: Present;
  readonly joint: Joint;
  readonly bow: number;
  /** The one of the two that is not under the pointer. */
  readonly far: Present;
}

/** The outermost closed region here that holds a node, if it does not hold the other one too. */
function closedAround({ here, insides, scale }: View, position: number, other: number): number | undefined {
  for (let inside = insides.get(0); inside !== undefined;) {
    const child = inside.regions.find(({ from, to }) => from <= position && position < to);
    if (child === undefined) return undefined;
    const isShared = child.from <= other && other < child.to;
    const within = insides.get(child.id);
    // What is too small to be asked for is closed.
    if (!isShared && (within === undefined || within.open > scale)) return here.regions.has(child.id) ? child.id : undefined;
    inside = within;
  }
  return undefined;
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
  const { inside: { region: { r } }, members, pairs } = contents;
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
  readonly nodes: ReadonlyMap<number, Dot>;
  /** How many nodes of each region are in the area, by the region of their record. */
  readonly nodesIn: ReadonlyMap<number, number>;
}

function presentIn(tiles: readonly Tile[], [left, top, right, bottom]: Area): Here {
  const isNear = ({ x, y, r }: { x: number; y: number; r: number }): boolean =>
    x + r >= left && x - r <= right && y + r >= top && y - r <= bottom;
  const regions = new Map<number, Present & { count: number }>();
  const [nodes, nodesIn] = [new Map<number, Dot>(), new Map<number, number>()];
  for (const { regions: there, nodes: dots } of tiles) {
    for (const [i, id] of there.id.entries()) {
      const end: End = { kind: "region", id, x: there.x[i]!, y: there.y[i]!, r: there.r[i]!, isNode: there.nodes[i] === 1n };
      regions.set(id, {
        end, isNear: isNear(end),
        from: scaleAt(there.zmin[i]!), depth: there.depth[i]!, count: Number(there.nodes[i]),
      });
    }
    for (const [i, id] of dots.id.entries()) {
      if (nodes.has(id)) continue;
      const home = dots.region[i]!;
      const end: End = { kind: "node", id, x: dots.x[i]!, y: dots.y[i]!, r: dots.r[i]!, isNode: true };
      nodes.set(id, {
        end, isNear: isNear(end), from: scaleAt(dots.zmin[i]!), depth: ABOVE, home, degree: dots.degree[i]!,
      });
      if (isNear(end)) nodesIn.set(home, (nodesIn.get(home) ?? 0) + 1);
    }
  }
  return { regions, nodes, nodesIn };
}
