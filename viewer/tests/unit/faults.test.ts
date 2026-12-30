// SPDX-License-Identifier: Apache-2.0 OR MIT
// Each rule of scripts/faults.ts finds a fault planted in a clean input.

import assert from "node:assert/strict";
import test from "node:test";
import { borderFaults, builtFaults, packageFaults } from "../../scripts/faults.ts";

const clean = [
  ["format/bytes.ts", ""],
  ["source/bytes.ts", 'import { need } from "../format/bytes.ts";\nimport { SAY } from "../words.ts";'],
  ["words.ts", ""],
] as const;

test("an import across a border is found, in every form of import", () => {
  assert.deepEqual(borderFaults(new Map(clean)), []);
  for (const line of [
    'import { x } from "../source/bytes.ts";', 'import type { X } from "../source/bytes.ts";',
    'export * from "../source/bytes.ts";', 'import "../source/bytes.ts";', 'await import("../source/bytes.ts")',
    'import {\n  x,\n} from "../source/bytes.ts";', 'import fs from "node:fs";', 'import x from "left-pad";',
    'import { x } from "./gone.ts";',
  ]) assert.equal(borderFaults(new Map([...clean, ["format/x.ts", line]])).length, 1, line);
  assert.equal(borderFaults(new Map([...clean, ["other/x.ts", ""]])).length, 1, "a module of no table");
});

test("a runtime dependency is found, in the manifest and in what is built", () => {
  assert.deepEqual(packageFaults({ devDependencies: {} }), []);
  for (const key of ["dependencies", "peerDependencies", "optionalDependencies"]) {
    assert.equal(packageFaults({ [key]: {} }).length, 1, key);
  }
  assert.deepEqual(builtFaults("viewer.js", 'const a="addressed /x/ // y";', [], ["src/a.ts"]), []);
  assert.equal(builtFaults("viewer.js", "", ["pmtiles"], []).length, 1);
  assert.equal(builtFaults("viewer.js", "", [], ["node_modules/pmtiles/index.js"]).length, 1);
  assert.equal(builtFaults("viewer.js", 'load("https://cdn.example/x.js")', [], []).length, 1);
  assert.equal(builtFaults("viewer.js", 'load("http://www.w3.org/2000/svg/x")', [], []).length, 1);
  assert.deepEqual(builtFaults("viewer.js", 'write({xmlns:"http://www.w3.org/2000/svg"})', [], []), []);
  assert.equal(builtFaults("viewer.js", "url(//cdn.example/x.woff2)", [], []).length, 1);
});

test("a word of one field is found in what is built", () => {
  for (const word of ["address", "Transfers", "wallet"]) {
    assert.equal(builtFaults("viewer.js", `say("${word}")`, [], []).length, 1, word);
  }
});
