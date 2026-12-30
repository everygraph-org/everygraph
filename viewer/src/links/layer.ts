// SPDX-License-Identifier: Apache-2.0 OR MIT
// The lines of the tiles that a view has: the rule of docs/spec/egmap.md § 3.8 on what the
// arrays say of the regions there. A line is in the list when both of its ends are in the
// tiles; what it is, and from which zoom, does not depend on them.

import { CLOSER } from "../format/directory.ts";
import { NEVER, type Tile } from "../format/tile.ts";
import type { Source } from "../source/source.ts";
import { linkCount, writtenAmount } from "../words.ts";
import { addWays, Amounts, plusBoth, restOf, turned, widthsOf, type Both, type Joint, type Ways } from "./amounts.ts";
import { allOpen, contentsOf, linksOf, outerOf, readAhead, singleAt, type AllOpen, type Contents, type Joined, type Outer, type Own, type Single } from "./contents.ts";
import { Known, type AnyKnown } from "./known.ts";
import { ABOVE, INK, LIT_INK, type Area, type Drawn, type End, type Line, type Far, type LineRule, type Lit, type Loop, type Mark, type Name, type Tiles } from "./line.ts";
import { sizesOf } from "./overview.ts";
import { Places } from "./places.ts";
import { discOf, ofNode, ofRegion, type Reached, type Seen } from "./reach.ts";
import { bowOf, LINK_BOW, NODE_LINES, rank, type Amount } from "./rule.ts";
import { isInBox, sumsOf, type Sizes, type Sums } from "./sums.ts";
import type { Inside } from "./tree.ts";
import { bandOf, keyOf, linksUnder } from "./under.ts";

/** An end that the tiles have. */
interface Present {
  readonly end: End;
  /** The scale from which it is drawn. */
  readonly from: number;
  readonly depth: number;
  /** Whether it is in the area of the view: only for that something is read. */
  readonly isNear: boolean;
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
interface Homed {
  readonly at: Present;
  readonly home: Inside;
}
/** What the last lines were made of, which those that are lit are made of too. */
interface View {
  readonly here: Here;
  readonly insides: ReadonlyMap<number, Inside>;
  /** By map position, those in an open region. */
  readonly nodes: ReadonlyMap<number, Homed>;
  readonly lines: readonly Line[];
  /** The scales at which bands give way, by `bandOf`. */
  readonly untilOf: ReadonlyMap<string, number>;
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
/** No region is open at a smaller radius: of one node, and of two members or more. */
const LEAST_OPEN_PX = { one: 8, more: 12 } as const;
/** Where all lines of a region are equal. */
const EQUAL_INK = 0.55;
/** So many of the strongest ends say their amounts. */
const MOST_SAID = 8;
/** From so many pixels on a band has a dot at its ends. */
const DOT_FROM = 2.5;

const scaleAt = (zoom: number): number => 256 * 2 ** zoom;
const zoomAt = (scale: number): number => (scale === Infinity ? NEVER : Math.log2(scale / 256));

/** The ink of an amount among those from `least` to `most`. */
const inkOf = (amount: Amount, least: Amount, most: Amount): number => {
  const [w, low, high] = [amount, least, most].map((v) => Math.sqrt(Number(v))) as [number, number, number];
  return low < high ? INK.least + ((INK.most - INK.least) * (w - low)) / (high - low) : EQUAL_INK;
};

/** An arrow has its head where more goes in than out, and two when the smaller amount is at least half of the larger. */
function headsOf([there, back]: Ways): readonly [Mark, Mark] {
  const head = (into: Amount, out: Amount): Mark => (into >= out || Number(into) * 2 >= Number(out) ? "head" : "none");
  return [head(back, there), head(there, back)];
}

/** The lines of every open region of a map. */
export const everyLine: LineRule = (source, changed) => {
  const amounts = Amounts.of(source);
  return amounts === null ? new Places(source, null, changed) : new Layer(source, amounts, changed);
};

class Layer extends Places {
  readonly #maxZoom: number;
  /** For the lines of the tiles, each is asked for when the scene is made; what the pointer and the tools ask for is apart, so that it can be left alone. */
  readonly #insides: Known<Inside>;
  readonly #groups: Known<Group>;
  /** Of a region, the scale from which all in it is open, as far as `#limit`. */
  readonly #allOpen: Known<AllOpen>;
  /** The scale up to which the last lines were asked for. */
  #limit = 0;
  /** For what is under the pointer: what joins a region to those outside its parent, and all the links of a node. */
  readonly #outer: Known<Outer>;
  readonly #own: Known<Own>;
  /** The groups that the lines of the tiles have not. */
  readonly #others: Known<Group>;
  /** Nodes by their map positions, of regions with too many members to read them all. */
  readonly #singles: Known<Single>;
  /** For what the caption says. */
  readonly #sizes: Known<Sizes>;
  readonly #amounts: Amounts;
  #view: View | null = null;
  readonly #widthOf: (amount: Amount) => number;
  /** The amounts of the links of the map. */
  readonly #links: { readonly least: Amount; readonly most: Amount };

  constructor(source: Source, amounts: Amounts, changed: () => void) {
    super(source, amounts, changed);
    this.#maxZoom = source.about.maxZoom;
    readAhead(source, amounts, this.ended.signal);
    const { tree } = this;
    this.#outer = new Known((id, stop) => outerOf(source, tree, amounts, id, stop), changed);
    this.#own = new Known((id, stop) => linksOf(source, amounts, id, stop), changed);
    this.#singles = new Known((position, stop) => singleAt(source, position, stop), changed);
    this.#sizes = new Known((id) => sizesOf(tree, amounts.main, id), changed);
    this.#amounts = amounts;
    this.#allOpen = new Known((id) => allOpen(source, tree, id, this.#limit), changed);
    this.#insides = new Known((id) => tree.inside(id), changed);
    const group = async (id: number, stop: AbortSignal): Promise<Group> => ordered(await contentsOf(source, tree, amounts, await tree.inside(id), stop));
    this.#groups = new Known(group, changed);
    this.#others = new Known(group, changed);
    this.#widthOf = widthsOf(amounts.counted).of;
    this.#links = amounts.counted.between_nodes ?? { least: 0, most: 0 };
  }

  override of({ tiles, zoom, area }: Tiles): Drawn {
    // A line starts to come half a zoom before it is whole.
    const limit = scaleAt(zoom === this.#maxZoom ? zoom + CLOSER : zoom + 1);
    this.#limit = limit;
    const here = presentIn(tiles, area);
    const insides = this.#open(here, limit);
    const [lines, loops]: [Line[], Loop[]] = [[], []];
    const [nodes, untilOf, bandsEnd] = [new Map<number, Homed>(), new Map<string, number>(), new Map<number, number>()];
    const groups: Group[] = [];
    for (const inside of insides.values()) {
      const { regions, region: { id }, open } = inside;
      if (open > limit && id !== 0) continue;
      // Nothing joins one region in the view. Of a node a link can go to another region. The caption
      // counts what joins the members that are too small to be drawn too, and those of a closed root.
      const isNeeded = (inside.nodes.length > 0 && isMet(area, inside.region)) || regions.filter((region) => isMet(area, region)).length > 1;
      const group = isNeeded ? this.#groups.get(id) : this.#groups.peek(id);
      if (group === undefined || open > limit) continue;
      groups.push(group);
      const ends = [...regions.map((region) => here.regions.get(region.id)), ...group.ids.map((node) => here.nodes.get(node))];
      const keys = [...regions.map((region) => keyOf("region", region.id)), ...group.nodes.map((position) => keyOf("node", position))];
      for (const [i, position] of group.nodes.entries()) {
        const at = ends[regions.length + i];
        if (at !== undefined) nodes.set(position, { at, home: inside });
      }
      for (const i of group.loops) {
        const at = ends[regions.length + i];
        if (at !== undefined) loops.push({ node: at.end, first: zoomAt(Math.max(open, at.from)) });
      }
      const depth = id === 0 ? 0 : here.regions.get(id)?.depth ?? ends.reduce((least, end) => Math.min(least, end?.depth ?? ABOVE), ABOVE) - 1;
      for (const { pair, room, linksRoom, bow, ink } of group.order) {
        const [a, b] = [ends[pair.a], ends[pair.b]];
        if (a === undefined || b === undefined) continue;
        const first = Math.max(room, open, a.from, b.from);
        let until = Infinity;
        if (pair.a < regions.length && linksRoom <= limit) {
          until = Math.max(first, linksRoom, this.#allOpenIn(inside, pair, a.isNear && b.isNear));
          if (until <= limit) untilOf.set(bandOf(keys[pair.a]!, keys[pair.b]!), until);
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
    for (const { one, other, until, joint } of linksUnder(groups.flatMap(({ rows }) => rows), insides, nodes, untilOf)) {
      lines.push(this.#line(one.at, other.at, joint, {
        first: Math.max(until, one.at.from, other.at.from), until: Infinity, bow: LINK_BOW,
        ink: inkOf(joint.amount, this.#links.least, this.#links.most), depth: ABOVE,
      }));
    }
    for (const known of [this.#insides, this.#groups, this.#allOpen]) known.sweep();
    lines.sort((a, b) => a.depth - b.depth || a.ink - b.ink || a.width - b.width);
    this.#view = { here, insides, nodes, lines, untilOf, scale: scaleAt(zoom) };
    return { lines, bandsEnd, loops };
  }

  override lit(what: Name | readonly [Name, Name] | null, box: Area, zoom: number): Lit | null {
    const view = this.#view;
    const found = what === null || view === null ? null
      : "kind" in what ? this.#ofOne(what, view, box, scaleAt(zoom)) : this.#between(what, view);
    for (const known of [this.#outer, this.#own, this.#others, this.#singles]) known.sweep();
    return found;
  }

  override sums(box: Area, zoom: number): Sums | null {
    if (this.#view === null) return null;
    const { here: { regions, nodes }, insides, untilOf } = this.#view;
    const sums = sumsOf({
      box, insides, untilOf, scale: scaleAt(zoom), measure: this.#amounts.main, isSigned: this.#amounts.isSigned,
      // A region that is open and in no tile is around one.
      regionFrom: (id) => regions.get(id)?.from ?? (insides.has(id) ? 0 : Infinity),
      nodeFrom: (id) => nodes.get(id)?.from ?? Infinity,
      groupOf: (id) => this.#groups.peek(id), sizesOf: (id) => this.#sizes.get(id),
    });
    this.#sizes.sweep();
    return sums;
  }

  protected override get all(): readonly AnyKnown[] {
    return [...super.all, this.#insides, this.#groups, this.#allOpen, this.#outer, this.#own, this.#others, this.#singles, this.#sizes];
  }

  /** The one line between two ends, stronger. */
  #between([a, b]: readonly [Name, Name], { lines }: View): Lit | null {
    const line = lines.find(({ ends }) => isNamed(ends[0], a) && isNamed(ends[1], b));
    if (line === undefined) return null;
    const { ends: [from, to], bow, amount } = line;
    const at = { x: (from.x + to.x) / 2 - bow * (to.y - from.y), y: (from.y + to.y) / 2 + bow * (to.x - from.x), r: 0 };
    return {
      ...this.#nothing, me: null, lines: [{ ...line, depth: ABOVE, ink: LIT_INK.most }],
      amounts: [{ at, isNode: false, text: writtenAmount(amount, this.#amounts.main.scale) }],
    };
  }

  /** The links of a region or a node, by what they lead to in a part of the view. */
  #ofOne(name: Name, { here, insides }: View, box: Area, scale: number): Lit | null {
    const { kind, id } = name;
    const seen: Seen = {
      scale, isIn: isInBox(box),
      from: ({ kind, id }) => (kind === "region" ? here.regions : here.nodes).get(id)?.from ?? (kind === "region" && insides.has(id) ? 0 : Infinity),
      inside: (id) => this.insides.get(id), group: (id) => this.#groups.peek(id) ?? this.#others.get(id), single: (position) => this.#singles.get(position),
    };
    /** As the tiles have it, which know how large a node is drawn. */
    const endOf = ({ kind, id }: Name, { x, y, r }: { readonly x: number; readonly y: number; readonly r: number | null }): End =>
      (kind === "region" ? here.regions : here.nodes).get(id)?.end ?? { kind, id, x, y, r: r ?? 0, isNode: r === null };
    const lit = (me: End, reached: Reached[], total: NonNullable<Lit["total"]>, inside: Lit["inside"]): Lit => ({ ...this.#litOf(me, reached, seen, endOf, total), inside });
    if (kind === "region") {
      const [inside, outer] = [this.insides.get(id), this.#outer.get(id)];
      const reached = outer && ofRegion(id, outer.row, seen);
      if (inside === undefined || outer === undefined || reached === undefined) return null;
      // A loop is inside, and may have what no list says.
      const isShared = this.#amounts.isShared(plusBoth(outer.inside, outer.total), true);
      return lit(endOf(name, discOf(inside.region)), reached, outer.total, { ...outer.inside, isShared });
    }
    const own = this.#own.get(id);
    if (own === undefined) return null;
    const me = endOf(name, { ...own, r: null });
    // Its region has no line either, and no band over it gives way: nothing of it is drawn.
    if (own.links === null) return { ...this.#nothing, me, isHere: seen.isIn({ ...own, r: null }), degree: BigInt(own.degree) };
    const reached = ofNode(own.at, own.links, seen);
    if (reached === undefined) return null;
    const { joint } = own.links;
    const nothing = this.#amounts.main.type === "float64" ? 0 : 0n;
    let total: Both = { links: linkCount(0), amount: nothing };
    let ways: Ways | null = this.#amounts.isDirected ? [nothing, nothing] : null;
    for (let link = 0; link < own.degree; link++) {
      const { main, links, mainWays } = joint(link);
      [total, ways] = [plusBoth(total, { links: linkCount(links), amount: main }), addWays(ways, mainWays)];
    }
    return lit(me, reached, { ...total, ways }, null);
  }

  /** What is lit without a link. */
  get #nothing(): Lit {
    return { degree: null, me: null, isHere: true, lines: [], dashes: 0, amounts: [], ends: [], total: null, inside: null, unlisted: { links: linkCount(0), amount: 0n }, measure: this.#amounts.main, isShared: false };
  }

  #litOf(
    me: End, all: readonly Reached[], { from, isIn }: Seen, endOf: (name: Name, disc: Reached) => End,
    total: NonNullable<Lit["total"]>,
  ): Lit {
    const away = ({ x, y }: Reached): number => (x - me.x) ** 2 + (y - me.y) ** 2;
    const isHere = isIn(me.isNode ? { ...me, r: null } : me);
    const reached = isHere ? [...all] : all.map((far) => ({ ...far, where: "hidden" as const }));
    reached.sort((a, b) => (a.joint.amount > b.joint.amount ? -1 : a.joint.amount < b.joint.amount ? 1 : away(a) - away(b) || a.name.id - b.name.id));
    const here = reached.filter(({ where }) => where === "here");
    const most = Number(here[0]?.joint.amount ?? 0);
    const isShared = this.#amounts.isShared(total, false);
    const ends = reached.map((far): Omit<Far, "part"> => ({
      name: far.name, at: endOf(far.name, far), isNode: far.r === null, where: far.where, links: linkCount(far.joint.links), amount: far.joint.main,
    }));
    const partOf = (one: Both): number => (isShared ? Number(one.amount) / Number(total.amount) : Number(one.links) / Number(total.links));
    const start = { end: me, from: 0 };
    const lines = here.map((far, i): Line => {
      const [end, { joint, bow }] = [{ end: endOf(far.name, far), from: from(far.name) }, far];
      const form = {
        first: end.from, until: Infinity, depth: ABOVE,
        ink: LIT_INK.least + (LIT_INK.most - LIT_INK.least) * (most > 0 ? Math.sqrt(Number(joint.amount) / most) : 1),
      };
      // Round a node there is room for so many lines, and each other end has a dash.
      return me.isNode && i >= NODE_LINES ? this.#line(end, start, turned(joint), { ...form, bow: -bow, isDash: true }) : this.#line(start, end, joint, { ...form, bow });
    });
    return {
      ...this.#nothing, me, isHere, lines: lines.reverse(), dashes: Math.max(me.isNode ? here.length - NODE_LINES : 0, 0), total, isShared,
      unlisted: { links: linkCount(restOf(total.links, ends.map(({ links }) => links))), amount: restOf(total.amount, ends.map(({ amount }) => amount)) },
      amounts: here.slice(0, MOST_SAID).map((far) => {
        const at = endOf(far.name, far);
        return { at, isNode: at.isNode, text: writtenAmount(far.joint.main, this.#amounts.main.scale) };
      }),
      // The order of the lines, but where all of a sum is 0.
      ends: ends.map((far) => ({ ...far, part: partOf(far) })).sort((a, b) => b.part - a.part),
    };
  }

  /** The regions of the tiles that can be open by `limit`, and all that are around them. */
  #open({ regions }: Here, limit: number): Map<number, Inside> {
    const found = new Map<number, Inside>();
    const ways = [...regions.values()].filter(({ end, count }) => end.r * limit >= LEAST_OPEN_PX[count === 1 ? "one" : "more"]);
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

  #line(a: Pick<Present, "end">, b: Pick<Present, "end">, { amount, ways, main }: Joint, { first, until, bow, ink, depth, isDash = false }: Form): Line {
    const width = this.#widthOf(amount);
    const plain: Mark = !(a.end.isNode && b.end.isNode) && width >= DOT_FROM ? "dot" : "none";
    return {
      ends: [a.end, b.end], bow, width, ink, depth, isDash, amount: main,
      marks: isDash ? ["none", "none"] : ways === null ? [plain, plain] : headsOf(ways),
      first: zoomAt(first), last: zoomAt(until),
    };
  }
}

const isNamed = (end: End, { kind, id }: Name): boolean => end.kind === kind && end.id === id;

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
  readonly nodes: ReadonlyMap<number, Present>;
}

/** Whether an area has a part of a disc, or of the square around it. */
const isMet = ([left, top, right, bottom]: Area, { x, y, r }: { readonly x: number; readonly y: number; readonly r: number }): boolean =>
  x + r >= left && x - r <= right && y + r >= top && y - r <= bottom;

function presentIn(tiles: readonly Tile[], area: Area): Here {
  const regions = new Map<number, Present & { count: number }>();
  const nodes = new Map<number, Present>();
  for (const { regions: there, nodes: dots } of tiles) {
    for (const [i, id] of there.id.entries()) {
      const end: End = { kind: "region", id, x: there.x[i]!, y: there.y[i]!, r: there.r[i]!, isNode: there.nodes[i] === 1n };
      regions.set(id, {
        end, isNear: isMet(area, end),
        from: scaleAt(there.zmin[i]!), depth: there.depth[i]!, count: Number(there.nodes[i]),
      });
    }
    for (const [i, id] of dots.id.entries()) {
      if (nodes.has(id)) continue;
      const end: End = { kind: "node", id, x: dots.x[i]!, y: dots.y[i]!, r: dots.r[i]!, isNode: true };
      nodes.set(id, {
        end, isNear: isMet(area, end), from: scaleAt(dots.zmin[i]!), depth: ABOVE,
      });
    }
  }
  return { regions, nodes };
}
