// SPDX-License-Identifier: Apache-2.0 OR MIT
// The loader against a source that answers when the test says so.

import assert from "node:assert/strict";
import { test } from "node:test";
import type { Tile } from "../../src/format/tile.ts";
import { Loader, tilesOf } from "../../src/load/loader.ts";
import type { About, Source } from "../../src/source/source.ts";
import { toMap } from "../../src/view/view.ts";

const SIZE = { width: 500, height: 500 };
const ZOOMS = { maxZoom: 6 };
const BYTES = 1000;

/** A tile of BYTES bytes, with nothing in it that the loader reads. */
function made(z: number, x: number, y: number): Tile {
  const id = new Uint32Array(new ArrayBuffer(BYTES), 0, 0);
  return { z, x, y, regions: { id }, nodes: { id } } as unknown as Tile;
}

/** Lets every promise that is settled go on: nothing here waits for a clock. */
const settle = (): Promise<void> => new Promise((resolve) => setImmediate(resolve));

function started({ keepBytes = 100 * BYTES, absent = [] as string[] } = {}) {
  /** Those who wait for each tile: more than one may, when it stands for tiles that are not there. */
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
  const loader = new Loader(source, keepBytes, () => { changes++; });
  const take = (name: string): PromiseWithResolvers<Tile | null>[] => {
    const all = waiting.get(name);
    assert.ok(all !== undefined, `${name} is not waited for, but ${[...waiting.keys()].join(" ")}`);
    waiting.delete(name);
    const those = [...all];
    all.clear();
    return those;
  };
  return {
    loader, asked, left, waiting,
    changes: () => changes,
    async answer(...names: string[]): Promise<void> {
      for (const name of names) {
        const [z, x, y] = name.split("/").map(Number) as [number, number, number];
        const tile = absent.includes(name) ? null : made(z, x, y);
        for (const { resolve } of take(name)) resolve(tile);
        await settle();
      }
    },
    async fail(name: string): Promise<void> {
      for (const { reject } of take(name)) reject(new Error(name));
      await settle();
    },
    held: () => loader.held.tiles.map(({ z, x, y }) => `${z}/${x}/${y}`).sort(),
  };
}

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
  loader.want(at(0.5, 0.5, 1), SIZE);
  assert.deepEqual([...asked].sort(), ["1/0/0", "1/0/1", "1/1/0", "1/1/1"]);
  loader.want(at(0.51, 0.5, 1.1), SIZE);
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
  const second = tilesOf(at(0.5, 0.5, 2), SIZE, ZOOMS).map((place) => place.join("/"));
  assert.deepEqual([...left].sort(), first.filter((name) => !second.includes(name)).sort());
  assert.ok(left.length > 0 && left.length < first.length);
  assert.equal(new Set(asked).size, asked.length, "none is asked for again");
  loader.stop();
  assert.deepEqual([...left].sort(), [...asked].sort());
});

test("until a tile is there, the nearest one above it stands in, and goes when the view is whole", async () => {
  const { loader, answer, held, waiting } = started();
  loader.want(at(0.5, 0.5, 0), SIZE);
  await answer("0/0/0");
  loader.want(at(0.3, 0.3, 3), SIZE);
  assert.deepEqual(held(), ["0/0/0"]);
  const [first, ...rest] = [...waiting.keys()];
  await answer(first!);
  assert.deepEqual(held(), ["0/0/0", first]);
  await answer(...rest);
  assert.deepEqual(held(), [first, ...rest].sort());
});

test("on the way out, what was drawn stays until the view is whole", async () => {
  const { loader, answer, held, waiting } = started();
  loader.want(at(0.3, 0.3, 3), SIZE);
  const deep = [...waiting.keys()];
  await answer(...deep);
  loader.want(at(0.5, 0.5, 0), SIZE);
  assert.deepEqual(held(), deep.sort());
  await answer("0/0/0");
  assert.deepEqual(held(), ["0/0/0"]);
});

test("where the map has no tile, the nearest one above it is asked for, and is the tile of the view", async () => {
  const absent = tilesOf(at(0.3, 0.3, 5), SIZE, ZOOMS).flatMap(([, x, y]) => [`5/${x}/${y}`, `4/${x >> 1}/${y >> 1}`]);
  const { loader, answer, held, waiting } = started({ absent });
  loader.want(at(0.3, 0.3, 5), SIZE);
  while (waiting.size > 0) await answer(waiting.keys().next().value!);
  assert.equal(loader.held.isSettled, true);
  assert.ok(held().length > 0 && held().every((name) => name.startsWith("3/")), held().join(" "));
});

test("a source without the tile of zoom 0 fails for its view, and does not ask on", async () => {
  const { loader, answer, held } = started({ absent: ["0/0/0"] });
  loader.want(at(0.5, 0.5, 0), SIZE);
  await answer("0/0/0");
  assert.deepEqual([held(), loader.held.isSettled], [[], true]);
  assert.match(String(loader.held.failure), /no tile of zoom 0/);
});

test("a tile that fails is told, does not hold up the others, and is asked for with the next view", async () => {
  const { loader, asked, answer, fail } = started();
  loader.want(at(0.5, 0.5, 1), SIZE);
  await answer("1/0/0", "1/0/1", "1/1/0");
  await fail("1/1/1");
  assert.equal(loader.held.isSettled, true);
  assert.match(String(loader.held.failure), /1\/1\/1/);
  loader.want(at(0.5, 0.5, 1), SIZE);
  assert.deepEqual(asked.slice(4), ["1/1/1"]);
  assert.deepEqual([loader.held.isSettled, loader.held.failure], [false, undefined]);
  await answer("1/1/1");
  assert.deepEqual([loader.held.isSettled, loader.held.failure], [true, undefined]);
});

test("what is kept stays within its bytes, and the top tile is never dropped", async () => {
  const { loader, asked, answer, waiting, held } = started({ keepBytes: 5 * BYTES });
  loader.want(at(0.5, 0.5, 0), SIZE);
  await answer("0/0/0");
  for (const x of [0.2, 0.8, 0.2]) {
    loader.want(at(x, 0.5, 4), SIZE);
    assert.ok(held().includes("0/0/0"));
    await answer(...waiting.keys());
  }
  const views = [0.2, 0.8].map((x) => tilesOf(at(x, 0.5, 4), SIZE, ZOOMS).length);
  assert.ok(asked.length > 1 + views[0]! + views[1]!, "the tiles of the first view were dropped, and asked for again");
  loader.want(at(0.5, 0.5, 0), SIZE);
  assert.equal(loader.held.isSettled, false, "a tile that is kept comes in the next turn");
  await settle();
  assert.deepEqual([held(), loader.held.isSettled], [["0/0/0"], true]);
});

test("through views of which none gets whole, no more is held than what is kept", async () => {
  const { loader, waiting, answer } = started({ keepBytes: 5 * BYTES });
  for (let i = 0; i < 20; i++) {
    loader.want(at(i / 20, 0.5, 6), SIZE);
    const [first] = waiting.keys();
    await answer(first!);
    assert.ok(loader.held.tiles.length <= 5 + 1, `${loader.held.tiles.length} tiles`);
  }
});
