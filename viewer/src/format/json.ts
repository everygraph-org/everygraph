// SPDX-License-Identifier: Apache-2.0 OR MIT
// The JSON of the metadata (§ 2.2). `JSON.parse` keeps the last of two equal keys and rounds
// an integer above 2^53, and says neither.

import { need, refuse, text } from "./bytes.ts";

/** An integer of 64 bits is a bigint, every other number a number. */
export type Json = null | boolean | string | bigint | number | Json[] | JsonObject;
/** A map and no object: a key such as `__proto__` is only a key. */
export type JsonObject = Map<string, Json>;

const MOST_DEPTH = 64;
const NO = "metadata: it is not the JSON of § 2.2";
const SPACE = /[ \t\n\r]*/y;
const NUMBER = /-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?/y;
const WORDS = [["null", null], ["true", true], ["false", false]] as const;

export function parseJson(bytes: Uint8Array): Json {
  const source = text(bytes, `${NO}, in UTF-8`);
  let at = 0;

  const token = (pattern: RegExp): string => {
    pattern.lastIndex = at;
    const found = pattern.exec(source)?.[0] ?? "";
    at += found.length;
    return found;
  };
  /** Takes `mark` and the space after it, if it is next. */
  const take = (mark: string): boolean => {
    if (!source.startsWith(mark, at)) return false;
    at += mark.length;
    token(SPACE);
    return true;
  };
  const string = (): string => {
    const start = at;
    do at += source[at] === "\\" ? 2 : 1;
    while (at < source.length && source[at] !== '"');
    at += 1;
    let value: string;
    try {
      value = JSON.parse(source.slice(start, at)) as string;
    } catch {
      refuse(NO);
    }
    need(value.isWellFormed(), `${NO}: half of a surrogate pair`);
    token(SPACE);
    return value;
  };
  const number = (): bigint | number => {
    const found = token(NUMBER);
    need(found !== "", NO);
    token(SPACE);
    if (/^-?[0-9]{1,20}$/.test(found) && found !== "-0") {
      const integer = BigInt(found);
      if (integer >= -(1n << 63n) && integer < 1n << 64n) return integer;
    }
    const value = Number(found);
    need(Number.isFinite(value), `${NO}: ${found.slice(0, 40)} is above the largest binary64 value`);
    return value;
  };
  /** The items up to `end`, each after the last one's comma. */
  const items = (end: string, item: () => void): void => {
    if (take(end)) return;
    do item();
    while (take(","));
    need(take(end), NO);
  };
  /** A value under `depth` objects and arrays. */
  const value = (depth: number): Json => {
    if (source[at] === '"') return string();
    for (const [word, meaning] of WORDS) if (take(word)) return meaning;
    const isObject = take("{");
    if (!isObject && !take("[")) return number();
    need(depth < MOST_DEPTH, `metadata: objects and arrays more than ${MOST_DEPTH} deep`);
    if (!isObject) {
      const array: Json[] = [];
      items("]", () => array.push(value(depth + 1)));
      return array;
    }
    const object: JsonObject = new Map();
    items("}", () => {
      const key = string();
      need(!object.has(key), "metadata: a key twice in one object");
      need(!key.startsWith("$serde_json::"), "metadata: a key that is reserved");
      need(take(":"), NO);
      object.set(key, value(depth + 1));
    });
    return object;
  };

  token(SPACE);
  const out = value(0);
  need(at === source.length, NO);
  return out;
}
