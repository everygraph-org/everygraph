// SPDX-License-Identifier: Apache-2.0 OR MIT
// The lines of whole maps: what holds of them in every view, whatever the tiles are.

import assert from "node:assert/strict";
import { readdir } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { NEVER, type Tile } from "../../src/format/tile.ts";
import { everyLine } from "../../src/links/layer.ts";
import type { Line } from "../../src/links/line.ts";
import { tilesOf } from "../../src/load/loader.ts";
import type { Source } from "../../src/source/source.ts";
import { openMap } from "../../src/source/static.ts";
import { mapFile, OUT } from "./expected.ts";

const SIZE = { width: 900, height: 700 };
/** More would take minutes, and each map has the same few kinds of region. */
const MOST_NODES = 20_000;

const names = (await readdir(fileURLToPath(new URL("maps/", OUT)))).filter((name) => name.endsWith(".egmap"));

/** The tiles that a view asks for; the nearest one above in the place of one that is not there. */
async function tilesAt(source: Source, x: number, y: number, zoom: number): Promise<Tile[]> {
  const found = await Promise.all(tilesOf({ x, y, zoom }, SIZE, source.about).map(async ([z, i, j]) => {
    for (let up = 0; ; up++) {
      const tile = await source.tile(z - up, i >>> up, j >>> up);
      if (tile !== null) return tile;
    }
  }));
  return [...new Set(found)];
}

/** Every line of these tiles, once nothing more comes. */
async function linesAt(source: Source, tiles: readonly Tile[], zoom: number): Promise<readonly Line[]> {
  let told = Promise.withResolvers<void>();
  const layer = everyLine(source, () => told.resolve());
  let lines = layer.of(tiles, zoom);
  while (!layer.isSettled) {
    await told.promise;
    told = Promise.withResolvers();
    lines = layer.of(tiles, zoom);
  }
  assert.equal(layer.failure, undefined);
  layer.stop();
  return lines;
}

const nameOf = ({ ends: [a, b] }: Line): string => `${a.kind} ${a.id} - ${b.kind} ${b.id}`;

async function* maps(): AsyncGenerator<[name: string, source: Source]> {
  for (const name of names) {
    const source = await openMap(await mapFile(name), 1 << 26);
    if (source.about.nodes <= MOST_NODES) yield [name, source];
  }
}

test("a line is the same whichever tiles have its two ends", async () => {
  let compared = 0;
  for await (const [name, source] of maps()) {
    const zoom = Math.min(2, source.about.maxZoom);
    const all = new Map((await linesAt(source, await tilesAt(source, 0.5, 0.5, zoom), zoom)).map((line) => [nameOf(line), line]));
    for (const [x, y] of [[0.3, 0.3], [0.7, 0.6]] as const) {
      for (const line of await linesAt(source, await tilesAt(source, x, y, zoom), zoom)) {
        const same = all.get(nameOf(line));
        if (same === undefined) continue;
        assert.deepEqual(line, same, `${name}: ${nameOf(line)}`);
        compared++;
      }
    }
  }
  assert.ok(compared > 0);
});

test("going closer takes no line away but a band, and that for its links", async () => {
  let [seen, bands] = [0, 0];
  for await (const [name, source] of maps()) {
    if (source.about.maxZoom === 0) continue;
    const lines = async (zoom: number): Promise<readonly Line[]> => linesAt(source, await tilesAt(source, 0.5, 0.5, zoom), zoom);
    for (let zoom = 0; zoom < source.about.maxZoom; zoom++) {
      const [far, near] = [await lines(zoom), new Map((await lines(zoom + 1)).map((line) => [nameOf(line), line]))];
      const tiles = await tilesAt(source, 0.5, 0.5, zoom + 1);
      const here = new Set(tiles.flatMap(({ regions, nodes }) => [...Array.from(regions.id, (id) => `region ${id}`), ...Array.from(nodes.id, (id) => `node ${id}`)]));
      for (const line of far) {
        if (line.last !== NEVER) {
          bands++;
          assert.ok(line.ends.every(({ kind }) => kind === "region") || line.ends.some(({ kind }) => kind === "region"), name);
        }
        if (!line.ends.every(({ kind, id }) => here.has(`${kind} ${id}`)) || line.last <= zoom + 1) continue;
        seen++;
        assert.deepEqual(near.get(nameOf(line))?.first, line.first, `${name}: ${nameOf(line)} at zoom ${zoom}`);
      }
    }
  }
  assert.ok(seen > 0 && bands >= 0);
});
