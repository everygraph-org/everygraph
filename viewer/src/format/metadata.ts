// SPDX-License-Identifier: Apache-2.0 OR MIT
// What a map says of its data, checked (§ 2.2, § 5.3, § 5.6). A name of a later version is no
// fault: the reader opens the map and says what it does not know.

import { need, needFormat, utf8Length } from "./bytes.ts";
import { hasKey, list, object, scalar, textOf, type Json, type JsonObject, type Scalar } from "./json.ts";

/** A part of the metadata that this reader does not know: its text, to be shown. */
export interface Unknown {
  readonly unknown: string;
}

export type Origin =
  | { readonly from: "result"; readonly operation: string; readonly column?: string; readonly key?: string }
  | { readonly from: "column"; readonly name: string; readonly digest?: string }
  | { readonly from: "outside"; readonly name: string; readonly type: string; readonly digest?: string }
  | Unknown;

/** What the edges between two nodes count for in the grouping: one, how many they are, or the sum of a column. */
export type Weight =
  | { readonly kind: "pairs" | "events" }
  | { readonly kind: "sum"; readonly column: string }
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

/** The least and the largest amount, integers without their scale. */
export type Extent = { readonly least: bigint; readonly most: bigint } | { readonly least: number; readonly most: number };

export interface Measure {
  readonly name: string;
  readonly kind: "pairs" | "events" | "sum";
  readonly type: keyof typeof AMOUNTS;
  readonly scale?: number;
  readonly column?: string;
  readonly digest?: string;
  /** Over the pairs of regions of `matrix.pairs` and `outer.regions`; null when there is none. */
  readonly between_regions: Extent | null;
  /** Over the links; null when there is none. */
  readonly between_nodes: Extent | null;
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
  readonly weak: boolean | null;
}

/** A type of node; the nodes of one follow one another, in the order of the types (§ 2.2). */
export interface NodeType {
  readonly name: string;
  readonly nodes: number;
}

export interface Metadata {
  readonly name: string;
  readonly description: string;
  readonly attribution: string;
  /** The thresholds of § 3.1, in pixels. */
  readonly zoom: {
    readonly region_px: number; readonly open_px: number; readonly node_px: number; readonly label_off_px: number;
  };
  /** How many nodes no zoom draws. */
  readonly undrawn_nodes: number;
  readonly source: {
    readonly graph?: string;
    readonly nodes: bigint;
    readonly edges: bigint;
    readonly directed: boolean;
    readonly view: readonly Step[] | null;
    readonly hierarchy: Origin;
    /** Null when nobody computed the grouping from the edges. */
    readonly weight: Weight | null;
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
  /** Where the map says them: two nodes of different types can have one identifier. */
  readonly node_types?: readonly NodeType[];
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

/** The scalar that `narrow` keeps. */
const of = <T>(narrow: (value: Scalar) => T | undefined): Test<T> => (v) => {
  const value = scalar(v);
  return value === undefined ? undefined : narrow(value);
};
const string = of((v) => (typeof v === "string" ? v : undefined));
const boolean = of((v) => (typeof v === "boolean" ? v : undefined));
const count = of((v) => (typeof v === "bigint" && v >= 0n ? v : undefined));
const number = of((v) => (typeof v === "bigint" || typeof v === "number" ? Number(v) : undefined));
const scale = of((v) => (typeof v === "bigint" && -76n <= v && v <= 76n ? Number(v) : undefined));
const matches = (pattern: RegExp): Test<string> => of((v) => (typeof v === "string" && pattern.test(v) ? v : undefined));
const orNull = <T>(test: Test<T>): Test<T | null> => (v) => (scalar(v) === null ? null : test(v));
const listOf = <T>(read: (item: Json) => T): Test<T[]> => (v) => list(v, read);

const HEX_64 = matches(/^[0-9a-f]{64}$/);
const HEX_32 = matches(/^[0-9a-f]{32}$/);
/** An integer from −2^63 to 2^64 − 1 as text. */
const integer: Test<string> = (v) => {
  const digits = matches(/^(?:0|-?[1-9][0-9]{0,19})$/)(v);
  return digits !== undefined && -(1n << 63n) <= BigInt(digits) && BigInt(digits) < 1n << 64n ? digits : undefined;
};
/** An integer from −2^255 to 2^255 − 1 as text (§ 2.2). */
const amount: Test<bigint> = (v) => {
  const digits = matches(/^(?:0|-?[1-9][0-9]{0,76})$/)(v);
  return digits !== undefined && BigInt.asIntN(256, BigInt(digits)) === BigInt(digits) ? BigInt(digits) : undefined;
};
const legend: Test<string[]> = (v) => {
  const kinds = list(v, string);
  const isKind = (kind: string | undefined): kind is string => kind !== undefined && utf8Length(kind) <= 1024;
  return kinds !== undefined && kinds.length <= 256 && kinds.every(isKind) && isEachOnce(kinds) ? kinds : undefined;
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

/** What each part needs of the whole: the map's counts, and the list of what is not known. */
interface Context extends Counts {
  readonly unknown: string[];
}

/** A digest, which a summary map does not have. */
const digest = (c: Context, o: JsonObject, what: string): { digest?: string } =>
  (c.summary > 0 ? {} : { digest: get(o, "digest", what, HEX_64) });

function readOrigin(c: Context, json: Json, what: string): Origin | undefined {
  const o = object(json);
  if (o === undefined) return undefined;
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
  return { unknown: textOf(json) };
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
function readStep(c: Context, json: Json, most: bigint): Step {
  const o = object(json);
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
      return known === undefined ? { unknown: textOf(json) } : { window: known };
    }
    default:
      c.unknown.push(`view: step ${key}`);
      return { unknown: textOf(json) };
  }
}

function readLayout(c: Context, json: Json): Metadata["source"]["layout"] | undefined {
  const o = object(json);
  if (o === undefined) return undefined;
  const kind = get(o, "kind", "layout", string);
  if (kind === "nested-discs" || kind === "coordinates") return { kind };
  c.unknown.push(`layout: kind ${kind}`);
  return { unknown: textOf(json) };
}

function readWeight(c: Context, json: Json): Weight | undefined {
  const o = object(json);
  if (o === undefined) return undefined;
  const kind = get(o, "kind", "weight", string);
  if (kind === "sum") return { kind, column: get(o, "column", "weight", string) };
  need(!o.has("column"), "metadata: weight: column does not go with its kind");
  if (kind === "pairs" || kind === "events") return { kind };
  c.unknown.push(`weight: kind ${kind}`);
  return { unknown: textOf(json) };
}

function readSource(c: Context, o: JsonObject): Metadata["source"] {
  const nodes = get(o, "nodes", "source", count);
  const edges = get(o, "edges", "source", count);
  const directed = get(o, "directed", "source", boolean);
  const graph = c.summary > 0 ? {} : { graph: get(o, "graph", "source", HEX_64) };
  const view = get(o, "view", "source", orNull((v) => {
    const steps = list(v, (step) => readStep(c, step, nodes));
    return steps?.length ? steps : undefined;
  }));
  need(nodes >= BigInt(c.nodes) && edges >= c.edges && (view !== null || nodes === BigInt(c.nodes)),
    "metadata: source counts fewer nodes or edges than the map, or others without a view");
  const hierarchy = get(o, "hierarchy", "source", (v) => readOrigin(c, v, "hierarchy"));
  const weight = get(o, "weight", "source", orNull((v) => readWeight(c, v)));
  need(weight === null || !("from" in hierarchy) || hierarchy.from === "result", "metadata: a weight of a grouping that nobody computed");
  return {
    ...graph, nodes, edges, directed,
    view, hierarchy, weight,
    layout: get(o, "layout", "source", (v) => readLayout(c, v)),
    engine: get(o, "engine", "source", string),
    seed: get(o, "seed", "source", integer),
  };
}

/** The name and the kind of a measure, and the measure when this reader knows its kind and type. */
function readMeasure(c: Context, json: Json): { name: string; kind: string; known?: Measure } {
  const o = object(json);
  need(o !== undefined, "metadata: a measure is not an object");
  const name = get(o, "name", "a measure", string);
  need(isName(name), `metadata: ${JSON.stringify(name)} does not name a measure`);
  const what = `measure ${name}`;
  const kind = get(o, "kind", what, string);
  const type = get(o, "type", what, string);
  if (!(kind === "pairs" || kind === "events" || kind === "sum") || !isKeyOf(AMOUNTS, type)) {
    c.unknown.push(`${what}: kind ${kind}, type ${type}`);
    return { name, kind };
  }
  const [isSum, isDecimal] = [kind === "sum", type.startsWith("decimal")];
  need(isSum === (type !== "uint64"), `metadata: ${what}: type is not one of its kind`);
  for (const [key, fits] of [["scale", isDecimal], ["column", isSum], ["digest", isSum]] as const) {
    need(fits || !o.has(key), `metadata: ${what}: ${key} does not go with its type`);
  }
  const between_regions = readExtent(o, "between_regions", what, type);
  const between_nodes = readExtent(o, "between_nodes", what, type);
  need(c.summary === 0 || between_nodes === null, `metadata: ${what}: between_nodes is not null in a summary map`);
  const known: Measure = {
    name, kind, type,
    ...(isSum && { column: get(o, "column", what, string), ...digest(c, o, what) }),
    ...(isDecimal && { scale: get(o, "scale", what, scale) }),
    between_regions, between_nodes,
  };
  return { name, kind, known };
}

function readExtent(o: JsonObject, key: string, what: string, type: Measure["type"]): Extent | null {
  const extent = get(o, key, what, orNull(object));
  if (extent === null) return null;
  const ends = <T>(test: Test<T>): { least: T; most: T } =>
    ({ least: get(extent, "least", `${what}: ${key}`, test), most: get(extent, "most", `${what}: ${key}`, test) });
  const out = type === "float64" ? ends(number) : ends(amount);
  need(out.least <= out.most, `metadata: ${what}: ${key}: least is not at most the largest`);
  return out;
}

function readLayer(c: Context, name: string, json: Json): Layer | undefined {
  need(isName(name), `metadata: ${JSON.stringify(name)} does not name a layer`);
  const what = `layer ${name}`;
  const o = object(json);
  need(o !== undefined, `metadata: ${what} is not an object`);
  const type = get(o, "type", what, string);
  if (!isKeyOf(LAYER_VALUES, type)) {
    c.unknown.push(`${what}: type ${type}`);
    return undefined;
  }
  const title = get(o, "title", what, string);
  const origin = get(o, "origin", what, (v) => readOrigin(c, v, what));
  const isApproximate = o.has("approximate") && get(o, "approximate", what, boolean);
  const isDecimal = type.startsWith("decimal");
  const isCategory = type === "category";
  for (const [key, fits] of [["scale", isDecimal], ["legend", isCategory]] as const) {
    need(fits || !o.has(key), `metadata: ${what}: ${key} does not go with its type`);
  }
  return {
    title, type, origin,
    ...optional(o, "unit", what, string),
    ...(isApproximate && { approximate: true }),
    ...(isDecimal && { scale: get(o, "scale", what, scale) }),
    ...(isCategory && { legend: get(o, "legend", what, legend) }),
  };
}

/** A control character, or one that stands between a type and an identifier, or between two types. */
const NOT_OF_A_TYPE = /[\u0000-\u001f\u007f-\u009f:,]/;

function readTypes(c: Context, o: JsonObject): NodeType[] {
  need(c.summary === 0, "metadata: a summary map has no node_types");
  let nodes = 0n;
  const types = get(o, "node_types", "it", listOf((json) => {
    const type = object(json);
    need(type !== undefined, "metadata: a type of node is not an object");
    const [name, own] = [get(type, "name", "a type of node", string), get(type, "nodes", "a type of node", count)];
    need(name !== "" && utf8Length(name) <= 255 && !NOT_OF_A_TYPE.test(name), "metadata: node_types are not names of types of nodes");
    nodes += own;
    return { name, nodes: Number(own) };
  }));
  need(types.length > 0, "metadata: node_types are not one type or more");
  need(isEachOnce(types.map(({ name }) => name)), "metadata: node_types are not types with a name each");
  need(nodes === BigInt(c.nodes), "metadata: node_types are not types that have the nodes of the map");
  return types;
}

/** The nodes `from` to `to`, `to` not included, that have the type of this name; null where the map has none of it. */
export function nodesOf({ node_types: types = [] }: Metadata, name: string): [from: number, to: number] | null {
  const at = types.findIndex((type) => type.name === name);
  if (at < 0) return null;
  const from = types.slice(0, at).reduce((sum, { nodes }) => sum + nodes, 0);
  return [from, from + types[at]!.nodes];
}

/** The type of a node; null where the map says none. */
export function typeOf({ node_types: types = [] }: Metadata, node: number): string | null {
  let end = 0;
  return types.find(({ nodes }) => node < (end += nodes))?.name ?? null;
}

export function readMetadata(json: Json, table: Counts): Metadata {
  const c: Context = { nodes: table.nodes, edges: table.edges, summary: table.summary, unknown: [] };
  const o = object(json);
  need(o !== undefined, "metadata: it is not an object");
  get(o, "format", "it", matches(/^everygraph-egmap$/));
  needFormat(get(o, "version", "it", matches(/^(?:0|[1-9][0-9]{0,4})\.(?:0|[1-9][0-9]{0,4})$/)), "metadata");
  const texts = {
    name: get(o, "name", "it", string),
    description: get(o, "description", "it", string),
    attribution: get(o, "attribution", "it", string),
  };
  const zoom = get(o, "zoom", "it", object);
  const pixels = (key: string): number => get(zoom, key, "zoom", number);
  const undrawn = Number(get(o, "undrawn_nodes", "it", count));
  need((table.summary > 0 ? table.nodes : 0) <= undrawn && undrawn <= table.nodes,
    "metadata: undrawn_nodes is not a count of the map's nodes, or not all of them in a summary map");
  const source = get(o, "source", "it", object);
  const described: JsonObject = o.has("layers") ? get(o, "layers", "it", object) : new Map();
  // Such a key confirms which graph the map is of (§ 2.2). A layer's own name is not one.
  const isConfirming = source.has("graph") || [o.get("source"), o.get("measures"), ...described.values()]
    .some((part) => part !== undefined && hasKey(part, ["key", "digest"]));
  need(c.summary === 0 || !isConfirming, "metadata: a summary map with an identity, a key or a digest");
  const madeFrom = readSource(c, source);

  const listed = get(o, "measures", "it", listOf((measure) => readMeasure(c, measure)));
  const measures = listed.flatMap(({ known }) => known ?? []);
  need(isEachOnce(listed.map(({ name }) => name)), "metadata: the name of a measure is there twice");
  need(listed.filter(({ kind }) => kind === "pairs").length === 1, "metadata: not one measure of kind pairs");
  need(isEachOnce(measures.map(({ kind, column }) => JSON.stringify([kind, column]))),
    "metadata: a measure of one kind and column is there twice");

  const levels = get(o, "levels", "it", listOf((json) => {
    const level = object(json);
    need(level !== undefined, "metadata: a level is not an object");
    return {
      modularity: get(level, "modularity", "a level", orNull(number)),
      baseline: get(level, "baseline", "a level", orNull(number)),
      weak: get(level, "weak", "a level", orNull(boolean)),
    };
  }));
  const layers = new Map<string, Layer>();
  // By name, so that what is unknown is said in one order whatever that of the file.
  for (const name of [...described.keys()].sort()) {
    const known = readLayer(c, name, described.get(name)!);
    if (known !== undefined) layers.set(name, known);
  }
  if (o.has("time")) get(o, "time", "it", object);
  const types = o.has("node_types") ? { node_types: readTypes(c, o) } : {};

  return {
    ...texts,
    zoom: {
      region_px: pixels("region_px"), open_px: pixels("open_px"),
      node_px: pixels("node_px"), label_off_px: pixels("label_off_px"),
    },
    undrawn_nodes: undrawn,
    source: madeFrom,
    measures,
    mainIsKnown: listed[0]?.known !== undefined,
    levels, layers, ...types, unknown: c.unknown,
    described: new Set([...listed.map(({ name }) => `measure ${name}`), ...[...described.keys()].map((name) => `layer ${name}`)]),
  };
}

const isKeyOf = <T extends object>(o: T, key: PropertyKey): key is keyof T => Object.hasOwn(o, key);
const isEachOnce = (values: readonly string[]): boolean => new Set(values).size === values.length;
