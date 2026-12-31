// SPDX-License-Identifier: Apache-2.0 OR MIT
// The reader against tools/egmap.py, which was written from docs/spec/egmap.md alone: each
// line of expected.py, on whole maps and on damaged ones.

import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { EgmapError } from "../../src/format/bytes.ts";
import { HEAD_BYTES, isTile, readDirectory, tileId } from "../../src/format/directory.ts";
import { parseJson } from "../../src/format/json.ts";
import { readMetadata } from "../../src/format/metadata.ts";
import { checkTile, readTile } from "../../src/format/tile.ts";
import type { Source } from "../../src/source/source.ts";
import { openMap } from "../../src/source/static.ts";
import { sealed } from "../made.ts";
import { assertAgrees, assertDump, assertItems, assertRefused, CACHE, tried } from "./agrees.ts";
import { assertSame, errorOf, expected, knownMetadata, mapFile, OUT, pastFiles, saidMetadata, saidTile, type Expected, type Items, type Said } from "./expected.ts";

async function readPart({ part, bytes }: Extract<Expected, { part: string }>, { about }: Source): Promise<Said | EgmapError> {
  const raw = Uint8Array.from(Buffer.from(bytes, "base64"));
  return tried(() => {
    switch (part) {
      case "payload": return saidTile(readTile(raw));
      case "tile": {
        const tile = readTile(raw);
        checkTile(tile, tile.z, tile.x, tile.y, about);
        return saidTile(tile);
      }
      case "metadata": {
        const metadata = readMetadata(parseJson(raw), about);
        return { said: saidMetadata(metadata), unknown: [...metadata.unknown] };
      }
      case "directory": {
        const { ids, offsets, lengths, runs } = readDirectory(raw, part);
        return pastFiles(Array.from(ids, (id, i) => [id, offsets[i]!, lengths[i]!, runs[i]!]));
      }
    }
  });
}

test("maps, whole and damaged, are read as tools/egmap.py reads them, or refused as it refuses", async (t) => {
  // The words that name the rule which each refused fixture breaks.
  const words = JSON.parse(await readFile(new URL("maps/refused.json", OUT), "utf8")) as { [name: string]: string };
  const counts = { whole: 0, refused: 0, "read in part": 0, payload: 0, tile: 0, directory: 0, metadata: 0, ids: 0 };
  const undamaged = new Map<string, { file: Blob; map: Source }>();
  for await (const line of expected()) {
    if ("ids" in line) {
      for (const [z, x, y, id] of line.ids) {
        counts.ids += 1;
        assertSame(tileId(Number(z), Number(x), Number(y)), id, `the id of ${z}/${x}/${y}`);
      }
      continue;
    }
    if (!undamaged.has(line.map) && ("part" in line || line.dump !== undefined)) {
      const file = await mapFile(line.map);
      undamaged.set(line.map, { file, map: await openMap(file, CACHE) });
    }
    if ("part" in line) {
      counts[line.part] += 1;
      const said = errorOf(line.is) !== undefined ? line.is
        : line.part === "metadata" ? known(line.is) : line.part === "directory" ? pastFiles(line.is as bigint[][]) : line.is;
      assertAgrees(await readPart(line, undamaged.get(line.map)!.map), said, `${line.part} of ${line.map}: ${line.bytes}`);
      continue;
    }
    if (line.dump !== undefined) {
      counts.whole += 1;
      await assertDump(undamaged.get(line.map)!.map, line.dump, line.map);
      continue;
    }
    const { patch, sealed: isSealed, error } = line;
    const at = `${line.map}${patch ? ` with ${patch[1]} at ${patch[0]}` : ""}`;
    let file = undamaged.get(line.map)?.file ?? (await mapFile(line.map));
    if (patch) {
      const [start, bytes] = [Number(patch[0]), Uint8Array.from(Buffer.from(patch[1], "base64"))];
      file = new Blob([file.slice(0, start), bytes, file.slice(start + bytes.length)]);
      if (isSealed) file = new Blob([sealed(Buffer.from(await file.slice(0, HEAD_BYTES).arrayBuffer())), file.slice(HEAD_BYTES)]);
    }
    const map = await tried(() => openMap(file, CACHE));
    if (map instanceof EgmapError) {
      counts.refused += 1;
      assertRefused(map, error, at);
      const word = patch ? undefined : words[/^refused-(.*)\.egmap$/.exec(line.map)![1]!];
      if (word !== undefined) assert.ok(map.message.includes(word), `${at}: "${map.message}" does not say "${word}"`);
    } else {
      counts["read in part"] += 1;
      assert.equal(error, undefined, `${at}: opened, and it breaks a rule`);
      await assertItems(map, line as Items, at);
    }
  }
  t.diagnostic(JSON.stringify(counts));
  for (const [what, count] of Object.entries(counts)) assert.ok(count > 0, `nothing was ${what}`);
});

function known(is: Said): Said {
  const { said, unknown } = is as { said: { [key: string]: Said }; unknown: string[] };
  return { said: knownMetadata(said, unknown), unknown };
}

test("a file that is no map, one that ends too early and one that breaks a rule are three different things", async () => {
  const map = await mapFile("full.egmap");
  const table = 127 + new DataView(await map.slice(0, 127).arrayBuffer()).getUint32(16, true);
  const without = async (at: number, bytes: string): Promise<Blob> => new Blob([map.slice(0, at), bytes, map.slice(at + bytes.length)]);
  for (const [what, file, wrong] of [
    ["nothing", new Blob([]), "cut"], ["the first letters of a map", new Blob(["PMT"]), "cut"],
    ["another short file", new Blob(["PNG"]), "no-map"], ["another long one", new Blob(["PNG".repeat(9000)]), "no-map"],
    ["an older container", await without(7, "\x02"), "no-map"], ["a container of other tiles", await without(table, "NO TABLE"), "no-map"],
    ["a changed byte of the header", await without(97, "\x01"), "broken"],
    ...[127, 1000, 16384, map.size - 1].map((size) => [`${size} bytes of it`, map.slice(0, size), "cut"] as const),
  ] as const) await assert.rejects(openMap(file, CACHE), { name: "EgmapError", wrong }, what);
  // A container of other tiles has other rules in its header too, and is no map before that.
  const other = await without(table, "NO TABLE");
  await assert.rejects(openMap(new Blob([other.slice(0, 97), "\x01\x01\x02", other.slice(100)]), CACHE), { wrong: "no-map" });
});

test("what is no place of a tile, and no values of an array, is not looked for", async () => {
  const map = await openMap(await mapFile("full.egmap"), CACHE);
  assert.notEqual(await map.tile(0, 0, 0), null);
  // Each of these has the id of a tile that is there.
  for (const [z, x, y] of [[0, 1, 0], [0, 0, 1], [0, -1, 0], [0, 0, -1], [-1, 0, 0], [17, 0, 0], [1, 0.5, 0], [NaN, 0, 0]] as const) {
    assert.equal(isTile(z, x, y), false, `${z}/${x}/${y}`);
    assert.equal(await map.tile(z, x, y), null);
  }
  assert.ok(isTile(16, 65535, 65535));
  const { count } = map.about.arrays.get("order.map")!;
  for (const [from, to] of [[-1, 1], [2, 1], [0, count + 1], [NaN, 1], [0.25, 1.25], [0, 1.5]] as const) {
    await assert.rejects(map.values("order.map", from, to), RangeError, `${from} to ${to}`);
  }
  await assert.rejects(map.values("order.mapp", 0, 1), RangeError);
});

test("any piece of an array is that piece of the whole", async () => {
  const map = await openMap(await mapFile("later.egmap"), CACHE);
  // One element of each width, each in more than one chunk.
  for (const name of ["adjacency.targets", "layers.l1.hist", "measures.m1.links", "measures.m4.outer"]) {
    const { chunk, count } = map.about.arrays.get(name)!;
    assert.ok(count > chunk, `${name} has one chunk`);
    const whole = [...await map.values(name, 0, count)];
    const edges = [0, 1, chunk - 1, chunk, chunk + 1, count - 1, count];
    for (const from of edges) {
      for (const to of edges.filter((to) => from <= to)) {
        assert.deepEqual([...await map.values(name, from, to)], whole.slice(from, to), `${name} ${from} to ${to}`);
      }
    }
  }
});
