// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import { test } from "node:test";
import { fade, fit, flight, kept, panned, quarterOfSize, scaleOf, toMap, toScreen, zoomed, type Camera } from "../../src/view/view.ts";

const SIZE = { width: 900, height: 600 };
const near = (a: number, b: number, by: number, what: string): void => assert.ok(Math.abs(a - b) <= by, `${what}: ${a}, not ${b}`);

test("the tile of a whole zoom is 256 pixels wide, and the centre is in the middle", () => {
  const camera = { x: 0.25, y: 0.75, zoom: 3 };
  assert.deepEqual(toScreen(camera, SIZE, 0.25, 0.75), [450, 300]);
  assert.deepEqual(toScreen(camera, SIZE, 0.25 + 1 / 8, 0.75), [450 + 256, 300]);
  assert.deepEqual(toMap(camera, SIZE, 450, 300 - 256), [0.25, 0.75 - 1 / 8]);
});

test("a radius has its pixels from the first quarter of a zoom that gives them", () => {
  assert.deepEqual([330 / 256, 330 / 512, 330 / 512 - 1e-9, 1].map((r) => quarterOfSize(r, 330)), [0, 4, 5, 2]);
  for (let r = 0.9; r > 1e-7; r *= 0.83) assert.equal(quarterOfSize(r, 330), Math.max(Math.ceil(4 * Math.log2(330 / 256 / r)), 0), `${r}`);
});

test("the first view has every disc whole, and touches the margin with one", () => {
  const discs = [{ x: 0.2, y: 0.5, r: 0.1 }, { x: 0.7, y: 0.4, r: 0.2 }];
  const camera = fit(discs, SIZE, 24);
  const edges = discs.flatMap(({ x, y, r }) => {
    const [cx, cy] = toScreen(camera, SIZE, x, y);
    const by = r * scaleOf(camera.zoom);
    return [cx - by, cy - by, SIZE.width - cx - by, SIZE.height - cy - by];
  });
  near(Math.min(...edges), 24, 1e-9, "the nearest edge");
});

test("a zoom leaves the point under the pointer where it is, and a pan moves all by the same", () => {
  const camera = { x: 0.3, y: 0.6, zoom: 5.2 };
  const before = toMap(camera, SIZE, 100, 500);
  const after = toMap(zoomed(camera, SIZE, 100, 500, 7.9, { least: 0, most: 9 }), SIZE, 100, 500);
  near(after[0], before[0], 1e-12, "x");
  near(after[1], before[1], 1e-12, "y");
  const [x, y] = toScreen(panned(camera, 30, -20), SIZE, ...before);
  near(x, 130, 1e-9, "x");
  near(y, 480, 1e-9, "y");
});

test("a zoom past the limit stops at it, with the point under the pointer still there", () => {
  const camera = { x: 0.3, y: 0.6, zoom: 5.2 };
  for (const [to, end] of [[12, 9], [-2, 1]] as const) {
    const after = zoomed(camera, SIZE, 100, 500, to, { least: 1, most: 9 });
    assert.equal(after.zoom, end);
    const [x, y] = toScreen(after, SIZE, ...toMap(camera, SIZE, 100, 500));
    near(x, 100, 1e-9, "x");
    near(y, 500, 1e-9, "y");
  }
});

test("a camera stays on the map and inside the zooms", () => {
  assert.deepEqual(kept({ x: -3, y: 2, zoom: 40 }, { least: 0, most: 9 }), { x: 0, y: 1, zoom: 9 });
  assert.deepEqual(kept({ x: 0.5, y: 0.5, zoom: -4 }, { least: -1, most: 9 }), { x: 0.5, y: 0.5, zoom: -1 });
});

const flights: [name: string, from: Camera, to: Camera][] = [
  ["across", { x: 0.1, y: 0.2, zoom: 6 }, { x: 0.8, y: 0.7, zoom: 6 }],
  ["in", { x: 0.5, y: 0.5, zoom: 0 }, { x: 0.52, y: 0.49, zoom: 14 }],
  ["out", { x: 0.52, y: 0.49, zoom: 14 }, { x: 0.5, y: 0.5, zoom: 0 }],
  ["straight in", { x: 0.5, y: 0.5, zoom: 1 }, { x: 0.5, y: 0.5, zoom: 9 }],
  ["nowhere", { x: 0.5, y: 0.5, zoom: 1 }, { x: 0.5, y: 0.5, zoom: 1 }],
  ["a hair", { x: 0.5, y: 0.5, zoom: 16 }, { x: 0.5 + 1e-7, y: 0.5, zoom: 16 }],
];
for (const [name, from, to] of flights) {
  test(`a flight ${name} starts and ends at its ends, and the picture moves at one speed`, () => {
    const { length, at } = flight(from, to, SIZE);
    assert.deepEqual(at(1), to);
    const [first, last] = [at(0), at(1 - 1e-9)];
    for (const [got, end] of [[first, from], [last, to]] as const) {
      near(got.zoom, end.zoom, 1e-6, "zoom");
      // In pixels of that end.
      near((got.x - end.x) * scaleOf(end.zoom), 0, 1e-2, "x");
      near((got.y - end.y) * scaleOf(end.zoom), 0, 1e-2, "y");
    }
    // The speed of van Wijk and Nuij: √(ρ² u′² + w′² / ρ²) / w, which is the length for each t.
    const rho = 1.3;
    for (let t = 0.05; t < 1; t += 0.1) {
      const [a, b] = [at(t - 1e-5), at(t + 1e-5)];
      const w = (c: Camera): number => SIZE.width / scaleOf(c.zoom);
      const across = Math.hypot(b.x - a.x, b.y - a.y);
      const speed = Math.hypot(rho * across, (w(b) - w(a)) / rho) / w(at(t)) / 2e-5;
      near(speed, length, 1e-3 * Math.max(length, 1), `speed at ${t}`);
    }
  });
}

test("what comes at zoom 4 is not there at 3.5, all there at 4, and grows between", () => {
  assert.deepEqual([3, 3.5, 3.75, 4, 9].map((zoom) => fade(zoom, 4)), [0, 0, 0.5, 1, 1]);
});
