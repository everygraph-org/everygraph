// SPDX-License-Identifier: Apache-2.0 OR MIT
// The rule of the lines (docs/spec/egmap.md § 3.8) against tests/shared/lines.py, which is written
// from the specification alone, and what the rule promises of every region.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { bowOf, isLeaf, LINK_BOW, NODE_LINES, rank, tightest, type Amount, type Group, type Member, type Pair } from "../../src/links/rule.ts";

const SHARED = new URL("../shared/", import.meta.url);

interface Case {
  readonly name: string;
  readonly r: number;
  readonly members: [x: number, y: number, r: number | null, volume: string | number][];
  readonly pairs: [a: number, b: number, amount: string | number, links: number][];
  readonly lines: [a: number, b: number, room: number | null, linksRoom: number | null, bow: number | null][];
}
const CASES = JSON.parse(readFileSync(new URL("lines.json", SHARED), "utf8")) as Case[];

const amountOf = (said: string | number): Amount => (typeof said === "string" ? BigInt(said) : said);
const groupOf = ({ r, members, pairs }: Case): Group => ({
  r,
  members: members.map(([x, y, r, volume]): Member => ({ x, y, r, volume: amountOf(volume) })),
  pairs: pairs.map(([a, b, amount, links]): Pair => ({ a, b, amount: amountOf(amount), links })),
});
const orNull = (scale: number): number | null => (scale === Infinity ? null : scale);

test("the shared cases are those that their script writes", () => {
  const said = execFileSync("python3", ["-I", fileURLToPath(new URL("lines.py", SHARED))], { maxBuffer: 1 << 26 });
  assert.equal(said.toString(), readFileSync(new URL("lines.json", SHARED), "utf8"));
});

for (const one of CASES) {
  test(`${one.name}: the order, the scales and the bows are those of the independent script, bit for bit`, () => {
    const group = groupOf(one);
    const isOfNodes = isLeaf(group.members);
    const lines = rank(group).map(({ pair, room, linksRoom }) =>
      [pair.a, pair.b, orNull(room), orNull(linksRoom), isOfNodes ? null : bowOf(pair, group.members)]);
    assert.deepEqual(lines, one.lines);
  });

  test(`${one.name}: the order of the pairs in the list does not matter`, () => {
    const group = groupOf(one);
    const turned = { ...group, pairs: group.pairs.toReversed() };
    assert.deepEqual(rank(turned), rank(group));
  });

  test(`${one.name}: at every scale the lines are the head of the order, and have their room`, () => {
    const group = groupOf(one);
    const px = isLeaf(group.members) ? 12 : 24;
    const lines = rank(group).filter(({ room }) => room < Infinity);
    const long = ({ pair: { a, b } }: { pair: Pair }): number => {
      const [from, to] = [group.members[a]!, group.members[b]!];
      return Math.max(Math.hypot(from.x - to.x, from.y - to.y) - (from.r ?? 0) - (to.r ?? 0), 0);
    };
    for (let i = 1; i < lines.length; i++) assert.ok(lines[i]!.room >= lines[i - 1]!.room);
    for (let zoom = 0; zoom <= 20; zoom += 0.25) {
      const scale = 256 * 2 ** zoom;
      const there = lines.filter(({ room }) => room <= scale);
      const all = there.reduce((sum, line) => sum + long(line) * scale, 0);
      const area = Math.PI * (group.r * scale) ** 2;
      assert.ok(all <= area / px * (1 + 1e-9), `zoom ${zoom}: ${all} px of lines in ${area} px`);
      const next = lines[there.length];
      if (next !== undefined) assert.ok(all + long(next) * scale > area / px * (1 - 1e-9), `zoom ${zoom}: the next one has room`);
    }
  });
}

test("no node has more than its lines, and those that are over leave their room to the others", () => {
  const { pairs, members, r } = groupOf(CASES.find(({ name }) => name.startsWith("a star"))!);
  const lines = rank({ pairs, members, r });
  const kept = lines.filter(({ room }) => room < Infinity);
  const of = (node: number): number => kept.filter(({ pair: { a, b } }) => a === node || b === node).length;
  assert.equal(of(0), NODE_LINES);
  assert.equal(lines.length - kept.length, 130 - NODE_LINES);
  assert.deepEqual(rank({ pairs: kept.map(({ pair }) => pair), members, r }).map(({ room }) => room), kept.map(({ room }) => room));
});

test("every member of a connected region has a line before any two that are joined have another", () => {
  for (const one of CASES) {
    const group = groupOf(one);
    const joined = new Set<number>();
    const part = group.members.map((_, i) => i);
    let parts = part.length;
    for (const { a, b } of group.pairs) {
      const [from, to] = [part[a]!, part[b]!];
      if (from === to) continue;
      parts--;
      for (const [i, of] of part.entries()) if (of === from) part[i] = to;
    }
    const forest = group.members.length - parts;
    for (const { pair } of rank(group).slice(0, forest)) joined.add(pair.a).add(pair.b);
    assert.deepEqual(joined, new Set(group.pairs.flatMap(({ a, b }) => [a, b])), one.name);
  }
});

test("the most tightly coupled pairs are among those with at least the amount of the middle one, for an odd and an even number", () => {
  // Each pair has members of its own, and the lighter it is the tighter.
  for (const [count, amounts] of [[1, [1]], [2, [2]], [3, [2, 3]], [4, [3, 4]], [5, [3, 4, 5]], [6, [4, 5, 6]]] as const) {
    const members = Array.from({ length: 2 * count }, (_, i): Member => ({ x: i / 20, y: 0.5, r: 0.01, volume: BigInt((1 + (i >> 1)) ** 2 * 10) }));
    const pairs = Array.from({ length: count }, (_, i): Pair => ({ a: 2 * i, b: 2 * i + 1, amount: BigInt(i + 1), links: 1 }));
    assert.deepEqual(tightest({ members, pairs }, 10).map(({ amount }) => Number(amount)), amounts, `${count} pairs`);
    assert.deepEqual(tightest({ members, pairs }, 2).map(({ amount }) => Number(amount)), amounts.slice(0, 2));
  }
});

test("a band goes around a disc that lies on its way, and has the least bow where none does", () => {
  const disc = (x: number, y: number, r: number): Member => ({ x, y, r, volume: 1n });
  const ends = [disc(0.2, 0.5, 0.05), disc(0.8, 0.5, 0.05)];
  assert.equal(bowOf({ a: 0, b: 1 }, ends), 0.04, "the least bow, where nothing is on the way");
  // To the right of the way is down, where y grows.
  assert.equal(bowOf({ a: 0, b: 1 }, [...ends, disc(0.5, 0.52, 0.02)]), -0.04);
  assert.equal(bowOf({ a: 0, b: 1 }, [...ends, disc(0.5, 0.5, 0.05)]), 0.12);
  assert.equal(bowOf({ a: 0, b: 1 }, [...ends, { ...disc(0.5, 0.5, 0.05), r: null }]), 0.04, "a node is in no way");
  assert.equal(LINK_BOW, 0.12);
});
