// SPDX-License-Identifier: Apache-2.0 OR MIT
// Whether this reader reads each file of a directory as tools/egmap.py does, for
// tools/check_fuzz_readers.py. A map that breaks no rule is read whole. Of any other one, each
// tile and each array is asked for alone: what only the check of a whole file sees, no viewer sees.
//
// Usage: node corpus.ts DIRECTORY EXPECTED     (what `tests/unit/expected.py … each` wrote)

import assert from "node:assert/strict";
import { openAsBlob } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { EgmapError } from "../src/format/bytes.ts";
import type { Source } from "../src/source/source.ts";
import { openMap } from "../src/source/static.ts";
import { assertDump, assertItems, assertRefused, CACHE, tried } from "./unit/agrees.ts";
import { expected, type Items } from "./unit/expected.ts";

/** What an open holds at most beside the bytes of the file (docs/spec/egmap.md § 9), and so any one tile. */
const MOST_BYTES = 32 << 20;

/** The bytes that the reader reserved by a number, not from bytes that are there. */
let reserved = 0;
for (const name of ["Uint8Array", "Uint16Array", "Uint32Array", "Int32Array", "Float32Array", "Float64Array", "BigUint64Array", "BigInt64Array", "ArrayBuffer"] as const) {
  globalThis[name] = new Proxy(globalThis[name] as typeof Uint8Array, {
    construct(target, given: [number], self) {
      if (typeof given[0] === "number") reserved += given[0] * (target.BYTES_PER_ELEMENT ?? 1);
      return Reflect.construct(target, given, self) as object;
    },
  }) as never;
}

const [directory, file] = process.argv.slice(2) as [string, string];
const counts = { whole: 0, refused: 0, "read in part": 0 };
let [differ, most] = [0, 0];
for await (const line of expected(pathToFileURL(resolve(file)))) {
  if (!("map" in line) || "part" in line) throw new Error("not a line of a map");
  const { map: name, dump, error } = line;
  const bounded = async <T>(what: string, read: () => Promise<T>, more = 0): Promise<T> => {
    const before = reserved;
    const is = await read();
    most = Math.max(most, reserved - before - more);
    assert.ok(reserved - before <= MOST_BYTES + more, `${what} reserved ${reserved - before} bytes`);
    return is;
  };
  try {
    const map = await bounded("the open", async () => tried(async () => openMap(await openAsBlob(resolve(directory, name)), CACHE)));
    if (map instanceof EgmapError) {
      assertRefused(map, dump === undefined ? error : undefined, name);
      counts.refused++;
      continue;
    }
    assert.equal(error, undefined, "opened, and it breaks a rule");
    const pages = [...map.about.arrays.values()].filter(({ name }) => /^search\.\d+$/.test(name));
    const watched: Source = {
      about: map.about, tile: (...at) => bounded(`tile ${at.slice(0, 3).join("/")}`, () => map.tile(...at)),
      // Three times the values at most, of 32 bytes the widest: the parts of the chunks, the chunks, and the copy.
      values: (array, from, to, signal) => bounded(`array ${array}`, () => map.values(array, from, to, signal), 3 * 32 * (to - from)),
      // The same for the pages, and what each look-up of one holds beside it.
      ...(map.find && { find: (text, most, signal) => bounded("the search", () => map.find!(text, most, signal), pages.reduce((sum, { count }) => sum + 4 * count, 0)) }),
    };
    await (dump === undefined ? assertItems(watched, line as Items, name) : assertDump(watched, dump, name));
    counts[dump === undefined ? "read in part" : "whole"]++;
  } catch (e) {
    differ++;
    console.log(`DIFFER ${name}: ${e instanceof Error ? e.stack : String(e)}`);
  }
}
console.log(`the viewer: ${Object.entries(counts).map(([what, count]) => `${count} ${what}`).join(", ")}, ${differ} read differently; an open or a tile reserved ${most} bytes at most`);
process.exitCode = differ === 0 && counts.whole > 0 && counts.refused > 0 && counts["read in part"] > 0 ? 0 : 1;
