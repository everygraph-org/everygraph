// SPDX-License-Identifier: Apache-2.0 OR MIT
// How wide the lines of a label are drawn, on a canvas whose characters all have one width.

import assert from "node:assert/strict";
import { test } from "node:test";
import { forgetWidths, Labels, type LabelStyle } from "../../src/draw/labels.ts";
import type { Label } from "../../src/scene/scene.ts";

/** What the label of a region says, the most that each line of it may take, and the width of its place. */
function drawn(forms: Label["forms"], advance: number, r = 0.2): { says: readonly string[]; edge: number[]; ink: number[]; width: number } {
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
    kind: "region", id: 1, x: 0.5, y: 0.5, r, forms, on: 0, hatched: 0, atEdge: 99, off: 99,
  } as unknown as Label;
  const at = { camera: { x: 0.5, y: 0.5, zoom: 1 }, size: { width: 900, height: 700 }, ratio: 1 };
  const [place] = new Labels(on as unknown as CanvasRenderingContext2D).draw([label], style, 0, 0, at, null);
  return { says: place!.says, edge, ink, width: place!.width };
}

test("each line of a label is drawn as wide as it is, and no wider than the builder counted", () => {
  globalThis.Path2D ??= class { roundRect(): void {} } as unknown as typeof Path2D;
  // The widths of tests/shared/widths.json.
  const counted = [785 / 16, 1037 / 16];
  const forms = [{ name: "WWWW", count: "1,234,567" }];
  const says = ["WWWW", "1,234,567"];
  assert.deepEqual(drawn(forms, 20), { says, edge: counted, ink: counted, width: counted[1] });
  assert.deepEqual(drawn(forms, 5), { says, edge: [20, 45], ink: [20, 45], width: 45 });
});

test("of what a label can say it says the first that fits in its circle, and the last one where none does", () => {
  const forms = [{ name: "2,731 small groups", count: "17,625" }, { name: "2,731 groups", count: "17,625" }, { name: null, count: "17,625" }];
  // At zoom 1 a circle has 512 times its radius: 77, 46 and 5 px, for lines of 90, 60 and 30.
  assert.deepEqual([0.15, 0.09, 0.01].map((r) => drawn(forms, 5, r).says), [["2,731 small groups", "17,625"], ["2,731 groups", "17,625"], ["17,625"]]);
});
