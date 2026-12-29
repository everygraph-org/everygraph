// SPDX-License-Identifier: Apache-2.0 OR MIT
// The room of a line against what the builder of a map counts: a test in Rust
// (crates/everygraph-map/src/builder/text.rs) holds the builder to the same list.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { room } from "../../src/draw/room.ts";

test("the room of a text is the width that the builder of the map counted for it", () => {
  const list = JSON.parse(readFileSync(new URL("../shared/widths.json", import.meta.url), "utf8")) as [text: string, sixteenths: number][];
  assert.ok(list.length > 20);
  assert.deepEqual(list.map(([text]) => [text, 16 * room(text)]), list);
  // A count has the font of figures, also with a word beside the number.
  assert.equal(16 * room("54,831 nodes", true), 1383);
});
