// SPDX-License-Identifier: Apache-2.0 OR MIT
// Which lines a region has, in which order, from which scale and with which bow: § 3.8 of
// docs/spec/egmap.md, step by step. Every decision is made with the four operations and square
// roots, in the order of that text, so that another program finds the same lines.

/** What a measure counts: exact, or a binary64 value of a `float64` measure. */
export type Amount = bigint | number;

/** A region or a node that is drawn in a region. */
export interface Member {
  readonly x: number;
  readonly y: number;
  /** Null for a node, whose radius no array has. */
  readonly r: number | null;
  readonly volume: Amount;
}

/** Two members, by their places in the list, the first before the second. */
export interface Pair {
  readonly a: number;
  readonly b: number;
  readonly amount: Amount;
  /** How many pairs of the graph it stands for. */
  readonly links: number;
}

/** A region with what is drawn in it: every member and every pair, wherever the view is. */
export interface Group {
  readonly r: number;
  readonly members: readonly Member[];
  readonly pairs: readonly Pair[];
}

/** A pair in its place in the order. */
export interface Ranked {
  readonly pair: Pair;
  /** The scale from which there is room for it; never, when a node of it has its lines already. */
  readonly room: number;
  /** For a band, the scale from which there is room for its links. */
  readonly linksRoom: number;
}

/** Pixels between lines, on average, among regions and among nodes. */
const ROOM_PX = { regions: 24, nodes: 12 } as const;
/** The mean radius of the members of an open region. */
const OPEN_PX = { regions: 14, nodes: 6 } as const;
/** The most lines of one node in a leaf. */
export const NODE_LINES = 105;
/** The bows that a band may have, a part of its length, in the order in which they are tried. */
const BOWS = [0.12, -0.12, 0.04, -0.04, 0.2, -0.2] as const;
/** The bow of a link between two nodes. */
export const LINK_BOW = 0.12;
/** That of a line which no region has at rest. */
export const LEAST_BOW = 0.04;
const POINTS = 32;

export const isLeaf = (members: readonly Member[]): boolean => members.every(({ r }) => r === null);

/** The scale from which so many members are large enough to carry lines, whatever is around them. */
export const openFrom = (r: number, members: number, isLeaf: boolean): number =>
  (OPEN_PX[isLeaf ? "nodes" : "regions"] * Math.sqrt(2 * members)) / r;

interface Orders {
  /** The places of the pairs, and the square of the way of each. */
  readonly all: readonly number[];
  readonly ways: Float64Array;
  /** Two orders of the pairs, by their places; of equals the nearer comes first, then the lower members. */
  readonly heavier: (i: number, j: number) => number;
  readonly tighter: () => (i: number, j: number) => number;
}

function ordersOf(members: readonly Member[], pairs: readonly Pair[]): Orders {
  const ways = Float64Array.from(pairs, ({ a, b }) => {
    const [dx, dy] = [members[a]!.x - members[b]!.x, members[a]!.y - members[b]!.y];
    return dx * dx + dy * dy;
  });
  const nearer = (i: number, j: number): number =>
    ways[i]! - ways[j]! || pairs[i]!.a - pairs[j]!.a || pairs[i]!.b - pairs[j]!.b;
  return {
    all: pairs.map((_, i) => i), ways,
    heavier(i, j) {
      const [v, w] = [pairs[i]!.amount, pairs[j]!.amount];
      return v > w ? -1 : v < w ? 1 : nearer(i, j);
    },
    tighter() {
      const coupled = pairs.map((pair) => coupling(pair, members));
      return (i, j) => compare(coupled[j]!, coupled[i]!) || nearer(i, j);
    },
  };
}

/**
 * The most tightly coupled pairs of a region, at most so many: of a light pair the coupling says
 * little, so only those are taken that are at least as heavy as the middle one of all.
 */
export function tightest<P extends Pair>({ members, pairs }: { readonly members: readonly Member[]; readonly pairs: readonly P[] }, most: number): P[] {
  if (pairs.length === 0) return [];
  const { all, heavier, tighter } = ordersOf(members, pairs);
  const least = pairs[all.toSorted(heavier)[Math.ceil(pairs.length / 2) - 1]!]!.amount;
  return all.filter((i) => pairs[i]!.amount >= least).sort(tighter()).slice(0, most).map((i) => pairs[i]!);
}

/** `more`: by how much the room of every line is raised, for the whole map. */
export function rank({ r, members, pairs }: Group, more = 1): Ranked[] {
  const isOfNodes = isLeaf(members);
  const { all, ways, heavier, tighter } = ordersOf(members, pairs);
  const lengths = Float64Array.from(pairs, ({ a, b }, i) => Math.max(Math.sqrt(ways[i]!) - (members[a]!.r ?? 0) - (members[b]!.r ?? 0), 0));
  const inForest = forest(all.toSorted(isOfNodes ? heavier : tighter()), pairs, members.length);
  const order = all.toSorted((i, j) => Number(inForest[j]) - Number(inForest[i]) || heavier(i, j));

  const [room, roomOfLinks] = [isOfNodes ? ROOM_PX.nodes : ROOM_PX.regions, ROOM_PX.nodes].map((px) => px * more) as [number, number];
  const area = Math.PI * (r * r);
  const held = new Uint8Array(members.length);
  let long = 0;
  let withLinks = order.reduce((sum, i) => sum + lengths[i]!, 0);
  return order.map((i) => {
    const pair = pairs[i]!;
    const { a, b, links } = pair;
    if (isOfNodes) {
      if (held[a]! >= NODE_LINES || held[b]! >= NODE_LINES) return { pair, room: Infinity, linksRoom: Infinity };
      held[a]!++;
      held[b]!++;
    }
    long += lengths[i]!;
    withLinks += links * Math.sqrt(ways[i]!) - lengths[i]!;
    return { pair, room: (room * long) / area, linksRoom: isOfNodes ? Infinity : (roomOfLinks * withLinks) / area };
  });
}

/** Of pairs in this order, those that join what the ones before them have not. */
function forest(order: readonly number[], pairs: readonly Pair[], members: number): boolean[] {
  const above = Uint32Array.from({ length: members }, (_, i) => i);
  const top = (i: number): number => {
    while (above[i] !== i) i = above[i] = above[above[i]!]!;
    return i;
  };
  const isIn = pairs.map(() => false);
  for (const i of order) {
    const [a, b] = [top(pairs[i]!.a), top(pairs[i]!.b)];
    if (a === b) continue;
    above[a] = b;
    isIn[i] = true;
  }
  return isIn;
}

/** The exact number `whole · 2^power`. */
interface Exact {
  readonly whole: bigint;
  readonly power: number;
}
/** An amount over the one that the same volumes would have at random, but for a factor that all have. */
interface Coupling {
  readonly amount: Exact;
  readonly volumes: Exact;
}

function exact(value: Amount): Exact {
  if (typeof value === "bigint") return { whole: value, power: 0 };
  let power = 0;
  // Each step is exact, and a binary64 value has at most 1,074 places after its point.
  for (; !Number.isInteger(value); value *= 2) power--;
  return { whole: BigInt(value), power };
}
const times = (a: Exact, b: Exact): Exact => ({ whole: a.whole * b.whole, power: a.power + b.power });
const larger = (a: Amount, b: Amount): Amount => (a > b ? a : b);

const coupling = ({ a, b, amount }: Pair, members: readonly Member[]): Coupling => ({
  amount: exact(amount),
  volumes: times(exact(larger(members[a]!.volume, amount)), exact(larger(members[b]!.volume, amount))),
});

/** Below 0 when the first coupling is the smaller. */
function compare(one: Coupling, other: Coupling): number {
  // An amount of 0 may have volumes of 0.
  if (one.amount.whole === 0n || other.amount.whole === 0n) return Number(one.amount.whole !== 0n) - Number(other.amount.whole !== 0n);
  const [v, w] = [times(one.amount, other.volumes), times(other.amount, one.volumes)];
  const power = Math.min(v.power, w.power);
  const by = (v.whole << BigInt(v.power - power)) - (w.whole << BigInt(w.power - power));
  return by < 0n ? -1 : by > 0n ? 1 : 0;
}

/** The bow of the band between two members: the one that crosses least, a part of its length. */
export function bowOf({ a, b }: { readonly a: number; readonly b: number }, members: readonly Member[]): number {
  const [from, to] = [members[a]!, members[b]!];
  const [dx, dy] = [to.x - from.x, to.y - from.y];
  // Only to save time: no point of a curve is further from the middle of the way than half the
  // way, and this keeps each disc that comes nearer than the whole way. So the margin is half
  // the way, far above any rounding. A way of no length has one curve for all bows.
  const [mx, my, way] = [(from.x + to.x) / 2, (from.y + to.y) / 2, Math.sqrt(dx * dx + dy * dy)];
  const near = members.filter(({ x, y, r }, i) =>
    r !== null && i !== a && i !== b && Math.sqrt((x - mx) * (x - mx) + (y - my) * (y - my)) < way + r);
  let [best, least] = [0, Infinity];
  for (const bow of BOWS) {
    const [cx, cy] = [mx - 2 * bow * dy, my + 2 * bow * dx];
    let hits = 0;
    for (let j = 0; j < POINTS; j++) {
      const t = (2 * j + 1) / (2 * POINTS);
      const [u, v, w] = [(1 - t) * (1 - t), 2 * t * (1 - t), t * t];
      const [x, y] = [u * from.x + v * cx + w * to.x, u * from.y + v * cy + w * to.y];
      if (near.some((disc) => (disc.x - x) * (disc.x - x) + (disc.y - y) * (disc.y - y) < disc.r! * disc.r!)) hits++;
    }
    const cost = 125 * hits + Math.round(1400 * Math.abs(bow));
    if (cost < least) [best, least] = [bow, cost];
  }
  return best;
}
