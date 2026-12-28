// SPDX-License-Identifier: Apache-2.0 OR MIT
// What a region or a node is called where no tile of the view says it: at the border and in a
// list. The words are those of the labels (docs/spec/egmap.md § 3.4).

import { need } from "../format/bytes.ts";
import type { Tile } from "../format/tile.ts";
import type { Source } from "../source/source.ts";
import { written } from "../words.ts";
import type { Tree } from "./tree.ts";

export interface Called {
  /** The name that a user gave it, or that of its main node; null when it has none. */
  readonly name: string | null;
  /** Of a region, `#` and its rank among its siblings, or `+` and the number of regions that it merges. */
  readonly key: string;
  /** The keys from the top down to the region, or to that which holds the node. */
  readonly path: string;
  /** The nodes of a region. */
  readonly nodes: number;
}

/** Kinds of region of several that are merged (docs/spec/egmap.md § 3.2). */
const AGGREGATE = 2;
const OTHER = 3;
/** In the place of a main member that there is not. */
const NONE = 4294967295;

export async function calledRegion(source: Source, tree: Tree, id: number, signal: AbortSignal): Promise<Called> {
  const { from, to } = await tree.region(id);
  const [way, given, [main]] = await Promise.all([
    tree.wayTo(id), givenName(source, id, signal), source.values("regions.main", 3 * id, 3 * id + 1, signal),
  ]);
  const keys = await Promise.all(way.map(async ({ id, rank }) => {
    const { kind } = await tree.region(id);
    return kind === AGGREGATE || kind === OTHER ? `+${written(Number((await source.values("regions.merged", id, id + 1, signal))[0]))}` : `#${written(rank)}`;
  }));
  const member = to - from === 1 ? from : Number(main);
  const name = given || (member === NONE ? null : await nameAt(source, member, signal));
  return { name, key: keys.at(-1) ?? "", path: keys.join("/"), nodes: to - from };
}

export async function calledNode(source: Source, tree: Tree, id: number, signal: AbortSignal): Promise<Called> {
  const at = Number((await source.values("order.inverse", id, id + 1, signal))[0]);
  const [name, home] = await Promise.all([nameAt(source, at, signal), tree.homeOf(at)]);
  return { name, key: "", path: (await calledRegion(source, tree, home, signal)).path, nodes: 1 };
}

async function givenName(source: Source, id: number, signal: AbortSignal): Promise<string | null> {
  if (!source.about.arrays.has("regions.name.offsets")) return null;
  const said = await source.values("regions.name.offsets", id, id + 2, signal);
  const [from, to] = [Number(said[0]), Number(said[1])];
  const { count } = source.about.arrays.get("regions.name.bytes")!;
  need(from <= to && to - from <= 1024 && to <= count, `array regions.name.offsets: the name of region ${id} is at no place`);
  return from === to ? null : new TextDecoder().decode(await source.values("regions.name.bytes", from, to, signal) as Uint8Array<ArrayBuffer>);
}

/** The name of the node at a map position, from the deepest tile there; null when it is in none. */
async function nameAt(source: Source, position: number, signal: AbortSignal): Promise<string | null> {
  const [[id], place] = await Promise.all([
    source.values("order.map", position, position + 1, signal), source.values("positions", 2 * position, 2 * position + 2, signal),
  ]);
  const { maxZoom } = source.about;
  const [x, y] = [place[0]!, place[1]!].map((v) => Math.min(Math.max(Math.floor(Number(v) * 2 ** maxZoom), 0), 2 ** maxZoom - 1)) as [number, number];
  let tile: Tile | null = null;
  for (let up = 0; tile === null && up <= maxZoom; up++) tile = await source.tile(maxZoom - up, x >>> up, y >>> up, signal);
  const row = tile?.nodes.id.indexOf(Number(id)) ?? -1;
  return row < 0 ? null : tile!.strings[tile!.nodes.name[row]!] ?? null;
}
