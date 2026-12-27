// SPDX-License-Identifier: Apache-2.0 OR MIT
// The width of a line, on a canvas that says what each character takes.

import assert from "node:assert/strict";
import test from "node:test";
import { forgetWidths, Labels, type LabelStyle } from "../../src/draw/labels.ts";
import type { Label } from "../../src/scene/scene.ts";

/** What the shipped font has, at 12 px; the system draws the others, and these at 8 px. */
const OWN: Record<string, number> = { a: 7, "é": 7, "—": 13 };
const SYSTEM: Record<string, number> = { "😀": 15, "ก": 7 };
const advance = (font: string, char: string): number =>
  (font.includes('"Own"') ? OWN[char] : undefined) ?? SYSTEM[char] ?? 8;

/** The most that a line of this text may take, as it was drawn. */
function drawnWidth(text: string): number {
  forgetWidths();
  const drawn: number[] = [];
  const on = {
    canvas: {}, font: "", setTransform() {}, clearRect() {}, fill() {}, strokeText() {},
    measureText(text: string) {
      return { width: [...text].reduce((sum, char) => sum + advance(this.font, char), 0) };
    },
    fillText: (_text: string, _x: number, _y: number, most: number) => drawn.push(most),
  };
  const style: LabelStyle = {
    canvas: "#000", ink: "#fff", soft: "#ccc",
    name: '600 12px "Own", system-ui, sans-serif', node: '400 12px "Own", system-ui, sans-serif', figure: '12px "Own", monospace',
  };
  const label = {
    kind: "node", id: 1, x: 0.5, y: 0.5, r: 0.01, lines: [{ text, on: 0 }], count: null, hatched: 0, atEdge: 0, off: 99,
  } as unknown as Label;
  const at = { camera: { x: 0.5, y: 0.5, zoom: 1 }, size: { width: 900, height: 700 }, ratio: 1 };
  const [place] = new Labels(on as unknown as CanvasRenderingContext2D).draw([label], style, 0, 0, at, null);
  assert.equal(drawn.length, 1);
  assert.equal(place!.width, drawn[0]);
  return drawn[0]!;
}

test("a character that the font does not have takes 1 em at most, and every other what it needs", () => {
  globalThis.Path2D ??= class { roundRect(): void {} } as unknown as typeof Path2D;
  assert.equal(drawnWidth("aaa"), 21);
  assert.equal(drawnWidth("😀".repeat(20)), 20 * 12);
  assert.equal(drawnWidth("aé😀"), 7 + 7 + 12);
  assert.equal(drawnWidth("กก"), 14);
  // Of the font itself, and wider than 1 em: the writer counted what it takes.
  assert.equal(drawnWidth("——"), 26);
});
