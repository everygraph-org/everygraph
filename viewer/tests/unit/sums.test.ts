// SPDX-License-Identifier: Apache-2.0 OR MIT
// The three amounts of a view, against the recount of sums.py, which takes the links one by one.

import assert from "node:assert/strict";
import test from "node:test";
import { everyLine } from "../../src/links/layer.ts";
import type { Sums } from "../../src/links/sums.ts";
import { Loader } from "../../src/load/loader.ts";
import type { Source } from "../../src/source/source.ts";
import { openMap } from "../../src/source/static.ts";
import { toMap, zoomIn, type Camera, type Size } from "../../src/view/view.ts";
import { counted, mapFile } from "./expected.ts";

/** Of a reader who goes from view to view on one map. */
async function* sumsOf(source: Source, views: readonly (Camera & Size)[]): AsyncGenerator<Sums | null> {
  let told = Promise.withResolvers<void>();
  const changed = (): void => told.resolve();
  const loader = new Loader(source, (await source.tile(0, 0, 0))!, 1 << 24, changed);
  const layer = everyLine(source, changed);
  for (const view of views) {
    loader.want(view, view);
    for (;;) {
      layer.of(loader.held);
      const box = [...toMap(view, view, 0, 0), ...toMap(view, view, view.width, view.height)] as const;
      const sums = layer.sums(box, zoomIn(view));
      if (layer.isSettled && loader.held.isSettled) {
        yield sums;
        break;
      }
      await told.promise;
      told = Promise.withResolvers();
    }
  }
  loader.stop();
  layer.stop();
}

test("the three amounts of a view are those of a recount from the links", async () => {
  const maps = await counted();
  assert.ok(maps.size > 20, `${maps.size} maps`);
  let whole = 0;
  for (const [name, all] of maps) {
    const source = await openMap(await mapFile(name), 1 << 26);
    const { arrays, metadata: { measures: [main] } } = source.about;
    const [total] = await source.values(`measures.${main!.name}.internal`, 0, 1);
    let at = 0;
    for await (const sums of sumsOf(source, all.map(({ view }) => view))) {
      const { map, view, ...said } = all[at++]!;
      const what = `${map} at ${JSON.stringify(view)}`;
      assert.notEqual(sums, null, what);
      const { drawn, leftOut, inside, measure: _, isSigned: __, ...counts } = sums!;
      const { drawn: d, leftOut: l, inside: i, ...counted } = said;
      assert.deepEqual(counts, counted, what);
      for (const [is, told] of [[drawn, d], [leftOut, l], [inside, i]] as const) {
        if (typeof told === "string") assert.equal(is, BigInt(told), what);
        else assert.ok(typeof is === "number" && Math.abs(is - told) <= 1e-9 * Math.max(1, Math.abs(told)), `${what}: ${is} is not ${told}`);
      }
      // Of the whole map, with no loop that only an open region has.
      if (view.zoom > 0 || view.width !== 256 || arrays.has("adjacency.loops")) continue;
      whole++;
      if (typeof total === "bigint") assert.equal((drawn as bigint) + (leftOut as bigint) + (inside as bigint), total, what);
      else assert.ok(Math.abs((drawn as number) + (leftOut as number) + (inside as number) - Number(total)) <= 1e-9 * Number(total), what);
    }
  }
  assert.ok(whole > 10, `${whole} whole maps`);
});
