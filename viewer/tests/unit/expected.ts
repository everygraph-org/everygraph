// SPDX-License-Identifier: Apache-2.0 OR MIT
// The maps that viewer/check.sh writes, what tools/egmap.py says of them (expected.py), and
// what this reader read in the same form.

import assert from "node:assert/strict";
import { createReadStream, openAsBlob } from "node:fs";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import type { Mark } from "../../src/links/line.ts";
import type { Where } from "../../src/links/reach.ts";
import type { ArrayEntry, Values } from "../../src/format/arrays.ts";
import { FORMAT } from "../../src/format/bytes.ts";
import type { Extent, Metadata, Unknown } from "../../src/format/metadata.ts";
import type { Tile } from "../../src/format/tile.ts";
import type { Camera, Size } from "../../src/view/view.ts";

export const OUT = new URL("../../out/", import.meta.url);
export const mapFile = (name: string): Promise<Blob> => openAsBlob(fileURLToPath(new URL(`maps/${name}`, OUT)));

/** JSON whose integers are bigints: the dump has integers of 64 bits. */
export type Said = null | boolean | string | bigint | number | Said[] | { [key: string]: Said };

type Place = [z: bigint, x: bigint, y: bigint];
/** What a map holds, each item asked for alone. */
export interface Items {
  names: string[];
  tiles: [Place, Said][];
  arrays: { [name: string]: Said };
  /** The identifiers of the nodes in the order of the search, each with its node and the type of that. */
  search?: Said;
}
export type Expected =
  | ({ map: string; patch?: [offset: bigint, bytes: string]; sealed?: boolean; error?: string; dump?: { [key: string]: Said } }
    & Partial<Items>)
  | { part: "payload" | "tile" | "directory" | "metadata"; map: string; bytes: string; is: Said }
  | { ids: [...Place, id: bigint][] };

/** `JSON.parse` with each integer as a bigint; its types do not know the third argument yet. */
const parsed = JSON.parse as (
  text: string, reviver: (key: string, value: unknown, context: { source?: string }) => unknown,
) => unknown;
const parseSaid = (text: string): unknown => parsed(text, (_, value, { source }) =>
  (typeof value === "number" && /^-?[0-9]+$/.test(source!) ? BigInt(source!) : value));

const linesOf = (file: string | URL) => createInterface({ input: createReadStream(new URL(file, OUT)) });

export async function* expected(file: string | URL = "expected.jsonl"): AsyncGenerator<Expected> {
  for await (const line of linesOf(file)) yield parseSaid(line) as Expected;
}

/** The whole dump of one map. No other line is parsed, which would take seconds. */
export async function dumpOf(name: string): Promise<Said> {
  for await (const line of linesOf("expected.jsonl")) {
    if (line.startsWith(`{"map":"${name}.egmap","dump":`)) return (parseSaid(line) as { dump: Said }).dump;
  }
  throw new Error(`no dump of ${name}`);
}

/** What sums.py counted of the lines of a view of a map. */
export interface Counted {
  readonly map: string;
  readonly view: Camera & Size;
  readonly isFar: boolean;
  readonly pairs: number;
  readonly lines: number;
  readonly dashes: number;
  readonly drawn: string | number;
  readonly leftOut: string | number;
  readonly inside: string | number;
  /** Of the first views alone: the pairs with a line, and what some regions and nodes are joined to. */
  readonly marks?: readonly CountedLine[];
  readonly things?: readonly CountedThing[];
}
/** The two things of a line, the depth of the region that has it, null for one above all, and its form. */
export type CountedLine = readonly [a: string, b: string, depth: number | null, width: number, ink: number, atA: Mark, atB: Mark];
/** What the links of a region or a node lead to; each thing is written as `region 3`. */
export interface CountedThing {
  readonly thing: string;
  readonly isHere: boolean;
  readonly total: string | number;
  readonly ways: readonly (string | number)[] | null;
  readonly unlisted: string | number;
  /** How many links there are, and how many of them no list has. */
  readonly links: readonly [all: number, unlisted: number];
  readonly ends: readonly (readonly [name: string, where: Where, amount: string | number])[];
}
export interface CountedTop {
  readonly groups: readonly (readonly [name: string, nodes: number])[];
  readonly inside: string | number;
  readonly small: { readonly groups: number; readonly amount: string | number } | null;
  readonly between: string | number;
  readonly links: readonly [inside: number, small: number, ungrouped: number, between: number];
  readonly pairs: number;
  /** In the groups and in all, by the measure that a part is taken of. */
  readonly held: readonly [inside: number, all: number];
  /** For each group, how much joins it to the one that it is joined to most, and to all, and how many are joined to it so much. */
  readonly strongest: readonly (readonly [most: number, all: number, ends: number])[];
  /** The pairs with the most between them, by the same measure. */
  readonly most: readonly (readonly [a: string, b: string, amount: number])[];
}

/** All that it counted, by map. */
export async function counted(): Promise<Map<string, { readonly overview: CountedTop; readonly views: Counted[] }>> {
  const maps = new Map<string, { overview: CountedTop; views: Counted[] }>();
  for await (const line of linesOf("sums.jsonl")) {
    const one = JSON.parse(line) as Counted | { map: string; overview: CountedTop };
    if ("overview" in one) maps.set(one.map, { overview: one.overview, views: [] });
    else maps.get(one.map)!.views.push(one);
  }
  return maps;
}
/** Whether an amount is the one that was counted: of binary64 values a sum depends on the order. */
export const isAmount = (is: number | bigint, told: string | number): boolean =>
  (typeof told === "string" ? is === BigInt(told) : typeof is === "number" && Math.abs(is - told) <= 1e-9 * Math.max(1, Math.abs(told)));
/** As `Counted` names a thing. */
export const nameOf = ({ kind, id }: { readonly kind: string; readonly id: number }): string => `${kind} ${id}`;

export const errorOf = (said: Said | undefined): string | undefined =>
  said !== null && typeof said === "object" && "error" in said ? (said.error as string) : undefined;

const bits = (floats: Float32Array<ArrayBuffer>): number[] =>
  [...new Uint32Array(floats.buffer, floats.byteOffset, floats.length)];

/** Columns as rows. */
const rows = (...columns: ArrayLike<Said>[]): Said[] =>
  Array.from(columns[0]!, (_, i) => columns.map((column) => column[i]!));

export function saidTile({ z, x, y, cover, regions, nodes, strings }: Tile): Said {
  return {
    z, x, y, cover,
    regions: rows(regions.id, bits(regions.x), bits(regions.y), bits(regions.r), regions.name, regions.merged,
      regions.nodes, regions.kind, regions.colour, regions.depth, regions.zmin, regions.zNodes, regions.zOn, regions.zFull,
      regions.zTop, regions.zEdge, regions.zOff),
    nodes: rows(nodes.id, nodes.region, bits(nodes.x), bits(nodes.y), bits(nodes.r), nodes.name, nodes.degree,
      nodes.colour, nodes.zmin, nodes.zOn, nodes.zBelow),
    strings: [...strings],
  };
}

export function saidValues({ element }: ArrayEntry, values: Values): Said {
  if (values instanceof Float32Array) return bits(values);
  if (values instanceof Float64Array) return [...new BigUint64Array(values.buffer)];
  if (!Array.isArray(values)) return [...values];
  return values.map((v) => (element === "i128" ? `${v}` : BigInt.asUintN(256, v).toString(16).padStart(64, "0")));
}

/** From 2^53 the reader rounds a place in the file, which is then past every file; an id is exact. */
export const pastFiles = (rows: readonly (readonly (number | bigint)[])[]): Said =>
  rows.map(([id, ...places]) => [id!, ...places.map((v) => Math.min(Number(v), 2 ** 53))]);

/** A value of the metadata as JSON, with what is unknown in its place and nothing `undefined`. */
function plain(value: unknown): Said {
  if (Array.isArray(value)) return value.map(plain);
  if (value instanceof Map) return Object.fromEntries([...value].map(([k, v]) => [k, plain(v)]));
  if (value === null || typeof value !== "object") return value as Said;
  if ("unknown" in value) return parseSaid((value as Unknown).unknown) as Said;
  return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, plain(v)]));
}

export function saidMetadata(metadata: Metadata): { [key: string]: Said } {
  const { name, description, attribution, zoom, undrawn_nodes, source, levels, layers, node_types } = metadata;
  const view = source.view?.map((step) => {
    if (!("window" in step)) return step;
    const { from, to } = step.window;
    return { window: { ...step.window, from: from?.toString() ?? null, to: to?.toString() ?? null } };
  });
  const inText = (extent: Extent | null): unknown =>
    extent && Object.fromEntries(Object.entries(extent).map(([k, v]) => [k, typeof v === "bigint" ? `${v}` : v]));
  const measures = metadata.measures.map((measure) =>
    ({ ...measure, between_regions: inText(measure.between_regions), between_nodes: inText(measure.between_nodes) }));
  return plain({
    format: "everygraph-egmap", version: FORMAT, name, description, attribution, zoom, undrawn_nodes, measures, levels,
    source: { ...source, view: view ?? null }, layers,
    ...(node_types && { node_types }),
  }) as { [key: string]: Said };
}

/** The metadata of a dump without the measures and layers that a reader leaves out. */
export function knownMetadata(said: { [key: string]: Said }, unknown: readonly string[]): { [key: string]: Said } {
  const isKnown = (what: string): boolean => !unknown.some((u) => u.startsWith(`${what}: kind `) || u.startsWith(`${what}: type `));
  return {
    ...said,
    measures: (said["measures"] as { name: string }[]).filter(({ name }) => isKnown(`measure ${name}`)),
    layers: Object.fromEntries(Object.entries(said["layers"] ?? {}).filter(([name]) => isKnown(`layer ${name}`))),
  };
}

/** Equal value by value; an integer may be a number here and a bigint there. */
export function assertSame(is: Said | undefined, said: Said | undefined, at: string): void {
  if (is !== null && said !== null && typeof is === "object" && typeof said === "object") {
    assert.equal(Array.isArray(is), Array.isArray(said), at);
    if (Array.isArray(is)) assert.equal(is.length, (said as Said[]).length, `${at}: its length`);
    else assert.deepEqual(Object.keys(is).sort(), Object.keys(said).sort(), `${at}: its keys`);
    for (const [key, value] of Object.entries(is)) assertSame(value, (said as { [key: string]: Said })[key], `${at}.${key}`);
    return;
  }
  const isSame = typeof is === "bigint" || typeof said === "bigint"
    ? typeof is !== "string" && typeof said !== "string" && typeof is !== "boolean" && is == said
    : Object.is(is, said);
  assert.ok(isSame, `${String(is)} is not ${String(said)}: ${at}`);
}
