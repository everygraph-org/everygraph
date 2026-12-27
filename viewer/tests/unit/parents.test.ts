// SPDX-License-Identifier: Apache-2.0 OR MIT
// The parents of regions against a source that answers when the test says so.

import assert from "node:assert/strict";
import { test } from "node:test";
import { Parents } from "../../src/load/parents.ts";
import type { About, Source } from "../../src/source/source.ts";

const settle = (): Promise<void> => new Promise((resolve) => setImmediate(resolve));

/** Regions of which each has the one at half its id around it. */
function started({ regions = 1 << 20, parent = (id: number): number => id >> 1 } = {}) {
  const asked: { from: number; to: number; answer: PromiseWithResolvers<Uint32Array<ArrayBuffer>>; signal: AbortSignal }[] = [];
  const source: Source = {
    about: { regions } as unknown as About,
    tile: () => assert.fail("no tile is asked for"),
    values(array, from, to, signal) {
      assert.equal(array, "regions.parent");
      assert.ok(0 <= from && from < to && to <= regions, `${from} to ${to}`);
      const answer = Promise.withResolvers<Uint32Array<ArrayBuffer>>();
      asked.push({ from, to, answer, signal: signal! });
      return answer.promise;
    },
  };
  let changes = 0;
  const parents = new Parents(source, () => { changes++; });
  return {
    parents, asked,
    changes: () => changes,
    async answer(): Promise<void> {
      await settle();
      for (const { from, to, answer } of asked.splice(0)) answer.resolve(Uint32Array.from({ length: to - from }, (_, i) => parent(from + i)));
      await settle();
    },
  };
}

test("the parents that a scene does not find are read together, those of near ids as one, and then told", async () => {
  const { parents, asked, answer, changes } = started();
  await answer();
  const [before, ids] = [changes(), [900, 40, 41, 50, 3000]];
  for (const id of ids) assert.equal(parents.of(id), undefined);
  assert.equal(parents.isSettled, false);
  await settle();
  assert.deepEqual(asked.map(({ from, to }) => [from, to]), [[40, 51], [900, 901], [3000, 3001]]);
  await answer();
  assert.deepEqual([changes() - before, parents.isSettled], [1, true]);
  for (const id of ids) assert.equal(parents.of(id), id >> 1);
  await settle();
  assert.deepEqual(asked, [], "what is known is not asked for again");
});

test("the first ones are asked for before any scene, if the map has a region", async () => {
  const { asked } = started({ regions: 2 });
  await settle();
  assert.deepEqual(asked.map(({ from, to }) => [from, to]), [[1, 2]]);
  const empty = started({ regions: 1 });
  await settle();
  assert.deepEqual([empty.asked, empty.parents.isSettled], [[], true]);
});

test("a parent that is not before its child is none, so every way up ends", async () => {
  const { parents, answer } = started({ parent: (id) => id + 1 });
  parents.of(7);
  await answer();
  assert.equal(parents.of(7), 0);
});

test("one that cannot be read is told, and asked for again only when it is said so", async () => {
  const { parents, asked, answer, changes } = started();
  await answer();
  const before = changes();
  parents.of(100);
  await settle();
  asked.splice(0)[0]!.answer.reject(new Error("no"));
  await settle();
  assert.deepEqual([changes() - before, parents.isSettled, String(parents.failure)], [1, true, "Error: no"]);
  assert.equal(parents.of(100), undefined);
  await settle();
  assert.deepEqual(asked, [], "else the next scene would ask, fail and be made again without an end");
  parents.retry();
  assert.equal(parents.failure, undefined);
  parents.of(100);
  await answer();
  assert.equal(parents.of(100), 50);
});

test("those that no scene used while 65,536 others came are forgotten", async () => {
  const { parents, asked, answer } = started();
  const scene = async (from: number, to: number): Promise<void> => {
    parents.of(5);
    for (let id = from; id < to; id++) parents.of(id);
    await answer();
  };
  for (let i = 1; i <= 3; i++) await scene(i * 70_000, (i + 1) * 70_000);
  assert.equal(parents.of(5), 2, "in every scene");
  assert.equal(parents.of(70_001), undefined);
  await settle();
  assert.deepEqual(asked.map(({ from }) => from), [70_001]);
});

test("after its end nothing is read, and nothing told", async () => {
  const { parents, asked, answer, changes } = started();
  await settle();
  const [{ signal }] = asked as [typeof asked[number]];
  parents.stop();
  assert.equal(signal.aborted, true);
  await answer();
  assert.equal(changes(), 0);
});
