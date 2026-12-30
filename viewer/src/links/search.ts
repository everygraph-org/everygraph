// SPDX-License-Identifier: Apache-2.0 OR MIT
// Finds a thing by a part of its name. Each list of the file is a finder of its own, which gives its
// best hits and how many there are; the search joins them and knows nothing else of them.

import { need } from "../format/bytes.ts";
import type { Source } from "../source/source.ts";
import type { Name } from "./line.ts";

/** How near a name is to what was asked: it is the same, it begins so, or it has that in it. */
export const NEARNESS = { same: 0, begins: 1, has: 2 } as const;
export type Nearness = (typeof NEARNESS)[keyof typeof NEARNESS];

export interface Hit {
  readonly name: Name;
  /** The name that was found, and where in it what was asked for is; two equal places where that cannot be said. */
  readonly text: string;
  readonly part: readonly [from: number, to: number];
  readonly nearness: Nearness;
  /** How many nodes a group has; of two as near, the larger one comes first. */
  readonly size: number;
  /** The type of a node in a graph that has several: two nodes can have one identifier. */
  readonly type: string | null;
}
export interface Hits {
  /** The nearest first. */
  readonly hits: readonly Hit[];
  /** How many there are, those that are not in the list too. */
  readonly total: number;
}

export interface Finder {
  /** What its names are of. */
  readonly of: "groups" | "nodes";
  /** What the text finds, as it was typed: a space at its ends is of it where a name has it. */
  find(text: string, most: number, stop: AbortSignal): Promise<Hits>;
}

/** Upper and lower case are one, and so are the two ways to write a letter with its accent. */
const folded = (text: string): string => text.normalize("NFC").toLowerCase();

/** What of a name a text is; null for nothing. */
export function matchOf(name: string, text: string): Pick<Hit, "part" | "nearness"> | null {
  const [all, asked] = [folded(name), folded(text)];
  const at = all.indexOf(asked);
  if (at < 0) return null;
  // Another case or another way to write an accent can have another length.
  const to = at + asked.length;
  return {
    nearness: all.length === asked.length ? NEARNESS.same : at === 0 ? NEARNESS.begins : NEARNESS.has,
    part: folded(name.slice(at, to)) === asked ? [at, to] : [0, 0],
  };
}

/** So many names are read at once. */
const BLOCK = 4096;
const decoder = new TextDecoder();

/** The names that a user gave to groups. A map has no index of them: it reads them all, a block at a time. */
const groupNames = (source: Source): Finder => ({
  of: "groups",
  async find(typed, most, stop) {
    const text = typed.trim();
    const { regions, arrays } = source.about;
    const { count } = arrays.get("regions.name.bytes")!;
    let [best, total]: [Hit[], number] = [[], 0];
    // The root has no name.
    for (let id = 1; id < regions; id += BLOCK) {
      const last = Math.min(id + BLOCK, regions);
      const at = Array.from(await source.values("regions.name.offsets", id, last + 1, stop) as ArrayLike<number | bigint>, Number);
      need(at.every((offset, i) => offset <= count && offset >= (at[i - 1] ?? 0)), "array regions.name.offsets: a name is at no place");
      if (at[0] === at.at(-1)) continue;
      const [bytes, nodes] = await Promise.all([
        source.values("regions.name.bytes", at[0]!, at.at(-1)!, stop) as Promise<Uint8Array<ArrayBuffer>>, source.values("regions.nodes", id, last, stop),
      ]);
      for (let i = 0; i < last - id; i++) {
        const name = decoder.decode(bytes.subarray(at[i]! - at[0]!, at[i + 1]! - at[0]!));
        const match = name === "" ? null : matchOf(name, text);
        if (match === null) continue;
        total++;
        best.push({ name: { kind: "region", id: id + i }, text: name, type: null, size: Number(nodes[i]), ...match });
      }
      best = nearest(best, most);
    }
    return { hits: best, total };
  },
});

/** The first of some hits: the nearest, then the largest, then the one with the lowest number. */
const nearest = (hits: readonly Hit[], most: number): Hit[] =>
  hits.toSorted((a, b) => a.nearness - b.nearness || b.size - a.size || a.name.id - b.name.id).slice(0, most);

/** The identifiers of all nodes, from the index in the map: those that are or begin so as they are written, then in other spellings. */
const nodeNames = (find: NonNullable<Source["find"]>): Finder => ({
  of: "nodes",
  async find(typed, most, stop) {
    let [text, found] = [typed, await find(typed, most, stop)];
    if (found.total === 0 && typed !== typed.trim()) [text, found] = [typed.trim(), await find(typed.trim(), most, stop)];
    const { hits, total } = found;
    return {
      hits: hits.map(({ node, text: name, isWhole, type, as }) => ({
        name: { kind: "node", id: node }, type, size: 1,
        // Of a name after its type, and of one that the map has cut, all is what was asked for.
        text: isWhole ? name : `${name}…`, part: matchOf(name, text)?.part ?? [0, name.length],
        nearness: as === "same" ? NEARNESS.same : NEARNESS.begins,
      })),
      total,
    };
  },
});

/** All that can be found in a map; none where no thing has a name that is listed. */
export const findersOf = (source: Source): Finder[] => [
  ...((source.about.arrays.get("regions.name.bytes")?.count ?? 0) > 0 ? [groupNames(source)] : []), ...(source.find ? [nodeNames(source.find)] : []),
];

/** What the finders have together, and whether that is all: one that cannot read its names leaves those of the others. */
export interface AllHits extends Hits {
  readonly isAll: boolean;
}

/** What all finders have, the nearest first: of equals those of the first finder. It fails when all of them do. */
export async function findAll(finders: readonly Finder[], text: string, most: number, stop: AbortSignal): Promise<AllHits> {
  const each = await Promise.allSettled(finders.map((finder) => finder.find(text, most, stop)));
  const found = each.flatMap((one) => (one.status === "fulfilled" ? [one.value] : []));
  if (found.length === 0 && each[0]?.status === "rejected") throw each[0].reason;
  return {
    isAll: found.length === each.length,
    hits: found.flatMap(({ hits }) => hits).sort((a, b) => a.nearness - b.nearness).slice(0, most), total: found.reduce((sum, { total }) => sum + total, 0),
  };
}
