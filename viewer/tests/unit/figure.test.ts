// SPDX-License-Identifier: Apache-2.0 OR MIT
// The sheet of a figure: its scale, and that each text of it has room, however long the numbers are.

import assert from "node:assert/strict";
import test from "node:test";
import { escaped } from "../../src/draw/figure.ts";
import { sheetOf, wrapped, type Item } from "../../src/draw/sheet.ts";
import { circlesOf, round } from "../../src/tools/figure.ts";
import { FIGURE, NODES } from "../../src/words.ts";

test("the scale has round numbers, and circles whose areas are as they are", () => {
  assert.deepEqual([0.99, 1, 1.9, 2, 4.99, 5, 9.9, 10, 1_999_999, 3e9].map(round), [0, 1, 1, 2, 2, 5, 5, 10, 1_000_000, 2_000_000_000]);
  for (let power = -9; power < 4; power += 0.01) {
    const areaOfOne = 10 ** power;
    const circles = circlesOf(areaOfOne);
    for (const { nodes, r } of circles) assert.ok(Math.abs(r * r / areaOfOne - nodes) < 1e-6 * nodes && r <= 22, `${areaOfOne}`);
    const [large, small] = circles;
    // Where one node is larger than the largest circle there is no scale.
    assert.equal(large === undefined, areaOfOne > 22 ** 2);
    if (large !== undefined) assert.ok(large.r > 13.9 || large.nodes === 1, `${areaOfOne}: ${large.r}`);
    if (small !== undefined) assert.ok(large!.nodes >= 4 * small.nodes && small.r > 6.2, `${areaOfOne}: ${small.r}`);
  }
});

test("a text is cut between its words, and a word that has no room inside it, with nothing lost", () => {
  const widthOf = (text: string): number => [...text].length;
  assert.deepEqual(wrapped("one two three", 7, widthOf), ["one two", "three"]);
  assert.deepEqual(wrapped("a 1234567890 b", 4, widthOf), ["a", "1234", "5678", "90 b"]);
  assert.deepEqual(wrapped("\u{1f600}\u{1f601}\u{1f602}", 1, widthOf), ["\u{1f600}", "\u{1f601}", "\u{1f602}"]);
  assert.deepEqual(wrapped("", 4, widthOf), [""]);
});

const style = { canvas: "#ffffff", ink: "#000000", soft: "#444444", name: "600 12px X", node: "12px X", figure: "12px Y" };
/** Where each text and each circle of a sheet is. */
function boxesOf(svg: string): { what: string; left: number; right: number; top: number; bottom: number }[] {
  const number = (tag: string, name: string): number => Number(new RegExp(` ${name}="([^"]*)"`).exec(tag)![1]);
  return [...svg.matchAll(/<(text|circle)( [^>]*?)\/?>([^<]*)/g)].map(([, kind, tag, text]) => {
    if (kind === "circle") {
      const [x, y, r] = [number(tag!, "cx"), number(tag!, "cy"), number(tag!, "r")];
      return { what: `a circle of ${r}`, left: x - r, right: x + r, top: y - r, bottom: y + r };
    }
    const [x, y, wide] = [number(tag!, "x"), number(tag!, "y"), number(tag!, "textLength")];
    return { what: text!, left: x - wide / 2, right: x + wide / 2, top: y - 10, bottom: y + 3 };
  });
}

test("on a sheet of any width nothing lies over another thing, with the longest names and numbers", () => {
  const long = NODES(18_446_744_073_709_551_615n);
  const scale: Item[] = [{ text: FIGURE.scale({ kind: "group", id: 1, name: "A group with a rather long name", isGiven: true, groups: 0, nodes: 5 }) }, { text: long, r: 22 }, { text: long, r: 11 }];
  const key: Item[] = [{ text: "Colour: followers, nodes of the whole map:" }, ...["--m1", "--m2", "--m3", null].map((hue) => ({ hue, text: `from 123,456,789,012 ${long} (100 %)` }))];
  for (const width of [120, 200, 333, 640, 1920]) {
    const { svg, height, width: whole } = sheetOf("", { width, height: 100 }, { title: "A".repeat(90), counts: long, rows: [key, scale], caption: `Distance is not a measurement · ${long} · ${long}` }, style, () => "#123456", (text) => 7 * [...text].length, "");
    const boxes = boxesOf(svg);
    assert.equal(boxes.filter(({ what }) => what.startsWith("a circle")).length, 6);
    for (const [i, a] of boxes.entries()) {
      assert.ok(a.left >= 15.9 && a.right <= whole - 15.9 && a.top >= 0 && a.bottom <= height, `${width} px: ${a.what} is on the sheet`);
      for (const b of boxes.slice(0, i)) assert.ok(a.left >= b.right || b.left >= a.right || a.top >= b.bottom || b.top >= a.bottom, `${width} px: ${a.what} lies over ${b.what}`);
    }
    // Nothing is left out.
    const text = boxes.map(({ what }) => what).join("").replace(/\s/g, "");
    assert.equal(text.split(long.replace(/\s/g, "")).length - 1, 9, `${width} px`);
  }
});

test("a figure has names as text, and a file has a name that every system takes", () => {
  assert.equal(escaped('<a b="1">&\u0000' + String.fromCharCode(0xd800) + "\u{1f600}"), "&lt;a b=&quot;1&quot;&gt;&amp;\ufffd\ufffd\u{1f600}");
  assert.equal(FIGURE.file("com-livejournal", "svg"), "com-livejournal-map.svg");
  assert.equal(FIGURE.file("../../a b:c/\u202e\u0000", "png"), "a-b-c-map.png");
  assert.equal(FIGURE.file("Čeština 図", "png"), "Čeština-図-map.png");
  assert.equal(FIGURE.file("???", "png"), "everygraph-map.png");
});
