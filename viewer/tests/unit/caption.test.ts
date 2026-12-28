// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import test from "node:test";
import type { Measure } from "../../src/format/metadata.ts";
import type { Sums } from "../../src/links/sums.ts";
import { saidOf } from "../../src/tools/caption.ts";
import { writtenAmount } from "../../src/words.ts";

const measure = (more: Partial<Measure> = {}): Measure => ({ name: "m1", kind: "pairs", type: "uint64", between_regions: null, between_nodes: null, ...more });
const of = (sums: Partial<Sums>): string =>
  saidOf({ measure: measure(), isSigned: false, isFar: false, pairs: 0, lines: 0, dashes: 0, drawn: 0n, leftOut: 0n, inside: 0n, ...sums }).join(". ");

test("the caption says the three amounts in the approved words, and none that is 0", () => {
  assert.equal(of({ pairs: 1973, lines: 110, drawn: 3_790_825n, leftOut: 2_128_308n, inside: 28_762_056n }),
    "110 of 1,973 connected pairs drawn: 64 % of the edges between what is shown. 2,128,308 edges left out. 28,762,056 edges are inside closed regions");
  assert.equal(of({ pairs: 254, lines: 254, drawn: 254n }), "254 of 254 connected pairs drawn: 100 % of the edges between what is shown");
  assert.equal(of({ pairs: 1256, lines: 105, dashes: 1151, drawn: 105n, leftOut: 1151n }),
    "105 of 1,256 connected pairs drawn: 8 % of the edges between what is shown. 1,151 edges left out. 1,151 leaves on the screen show a dash toward their node");
  assert.equal(of({ pairs: 1, drawn: 0n, leftOut: 1n, inside: 1n, dashes: 1 }),
    "0 of 1 connected pair drawn: 0 % of the edges between what is shown. 1 edge left out. 1 edge is inside closed regions. 1 leaf on the screen shows a dash toward its node");
  assert.equal(of({ isFar: true, pairs: 120, leftOut: 120n, inside: 120n }),
    "0 of 120 connected pairs drawn: zoom in to see them. 120 edges left out. 120 edges are inside closed regions");
  assert.equal(of({}), "");
});

test("a part is whole only where nothing is missing, and nothing only where nothing is there", () => {
  const share = (drawn: bigint, leftOut: bigint): string => /: (.*) of/.exec(of({ pairs: 2, lines: 1, drawn, leftOut }))![1]!;
  assert.deepEqual([[10n ** 40n, 1n], [995n, 5n], [99n, 1n], [1n, 99n], [9n, 991n], [0n, 9n]].map(([a, b]) => share(a!, b!)),
    ["over 99 %", "over 99 %", "99 %", "1 %", "under 1 %", "0 %"]);
});

test("a sum is in the name of its column, exact where the file is, rounded and said to be where it has binary64", () => {
  const sums = { pairs: 3, lines: 2, inside: 0n, leftOut: 50n } as const;
  assert.equal(of({ ...sums, measure: measure({ kind: "sum", type: "decimal128", scale: 2, column: "clicks" }), drawn: 123_456_789n }),
    "2 of 3 connected pairs drawn: over 99 % of the clicks between what is shown. 0.50 clicks left out");
  assert.equal(of({ ...sums, measure: measure({ kind: "sum", type: "float64", column: "clicks" }), drawn: 0.1, leftOut: 0.1 + 0.2, inside: 1 / 3 }),
    "2 of 3 connected pairs drawn: 25 % of the clicks between what is shown. ≈ 0.3 clicks left out. ≈ 0.333333 clicks inside closed regions");
  // With amounts below 0 a part of the sum says nothing.
  assert.equal(of({ ...sums, isSigned: true, measure: measure({ kind: "sum", type: "decimal128", scale: 0, column: "rating" }), drawn: -7n }),
    "2 of 3 connected pairs drawn: −7 rating. 50 rating left out");
});

test("an amount below 0 has its sign, however small it is, and an exact one the same sign", () => {
  assert.deepEqual([-0.5, -0.25, -3.5, -1e-9, -1234.5, -1e30, 0, -0].map((amount) => writtenAmount(amount)),
    ["≈ −0.5", "≈ −0.25", "≈ −3.5", "≈ −1e-9", "≈ −1,234.5", "≈ −1e+30", "≈ 0", "≈ 0"]);
  assert.deepEqual([writtenAmount(-5n), writtenAmount(-5n, 1), writtenAmount(-1234n, 2)], ["−5", "−0.5", "−12.34"]);
});
