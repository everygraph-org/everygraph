// SPDX-License-Identifier: Apache-2.0 OR MIT
// The parents of regions against a source that answers when the test says so.

import assert from "node:assert/strict";
import { test } from "node:test";
import { EgmapError } from "../../src/format/bytes.ts";
import { Parents } from "../../src/load/parents.ts";
import { SourceError } from "../../src/source/bytes.ts";
import type { About, Source } from "../../src/source/source.ts";

const range = (from: number, to: number): number[] => Array.from({ length: to - from }, (_, i) => from + i);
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
      signal!.addEventListener("abort", () => answer.reject(signal!.reason));
      return answer.promise;
    },
  };
  let changes = 0;
  const parents = new Parents(source, () => { changes++; });
  return {
    parents, asked,
    /** What a scene with these regions does. */
    scene(ids: Iterable<number>): void {
      for (const id of ids) parents.of(id);
      parents.read();
    },
    changes: () => changes,
    /** Answers until nothing more is asked, and says how often it was. */
    async answer(): Promise<number> {
      let times = 0;
      for (await settle(); asked.length > 0; await settle()) {
        for (const { from, to, answer } of asked.splice(0)) answer.resolve(Uint32Array.from({ length: to - from }, (_, i) => parent(from + i)));
        times++;
      }
      return times;
    },
  };
}

test("the parents that a scene does not find are read together, those of near ids as one, and then told", async () => {
  const { parents, asked, answer, changes } = started();
  const ids = [900, 40, 41, 50, 3000];
  for (const id of ids) assert.equal(parents.of(id), undefined);
  parents.read();
  assert.equal(parents.isSettled, false);
  await settle();
  assert.deepEqual(asked.map(({ from, to }) => [from, to]), [[40, 51], [900, 901], [3000, 3001]]);
  await answer();
  assert.deepEqual([changes(), parents.isSettled], [1, true]);
  for (const id of ids) assert.equal(parents.of(id), id >> 1);
  await settle();
  assert.deepEqual(asked, [], "what is known is not asked for again");
});

test("a parent that is not before its child is none, so every way up ends, and the file is said to be damaged", async () => {
  const { parents, answer, scene } = started({ parent: (id) => (id === 7 ? 7 : 0) });
  scene([7]);
  await answer();
  assert.equal(parents.of(7), 0);
  parents.retry();
  assert.match(String(parents.failure), /^EgmapError: .*the parent of 7,/, "also with the next tiles");
});

// The root is above region 1, so region n is n deep.
for (const [id, isWhole] of [[255, true], [256, false], [999_999, false]] as const) {
  test(`the way up from ${id} regions in each other is told once, ${isWhole ? "whole" : "up to 255 steps, and then as damage"}`, async () => {
    const { parents, answer, changes, scene } = started({ parent: (id) => id - 1 });
    scene([id]);
    assert.equal(await answer(), 255);
    assert.deepEqual([changes(), parents.isSettled], [1, true]);
    let steps = 0;
    for (let at: number = id; at > 0; steps++) {
      const parent = parents.of(at);
      assert.notEqual(parent, undefined, `region ${at}`);
      at = parent!;
    }
    parents.read();
    assert.equal(await answer(), 0, "the scene has all that it goes through");
    if (isWhole) assert.deepEqual([steps, parents.failure], [255, undefined]);
    else assert.match(String(parents.failure), /^EgmapError: .*after 255 steps/);
  });
}

test("a map whose ways up have more than 1,048,576 regions is drawn without its tree, and asks for it no more", async () => {
  // 100,000 ways that never meet.
  const [ways, first] = [100_000, 20_000_000];
  const { parents, asked, answer, changes, scene } = started({ regions: 1 << 25, parent: (id) => Math.max(id - ways, 0) });
  scene(range(first, first + ways));
  assert.equal(await answer(), 11, "ten questions have fewer than that");
  assert.deepEqual([changes(), parents.isSettled], [1, true]);
  for (const from of [first, first + 1_000_000, 5]) {
    parents.retry();
    assert.match(String(parents.failure), /more than 1048576 regions/);
    assert.equal(parents.of(from), 0);
    scene(range(from, from + ways));
    await settle();
    assert.deepEqual([asked.length, parents.isSettled], [0, true]);
  }
});

test("however the view moves, no more is held than what two scenes need", async () => {
  // Each view has 9,000 ways of 20 regions, which never meet.
  const [ways, size] = [9_000, 180_000];
  const parent = (id: number): number => ((id - 1) % size < ways ? 0 : id - ways);
  const view = (v: number): number[] => range(v * size + 1 + size - ways, v * size + 1 + size);
  const { parents, answer, scene } = started({ regions: 1 << 24, parent });
  const views = 8;
  // Back to all the old ones before each new one: what is used again is not old.
  for (let last = 0; last < views; last++) {
    for (let v = 0; v <= last; v++) {
      parents.retry();
      scene(view(v));
      await answer();
      // The scene that is made when they are there goes all the way up.
      for (const id of view(v)) for (let at = id; at > 0;) at = parents.of(at)!;
      parents.read();
    }
  }
  const held = range(1, views * size + 1).filter((id) => parents.of(id) !== undefined);
  assert.ok(size <= held.length && held.length <= 2 * size, `${held.length} are held`);
  assert.equal(parents.failure, undefined);
});

test("what only the scene before needed is taken back, after the new one has asked", async () => {
  const { parents, asked, answer, changes, scene } = started();
  scene([1000, 5000]);
  const old = asked.splice(0);
  let atEnd = -1;
  old[0]!.signal.addEventListener("abort", () => { atEnd = asked.length; });
  scene([1000, 9000]);
  assert.deepEqual([asked.map(({ from }) => from), old.map(({ signal }) => signal.aborted), atEnd], [[1000, 9000], [true, true], 2]);
  await settle();
  assert.equal(parents.failure, undefined, "what was taken back has not failed");
  await answer();
  assert.deepEqual([parents.of(1000), parents.of(9000)], [500, 4500], "also what both need");
  // No question stays open, however often the view moves on.
  for (let i = 0; i < 100; i++) scene([20_000 + 100 * i]);
  assert.equal(asked.filter(({ signal }) => !signal.aborted).length, 1);
  asked.splice(0, asked.length - 1);
  const before = changes();
  await answer();
  assert.deepEqual([changes() - before, parents.isSettled, parents.of(29_900)], [1, true, 14_950]);
  scene([40_000]);
  const [{ signal }] = asked as [typeof asked[number]];
  scene([29_900]);
  assert.deepEqual([signal.aborted, parents.isSettled], [true, true], "a scene that has all needs nothing");
});

test("one that cannot be read is told, and asked for again only when it is said so", async () => {
  const { parents, asked, answer, changes, scene } = started();
  scene([100]);
  await settle();
  asked.splice(0)[0]!.answer.reject(new SourceError("unreachable", "no"));
  await settle();
  assert.deepEqual([changes(), parents.isSettled, parents.isMissing, String(parents.failure)], [1, true, true, "SourceError: no"]);
  assert.equal(parents.of(100), undefined);
  parents.read();
  await settle();
  assert.deepEqual(asked, [], "else the next scene would ask, fail and be made again without an end");
  parents.retry();
  scene([100]);
  assert.deepEqual([parents.isMissing, String(parents.failure)], [false, "SourceError: no"], "it is still not there");
  await answer();
  assert.deepEqual([parents.of(100), parents.failure], [50, undefined]);
});

test("one that a new request cannot bring is told, and not asked for again; with the next view it is, but for damage", async () => {
  const { parents, asked, answer, scene } = started();
  for (const [id, error] of [[100, new SourceError("status", "404")], [200, new EgmapError("damaged")]] as const) {
    scene([id]);
    asked.splice(0)[0]!.answer.reject(error);
    await settle();
    parents.retry();
    scene([id]);
    await settle();
    assert.deepEqual([asked, parents.isMissing, parents.failure], [[], false, error]);
  }
  parents.renew();
  scene([100, 200]);
  assert.deepEqual(asked.map(({ from, to }) => [from, to]), [[100, 101]]);
  await answer();
  assert.deepEqual([parents.of(100), parents.of(200), String(parents.failure)], [50, 0, "EgmapError: damaged"]);
});

test("why one could not be read is said until no scene needs it", async () => {
  const { parents, asked, scene } = started();
  scene([100]);
  asked.splice(0)[0]!.answer.reject(new SourceError("busy", "503"));
  await settle();
  parents.retry();
  scene([]);
  assert.equal(parents.failure, undefined);
});

test("after its end nothing is read, and nothing told", async () => {
  const { parents, asked, answer, changes, scene } = started();
  scene([100]);
  const [{ signal }] = asked as [typeof asked[number]];
  parents.stop();
  assert.equal(signal.aborted, true);
  await answer();
  assert.equal(changes(), 0);
});
