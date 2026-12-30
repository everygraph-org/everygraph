// SPDX-License-Identifier: Apache-2.0 OR MIT
// How wide the lines of a label are drawn, on a canvas whose characters all have one width.

import assert from "node:assert/strict";
import { test } from "node:test";
import { forgetWidths, Labels, type LabelPlace, type LabelStyle } from "../../src/draw/labels.ts";
import type { Label, Look } from "../../src/scene/scene.ts";

const STYLE: LabelStyle = { canvas: "#000", ink: "#fff", soft: "#ccc", name: "a", node: "b", figure: "c" };
const labelOf = (look: Partial<Look>, r = 0.2): Label =>
  ({ kind: "region", id: 1, x: 0.5, y: 0.5, r, looks: [{ from: 0, stand: "middle", name: "WWWW", count: null, ...look }], off: 99, hasName: true });

/** Each text of a label, with the most that it may take and where its middle is, and the place of the whole. */
function drawn(look: Partial<Look>, advance: number): { edge: number[]; ink: number[]; at: number[][]; place: number[] } {
  forgetWidths();
  globalThis.Path2D ??= class { roundRect(): void {} } as unknown as typeof Path2D;
  const [edge, ink, at]: [number[], number[], number[][]] = [[], [], []];
  const on = {
    canvas: {}, setTransform() {}, clearRect() {}, fill() {},
    measureText: (text: string) => ({ width: advance * [...text].length }),
    strokeText: (_text: string, _x: number, _y: number, most: number) => edge.push(most),
    fillText: (_text: string, x: number, y: number, most: number) => {
      ink.push(most);
      at.push([x, y]);
    },
  };
  const view = { camera: { x: 0.5, y: 0.5, zoom: 1 }, size: { width: 900, height: 700 }, ratio: 1 };
  const [{ left, top, width, height }] = new Labels(on as unknown as CanvasRenderingContext2D).draw([labelOf(look)], STYLE, 0, 0, view, null) as [LabelPlace];
  return { edge, ink, at, place: [left, top, width, height] };
}

test("each line of a label is drawn as wide as it is, and no wider than the builder counted", () => {
  // The widths of tests/shared/widths.json.
  const counted = [785 / 16, 1037 / 16];
  const wide = drawn({ count: "1,234,567" }, 20);
  assert.deepEqual([wide.edge, wide.ink, wide.place[2]], [counted, counted, counted[1]]);
  const narrow = drawn({ count: "1,234,567" }, 5);
  assert.deepEqual([narrow.edge, narrow.ink, narrow.place[2]], [[20, 45], [20, 45], 45]);
});

test("a count is below the name inside a region, and beside it on the outline", () => {
  // At zoom 1 the circle has 512 times its radius, 102.4 px, around (450, 350).
  assert.deepEqual(drawn({ count: "54,831" }, 5), { edge: [20, 30], ink: [20, 30], at: [[450, 361 - 14], [450, 361]], place: [435, 336, 30, 28] });
  const { at, place } = drawn({ stand: "outline", count: "54,831" }, 5);
  // A name of 20 px, 8 px, and a count of 30 px, in the middle of the highest point.
  assert.deepEqual(place, [421, 350 - 102.4 - 7, 58, 14]);
  assert.deepEqual(at.map(([x]) => x), [431, 464]);
  assert.equal(at[0]![1], at[1]![1]);
  assert.deepEqual(drawn({ stand: "top", count: "54,831" }, 5).place, [435, 350 - 102.4 + 6, 30, 28]);
});
