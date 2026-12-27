// SPDX-License-Identifier: Apache-2.0 OR MIT
// How wide the lines of a label are drawn, on a canvas whose characters all have one width.

import assert from "node:assert/strict";
import { test } from "node:test";
import { forgetWidths, Labels, type LabelStyle } from "../../src/draw/labels.ts";
import type { Label } from "../../src/scene/scene.ts";

/** The most that each line of a region's label may take, and the width of its place. */
function drawn(texts: string[], count: string, advance: number): { edge: number[]; ink: number[]; width: number } {
  forgetWidths();
  const [edge, ink]: [number[], number[]] = [[], []];
  const on = {
    canvas: {}, setTransform() {}, clearRect() {},
    measureText: (text: string) => ({ width: advance * [...text].length }),
    strokeText: (_text: string, _x: number, _y: number, most: number) => edge.push(most),
    fillText: (_text: string, _x: number, _y: number, most: number) => ink.push(most),
  };
  const style: LabelStyle = { canvas: "#000", ink: "#fff", soft: "#ccc", name: "a", node: "b", figure: "c" };
  const label = {
    kind: "region", id: 1, x: 0.5, y: 0.5, r: 0.2, lines: texts.map((text) => ({ text, on: 0 })), count, hatched: 0, atEdge: 99, off: 99,
  } as unknown as Label;
  const at = { camera: { x: 0.5, y: 0.5, zoom: 1 }, size: { width: 900, height: 700 }, ratio: 1 };
  const [place] = new Labels(on as unknown as CanvasRenderingContext2D).draw([label], style, 0, 0, at, null);
  return { edge, ink, width: place!.width };
}

test("each line of a label is drawn as wide as it is, and no wider than the builder counted", () => {
  globalThis.Path2D ??= class { roundRect(): void {} } as unknown as typeof Path2D;
  // The widths of tests/shared/widths.json.
  const counted = [466 / 16, 785 / 16, 1037 / 16];
  assert.deepEqual(drawn(["東京1", "WWWW"], "1,234,567", 20), { edge: counted, ink: counted, width: counted[2] });
  assert.deepEqual(drawn(["東京1", "WWWW"], "1,234,567", 5), { edge: [15, 20, 45], ink: [15, 20, 45], width: 45 });
});
