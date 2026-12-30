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
  /** How many there are, also those that `hits` has no room for: as the text is written, and in the other spellings. */
  readonly total: number;
  /** How many the other spellings find. Nobody looks for them, and this is null, when the text as it is written fills `hits`. */
  readonly spelled: number | null;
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
  /** How the last text compares with the one before it. */
  order = 0;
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

/** Calls `tell` with each name of a page, in their order; what it was told is right only when this has thrown nothing. */
function eachName(page: Uint8Array, told: Told, nodes: number, tell: (text: string, bytes: Uint8Array, node: number) => void): void {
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
    const text = textOf(rows.text, `${PAGE}: a text that is not UTF-8`);
    need(cut(rows.text).length === rows.text.length, `${PAGE}: a beginning that is longer than the least`);
    tell(text, rows.text, node);
  }
  const [goesOn, isLast] = [rows.rest[0] === 1, told.before + told.names === nodes];
  need(!goesOn || !isLast, `${PAGE}: its last text goes on, and no name follows`);
  const order = told.bound === null ? 0 : compare(told.bound, rows.text);
  need(goesOn || isLast ? order === 0 : order >= 0, `${PAGE}: its last name is not the one that the index says`);
}

/** The first of the pages of `below` for which `is` holds, as a page of the index says them; null for none. */
function findPage(page: Uint8Array, told: Told, below: ArrayEntry, is: (page: Told) => boolean): Told | null {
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
  need((child + rows.count === chunks) === (end === chunksEnd), wrong);
  need(told.bound === null || compare(told.bound, rows.text) === 0, `${PAGE}: its bound is not that of the last page below it`);
  return found;
}

const encoder = new TextEncoder();

/** The other ways to write a text that are looked for, without those that find nothing more. */
function spellings(text: string): string[] {
  const composed = text.normalize("NFC");
  const lower = composed.toLowerCase();
  const [first = ""] = lower;
  const others = [composed, lower, composed.toUpperCase(), first.toUpperCase() + lower.slice(first.length)];
  return others.filter((one, i) => ![text, ...others.slice(0, i)].some((before) => one.startsWith(before)));
}

/** The look-ups of one map. A name has a place: how many are before it in their order, by the bytes of the texts, then by node. */
export class NodeSearch {
  readonly #levels: readonly ArrayEntry[];
  readonly #nodes: number;
  readonly #metadata: Metadata;
  readonly #read: ReadPage;

  /** `levels` are those of the map, one at least, and of `nodes` nodes. */
  constructor(levels: readonly ArrayEntry[], nodes: number, metadata: Metadata, read: ReadPage) {
    this.#levels = levels;
    this.#nodes = nodes;
    this.#metadata = metadata;
    this.#read = read;
  }

  /** The nodes that a text finds, `most` of them at the most. */
  async find(text: string, most: number): Promise<NodeHits> {
    // Half of a surrogate pair is in no identifier.
    if (!text.isWellFormed()) return { hits: [], total: 0, spelled: null };
    const hits: NodeHit[] = [];
    const add = async (from: number, to: number, as: NodeHit["as"]): Promise<void> => {
      for (const name of await this.names(from, Math.min(to, from + most - hits.length))) {
        hits.push({ ...name, type: typeOf(this.#metadata, name.node), as: as === "same" && !name.isWhole ? "begins" : as });
      }
    };
    const [from, to] = await this.beginning(text);
    const same = await this.#equal(text);
    const [typed, typedEnd] = await this.#ofType(text);
    await add(from, same, "same");
    await add(typed, typedEnd, "same");
    await add(same, to, "begins");
    const total = to - from + typedEnd - typed;
    if (hits.length >= most) return { hits, total, spelled: null };
    let spelled = 0;
    for (const other of spellings(text)) {
      const [from, to] = await this.beginning(other);
      await add(from, to, "spelled");
      spelled += to - from;
    }
    return { hits, total: total + spelled, spelled };
  }

  /** The places of the names that begin with a text, the end not included. */
  async beginning(text: string): Promise<[from: number, to: number]> {
    const key = cut(encoder.encode(text));
    if (key.length === 0) return [0, this.#nodes];
    const after = key.slice();
    // No byte of UTF-8 is 255.
    after[after.length - 1]! += 1;
    return [await this.#first(key), await this.#first(after)];
  }

  /** The names at the places `from` to `to`, `to` not included. All of them are held: the caller bounds how many. */
  async names(from: number, to: number): Promise<Pick<NodeHit, "node" | "text" | "isWhole">[]> {
    const names: Pick<NodeHit, "node" | "text" | "isWhole">[] = [];
    to = Math.min(to, this.#nodes);
    while (from < to) {
      const { page, told } = (await this.#page((told) => told.before + told.names > from))!;
      let place = told.before;
      eachName(page, told, this.#nodes, (text, bytes, node) => {
        if (from <= place && place < to) names.push({ node, text, isWhole: bytes.length <= WHOLE });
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
  async #ofType(text: string): Promise<[from: number, to: number]> {
    const colon = text.indexOf(":");
    const nodes = colon < 0 ? null : nodesOf(this.#metadata, text.slice(0, colon));
    if (nodes === null) return [0, 0];
    const rest = text.slice(colon + 1);
    const [first, end] = [await this.#first(cut(encoder.encode(rest))), await this.#equal(rest)];
    const from = await this.#firstNode(first, end, nodes[0]);
    return [from, await this.#firstNode(from, end, nodes[1])];
  }

  /** The first of the places of one text whose node is not below `node`. */
  async #firstNode(from: number, to: number, node: number): Promise<number> {
    while (from < to) {
      const middle = Math.floor((from + to) / 2);
      const [name] = await this.names(middle, middle + 1);
      if (name!.node < node) from = middle + 1;
      else to = middle;
    }
    return from;
  }

  /** The place of the first name whose text is not below `key`. */
  async #first(key: Uint8Array): Promise<number> {
    const found = await this.#page(({ bound }) => bound !== null && compare(bound, key) >= 0);
    if (found === null) return this.#nodes;
    let place = found.told.before;
    eachName(found.page, found.told, this.#nodes, (_, bytes) => { if (compare(bytes, key) < 0) place++; });
    return place;
  }

  /** The first page of names for which `is` holds, and what the index says of it; null for none. */
  async #page(is: (page: Told) => boolean): Promise<{ page: Uint8Array; told: Told } | null> {
    const root = this.#levels.at(-1)!;
    let told: Told = { number: 0, at: { offset: 0, length: root.length - 16 }, before: 0, names: this.#nodes, above: null, bound: null };
    for (let k = this.#levels.length - 1; k > 0; k--) {
      const page = await this.#read(this.#levels[k]!, told.number, told.at);
      const next = findPage(page, told, this.#levels[k - 1]!, is);
      if (next === null) return null;
      told = next;
    }
    return { page: await this.#read(this.#levels[0]!, told.number, told.at), told };
  }
}
