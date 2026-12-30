// SPDX-License-Identifier: Apache-2.0 OR MIT
// A map file of a graph that no fixture has, from its links: a fixture with other arrays, tiles
// and metadata.

import assert from "node:assert/strict";
import { gunzipSync, gzipSync } from "node:zlib";
import type { Values } from "../src/format/arrays.ts";
import { short } from "../src/words.ts";
import { withArray, withEntry, withMadeTiles, withMetadata, type MadeNode, type MadeRegion } from "./made.ts";
import { mapBytes } from "./server.ts";
import { drawnIn, graphSource, type Graph } from "./unit/graph.ts";

const CODES = new Map<unknown, number>([[Uint8Array, 1], [Uint32Array, 3], [BigUint64Array, 4], [Float32Array, 5], [Float64Array, 8]]);
/** Decimals of 128 bits, as the file has them. */
const DECIMALS = 10;
/** So small that what is read of an array is a small part of it. */
const CHUNK_BYTES = 1024;

type Typed = Uint8Array | Uint32Array | BigUint64Array | Float32Array | Float64Array;
const typed = (values: Values): Typed => (Array.isArray(values) ? BigUint64Array.from(values) : values as Typed);
/** Each as its lower and its upper 64 bits. */
const decimals = (values: readonly bigint[]): BigUint64Array => BigUint64Array.from(values.flatMap((v) => [BigInt.asUintN(64, v), BigInt.asUintN(64, v >> 64n)]));
const bytesOf = ({ buffer, byteOffset, byteLength }: Typed): Uint8Array => new Uint8Array(buffer, byteOffset, byteLength);
const sizeOf = ({ BYTES_PER_ELEMENT: width }: Typed): number => CHUNK_BYTES / width;

function chunks(values: Typed): Uint8Array[] {
  const bytes = bytesOf(values);
  return Array.from({ length: Math.ceil(bytes.length / CHUNK_BYTES) }, (_, i) =>
    gzipSync(bytes.subarray(i * CHUNK_BYTES, (i + 1) * CHUNK_BYTES), { level: 1 }));
}

/** What a user called the map, its groups by their id, and its nodes: each has its id as its name without that. */
export interface Names {
  readonly map?: string;
  readonly groups?: Readonly<Record<number, string>>;
  readonly node?: (id: number) => string;
}

/** The file, with these of its nodes in one tile, all drawn from zoom 0. */
export async function graphFile(graph: Graph, shown: Iterable<number> = Array(graph.nodes).keys(), names: Names = {}): Promise<Buffer> {
  const { nodes, regions, links, place = () => [0.5, 0.5], maxZoom = 0 } = graph;
  const { source } = graphSource(graph);
  const counts = regions.length + 1;
  const { measures, source: { directed } } = source.about.metadata;
  const isDecimal = (name: string): boolean => measures.some((measure) => measure.type === "decimal128" && name.startsWith(`measures.${measure.name}.`));
  const read = new Map(await Promise.all([...source.about.arrays].map(async ([name, { count }]) => {
    const values = await source.values(name, 0, count);
    return [name, isDecimal(name) ? decimals(values as bigint[]) : typed(values)] as const;
  })));
  // The region that holds a node, by the first and the last one: of two, the later one is inside.
  const homes = new Uint32Array(nodes);
  for (const [i, { from, to }] of regions.entries()) homes.fill(i + 1, from, to);
  const degrees = new Uint32Array(nodes);
  for (const [a, b] of links) for (const end of [a, b]) degrees[end]!++;
  const nameOf = (id: number): string => names.node?.(id) ?? String(id);
  read.set("regions.partner", new Uint32Array(counts));
  const given = Array.from({ length: counts }, (_, id) => Buffer.from(names.groups?.[id] ?? ""));
  if (names.groups !== undefined) {
    let end = 0;
    read.set("regions.name.offsets", BigUint64Array.from([0, ...given.map(({ length }) => (end += length))], BigInt));
    read.set("regions.name.bytes", new Uint8Array(Buffer.concat(given)));
  }

  let map = mapBytes("meeting.egmap");
  const table = 127 + Number(map.readBigUInt64LE(16));
  for (const [field, count] of [[16, nodes], [24, counts], [32, links.length]] as const) map.writeBigUInt64LE(BigInt(count), table + field);
  const packed = map.subarray(Number(map.readBigUInt64LE(24)), Number(map.readBigUInt64LE(24)) + Number(map.readBigUInt64LE(32)));
  const metadata = JSON.parse(gunzipSync(packed).toString()) as { source: object; measures: object[] };
  Object.assign(metadata.source, { nodes, edges: links.length, directed });
  if (names.map !== undefined) Object.assign(metadata, { name: names.map });
  const inText = (extent: object | null): object | null =>
    extent && Object.fromEntries(Object.entries(extent).map(([key, amount]) => [key, typeof amount === "number" ? amount : String(amount)]));
  metadata.measures = measures.map((measure) => ({
    ...measure, ...(measure.kind === "sum" ? { digest: "5c".repeat(32) } : {}), between_regions: inText(measure.between_regions), between_nodes: inText(measure.between_nodes),
  }));
  map = withMetadata(map, gzipSync(JSON.stringify(metadata)));

  const [ofMeasures, others] = [true, false].map((is) => [...read].filter(([name]) => name.startsWith("measures.") === is));
  for (const [name, values] of others!) {
    // The fixture has no directions, no loop and no names of groups.
    if (name === "adjacency.dir" || name === "adjacency.loops" || name.startsWith("regions.name.")) map = withEntry(map, name, CODES.get(values.constructor)!);
    map = withArray(map, name, sizeOf(values), values.length, chunks(values));
  }
  // These are in a table of their own, which has the place of each.
  const entries = ofMeasures!.sort(([a], [b]) => (a < b ? -1 : 1)).map(([name, values]) => {
    const parts = chunks(values);
    const index = new BigUint64Array(parts.length + 1);
    parts.forEach(({ length }, i) => { index[i + 1] = index[i]! + BigInt(length); });
    const [entry, code, body] = [Buffer.alloc(64), isDecimal(name) ? DECIMALS : CODES.get(values.constructor), Buffer.concat([...parts, bytesOf(index)])];
    assert.ok(code !== undefined, name);
    entry.write(name);
    entry.writeUInt8(code, 32);
    // A decimal is two of its words.
    const words = isDecimal(name) ? 2 : 1;
    entry.writeUInt32LE(sizeOf(values) / words, 36);
    for (const [field, value] of [[40, values.length / words], [48, map.length], [56, body.length]] as const) entry.writeBigUInt64LE(BigInt(value), field);
    map = Buffer.concat([map, body]);
    return entry;
  });
  map = withArray(map, "measures", Math.max(entries.length, 16), entries.length, [gzipSync(Buffer.concat(entries))]);

  map = withMadeTiles(map, maxZoom, {
    regions: drawnIn(regions).map(({ id, depth, parent, x, y, r, from, to, kind = 0, colour = 0 }): MadeRegion =>
      ({ id, x, y, r, nodes: to - from, kind, colour, depth, parent, name: kind === 2 ? "" : short(names.groups?.[id] ?? nameOf(from)), zOn: 0 })),
    nodes: Array.from(shown, (id): MadeNode => {
      const [x, y] = place(id);
      return { id, region: homes[id]!, x, y, r: 1e-3, degree: degrees[id]!, name: nameOf(id) };
    }),
  });
  // The tile knows nothing of a region that is never drawn.
  const parents = read.get("regions.parent")!;
  return withArray(map, "regions.parent", sizeOf(parents), counts, chunks(parents));
}
