// SPDX-License-Identifier: Apache-2.0 OR MIT
// What a region or a node is called where no tile of the view says it: at the border and in a
// list. The words are in words.ts.

import { need } from "../format/bytes.ts";
import type { Tile } from "../format/tile.ts";
import type { Source } from "../source/source.ts";
import type { Called } from "../words.ts";
import { inGraph, positionOf } from "./ids.ts";
import { AGGREGATE, type Tree } from "./tree.ts";

/** The other kind of region that stands for many, and that of the nodes without a group (docs/spec/egmap.md § 3.2). */
const OTHER = 3;
const UNGROUPED = 7;
/** In the place of a main member that there is not. */
const NONE = 4294967295;
/** So many main members has a region at most. */
const MAINS = 3;

/** Whether a region stands for many, or for the nodes in none: what is in it was not found together. */
export const kindOf = (kind: number): Exclude<Called["kind"], "node"> =>
  (kind === AGGREGATE || kind === OTHER ? "small" : kind === UNGROUPED ? "ungrouped" : "group");

/** How many groups a region stands for, those in an aggregate inside it one by one. */
export const mergedIn = async (source: Source, id: number, signal: AbortSignal): Promise<number> =>
  Number((await source.values("regions.merged", id, id + 1, signal))[0]);

export async function calledRegion(source: Source, tree: Tree, id: number, signal: AbortSignal): Promise<Called> {
  const { from, to, kind: code } = await tree.region(id);
  const kind = kindOf(code);
  const [given, [main], groups] = await Promise.all([
    givenName(source, id, signal), mainsIn(source, id, 1, signal), kind === "small" ? mergedIn(source, id, signal) : 0,
  ]);
  const nodes = to - from;
  // What one sees of a region of one node is that node; a summary has no nodes to name.
  const at = nodes === 1 && kind === "group" && source.about.arrays.has("order.map") ? from : main;
  const node = at === undefined || given !== null ? null : await nodeAt(source, at, signal);
  return nodes === 1 && node !== null
    ? { kind: "node", id: await inGraph(source, node.id, signal), name: node.name, isGiven: true, groups: 0, nodes }
    : { kind, id, name: given ?? node?.name ?? null, isGiven: given !== null, groups, nodes };
}

export async function calledNode(source: Source, id: number, signal: AbortSignal): Promise<Called> {
  const [node, called] = await Promise.all([positionOf(source, id, signal).then((at) => nodeAt(source, at, signal)), inGraph(source, id, signal)]);
  return { kind: "node", id: called, name: node.name, isGiven: true, groups: 0, nodes: 1 };
}

/** A main node of a region. */
export interface Main {
  readonly id: number;
  /** Whole. This and the degree are null when no tile has the node. */
  readonly name: string | null;
  readonly degree: bigint | null;
  /** Its disc, `r` 0 when no tile has it. */
  readonly at: { readonly x: number; readonly y: number; readonly r: number };
}
/** Its main nodes, the first first; none for a region of one node. */
export async function mainsOf(source: Source, tree: Tree, id: number, signal: AbortSignal): Promise<Main[]> {
  const { from, to } = await tree.region(id);
  return to - from === 1 ? [] : Promise.all((await mainsIn(source, id, MAINS, signal)).map((at) => nodeAt(source, at, signal)));
}

/** The map positions of the first main members of a region. */
async function mainsIn(source: Source, id: number, most: number, signal: AbortSignal): Promise<number[]> {
  // A summary map has none (docs/spec/egmap.md § 5.3).
  if (!source.about.arrays.has("regions.main")) return [];
  return Array.from(await source.values("regions.main", MAINS * id, MAINS * id + most, signal), Number).filter((at) => at !== NONE);
}

async function givenName(source: Source, id: number, signal: AbortSignal): Promise<string | null> {
  if (!source.about.arrays.has("regions.name.offsets")) return null;
  const said = await source.values("regions.name.offsets", id, id + 2, signal);
  const [from, to] = [Number(said[0]), Number(said[1])];
  const { count } = source.about.arrays.get("regions.name.bytes")!;
  need(from <= to && to - from <= 1024 && to <= count, `array regions.name.offsets: the name of region ${id} is at no place`);
  return from === to ? null : new TextDecoder().decode(await source.values("regions.name.bytes", from, to, signal) as Uint8Array<ArrayBuffer>);
}

/** How strong the split of a region into its children is. */
export interface Split {
  /** Whether the links say too little for it. */
  readonly isWeak: boolean;
  /** How many bits describe its links with the split, and without it: 0 and 0 for a region that is not split. */
  readonly bits: readonly [split: number, whole: number];
}
/** Null where nobody computed it. */
export async function splitOf({ about }: Source, tree: Tree, id: number): Promise<Split | null> {
  if (!about.arrays.has("regions.split.weak")) return null;
  const [weak, ...bits] = (await Promise.all(["weak", "with", "without"].map((name) => tree.values(`regions.split.${name}`, id, id + 1)))).flat().map(Number);
  return { isWeak: weak === 1, bits: bits as [number, number] };
}

/** The node at a map position, from the deepest tile there. */
async function nodeAt(source: Source, position: number, signal: AbortSignal): Promise<Main> {
  const [[id], place] = await Promise.all([
    source.values("order.map", position, position + 1, signal), source.values("positions", 2 * position, 2 * position + 2, signal),
  ]);
  const { maxZoom } = source.about;
  const [mx, my] = [Number(place[0]), Number(place[1])];
  const [x, y] = [mx, my].map((v) => Math.min(Math.max(Math.floor(v * 2 ** maxZoom), 0), 2 ** maxZoom - 1)) as [number, number];
  let tile: Tile | null = null;
  for (let up = 0; tile === null && up <= maxZoom; up++) tile = await source.tile(maxZoom - up, x >>> up, y >>> up, signal);
  const row = tile?.nodes.id.indexOf(Number(id)) ?? -1;
  if (row < 0) return { id: Number(id), name: null, degree: null, at: { x: mx, y: my, r: 0 } };
  const { strings, nodes } = tile!;
  return { id: Number(id), name: strings[nodes.name[row]!] || null, degree: nodes.degree[row]!, at: { x: mx, y: my, r: nodes.r[row]! } };
}
