// SPDX-License-Identifier: Apache-2.0 OR MIT
// The loader against a source that answers when the test says so.

import assert from "node:assert/strict";
import { test } from "node:test";
import { EgmapError } from "../../src/format/bytes.ts";
import { bytesOf, type Tile } from "../../src/format/tile.ts";
import { Loader, tilesOf } from "../../src/load/loader.ts";
import { SourceError } from "../../src/source/bytes.ts";
import type { About, Source } from "../../src/source/source.ts";
import { openMap } from "../../src/source/static.ts";
import { toMap } from "../../src/view/view.ts";
import { mapFile } from "./expected.ts";

const SIZE = { width: 500, height: 500 };
/** A view of one tile alone, at its centre. */
const SMALL = { width: 10, height: 10 };
const ZOOMS = { maxZoom: 6 };
/** What a tile of `made` counts: 1,000 bytes of columns, and 1,024 for the tile itself. */
const BYTES = 2024;

/** A tile with nothing in it that the loader reads, but its strings. */
function made(z: number, x: number, y: number, strings: readonly string[] = []): Tile {
  const id = new Uint32Array(new ArrayBuffer(strings.length > 0 ? 0 : 1000), 0, 0);
  return { z, x, y, regions: { id }, nodes: { id }, lines: { region: id }, strings } as unknown as Tile;
}

/** Lets every promise that is settled go on: nothing here waits for a clock. */
const settle = (): Promise<void> => new Promise((resolve) => setImmediate(resolve));

function started({ keepBytes = 100 * BYTES, absent = (_: string): boolean => false, strings = [] as readonly string[] } = {}) {
  /** Those who wait for each tile, of whom each gets a copy of its own, as from the worker. */
  const waiting = new Map<string, Set<PromiseWithResolvers<Tile | null>>>();
  const asked: string[] = [];
  const left: string[] = [];
  const source: Source = {
    about: ZOOMS as unknown as About,
    tile(z, x, y, signal) {
      const name = `${z}/${x}/${y}`;
      const answer = Promise.withResolvers<Tile | null>();
      asked.push(name);
      const all = waiting.get(name) ?? new Set();
      waiting.set(name, all.add(answer));
      signal!.addEventListener("abort", () => {
        if (all.delete(answer)) left.push(name);
        if (all.size === 0 && waiting.get(name) === all) waiting.delete(name);
        answer.reject(signal!.reason);
      });
      return answer.promise;
    },
    values: () => assert.fail("no array is asked for"),
  };
  let changes = 0;
  const loader = new Loader(source, made(0, 0, 0), keepBytes, () => {
    changes++;
    // As the map, which draws what is there after each change.
    void loader.held;
  });
  const take = (name: string): PromiseWithResolvers<Tile | null>[] => {
    const all = waiting.get(name);
    assert.ok(all !== undefined, `${name} is not waited for, but ${[...waiting.keys()].join(" ")}`);
    waiting.delete(name);
    const those = [...all];
    all.clear();
    return those;
  };
  const answer = async (...names: string[]): Promise<void> => {
    for (const name of names) {
      const [z, x, y] = name.split("/").map(Number) as [number, number, number];
      for (const { resolve } of take(name)) resolve(absent(name) ? null : made(z, x, y, strings));
      await settle();
    }
  };
  return {
    loader, asked, left, waiting, answer,
    changes: () => changes,
    async fail(name: string, error: Error = new SourceError("unreachable", name)): Promise<void> {
      for (const { reject } of take(name)) reject(error);
      await settle();
    },
    /** Answers until nobody waits. */
    async all(): Promise<void> {
      while (waiting.size > 0) await answer(waiting.keys().next().value!);
    },
    held: () => loader.held.tiles.map(({ z, x, y }) => `${z}/${x}/${y}`).sort(),
  };
}

/** The view of one tile. */
const on = (name: string) => {
  const [z, x, y] = name.split("/").map(Number) as [number, number, number];
  return at((x + 0.5) / 2 ** z, (y + 0.5) / 2 ** z, z);
};

const at = (x: number, y: number, zoom: number) => ({ x, y, zoom });

test("the tiles of a view are those of the nearest whole zoom that it meets, the middle one first", () => {
  for (const zoom of [-1, 0.4, 2.4, 2.6, 4, 9]) {
    for (const [x, y] of [[0.5, 0.5], [0.31, 0.77], [0, 1], [0.99, 0.02]] as const) {
      const camera = at(x, y, zoom);
      const places = tilesOf(camera, SIZE, ZOOMS);
      const z = Math.min(Math.max(Math.round(zoom), 0), 6);
      // Every tile of the zoom, tried one by one.
      const [left, top] = toMap(camera, SIZE, 0, 0);
      const [right, bottom] = toMap(camera, SIZE, SIZE.width, SIZE.height);
      const meets: string[] = [];
      for (let i = 0; i < 2 ** z; i++) {
        for (let j = 0; j < 2 ** z; j++) {
          if (i / 2 ** z < right && (i + 1) / 2 ** z > left && j / 2 ** z < bottom && (j + 1) / 2 ** z > top) meets.push(`${z}/${i}/${j}`);
        }
      }
      assert.deepEqual(places.map(String).map((name) => name.replaceAll(",", "/")).sort(), meets.sort(), `${camera.x} ${camera.y} ${zoom}`);
      const [, i, j] = places[0]!;
      const n = 2 ** z;
      const isInside = (v: number, cell: number): boolean => cell <= v * n && v * n <= cell + 1;
      assert.ok(isInside(x, i) && isInside(y, j), "the first is under the centre");
    }
  }
});

test("a view beside the map needs no tile", () => {
  assert.deepEqual(tilesOf(at(5, 0.5, 3), SIZE, ZOOMS), []);
});

test("only the tiles of the view are asked for, and each of them once", async () => {
  const { loader, asked, answer, changes, held } = started();
  assert.equal(loader.want(at(0.5, 0.5, 1), SIZE), true);
  assert.deepEqual([...asked].sort(), ["1/0/0", "1/0/1", "1/1/0", "1/1/1"]);
  assert.equal(loader.want(at(0.51, 0.5, 1.1), SIZE), false, "no other tile");
  assert.equal(asked.length, 4);
  assert.equal(loader.held.isSettled, false);
  const before = changes();
  await answer("1/0/0", "1/0/1", "1/1/0");
  assert.equal(loader.held.isSettled, false);
  await answer("1/1/1");
  assert.equal(loader.held.isSettled, true);
  assert.equal(changes(), before + 4);
  assert.deepEqual(held(), ["1/0/0", "1/0/1", "1/1/0", "1/1/1"]);
});

test("a tile that the next view does not need is left at once, and one that it needs is not", async () => {
  const { loader, asked, left } = started();
  loader.want(at(0.25, 0.5, 2), SIZE);
  const first = [...asked];
  loader.want(at(0.5, 0.5, 2), SIZE);
  await settle();
  const second = tilesOf(at(0.5, 0.5, 2), SIZE, ZOOMS).map((place) => place.join("/"));
  assert.deepEqual([...left].sort(), first.filter((name) => !second.includes(name)).sort());
  assert.ok(left.length > 0 && left.length < first.length);
  assert.equal(new Set(asked).size, asked.length, "none is asked for again");
  loader.stop();
  await settle();
  assert.deepEqual([...left].sort(), [...asked].sort());
});

test("until a tile is there, the nearest one above it stands in, and goes when the view is whole", async () => {
  const { loader, all, answer, held, waiting } = started();
  loader.want(at(0.3, 0.3, 4), SIZE);
  assert.deepEqual(held(), ["0/0/0"], "the top one, which nobody asked for");
  loader.want(on("2/1/1"), SMALL);
  await answer("2/1/1");
  loader.want(on("4/4/4"), SMALL);
  assert.deepEqual(held(), ["2/1/1"]);
  loader.want(at(0.3, 0.3, 4), SIZE);
  assert.deepEqual(held(), ["0/0/0", "2/1/1"], "of each place its own");
  const [first] = [...waiting.keys()];
  await answer(first!);
  assert.ok(held().includes(first!) && held().includes("0/0/0"));
  await all();
  assert.deepEqual(held(), tilesOf(at(0.3, 0.3, 4), SIZE, ZOOMS).map((place) => place.join("/")).sort());
});

test("on the way out, what was drawn stays until the view is whole", async () => {
  const { loader, all, answer, held, waiting } = started();
  loader.want(at(0.3, 0.3, 3), SIZE);
  const deep = [...waiting.keys()];
  await all();
  loader.want(at(0.5, 0.5, 1), SIZE);
  assert.deepEqual(held(), [...deep, "0/0/0"].sort());
  const [first] = [...waiting.keys()];
  await answer(first!);
  assert.deepEqual(held(), [...deep, "0/0/0", first].sort());
  await all();
  assert.deepEqual(held(), ["1/0/0", "1/0/1", "1/1/0", "1/1/1"]);
});

test("where the map has no tile, the nearest one above it is that of the view, read once for all its places", async () => {
  const { loader, all, asked, held } = started({ absent: (name) => Number(name.split("/")[0]) > 3 });
  loader.want(at(0.25, 0.25, 5), SIZE);
  await all();
  assert.equal(loader.held.isSettled, true);
  const places = new Set(tilesOf(at(0.25, 0.25, 5), SIZE, ZOOMS).map(([, x, y]) => `3/${x >> 2}/${y >> 2}`));
  assert.equal(places.size, 4);
  assert.deepEqual(held(), [...places].sort(), "one copy of each");
  assert.deepEqual(asked.filter((name) => name.startsWith("3/")).sort(), [...places].sort());
  // Another place under one of them, which is kept.
  loader.want(at(0.26, 0.25, 5), SIZE);
  await all();
  assert.equal(new Set(held()).size, held().length);
});

test("one tile for two places is one copy, also when one of them leaves, or comes later, and none has room", async () => {
  const { loader, waiting, answer, asked, held } = started({ keepBytes: 0, absent: (name) => name.startsWith("5/") });
  loader.want(on("5/8/8"), SMALL);
  await answer("5/8/8");
  const both = { x: 9 / 32, y: 8.5 / 32, zoom: 5 };
  loader.want(both, SMALL);
  await answer("5/9/8");
  // The first place has left the view, and the second one waits on.
  loader.want(on("5/9/8"), SMALL);
  await answer("4/4/4");
  assert.deepEqual(held(), ["4/4/4"]);
  loader.want(both, SMALL);
  await answer("5/8/8");
  assert.deepEqual([held(), waiting.size], [["4/4/4"], 0]);
  assert.equal(asked.filter((name) => name === "4/4/4").length, 1);
});

test("where the map has nothing but its top tile, that is the view's", async () => {
  const { loader, all, asked, held } = started({ absent: () => true });
  loader.want(at(0.3, 0.3, 5), SIZE);
  await all();
  assert.deepEqual([held(), loader.held.isSettled, asked.includes("0/0/0")], [["0/0/0"], true, false]);
});

test("a tile that fails is told, does not hold up the others, and is asked for with the next view", async () => {
  const { loader, asked, answer, fail } = started();
  loader.want(at(0.5, 0.5, 1), SIZE);
  await answer("1/0/0", "1/0/1", "1/1/0");
  await fail("1/1/1");
  assert.deepEqual([loader.held.isSettled, loader.held.isMissing], [true, true]);
  assert.match(String(loader.held.failure), /1\/1\/1/);
  loader.want(at(0.5, 0.5, 1), SIZE);
  assert.deepEqual(asked.slice(4), ["1/1/1"]);
  assert.deepEqual([loader.held.isSettled, loader.held.isMissing], [false, false]);
  assert.match(String(loader.held.failure), /1\/1\/1/, "it is still not there");
  await answer("1/1/1");
  assert.deepEqual([loader.held.isSettled, loader.held.failure], [true, undefined]);
});

test("a tile that a new request cannot bring is told, and not asked for again while it is in the view", async () => {
  for (const error of [new EgmapError("damaged"), new SourceError("status", "404"), new SourceError("changed", "")]) {
    const { loader, asked, answer, fail, changes } = started();
    loader.want(at(0.5, 0.5, 1), SIZE);
    await answer("1/0/0", "1/0/1", "1/1/0");
    await fail("1/1/1", error);
    const [before, told] = [asked.length, changes()];
    loader.want(at(0.5, 0.5, 1), SIZE);
    assert.deepEqual([asked.length, changes(), loader.held.failure, loader.held.isMissing], [before, told, error, false]);
  }
});

test("past its bytes the loader drops what was used longest ago; to stand in for another is a use", async () => {
  const { loader, asked, all } = started({ keepBytes: 3 * BYTES });
  /** Whether the tile of this view had to be asked for. */
  const isAsked = async (name: string): Promise<boolean> => {
    const before = asked.length;
    loader.want(on(name), SMALL);
    await all();
    return asked.length > before;
  };
  for (const name of ["3/1/1", "3/5/5", "3/6/6"]) assert.equal(await isAsked(name), true, name);
  assert.equal(await isAsked("3/1/1"), false, "three have room");
  // The fourth is under the second, which stands in for it; so the third goes.
  assert.equal(await isAsked("4/10/10"), true);
  assert.equal(await isAsked("3/5/5"), false);
  assert.equal(await isAsked("3/1/1"), false);
  assert.equal(await isAsked("3/6/6"), true);
  assert.equal(await isAsked("4/10/10"), true, "it was used longest ago then");
});

test("a tile of strings alone is dropped as every other, by what its strings take", async () => {
  // 1,000 strings of 18 characters: two bytes each, and 32 for the string; and 1,024 for the tile.
  const strings = Array.from({ length: 1000 }, (_, i) => `a string with ${1000 + i}`);
  const bytes = 1000 * (2 * 18 + 32) + 1024;
  for (const [room, isKept] of [[2 * bytes, true], [2 * bytes - 1, false]] as const) {
    const { loader, asked, all } = started({ keepBytes: room, strings });
    for (const name of ["3/1/1", "3/5/5", "3/1/1"]) {
      loader.want(on(name), SMALL);
      await all();
    }
    assert.deepEqual(asked, isKept ? ["3/1/1", "3/5/5"] : ["3/1/1", "3/5/5", "3/1/1"]);
  }
});

test("through views of which none gets whole, no more is held than what is kept and the top tile", async () => {
  const { loader, waiting, answer } = started({ keepBytes: 5 * BYTES });
  for (let i = 0; i < 20; i++) {
    loader.want(at(i / 20, 0.5, 6), SIZE);
    const [first] = waiting.keys();
    await answer(first!);
    assert.ok(loader.held.tiles.length <= 5 + 1, `${loader.held.tiles.length} tiles`);
  }
});

test("the strings, the columns and the tile itself are what a decoded tile counts", async () => {
  const map = await openMap(await mapFile("full.egmap"), 1 << 20);
  const tile = (await map.tile(0, 0, 0))!;
  const text = tile.strings.reduce((sum, { length }) => sum + 2 * length + 32, 0);
  assert.ok(tile.strings.length > 0 && tile.regions.id.length > 0);
  assert.equal(bytesOf(tile), tile.regions.id.buffer.byteLength + text + 1024, "its columns are of one buffer, which counts once");
});
