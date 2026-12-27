// SPDX-License-Identifier: Apache-2.0 OR MIT
// The JSON of the metadata (§ 2.2). `JSON.parse` keeps the last of two equal keys and rounds
// an integer above 2^53, and says neither. It also builds all that it reads, which may be more
// than 100 MiB (§ 9): here the text is checked in place, and only what is asked for is built.

import { need, refuse, text } from "./bytes.ts";

/** A value in a checked text: the place where it starts. */
export interface Json {
  readonly source: string;
  readonly at: number;
}
/** A map and no object: a key such as `__proto__` is only a key. */
export type JsonObject = ReadonlyMap<string, Json>;
/** An integer of 64 bits is a bigint, every other number a number. */
export type Scalar = null | boolean | string | bigint | number;

/** Told of each item inside a value, at any depth: its key, null in an array, and its place. */
type Seen = (key: string | null, at: number, depth: number) => void;

const MOST_DEPTH = 64;
const NO = "metadata: it is not the JSON of § 2.2";
const SPACE = /[ \t\n\r]*/y;
const NUMBER = /-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?/y;
const WORDS = [["null", null], ["true", true], ["false", false]] as const;

/** Checks that all of `bytes` is one value, and gives it. */
export function parseJson(bytes: Uint8Array): Json {
  const source = text(bytes, `${NO}, in UTF-8`);
  const at = pastSpace(source, 0);
  need(pass(source, at, 0) === source.length, NO);
  return { source, at };
}

/** The value, or undefined for an object or an array. */
export const scalar = ({ source, at }: Json): Scalar | undefined =>
  (source[at] === "{" || source[at] === "[" ? undefined : scalarAt(source, at).value);

export function object({ source, at }: Json): JsonObject | undefined {
  if (source[at] !== "{") return undefined;
  const out = new Map<string, Json>();
  pass(source, at, 0, (key, at, depth) => { if (depth === 0) out.set(key!, { source, at }); });
  return out;
}

/** What `read` makes of each item of an array, one after the other. */
export function list<T>({ source, at }: Json, read: (item: Json) => T): T[] | undefined {
  if (source[at] !== "[") return undefined;
  const out: T[] = [];
  pass(source, at, 0, (_, at, depth) => { if (depth === 0) out.push(read({ source, at })); });
  return out;
}

/** Whether an object in the value, at any depth, has one of `keys`. */
export function hasKey({ source, at }: Json, keys: readonly string[]): boolean {
  let has = false;
  pass(source, at, 0, (key) => { has ||= key !== null && keys.includes(key); });
  return has;
}

/** The value as it is written. */
export const textOf = ({ source, at }: Json): string => source.slice(at, pass(source, at, 0)).trimEnd();

/** Checks the value at `at`, under `depth` objects and arrays; gives the place after it and its space. */
function pass(source: string, at: number, depth: number, seen?: Seen): number {
  const isObject = source[at] === "{";
  if (!isObject && source[at] !== "[") return pastSpace(source, scalarAt(source, at).end);
  need(depth < MOST_DEPTH, `metadata: objects and arrays more than ${MOST_DEPTH} deep`);
  const last = isObject ? "}" : "]";
  const keys = new Set<string>();
  at = pastSpace(source, at + 1);
  if (source[at] === last) return pastSpace(source, at + 1);
  for (;;) {
    let key: string | null = null;
    if (isObject) {
      const { value, end } = stringAt(source, at);
      need(!keys.has(value), "metadata: a key twice in one object");
      need(!value.startsWith("$serde_json::"), "metadata: a key that is reserved");
      keys.add(value);
      key = value;
      at = pastSpace(source, end);
      need(source[at] === ":", NO);
      at = pastSpace(source, at + 1);
    }
    seen?.(key, at, depth);
    at = pass(source, at, depth + 1, seen);
    if (source[at] === last) return pastSpace(source, at + 1);
    need(source[at] === ",", NO);
    at = pastSpace(source, at + 1);
  }
}

const pastSpace = (source: string, at: number): number => at + tokenAt(SPACE, source, at).length;

function tokenAt(pattern: RegExp, source: string, at: number): string {
  pattern.lastIndex = at;
  return pattern.exec(source)?.[0] ?? "";
}

function scalarAt(source: string, at: number): { value: Scalar; end: number } {
  if (source[at] === '"') return stringAt(source, at);
  for (const [word, value] of WORDS) if (source.startsWith(word, at)) return { value, end: at + word.length };
  const found = tokenAt(NUMBER, source, at);
  need(found !== "", NO);
  const end = at + found.length;
  if (/^-?[0-9]{1,20}$/.test(found) && found !== "-0") {
    const integer = BigInt(found);
    if (integer >= -(1n << 63n) && integer < 1n << 64n) return { value: integer, end };
  }
  const value = Number(found);
  need(Number.isFinite(value), `${NO}: ${found.slice(0, 40)} is above the largest binary64 value`);
  return { value, end };
}

function stringAt(source: string, at: number): { value: string; end: number } {
  need(source[at] === '"', NO);
  let end = at;
  do end += source[end] === "\\" ? 2 : 1;
  while (end < source.length && source[end] !== '"');
  end += 1;
  let value: string;
  try {
    value = JSON.parse(source.slice(at, end)) as string;
  } catch {
    refuse(NO);
  }
  need(value.isWellFormed(), `${NO}: half of a surrogate pair`);
  return { value, end };
}
