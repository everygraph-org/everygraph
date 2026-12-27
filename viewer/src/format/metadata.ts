// SPDX-License-Identifier: Apache-2.0 OR MIT
// What a map says of its data, checked (§ 2.2, § 5.3, § 5.6). A name of a later version is no
// fault: the reader opens the map and says what it does not know.

import { need } from "./bytes.ts";
import type { Json, JsonObject } from "./json.ts";

/** A part of the metadata that this reader does not know, to be shown by its keys and values. */
export interface Unknown {
  readonly unknown: JsonObject;
}

export type Origin =
  | { readonly from: "result"; readonly operation: string; readonly column?: string; readonly key?: string }
  | { readonly from: "column"; readonly name: string; readonly digest?: string }
  | { readonly from: "outside"; readonly name: string; readonly type: string; readonly digest?: string }
  | Unknown;

export interface Window {
  readonly column: string;
  readonly unit: "s" | "ms" | "us" | "ns" | null;
  readonly from: bigint | null;
  readonly to: bigint | null;
}

/** One step of the view, and what it keeps. */
export type Step =
  | { readonly window: Window }
  | { readonly edges: string }
  | { readonly nodes: string }
  | { readonly node_set: { readonly nodes: bigint; readonly digest?: string } }
  | Unknown;

/** The elements of the amounts of a measure, by its type. */
export const AMOUNTS = { uint64: "u64", decimal128: "i128", decimal256: "i256", float64: "f64" } as const;

export interface Measure {
  readonly name: string;
  readonly kind: "pairs" | "events" | "sum";
  readonly type: keyof typeof AMOUNTS;
  readonly scale?: number;
  readonly column?: string;
  readonly digest?: string;
}

/** The elements of the values of a layer, by its type. */
export const LAYER_VALUES = {
  uint8: "u8", uint16: "u16", uint32: "u32", uint64: "u64", int32: "i32", int64: "i64", float32: "f32",
  float64: "f64", decimal128: "i128", decimal256: "i256", category: "u8",
} as const;

export interface Layer {
  readonly title: string;
  readonly type: keyof typeof LAYER_VALUES;
  readonly origin: Origin;
  readonly unit?: string;
  readonly approximate?: true;
  readonly scale?: number;
  readonly legend?: readonly string[];
}

export interface Level {
  readonly modularity: number | null;
  readonly baseline: number | null;
  readonly weak: boolean;
}

export interface Metadata {
  readonly name: string;
  readonly description: string;
  readonly attribution: string;
  /** The thresholds of § 3.1, in pixels. */
  readonly zoom: {
    readonly region_px: number; readonly open_px: number; readonly node_px: number; readonly label_off_px: number;
  };
  readonly source: {
    readonly graph?: string;
    readonly nodes: bigint;
    readonly edges: bigint;
    readonly directed: boolean;
    readonly view: readonly Step[] | null;
    readonly hierarchy: Origin;
    readonly layout: { readonly kind: "nested-discs" | "coordinates" } | Unknown;
    readonly engine: string;
    readonly seed: string;
  };
  /** Those that this reader knows, in the order of the file: the first is the one to show. */
  readonly measures: readonly Measure[];
  /** Whether the first is the file's main one, for which `regions.partner` was made. */
  readonly mainIsKnown: boolean;
  readonly levels: readonly Level[];
  /** Those that this reader knows, by name. */
  readonly layers: ReadonlyMap<string, Layer>;
  /** The measures and layers that it names, known or not: `measure m1`, `layer l1`. */
  readonly described: ReadonlySet<string>;
  /** What it says and this reader does not know, each in a few words. */
  readonly unknown: readonly string[];
}

/** The counts of the section table that the metadata must agree with. */
export interface Counts {
  readonly nodes: number;
  readonly edges: bigint;
  readonly summary: number;
}

// A test of a value, which gives the value or undefined.
type Test<T> = (value: Json) => T | undefined;

const string: Test<string> = (v) => (typeof v === "string" ? v : undefined);
const boolean: Test<boolean> = (v) => (typeof v === "boolean" ? v : undefined);
const object: Test<JsonObject> = (v) => (v instanceof Map ? v : undefined);
const array: Test<Json[]> = (v) => (Array.isArray(v) ? v : undefined);
const count: Test<bigint> = (v) => (typeof v === "bigint" && v >= 0n ? v : undefined);
const number: Test<number> = (v) => (typeof v === "bigint" || typeof v === "number" ? Number(v) : undefined);
const scale: Test<number> = (v) => (typeof v === "bigint" && -76n <= v && v <= 76n ? Number(v) : undefined);
const matches = (pattern: RegExp): Test<string> => (v) => (typeof v === "string" && pattern.test(v) ? v : undefined);
const orNull = <T>(test: Test<T>): Test<T | null> => (v) => (v === null ? null : test(v));

const HEX_64 = matches(/^[0-9a-f]{64}$/);
const HEX_32 = matches(/^[0-9a-f]{32}$/);
/** An integer from −2^63 to 2^64 − 1 as text. */
const integer: Test<string> = (v) => {
  const digits = matches(/^(?:0|-?[1-9][0-9]{0,19})$/)(v);
  return digits !== undefined && -(1n << 63n) <= BigInt(digits) && BigInt(digits) < 1n << 64n ? digits : undefined;
};
const legend: Test<string[]> = (v) => {
  const kinds = array(v)?.filter((kind) => typeof kind === "string");
  if (kinds === undefined || kinds.length !== (v as Json[]).length || kinds.length > 256) return undefined;
  const size = new TextEncoder();
  return new Set(kinds).size === kinds.length && kinds.every((k) => size.encode(k).length <= 1024)
    ? kinds : undefined;
};

function get<T>(o: JsonObject, key: string, what: string, test: Test<T>): T {
  const value = o.get(key);
  need(value !== undefined, `metadata: ${what} has no ${key}`);
  const tested = test(value);
  need(tested !== undefined, `metadata: ${what}: ${key} is not what § 2.2 says`);
  return tested;
}

/** `{ [key]: value }` when the object has the key, else nothing. */
const optional = <K extends string, T>(o: JsonObject, key: K, what: string, test: Test<T>): { [k in K]?: T } =>
  (o.has(key) ? { [key]: get(o, key, what, test) } : {}) as { [k in K]?: T };

const isName = (name: string): boolean => /^[a-z0-9_-]{1,12}$/.test(name);

const COLUMN_TYPE = new RegExp(
  String.raw`^(?:u?int(?:8|16|32|64)|float(?:32|64)|bool|dictionary|timestamp\[(?:s|ms|us|ns)\]|` +
  String.raw`fixed_size_binary\[(?<width>[1-9][0-9]{0,6})\]|` +
  String.raw`decimal(?<bits>128|256)\((?<digits>[1-9][0-9]?), (?<scale>0|-?[1-9][0-9]?)\))$`);

/** Whether `text` is a type of docs/spec/eg-columns.md § 2, as it is written there. */
function isColumnType(text: string): boolean {
  const found = COLUMN_TYPE.exec(text);
  if (found === null) return false;
  const { width = 1, bits, digits = 1, scale = 0 } = found.groups ?? {};
  return Number(width) <= 1 << 20 && Number(digits) <= (bits === "128" ? 38 : 76) && Math.abs(Number(scale)) <= 76;
}

/** Whether a value has, at any depth, a key that confirms which graph the map is of (§ 2.2). */
function hasFingerprint(value: Json | undefined): boolean {
  if (Array.isArray(value)) return value.some(hasFingerprint);
  if (!(value instanceof Map)) return false;
  return value.has("key") || value.has("digest") || [...value.values()].some(hasFingerprint);
}

/** What each part needs of the whole: the map's counts, and the list of what is not known. */
interface Context extends Counts {
  readonly unknown: string[];
}

/** A digest, which a summary map does not have. */
const digest = (c: Context, o: JsonObject, what: string): { digest?: string } =>
  (c.summary > 0 ? {} : { digest: get(o, "digest", what, HEX_64) });

function readOrigin(c: Context, o: JsonObject, what: string): Origin {
  const from = get(o, "from", what, string);
  if (from === "result") {
    return {
      from, operation: get(o, "operation", what, string),
      ...optional(o, "column", what, string), ...optional(o, "key", what, HEX_32),
    };
  }
  if (from === "column") return { from, name: get(o, "name", what, string), ...digest(c, o, what) };
  if (from === "outside") {
    const type = get(o, "type", what, string);
    if (isColumnType(type)) return { from, type, name: get(o, "name", what, string), ...digest(c, o, what) };
    c.unknown.push(`${what}: outside values of type ${type}`);
  } else {
    c.unknown.push(`${what}: origin ${from}`);
  }
  return { unknown: o };
}

function readWindow(c: Context, o: JsonObject): Window | undefined {
  const unit = get(o, "unit", "window", orNull(string));
  if (unit !== null && unit !== "s" && unit !== "ms" && unit !== "us" && unit !== "ns") {
    c.unknown.push(`view: unit ${unit}`);
    return undefined;
  }
  const end = (key: string): bigint | null => {
    const digits = get(o, key, "window", orNull(integer));
    return digits === null ? null : BigInt(digits);
  };
  const [from, to] = [end("from"), end("to")];
  need(from !== null || to !== null, "metadata: a window: from is not an end, nor is to");
  need(from === null || to === null || from <= to, "metadata: a window: from is not at or before to");
  return { column: get(o, "column", "window", string), unit, from, to };
}

/** `most` is how many nodes the graph has: a step after a set of nodes only takes some away. */
function readStep(c: Context, value: Json, most: bigint): Step {
  const o = object(value);
  need(o?.size === 1, "metadata: a step of the view is not one key");
  const key = o.keys().next().value!;
  const inner = (): JsonObject => get(o, key, "a step", object);
  switch (key) {
    case "edges": return { edges: get(o, key, "a step", string) };
    case "nodes": return { nodes: get(o, key, "a step", string) };
    case "node_set": {
      const nodes = get(inner(), "nodes", key, count);
      need(BigInt(c.nodes) <= nodes && nodes <= most,
        "metadata: a node_set is not from the nodes of the map to those of the graph");
      return { node_set: { nodes, ...digest(c, inner(), key) } };
    }
    case "window": {
      const known = readWindow(c, inner());
      return known === undefined ? { unknown: o } : { window: known };
    }
    default:
      c.unknown.push(`view: step ${key}`);
      return { unknown: o };
  }
}

function readLayout(c: Context, o: JsonObject): Metadata["source"]["layout"] {
  const kind = get(o, "kind", "layout", string);
  if (kind === "nested-discs" || kind === "coordinates") return { kind };
  c.unknown.push(`layout: kind ${kind}`);
  return { unknown: o };
}

function readSource(c: Context, o: JsonObject): Metadata["source"] {
  const nodes = get(o, "nodes", "source", count);
  const edges = get(o, "edges", "source", count);
  const directed = get(o, "directed", "source", boolean);
  const graph = c.summary > 0 ? {} : { graph: get(o, "graph", "source", HEX_64) };
  const steps = get(o, "view", "source", orNull((v) => (array(v)?.length ? array(v) : undefined)));
  need(nodes >= BigInt(c.nodes) && edges >= c.edges && (steps !== null || nodes === BigInt(c.nodes)),
    "metadata: source counts fewer nodes or edges than the map, or others without a view");
  return {
    ...graph, nodes, edges, directed,
    view: steps?.map((s) => readStep(c, s, nodes)) ?? null,
    hierarchy: readOrigin(c, get(o, "hierarchy", "source", object), "hierarchy"),
    layout: readLayout(c, get(o, "layout", "source", object)),
    engine: get(o, "engine", "source", string),
    seed: get(o, "seed", "source", integer),
  };
}

/** The name of a measure, and the measure when its kind and type are known. */
function readMeasure(c: Context, value: Json): [string, Measure | undefined] {
  const o = object(value);
  need(o !== undefined, "metadata: a measure is not an object");
  const name = get(o, "name", "a measure", string);
  need(isName(name), `metadata: ${JSON.stringify(name)} does not name a measure`);
  const what = `measure ${name}`;
  const kind = get(o, "kind", what, string);
  const type = get(o, "type", what, string);
  if (!(kind === "pairs" || kind === "events" || kind === "sum") || !isKeyOf(AMOUNTS, type)) {
    c.unknown.push(`${what}: kind ${kind}, type ${type}`);
    return [name, undefined];
  }
  const [isSum, isDecimal] = [kind === "sum", type.startsWith("decimal")];
  need(isSum === (type !== "uint64"), `metadata: ${what}: type is not one of its kind`);
  for (const [key, fits] of [["scale", isDecimal], ["column", isSum], ["digest", isSum]] as const) {
    need(fits || !o.has(key), `metadata: ${what}: ${key} does not go with its type`);
  }
  return [name, {
    name, kind, type,
    ...(isSum && { column: get(o, "column", what, string), ...digest(c, o, what) }),
    ...(isDecimal && { scale: get(o, "scale", what, scale) }),
  }];
}

function readLayer(c: Context, name: string, value: Json): Layer | undefined {
  need(isName(name), `metadata: ${JSON.stringify(name)} does not name a layer`);
  const what = `layer ${name}`;
  const o = object(value);
  need(o !== undefined, `metadata: ${what} is not an object`);
  const type = get(o, "type", what, string);
  if (!isKeyOf(LAYER_VALUES, type)) {
    c.unknown.push(`${what}: type ${type}`);
    return undefined;
  }
  const title = get(o, "title", what, string);
  const from = readOrigin(c, get(o, "origin", what, object), what);
  const isApproximate = o.has("approximate") && get(o, "approximate", what, boolean);
  const isDecimal = type.startsWith("decimal");
  const isCategory = type === "category";
  for (const [key, fits] of [["scale", isDecimal], ["legend", isCategory]] as const) {
    need(fits || !o.has(key), `metadata: ${what}: ${key} does not go with its type`);
  }
  return {
    title, type, origin: from,
    ...optional(o, "unit", what, string),
    ...(isApproximate && { approximate: true }),
    ...(isDecimal && { scale: get(o, "scale", what, scale) }),
    ...(isCategory && { legend: get(o, "legend", what, legend) }),
  };
}

export function readMetadata(json: Json, table: Counts): Metadata {
  const c: Context = { nodes: table.nodes, edges: table.edges, summary: table.summary, unknown: [] };
  const o = object(json);
  need(o !== undefined, "metadata: it is not an object");
  get(o, "format", "it", (v) => v === "everygraph-egmap" || undefined);
  get(o, "version", "it", matches(/^1\.[0-9]+$/));
  const texts = {
    name: get(o, "name", "it", string),
    description: get(o, "description", "it", string),
    attribution: get(o, "attribution", "it", string),
  };
  const zoom = get(o, "zoom", "it", object);
  const pixels = (key: string): number => get(zoom, key, "zoom", number);
  const source = get(o, "source", "it", object);
  // A layer's own name is not such a key.
  const layersSaid = object(o.get("layers") ?? null)?.values() ?? [];
  need(c.summary === 0 || !(source.has("graph") || [source, o.get("measures"), ...layersSaid].some(hasFingerprint)),
    "metadata: a summary map with an identity, a key or a digest");
  const madeFrom = readSource(c, source);

  const listed = get(o, "measures", "it", array).map((value) => readMeasure(c, value));
  const measures = listed.flatMap(([, m]) => m ?? []);
  need(isEachOnce(listed.map(([name]) => name)), "metadata: the name of a measure is there twice");
  need(get(o, "measures", "it", array).filter((m) => object(m)?.get("kind") === "pairs").length === 1,
    "metadata: not one measure of kind pairs");
  need(isEachOnce(measures.map(({ kind, column }) => JSON.stringify([kind, column]))),
    "metadata: a measure of one kind and column is there twice");

  const levels = get(o, "levels", "it", array).map((value) => {
    const level = object(value);
    need(level !== undefined, "metadata: a level is not an object");
    return {
      modularity: get(level, "modularity", "a level", orNull(number)),
      baseline: get(level, "baseline", "a level", orNull(number)),
      weak: get(level, "weak", "a level", boolean),
    };
  });
  const layers = new Map<string, Layer>();
  // By name, so that what is unknown is said in one order whatever that of the file.
  const described = o.has("layers") ? get(o, "layers", "it", object) : new Map<string, Json>();
  for (const name of [...described.keys()].sort()) {
    const known = readLayer(c, name, described.get(name)!);
    if (known !== undefined) layers.set(name, known);
  }
  if (o.has("time")) get(o, "time", "it", object);

  return {
    ...texts,
    zoom: {
      region_px: pixels("region_px"), open_px: pixels("open_px"),
      node_px: pixels("node_px"), label_off_px: pixels("label_off_px"),
    },
    source: madeFrom,
    measures,
    mainIsKnown: listed[0]?.[1] !== undefined,
    levels, layers, unknown: c.unknown,
    described: new Set([...listed.map(([name]) => `measure ${name}`), ...[...described.keys()].map((name) => `layer ${name}`)]),
  };
}

const isKeyOf = <T extends object>(o: T, key: PropertyKey): key is keyof T => Object.hasOwn(o, key);
const isEachOnce = (values: readonly string[]): boolean => new Set(values).size === values.length;
