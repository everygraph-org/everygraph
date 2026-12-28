// SPDX-License-Identifier: Apache-2.0 OR MIT
// How many markers the border has, and where.

import assert from "node:assert/strict";
import test from "node:test";
import { markerBoxes, mostMarkers, overlap } from "../../src/draw/markers.ts";

const SIZE = { width: 1200, height: 800 };

test("the border has a marker for each 320 px at most, and no more once 95 % is shown", () => {
  const many = Array.from({ length: 50 }, () => 0.01);
  assert.equal(mostMarkers(many, 0, SIZE), 12);
  assert.equal(mostMarkers(many, 0, { width: 320, height: 319 }), 3);
  assert.equal(mostMarkers([0.5, 0.3, 0.16, 0.04], 0, SIZE), 3);
  assert.equal(mostMarkers([0.5, 0.3, 0.12, 0.04, 0.02], 0, SIZE), 4);
  assert.equal(mostMarkers([0.2, 0.1], 0.8, SIZE), 1);
  assert.equal(mostMarkers([0.03, 0.02], 0.95, SIZE), 0);
  assert.equal(mostMarkers([], 0.2, SIZE), 0);
});

test("a marker is where the way to its end leaves the view", () => {
  const plate = { width: 60, height: 22 };
  const middleOf = (at: readonly [number, number], from: readonly [number, number] = [600, 400]): number[] => {
    const [box] = markerBoxes([{ at, ...plate }], from, SIZE);
    return [box!.left + box!.width / 2, box!.top + box!.height / 2];
  };
  assert.deepEqual(middleOf([2400, 400]), [1162, 400]);
  assert.deepEqual(middleOf([600, -5000]), [600, 19]);
  // Twice as far to the left as up: it meets the left border first.
  assert.deepEqual(middleOf([-1400, -600]), [38, 119]);
  // From outside, as of a selection that is not in the view.
  assert.deepEqual(middleOf([-300, 300], [600, 400]).map(Math.round), [38, 338]);
});

test("markers in one direction lie beside each other, each whole and in the view, and one without room is not there", () => {
  const ends = Array.from({ length: 12 }, (_, i) => ({ at: [3000 + i, 400] as const, width: 80, height: 22 }));
  const boxes = markerBoxes(ends, [600, 400], SIZE);
  const there = boxes.filter((box) => box !== null);
  // Up to 160 px from where its way leaves the view.
  assert.deepEqual([there.length, boxes.at(-1)], [11, null]);
  for (const [i, box] of there.entries()) {
    assert.ok(box.left >= 8 && box.top >= 8 && box.left + box.width <= SIZE.width - 8 && box.top + box.height <= SIZE.height - 8);
    assert.ok(there.slice(0, i).every((other) => !overlap(box, other)));
  }
  assert.deepEqual(markerBoxes([{ at: [900, 10], width: 80, height: 22 }], [30, 10], { width: 90, height: 20 }), [null]);
  // A small view has room for some alone.
  const few = markerBoxes(ends, [100, 60], { width: 200, height: 120 }).filter((box) => box !== null);
  assert.ok(few.length > 0 && few.length < 12, `${few.length}`);
});
