// SPDX-License-Identifier: Apache-2.0 OR MIT
// How wide the lines of a label are drawn, on a canvas whose characters all have one width.

import assert from "node:assert/strict";
import { test } from "node:test";
import { forgetWidths, Labels, type LabelStyle } from "../../src/draw/labels.ts";
import type { Label } from "../../src/scene/scene.ts";

const STYLE: LabelStyle = { canvas: "#000", ink: "#fff", soft: "#ccc", name: "a", node: "b", figure: "c" };
const labelOf = (forms: Label["forms"], r: number, x = 0.5): Label =>
  ({ kind: "region", id: x, x, y: 0.5, r, forms, on: 0, hatched: 0, atEdge: 99, off: 99 }) as unknown as Label;

/** What the labels say, the most that each line of them may take, and the width of their places. */
function drawnAll(labels: readonly Label[], advance: number): { says: (readonly string[])[]; edge: number[]; ink: number[]; widths: number[] } {
  forgetWidths();
  globalThis.Path2D ??= class { roundRect(): void {} } as unknown as typeof Path2D;
  const [edge, ink]: [number[], number[]] = [[], []];
  const on = {
    canvas: {}, setTransform() {}, clearRect() {},
    measureText: (text: string) => ({ width: advance * [...text].length }),
    strokeText: (_text: string, _x: number, _y: number, most: number) => edge.push(most),
    fillText: (_text: string, _x: number, _y: number, most: number) => ink.push(most),
  };
  const at = { camera: { x: 0.5, y: 0.5, zoom: 1 }, size: { width: 900, height: 700 }, ratio: 1 };
  const places = new Labels(on as unknown as CanvasRenderingContext2D).draw(labels, STYLE, 0, 0, at, null);
  return { says: places.map(({ says }) => says), edge, ink, widths: places.map(({ width }) => width) };
}
function drawn(forms: Label["forms"], advance: number, r = 0.2): { says: readonly string[]; edge: number[]; ink: number[]; width: number } {
  const { says, edge, ink, widths } = drawnAll([labelOf(forms, r)], advance);
  return { says: says[0]!, edge, ink, width: widths[0]! };
}

test("each line of a label is drawn as wide as it is, and no wider than the builder counted", () => {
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

test("a label says more only where that takes no place of another one, before or after it", () => {
  const forms = [{ name: null, count: "54,831 nodes" }, { name: null, count: "54,831" }];
  // Lines of 60 and 30 px. At 40 px from each other two short ones have room, a long one beside a short one has none.
  const says = (...at: number[]): string[] => drawnAll(at.map((px) => labelOf(forms, 0.1, 0.5 + px / 512)), 5).says.flat();
  assert.deepEqual(says(0, 40, 140), ["54,831", "54,831", "54,831 nodes"]);
  // At 50 px the first has room for the long one, and then the second has not.
  assert.deepEqual(says(0, 50), ["54,831 nodes", "54,831"]);
});
