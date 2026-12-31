// SPDX-License-Identifier: Apache-2.0 OR MIT
// Whether this reader reads a map as tools/egmap.py says that it is, or refuses it as that does.

import assert from "node:assert/strict";
import { EgmapError, VersionError } from "../../src/format/bytes.ts";
import type { Source } from "../../src/source/source.ts";
import { assertSame, errorOf, knownMetadata, saidMetadata, saidTile, saidValues, type Items, type Said } from "./expected.ts";

export const CACHE = 1 << 24;
/** Tiles asked for of a map at most, spread over it: one fixture has 70,000. */
const MOST_TILES = 400;

/** The value, or the error when the reader refuses; any other failure is a fault of the reader. */
export async function tried<T>(read: () => T | Promise<T>): Promise<T | EgmapError> {
  try {
    return await read();
  } catch (e) {
    if (e instanceof EgmapError) return e;
    throw e;
  }
}

/** Both refuse, and a map of another version is not said to be damaged. */
export function assertRefused(is: EgmapError, error: string | undefined, at: string): void {
  assert.ok(error !== undefined, `${at}: refused (${is.message}), and it breaks no rule`);
  assert.equal(is instanceof VersionError, /^(?:tile \d+: )?another version/.test(error), `${at}: ${is.message}, and not ${error}`);
}

/** What was read is what was said: the same value, or a refusal by both. */
export function assertAgrees(is: Said | EgmapError, said: Said, at: string): void {
  const error = errorOf(said);
  if (is instanceof EgmapError) {
    assertRefused(is, error, at);
  } else {
    assert.equal(error, undefined, `${at}: read, and it breaks a rule`);
    assertSame(is, said, at);
  }
}

/** What is wrong with a search and no look-up sees: a node that has the place of another, a border of two pages that hides a name, and the numbers of the pages and the chunk indexes, which it does not read. */
const UNSEEN = /^(?:a node is twice in search\.0|a page of search\.\*: (?:it is not about the pages below it|a bound is not between|whether its last text goes on)|array search\.\d+: the chunk)/;

/** All names, one page after the other: a page that breaks a rule is refused with what it says. */
async function assertSearch(map: Source, search: Said, at: string): Promise<void> {
  const is = await tried(async () => (await map.find!("", Infinity)).hits.map(({ text, node, type }): Said => [text, node, type]));
  if (is instanceof EgmapError || !UNSEEN.test(errorOf(search) ?? "")) assertAgrees(is, search, `${at} search`);
}

export async function assertItems(map: Source, { names, tiles, arrays, search }: Items, at: string): Promise<void> {
  assert.deepEqual([...map.about.arrays.keys()].sort(), names, `${at}: its arrays`);
  const step = Math.ceil(tiles.length / MOST_TILES);
  for (const [place, said] of tiles.filter((_, i) => i % step === 0 || i === tiles.length - 1)) {
    const [z, x, y] = place.map(Number) as [number, number, number];
    const is = await tried(async () => {
      const tile = await map.tile(z, x, y);
      assert.ok(tile !== null, `${at}: no tile ${z}/${x}/${y}`);
      return saidTile(tile);
    });
    assertAgrees(is, said, `${at} ${z}/${x}/${y}`);
  }
  for (const [name, said] of Object.entries(arrays)) {
    const array = map.about.arrays.get(name)!;
    assertAgrees(await tried(async () => saidValues(array, await map.values(name, 0, array.count))), said, `${at} ${name}`);
  }
  assert.equal(map.find === undefined, search === undefined, `${at}: whether its nodes can be searched`);
  if (search !== undefined) await assertSearch(map, search, at);
}

/** The whole dump of a map that breaks no rule. */
export async function assertDump(map: Source, dump: { [key: string]: Said }, at: string): Promise<void> {
  const { nodes, regions, edges, summary, maxZoom, tileCount, metadata, arrays, unknown } = map.about;
  assertSame({ nodes, regions, edges, summary }, dump["info"], `${at} info`);
  assertSame([0, maxZoom], dump["zooms"], `${at} zooms`);
  assertSame(tileCount, dump["tile_count"], `${at} tile_count`);
  // The kinds of region are in an array, which opening a map does not read.
  const said = (dump["unknown"] as string[]).filter((what) => !what.startsWith("region kind "));
  assertSame([...unknown], said, `${at} unknown`);
  assertSame(saidMetadata(metadata), knownMetadata(dump["metadata"] as { [key: string]: Said }, said), `${at} metadata`);
  assertSame(metadata.measures[0]?.name ?? null, dump["main"], `${at} main`);
  const [first] = (dump["metadata"] as { measures: { name: string }[] }).measures;
  assertSame(metadata.mainIsKnown, first?.name === dump["main"], `${at} mainIsKnown`);
  const codes = [, "u8", "u16", "u32", "u64", "f32", "i32", "i64", "f64", "table", "i128", "i256"];
  assertSame([...arrays.values()].sort((a, b) => (a.name < b.name ? -1 : 1))
    .map(({ name, element, chunk, count }) => ({ name, element: codes.indexOf(element), chunk, count })),
  dump["sections"], `${at} sections`);

  const tiles = (dump["tiles"] as { z: bigint; x: bigint; y: bigint }[]).map((tile): Items["tiles"][number] =>
    [[tile.z, tile.x, tile.y], tile as unknown as Said]);
  const values = dump["arrays"] as { [name: string]: Said };
  const search = dump["search"] ?? undefined;
  await assertItems(map, { names: Object.keys(values).sort(), tiles, arrays: values, ...(search !== undefined && { search }) }, at);
  const there = new Set(tiles.map(([place]) => place.join("/")));
  for (let z = 0; z <= Math.min(maxZoom + 1, 3); z++) {
    for (let x = 0; x < 2 ** z; x++) {
      for (let y = 0; y < 2 ** z; y++) {
        if (!there.has([z, x, y].join("/"))) assert.equal(await map.tile(z, x, y), null, `${at}: a tile that it does not have`);
      }
    }
  }
}
