// SPDX-License-Identifier: Apache-2.0 OR MIT
// The search of the nodes by their identifiers (§ 5.7): a sorted table in pages, with levels of
// pages above it that say where each is. A look-up reads one page a level, and trusts none.

import { chunksOf, type ArrayEntry } from "./arrays.ts";
import { need, text as textOf, Varints, type Span } from "./bytes.ts";
import { nodesOf, typeOf, type Metadata } from "./metadata.ts";

/** The most bytes of a text that is a whole identifier; and of any text, which ends with the character that passes them. */
const WHOLE = 1024;
const LONGEST = WHOLE + 4;

/** A node that a text finds. */
export interface NodeHit {
  readonly node: number;
  /** Its identifier; only the beginning of it, of more than 1,024 bytes, where `isWhole` is false. */
  readonly text: string;
  readonly isWhole: boolean;
  /** Its type, null where the map says none: two nodes of different types can have one identifier. */
  readonly type: string | null;
  /**
   * Whether the text is its whole identifier, after its type or not; or its first letters; or that
   * only in another spelling. A longer identifier than the map keeps is never `same`: others may
   * begin alike.
   */
  readonly as: "same" | "begins" | "spelled";
}

export interface NodeHits {
  /** The same first, then those that begin with the text, then its other spellings, each in the order of the map. */
  readonly hits: readonly NodeHit[];
  /** How many there are, in the other spellings too, and also those that `hits` has no room for. */
  readonly total: number;
}

/** Reads the chunk `i` of a level of the index, which is at `at` from the start of its array. */
export type ReadPage = (level: ArrayEntry, i: number, at: Span) => Promise<Uint8Array>;

const PAGE = "a page of search.*";

/** What is known of a page before it is read. */
interface Told {
  /** Its number in its array, and where it is there. */
  readonly number: number;
  readonly at: Span;
  /** The names before it, and those in it or below it. */
  readonly before: number;
  readonly names: number;
  /** The bounds of the page before it, and its own; null where nothing says it. */
  readonly above: Uint8Array | null;
  readonly bound: Uint8Array | null;
}

function compare(a: Uint8Array, b: Uint8Array): number {
  const most = Math.min(a.length, b.length);
  for (let i = 0; i < most; i++) if (a[i] !== b[i]) return a[i]! - b[i]!;
  return a.length - b.length;
}

/** The texts of a page, one after the other in one buffer: a page can hold texts a thousand times as long as it is. */
class Rows {
  readonly before: number;
  readonly count: number;
  /** Of names, whether the last text goes on, as 0 or 1; else the number and the place of the first page below. */
  readonly rest: readonly number[];
  /** How the last text compares with the one before it, and how many bytes from its start are the same. */
  order = 0;
  shared = 0;
  readonly #page: Uint8Array;
  readonly #lengths: Varints;
  readonly #values: Varints;
  #texts: number;
  #left: number;
  readonly #text = new Uint8Array(LONGEST);
  #length = 0;

  /** Checks the head of a page, of names or of the index, and the lengths of its texts. */
  constructor(page: Uint8Array, isNames: boolean) {
    const numbers = new Varints(page, PAGE);
    [this.before, this.count] = [numbers.next(), numbers.next()];
    this.rest = isNames ? [numbers.next()] : [numbers.next(), numbers.next()];
    need(!isNames || this.rest[0]! <= 1, `${PAGE}: a text goes on or not`);
    const bytes = numbers.next();
    // Each text has three integers or more.
    need(1 <= this.count && this.count <= page.length / 3, `${PAGE}: no text, or more than it has room for`);
    this.#lengths = new Varints(page, PAGE, numbers.at);
    let [last, sum] = [0, 0];
    for (let i = 0; i < this.count; i++) {
      const [length, shared] = [numbers.next(), numbers.next()];
      need(length <= LONGEST && shared <= Math.min(length, last), `${PAGE}: a text is too long, or shares more than there is`);
      last = length;
      sum += length - shared;
    }
    need(sum === bytes && bytes <= page.length - numbers.at, `${PAGE}: the texts do not have the bytes that it says`);
    this.#page = page;
    this.#texts = numbers.at;
    this.#values = new Varints(page, PAGE, numbers.at + bytes);
    this.#left = this.count;
  }

  /** The last text, until the next one is read. */
  get text(): Uint8Array {
    return this.#text.subarray(0, this.#length);
  }

  /** Goes to the next text; false at the end, after which there are only zeros. */
  next(): boolean {
    if (this.#left === 0) {
      need(this.#page.subarray(this.#values.at).every((byte) => byte === 0), `${PAGE}: bytes after its content`);
      return false;
    }
    this.#left--;
    const [length, shared] = [this.#lengths.next(), this.#lengths.next()];
    const own = this.#page.subarray(this.#texts, this.#texts += length - shared);
    this.order = compare(own, this.text.subarray(shared));
    this.shared = shared;
    this.#text.set(own, shared);
    this.#length = length;
    return true;
  }

  /** The next integer beside the texts. */
  value(): number {
    return this.#values.next();
  }
}

/** Refuses a page whose head is another than what the page above says of it. */
const needTold = (told: Told, before: number, names: number): void =>
  need(before === told.before && names === told.names, `${PAGE}: other names than the index says`);

/** A text as the table has it: all of it, or as few of its first characters as have more than 1,024 bytes. */
function cut(bytes: Uint8Array): Uint8Array {
  let end = Math.min(bytes.length, WHOLE + 1);
  while (end < bytes.length && (bytes[end]! & 0xc0) === 0x80) end++;
  return bytes.subarray(0, end);
}

/** Where the last character of a text starts, of which more may follow. */
function lastOf(text: Uint8Array): number {
  let at = Math.max(text.length - 1, 0);
  while (at > 0 && (text[at]! & 0xc0) === 0x80) at--;
  return at;
}

const NOT_TEXT = `${PAGE}: a text that is not UTF-8`;

/**
 * Checks the last text of `rows`, where the one before it was checked. Of what they share only the
 * last character, which may end otherwise here, is read again: a page can have a hundred thousand
 * texts of a thousand bytes.
 */
function checkText({ text, shared }: Rows): void {
  const own = text.subarray(lastOf(text.subarray(0, shared)));
  if (own.some((byte) => byte >= 0x80)) textOf(own, NOT_TEXT);
  need(lastOf(text) <= WHOLE, `${PAGE}: a beginning that is longer than the least`);
}

/** Counts the texts of a page that are below `key`, of each reading only what it does not share with the one before it. */
class Below {
  count = 0;
  readonly #key: Uint8Array;
  /** How many bytes from its start the last text and the key share, and whether it is below. */
  #same = 0;
  #is = false;

  constructor(key: Uint8Array) {
    this.#key = key;
  }

  take(text: Uint8Array, shared: number): void {
    // Else it differs from the key where the last one did.
    if (shared <= this.#same) {
      const most = Math.min(text.length, this.#key.length);
      let same = shared;
      while (same < most && text[same] === this.#key[same]) same++;
      this.#same = same;
      this.#is = same < this.#key.length && (same === text.length || text[same]! < this.#key[same]!);
    }
    if (this.#is) this.count++;
  }
}

/** Calls `tell` with the text of each name of a page, how much of it is that of the one before, and its node, in their order; what it was told is right only when this has thrown nothing. */
function eachName(page: Uint8Array, told: Told, nodes: number, tell: (text: Uint8Array, shared: number, node: number) => void): void {
  const rows = new Rows(page, true);
  needTold(told, rows.before, rows.count);
  let node = 0;
  for (let i = 0; rows.next(); i++) {
    const [last, step] = [node, rows.value()];
    node += step % 2 === 0 ? step / 2 : -(step + 1) / 2;
    need(0 <= node && node < nodes, `${PAGE}: a node that the map does not have`);
    const isAfter = i === 0 ? told.above === null || compare(told.above, rows.text) <= 0
      : rows.order > 0 || (rows.order === 0 && node > last);
    need(isAfter, `${PAGE}: the names are not in order`);
    checkText(rows);
    tell(rows.text, rows.shared, node);
  }
  const [goesOn, isLast] = [rows.rest[0] === 1, told.before + told.names === nodes];
  need(!goesOn || !isLast, `${PAGE}: its last text goes on, and no name follows`);
  const order = told.bound === null ? 0 : compare(told.bound, rows.text);
  need(goesOn || isLast ? order === 0 : order >= 0, `${PAGE}: its last name is not the one that the index says`);
}

/** The first of the pages of `below` for which `is` holds, as a page of the index says them in a map of `nodes` nodes; null for none. */
function findPage(page: Uint8Array, told: Told, nodes: number, below: ArrayEntry, is: (page: Told) => boolean): Told | null {
  const rows = new Rows(page, false);
  const [child, start] = rows.rest as [number, number];
  const chunks = chunksOf(below);
  const chunksEnd = below.length - 8 * (chunks + 1);
  const wrong = `${PAGE}: the pages below it do not fill their array`;
  need(child + rows.count <= chunks && (child === 0) === (start === 0), wrong);
  let [found, end, before]: [Told | null, number, number] = [null, start, rows.before];
  let above = told.above;
  for (let number = child; rows.next(); number++) {
    need(number === child ? above === null || compare(above, rows.text) <= 0 : rows.order >= 0, `${PAGE}: the bounds are not in order`);
    const [length, names] = [rows.value(), rows.value()];
    need(length > 0 && end + length <= chunksEnd, wrong);
    need(names > 0 && before + names <= told.before + told.names, `${PAGE}: other names than the index says`);
    const each: Told = { number, at: { offset: end, length }, before, names, above, bound: rows.text.slice() };
    if (found === null && is(each)) found = each;
    above = each.bound;
    [end, before] = [end + length, before + names];
  }
  needTold(told, rows.before, before - rows.before);
  // The last page below it is the last of its array, ends where that does, and has the last name.
  const isLast = child + rows.count === chunks;
  need(isLast === (end === chunksEnd) && isLast === (told.before + told.names === nodes), wrong);
  need(told.bound === null || compare(told.bound, rows.text) === 0, `${PAGE}: its bound is not that of the last page below it`);
  return found;
}

const encoder = new TextEncoder();

/** The other ways to write a text that are looked for. */
function spellings(text: string): string[] {
  const lower = text.toLowerCase();
  const [first = ""] = lower;
  const cases = [text, lower, text.toUpperCase(), first.toUpperCase() + lower.slice(first.length)];
  // Composed after the change of case, which can take a letter and its accent apart.
  return [...new Set(cases.map((one) => one.normalize("NFC")))].filter((one) => one !== text);
}

/** How long the pages are gone through until a stop is looked for, in milliseconds. */
const WORK_MS = 8;

/** Places of names, `to` not included. */
type Places = readonly [from: number, to: number];

/** What of `places` is in none of `others`. */
const without = (places: Places, others: readonly Places[]): Places[] => others.reduce<Places[]>((left, [from, to]) =>
  left.flatMap(([a, b]): Places[] => [[a, Math.min(b, from)], [Math.max(a, to), b]]).filter(([a, b]) => a < b), [places]);

/** The look-ups of one map. A name has a place: how many are before it in their order, by the bytes of the texts, then by node. */
export class NodeSearch {
  readonly #levels: readonly ArrayEntry[];
  readonly #nodes: number;
  readonly #metadata: Metadata;
  readonly #read: ReadPage;
  readonly #stop: AbortSignal | undefined;
  /** The last page to be gone through, and when what waits for this thread could last go on. */
  #turn: Promise<unknown> = Promise.resolve();
  #since = performance.now();

  /** `levels` are those of the map, one at least, and of `nodes` nodes. A look-up ends by `stop`, also where it has all its pages. */
  constructor(levels: readonly ArrayEntry[], nodes: number, metadata: Metadata, read: ReadPage, stop?: AbortSignal) {
    this.#levels = levels;
    this.#nodes = nodes;
    this.#metadata = metadata;
    this.#read = read;
    this.#stop = stop;
  }

  /** The nodes that a text finds, `most` of them at the most. */
  async find(text: string, most: number): Promise<NodeHits> {
    // Half of a surrogate pair is in no identifier.
    if (!text.isWellFormed()) return { hits: [], total: 0 };
    // All at once, so that a server is waited for as long as for one text.
    const [begins, same, typed, ...spelled] = await Promise.all([
      this.beginning(text), this.#equal(text), this.#ofType(text), ...spellings(text).map((other) => this.beginning(other)),
    ]);
    const hits: NodeHit[] = [];
    // Two texts that are not the same can be so as far as the table has them: each name is given once.
    const given: Places[] = [];
    let total = 0;
    const add = async (places: Places, as: NodeHit["as"]): Promise<void> => {
      for (const [from, to] of without(places, given)) {
        for (const name of await this.names(from, Math.min(to, from + most - hits.length))) {
          hits.push({ ...name, type: typeOf(this.#metadata, name.node), as: as === "same" && !name.isWhole ? "begins" : as });
        }
        total += to - from;
      }
      given.push(places);
    };
    await add([begins[0], same], "same");
    await add(typed, "same");
    await add([same, begins[1]], "begins");
    for (const places of spelled) await add(places, "spelled");
    return { hits, total };
  }

  /** The places of the names that begin with a text, the end not included. */
  async beginning(text: string): Promise<Places> {
    const key = cut(encoder.encode(text));
    if (key.length === 0) return [0, this.#nodes];
    const after = key.slice();
    // No byte of UTF-8 is 255.
    after[after.length - 1]! += 1;
    return Promise.all([this.#first(key), this.#first(after)]);
  }

  /** The names at the places `from` to `to`, `to` not included. All of them are held: the caller bounds how many. */
  async names(from: number, to: number): Promise<Pick<NodeHit, "node" | "text" | "isWhole">[]> {
    const names: Pick<NodeHit, "node" | "text" | "isWhole">[] = [];
    to = Math.min(to, this.#nodes);
    while (from < to) {
      const told = (await this.#find((told) => told.before + told.names > from))!;
      let place = told.before;
      await this.#eachName(told, (text, _, node) => {
        if (from <= place && place < to) names.push({ node, text: textOf(text, NOT_TEXT), isWhole: text.length <= WHOLE });
        place++;
      });
      from = place;
    }
    return names;
  }

  /** The place after the names whose text is `text`, or would be after them. */
  #equal(text: string): Promise<number> {
    const key = cut(encoder.encode(text));
    const after = new Uint8Array(key.length + 1);
    after.set(key);
    return this.#first(after);
  }

  /** The places of the names that a text `T:rest` finds, `rest` of the type `T`. */
  async #ofType(text: string): Promise<Places> {
    const colon = text.indexOf(":");
    const nodes = colon < 0 ? null : nodesOf(this.#metadata, text.slice(0, colon));
    if (nodes === null) return [0, 0];
    const rest = text.slice(colon + 1);
    const [first, end] = await Promise.all([this.#first(cut(encoder.encode(rest))), this.#equal(rest)]);
    return Promise.all([this.#firstNode(first, end, nodes[0]), this.#firstNode(first, end, nodes[1])]);
  }

  /** The first of the places of one text whose node is not below `node`. */
  async #firstNode(from: number, to: number, node: number): Promise<number> {
    while (from < to) {
      const middle = Math.floor((from + to) / 2);
      const told = (await this.#find((told) => told.before + told.names > middle))!;
      // All of them that are in this page, at once.
      const [first, end] = [Math.max(from, told.before), Math.min(to, told.before + told.names)];
      let [place, below] = [told.before, 0];
      await this.#eachName(told, (_, __, of) => {
        if (first <= place && place < end && of < node) below++;
        place++;
      });
      if (below === end - first) from = end;
      else if (below > 0) return first + below;
      else to = first;
    }
    return from;
  }

  /** The place of the first name whose text is not below `key`. */
  async #first(key: Uint8Array): Promise<number> {
    const told = await this.#find(({ bound }) => bound !== null && compare(bound, key) >= 0);
    if (told === null) return this.#nodes;
    const below = new Below(key);
    await this.#eachName(told, (text, shared) => below.take(text, shared));
    return told.before + below.count;
  }

  /** What the index says of the first page of names for which `is` holds; null for none. */
  async #find(is: (page: Told) => boolean): Promise<Told | null> {
    const root = this.#levels.at(-1)!;
    let told: Told = { number: 0, at: { offset: 0, length: root.length - 16 }, before: 0, names: this.#nodes, above: null, bound: null };
    for (let k = this.#levels.length - 1; k > 0; k--) {
      const of = told;
      const next = await this.#through(k, of, (page) => findPage(page, of, this.#nodes, this.#levels[k - 1]!, is));
      if (next === null) return null;
      told = next;
    }
    return told;
  }

  #eachName(told: Told, tell: Parameters<typeof eachName>[3]): Promise<void> {
    return this.#through(0, told, (page) => eachName(page, told, this.#nodes, tell));
  }

  /** Reads a page of the level `k` and goes `through` it. The look-ups that wait take turns, so that each sees how long the ones before it took. */
  async #through<T>(k: number, { number, at }: Told, through: (page: Uint8Array) => T): Promise<T> {
    const page = await this.#read(this.#levels[k]!, number, at);
    const turn = this.#turn.then(async () => {
      if (performance.now() - this.#since > WORK_MS) {
        // A stop is a message, which comes when this thread has nothing to do.
        await new Promise<void>((resolve) => { setTimeout(resolve); });
        this.#since = performance.now();
      }
      this.#stop?.throwIfAborted();
      return through(page);
    });
    // An error is that of its look-up alone.
    this.#turn = turn.catch(() => undefined);
    return turn;
  }
}
