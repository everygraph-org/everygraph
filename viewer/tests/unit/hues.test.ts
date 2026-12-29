// SPDX-License-Identifier: Apache-2.0 OR MIT
// The hues of the regions, which the builder of a map chooses in whole numbers
// (docs/spec/egmap.md § 3.2): the reference that the design system keeps gives the same ones on
// five real maps, and the margins between them are those of the colours that the viewer draws. A
// test in Rust (crates/everygraph-map/src/egmap/hues.rs) holds the builder to the same file.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const read = (path: string): string => readFileSync(new URL(`../../../${path}`, import.meta.url), "utf8");

type Theme = "light" | "dark";
interface Family {
  readonly VISION: readonly string[];
  readonly dE: (a: string, b: string, vision: string) => number;
  readonly contrast: (a: string, b: string) => number;
  readonly colour: (region: { depth: number }, top: string, canvas: string) => string;
  readonly touching: (discs: readonly { x: number; y: number; r: number }[]) => number[][];
  readonly assign: (
    tops: readonly { n: number; neutral: boolean }[], adj: number[][],
    colours: Record<Theme, readonly string[]> & { readonly neutral: Record<Theme, string> }) => number[];
}
const page = {} as { RegionFamily: Family };
runInNewContext(read("design/system/pages/assets/region-family.js"), { window: page });
const { VISION, dE, contrast, colour, touching, assign } = page.RegionFamily;

const tokens = read("design/system/tokens.css");
/** The colours of a map, --d1 to --d10, of the light theme and then of the dark one. */
const said = Array.from(tokens.matchAll(/--d(\d+): (#[0-9a-f]{6})/g), ([, i, colour]) => [Number(i), colour!] as const);
const [light, dark] = [said.slice(0, 10), said.slice(10)].map((all) => all.map(([, colour]) => colour)) as [string[], string[]];

const shared = JSON.parse(read("viewer/tests/shared/hues.json")) as {
  readonly margins: readonly (readonly number[])[];
  readonly maps: readonly { readonly name: string; readonly tops: readonly [x: number, y: number, r: number, nodes: number, neutral: boolean][]; readonly hues: readonly number[] }[];
};

test("the margins of the hues are those of the colours, for the reader and the theme that part them worst", () => {
  assert.deepEqual(said.map(([i]) => i), [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
  const margin = (a: string, b: string): number => Math.min(...VISION.map((vision) => dE(a, b, vision) / (vision === "normal" ? 15 : 8)));
  assert.deepEqual(light.map((_, i) => light.slice(0, i).map((_, j) =>
    Math.round(10_000 * Math.min(margin(light[i]!, light[j]!), margin(dark[i]!, dark[j]!))))), shared.margins);
});

test("a region at any depth has 3 to 1 on the canvas", () => {
  const canvases = Array.from(tokens.matchAll(/--map-bg: (#[0-9a-f]{6})/g), ([, colour]) => colour!);
  assert.equal(canvases.length, 2);
  for (const [i, canvas] of canvases.entries()) {
    const all = (i === 0 ? light : dark).flatMap((top) => [1, 2, 3, 4, 5, 6, 40].map((depth) => contrast(colour({ depth }, top, canvas), canvas)));
    assert.ok(Math.min(...all) >= 3, `${canvas}: ${Math.min(...all)}`);
  }
});

for (const { name, tops, hues } of shared.maps) {
  test(`the hues of ${name} are those of the reference, and no two regions that touch have one`, () => {
    const adj = touching(tops.map(([x, y, r]) => ({ x, y, r })));
    const colours = { light: light.slice(0, 9), dark: dark.slice(0, 9), neutral: { light: light[9]!, dark: dark[9]! } };
    assert.deepEqual(Array.from(assign(tops.map(([, , , n, neutral]) => ({ n, neutral })), adj, colours)), hues);
    const pairs = adj.flatMap((near, i) => near.filter((j) => j > i).map((j) => [i, j] as const));
    assert.ok(pairs.length > 50, `${pairs.length} pairs`);
    assert.deepEqual(pairs.filter(([i, j]) => hues[i] === hues[j] && hues[i] !== 9), []);
  });
}
