// SPDX-License-Identifier: Apache-2.0 OR MIT
// A map file of a graph that no fixture has, from its links: a fixture with other arrays, tiles
// and metadata. The graph has no directions and no amounts.

import assert from "node:assert/strict";
import { gunzipSync, gzipSync } from "node:zlib";
import type { Values } from "../src/format/arrays.ts";
import { withArray, withMadeTiles, withMetadata, type MadeNode, type MadeRegion } from "./made.ts";
import { mapBytes } from "./server.ts";
import { graphSource, type Graph } from "./unit/graph.ts";

/** In the place of a main member that there is not. */
const NONE = 4294967295;
const CODES = new Map<unknown, number>([[Uint8Array, 1], [Uint32Array, 3], [BigUint64Array, 4], [Float32Array, 5]]);
/** So small that what is read of an array is a small part of it. */
const CHUNK_BYTES = 1024;

type Typed = Uint8Array | Uint32Array | BigUint64Array | Float32Array;
const typed = (values: Values): Typed => (Array.isArray(values) ? BigUint64Array.from(values) : values as Typed);
const bytesOf = ({ buffer, byteOffset, byteLength }: Typed): Uint8Array => new Uint8Array(buffer, byteOffset, byteLength);
const sizeOf = ({ BYTES_PER_ELEMENT: width }: Typed): number => CHUNK_BYTES / width;

function chunks(values: Typed): Uint8Array[] {
  const bytes = bytesOf(values);
  return Array.from({ length: Math.ceil(bytes.length / CHUNK_BYTES) }, (_, i) =>
    gzipSync(bytes.subarray(i * CHUNK_BYTES, (i + 1) * CHUNK_BYTES), { level: 1 }));
}

/** The file, with these of its nodes in one tile, all drawn from zoom 0, each with its id as its name. */
export async function graphFile(graph: Graph, shown: Iterable<number> = Array(graph.nodes).keys()): Promise<Buffer> {
  const { nodes, regions, links, place = () => [0.5, 0.5], maxZoom = 0 } = graph;
  const { source } = graphSource(graph);
  const counts = regions.length + 1;
  const read = new Map(await Promise.all([...source.about.arrays].map(async ([name, { count }]) => [name, typed(await source.values(name, 0, count))] as const)));
  // The region that holds a node, by the first and the last one: of two, the later one is inside.
  const homes = new Uint32Array(nodes);
  for (const [i, { from, to }] of regions.entries()) homes.fill(i + 1, from, to);
  const degrees = new Uint32Array(nodes);
  for (const [a, b] of links) for (const end of [a, b]) degrees[end]!++;
  read.set("regions.main", Uint32Array.from([{ from: 0 }, ...regions].flatMap(({ from }) => [from, NONE, NONE])));
  read.set("regions.merged", new Uint32Array(counts));
  read.set("regions.partner", new Uint32Array(counts));

  let map = mapBytes("meeting.egmap");
  const table = 127 + Number(map.readBigUInt64LE(16));
  for (const [field, count] of [[16, nodes], [24, counts], [32, links.length]] as const) map.writeBigUInt64LE(BigInt(count), table + field);
  const packed = map.subarray(Number(map.readBigUInt64LE(24)), Number(map.readBigUInt64LE(24)) + Number(map.readBigUInt64LE(32)));
  const metadata = JSON.parse(gunzipSync(packed).toString()) as { source: object; measures: object[] };
  Object.assign(metadata.source, { nodes, edges: links.length });
  const [{ between_regions, between_nodes }] = source.about.metadata.measures as readonly unknown[] as readonly [{ between_regions: object | null; between_nodes: object | null }];
  const inText = (extent: object | null): object | null => extent && Object.fromEntries(Object.entries(extent).map(([key, amount]) => [key, String(amount)]));
  Object.assign(metadata.measures[0]!, { between_regions: inText(between_regions), between_nodes: inText(between_nodes) });
  map = withMetadata(map, gzipSync(JSON.stringify(metadata)));

  const [ofMeasures, others] = [true, false].map((is) => [...read].filter(([name]) => name.startsWith("measures.") === is));
  for (const [name, values] of others!) map = withArray(map, name, sizeOf(values), values.length, chunks(values));
  // These are in a table of their own, which has the place of each.
  const entries = ofMeasures!.sort(([a], [b]) => (a < b ? -1 : 1)).map(([name, values]) => {
    const parts = chunks(values);
    const index = new BigUint64Array(parts.length + 1);
    parts.forEach(({ length }, i) => { index[i + 1] = index[i]! + BigInt(length); });
    const [entry, code, body] = [Buffer.alloc(64), CODES.get(values.constructor), Buffer.concat([...parts, bytesOf(index)])];
    assert.ok(code !== undefined, name);
    entry.write(name);
    entry.writeUInt8(code, 32);
    entry.writeUInt32LE(sizeOf(values), 36);
    for (const [field, value] of [[40, values.length], [48, map.length], [56, body.length]] as const) entry.writeBigUInt64LE(BigInt(value), field);
    map = Buffer.concat([map, body]);
    return entry;
  });
  map = withArray(map, "measures", Math.max(entries.length, 16), entries.length, [gzipSync(Buffer.concat(entries))]);

  const depths = [0];
  for (const { parent } of regions) depths.push(depths[parent]! + 1);
  return withMadeTiles(map, maxZoom, {
    regions: regions.map(({ parent, x, y, r, from, to, kind = 0 }, i): MadeRegion =>
      ({ id: i + 1, x, y, r, nodes: to - from, kind, depth: depths[i + 1]!, parent, lines: [{ text: String(from), on: 0 }] })),
    nodes: Array.from(shown, (id): MadeNode => {
      const [x, y] = place(id);
      return { id, region: homes[id]!, x, y, r: 1e-3, degree: degrees[id]!, name: String(id) };
    }),
  });
}
