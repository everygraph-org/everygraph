// SPDX-License-Identifier: Apache-2.0 OR MIT
// The colour of each part of the map on the screen, against the file and the tokens of the design.

import { expect, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { touch } from "../../src/links/hues.ts";
import { scaleOf, toScreen, type Camera, type Size } from "../../src/view/view.ts";
import { withMadeTiles, type MadeNode, type MadeRegion, type MadeTile } from "../made.ts";
import { answerRange, mapBytes, type Server } from "../server.ts";
import { colours, drawn, moved, seenColours, strips } from "./map.ts";
import { test } from "./page.ts";
import { serves } from "./tree.ts";

type Rgb = readonly number[];
const TOKENS = readFileSync(new URL("../../../design/system/tokens.css", import.meta.url), "utf8");
/** The value of a token: the light theme has the first one of the file, and the dark one the second. */
const token = (name: string, theme: "light" | "dark"): Rgb => {
  const [light, dark] = [...TOKENS.matchAll(new RegExp(`${name}: (#[0-9a-f]{6})`, "g"))].map(([, hex]) => hex!);
  return Buffer.from((theme === "light" ? light! : dark!).slice(1), "hex").toJSON().data;
};
/** The hue of each colour of a file: nine, and the neutral one. */
const HUES = Array.from({ length: 10 }, (_, i) => `--d${i + 1}`);
/** The part `a` of a colour over another. */
const over = (colour: Rgb, ground: Rgb, a: number): Rgb => colour.map((c, i) => ground[i]! + a * (c - ground[i]!));
const away = (a: Rgb, b: Rgb): number => Math.max(...a.map((c, i) => Math.abs(c - b[i]!)));

const region = (id: number, x: number, y: number, r: number, more: Partial<MadeRegion> = {}): MadeRegion =>
  ({ id, x, y, r, nodes: 5, kind: 0, depth: 1, ...more });
const node = (id: number, region: number, x: number, y: number, more: Partial<MadeNode> = {}): MadeNode =>
  ({ id, region, x, y, r: 0.02, degree: 1, ...more });

/** In two corners, so that the whole map is the square, and a view may be at each zoom from 1.3 on. */
const CORNERS = [region(24, 0.02, 0.02, 0.002), region(25, 0.98, 0.98, 0.002)];

/** Draws a map that has these tiles alone, the first of zoom 0, and gives where its points are on the screen at a camera. */
async function made(
  viewer: Page, server: Server, theme: "light" | "dark", at: Camera, top: MadeTile, ...tiles: MadeTile[]
): Promise<(x: number, y: number) => [number, number]> {
  const map = withMadeTiles(mapBytes("full.egmap"), Math.max(0, ...tiles.map(({ at }) => at?.[0] ?? 0)),
    { ...top, regions: [...top.regions ?? [], ...CORNERS] }, ...tiles);
  server.answer = (request, response) => answerRange(request, response, map);
  await drawn(viewer, server, "full", { theme });
  const size: Size = { width: 900, height: 700 - await strips(viewer) };
  const camera = await moved(viewer, at);
  return (x, y) => toScreen(camera, size, x, y);
}

/** Of regions in each other. Past the fifth the colour stays: there it has 3 to 1 on the canvas. */
const DEPTHS = [1, 2, 4, 9] as const;
for (const theme of ["dark", "light"] as const) {
  test(`${theme}: a region and a node have the hue of the file, and a deeper one is nearer to the dark canvas`, async ({ viewer, server }) => {
    const canvas = token("--map-bg", theme);
    const places = HUES.map((_, i) => [0.1 + 0.2 * (i % 5), 0.25 + 0.5 * Math.floor(i / 5)] as const);
    // Each region has a node of another colour than its own, which no writer gives it.
    const regions = places.map(([x, y], i) => region(i + 1, x, y, 0.08, { colour: i }));
    const nodes = places.map(([x, y], i) => node(i, i + 1, x, y, { colour: 9 - i }));
    // And four regions, each in the one before it, with a node in the last. Their centre is that
    // of the view, so with these radii each has its outline in the middle of a pixel.
    const k = scaleOf(1.3);
    const nest = [43.5, 34.5, 25.5, 16.5].map((r, i) => region(11 + i, 0.5, 0.5, r / k, { depth: DEPTHS[i]!, parent: i === 0 ? 0 : 10 + i }));
    const at = await made(viewer, server, theme, { x: 0.5, y: 0.5, zoom: 1.3 },
      { regions: [...regions, ...nest], nodes: [...nodes, node(10, 14, 0.5, 0.5, { r: 0.01 })] });
    const seen = await colours(viewer, places.flatMap(([x, y]) => {
      const [px, py] = at(x, y);
      return [[px, py], [px - 0.08 * k, py]] as [number, number][];
    }));
    for (const [i, name] of HUES.entries()) {
      expect(away(seen[2 * i + 1]!, token(name, theme)), `the outline of a region of colour ${i}`).toBeLessThan(3);
      expect(away(seen[2 * i]!, token(HUES[9 - i]!, theme)), `a node of colour ${9 - i}`).toBeLessThan(3);
    }
    const [x, y] = at(0.5, 0.5);
    const deep = await colours(viewer, [...nest.map(({ r }): [number, number] => [x - r * k, y]), [x, y]]);
    const step = theme === "dark" ? 0.07 : 0;
    for (const [i, depth] of [...DEPTHS, DEPTHS[3]].entries()) {
      const want = over(canvas, token("--d1", theme), Math.min(step * (depth - 1), 0.26));
      expect(away(deep[i]!, want), `depth ${depth}: ${deep[i]} for ${want}`).toBeLessThan(3);
    }
  });
}

test("a closed region has a tint of 12 %, one whose contents show 5 %, and there it is on the way between", async ({ viewer, server }) => {
  const [canvas, hue] = [token("--map-bg", "dark"), token("--d1", "dark")];
  // The node of the third shows from zoom 3 on, in a tile of that zoom.
  const regions = [region(1, 0.3, 0.3, 0.05), region(2, 0.45, 0.3, 0.05), region(3, 0.3, 0.45, 0.05)];
  const [near, late] = [node(1, 2, 0.45, 0.3, { r: 0.005 }), node(2, 3, 0.3, 0.45, { r: 0.005, zmin: 3 })];
  const at = await made(viewer, server, "dark", { x: 0.37, y: 0.37, zoom: 2 }, { regions, nodes: [near] },
    { at: [3, 2, 3], regions: [regions[2]!], nodes: [late] });
  const tints = async (at: (x: number, y: number) => [number, number]): Promise<number[]> =>
    (await colours(viewer, regions.map(({ x, y }) => at(x, y + 0.03)))).map((colour) =>
      colour.reduce((sum, c, i) => sum + (c - canvas[i]!) / (hue[i]! - canvas[i]!), 0) / 3);
  const is = async (which: number[], want: number[], at: (x: number, y: number) => [number, number]): Promise<void> => {
    const seen = await tints(at);
    for (const [i, one] of which.entries()) expect(Math.abs(seen[one]! - want[i]!), `region ${one + 1}: ${seen[one]}`).toBeLessThan(0.012);
  };
  await is([0, 1, 2], [0.12, 0.05, 0.12], at);
  const size: Size = { width: 900, height: 700 - await strips(viewer) };
  for (const [zoom, want] of [[2.75, 0.085], [3, 0.05]] as const) {
    const camera = await moved(viewer, { x: 0.37, y: 0.37, zoom });
    await is([2], [want], (x, y) => toScreen(camera, size, x, y));
  }
});

/** How many pixels an outline has of its colour, across it on the left of a disc, from outside. */
async function widthOf(viewer: Page, [x, y]: readonly [number, number], r: number, hue: Rgb): Promise<number> {
  const edge = Math.floor(x - r);
  const row = await colours(viewer, Array.from({ length: 11 }, (_, i): [number, number] => [edge - 5 + i, y]));
  return row.reduce((sum, colour, i) => {
    const ground = i <= 5 ? row[0]! : row.at(-1)!;
    return sum + colour.reduce((part, c, k) => part + (c - ground[k]!) / (hue[k]! - ground[k]!), 0) / 3;
  }, 0);
}

test("an outline has 2 px at the top, 1.5 px below, and 1 px around nodes, on an aggregate and on a small one", async ({ viewer, server }) => {
  const canvas = token("--map-bg", "dark");
  const below = { depth: 2, parent: 2 };
  const regions = [
    region(1, 0.25, 0.5, 0.1), region(2, 0.6, 0.5, 0.2), region(3, 0.5, 0.5, 0.07, below), region(4, 0.7, 0.5, 0.07, below),
    region(5, 0.9, 0.5, 0.04, { kind: 2 }), region(6, 0.25, 0.75, 7 / scaleOf(2)),
  ];
  // The aggregate is open, so that no stripe is beside its outline.
  const nodes = [node(1, 4, 0.7, 0.5), node(2, 5, 0.9, 0.5)];
  const at = await made(viewer, server, "dark", { x: 0.55, y: 0.5, zoom: 2 }, { regions, nodes });
  for (const [id, want] of [[1, 2], [2, 2], [3, 1.5], [4, 1], [5, 1], [6, 1]] as const) {
    const { x, y, r, depth } = regions[id - 1]!;
    const width = await widthOf(viewer, at(x, y), r * scaleOf(2), over(canvas, token("--d1", "dark"), 0.07 * (depth - 1)));
    expect(Math.abs(width - want), `region ${id}: ${width} px`).toBeLessThan(0.2);
  }
});

test("a region and a node come in over the half zoom before their first one", async ({ viewer, server }) => {
  const canvas = token("--map-bg", "dark");
  const [first, late] = [region(1, 0.5, 0.5, 0.45), region(2, 0.6, 0.6, 0.03, { colour: 1, zmin: 3, parent: 1, depth: 2 })];
  const dot = node(1, 1, 0.7, 0.6, { colour: 2, zmin: 3 });
  await made(viewer, server, "dark", { x: 0.6, y: 0.6, zoom: 2 }, { regions: [first] },
    { at: [3, 4, 4], cover: 1, regions: [first, late] }, { at: [3, 5, 4], cover: 1, regions: [first, late], nodes: [dot] });
  const size: Size = { width: 900, height: 700 - await strips(viewer) };
  for (const [zoom, part] of [[2.5, 0], [2.75, 0.5], [3, 1]] as const) {
    const camera = await moved(viewer, { x: 0.62, y: 0.6, zoom });
    const [seen, ground] = await colours(viewer, [toScreen(camera, size, dot.x, dot.y), toScreen(camera, size, 0.66, 0.6)]);
    expect(away(seen!, over(token("--d3", "dark"), ground!, part)), `the node at ${zoom}`).toBeLessThan(3);
    const hue = over(canvas, token("--d2", "dark"), 0.07);
    const width = await widthOf(viewer, toScreen(camera, size, late.x, late.y), late.r * scaleOf(zoom), hue);
    expect(Math.abs(width - 1.5 * part), `the outline at ${zoom}: ${width} px`).toBeLessThan(0.2);
  }
});

/** The relative luminance of WCAG 2.2, and the contrast of two colours. */
const luminance = (colour: Rgb): number => colour.map((c) => c / 255)
  .map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4)).reduce((sum, c, i) => sum + c * [0.2126, 0.7152, 0.0722][i]!, 0);
const contrast = (a: Rgb, b: Rgb): number => {
  const [low, high] = [luminance(a), luminance(b)].sort((a, b) => a - b) as [number, number];
  return (high + 0.05) / (low + 0.05);
};

for (const theme of ["dark", "light"] as const) {
  test(`${theme}: a name and a count have a contrast of 4.5 to 1 on all that is behind them, over every hue`, async ({ viewer, server }) => {
    // Without its ink a label leaves all that is behind it, with its box and the edge of its letters.
    await viewer.evaluate(() => { CanvasRenderingContext2D.prototype.fillText = () => {}; });
    const places = HUES.map((_, i) => [0.1 + 0.2 * (i % 5), 0.25 + 0.5 * Math.floor(i / 5)] as const);
    const [ink, soft] = [token("--map-ink", theme), token("--ink-2", theme)];
    for (const [stand, look] of [["middle", {}], ["outline", { zEdge: 0 }], ["hatched", { kind: 2, merged: 12 }], ["below", null]] as const) {
      const name = stand === "hatched" ? "" : "WWWWWW";
      const outer = places.map(([x, y], i) => region(i + 1, x, y, 0.09, { colour: i, ...(look && { ...look, name, zOn: 0 }) }));
      // The outline of a region of another hue crosses the name.
      const inner = places.map(([x, y], i) => region(11 + i, x, stand === "outline" ? y - 0.09 : y, 0.028, { colour: (i + 3) % 10, parent: i + 1, depth: 2 }));
      const nodes = places.map(([x, y], i) => node(i, i + 1, x, y, { colour: i, name: "WWWWWW", zOn: 0 }));
      await made(viewer, server, theme, { x: 0.5, y: 0.5, zoom: 1.3 },
        look === null ? { regions: outer, nodes } : { regions: stand === "hatched" ? outer : [...outer, ...inner] });
      const labels = await viewer.evaluate(() => window.map.shown.labels.map(({ stand, left, top, width, height }) => ({ stand, left, top, width, height })));
      expect(labels.map((label) => label.stand)).toEqual(places.map(() => (stand === "hatched" ? "middle" : stand)));
      const points = labels.flatMap(({ left, top, width, height }) => Array.from({ length: Math.floor(width) * Math.floor(height) }, (_, i): [number, number] =>
        [left + i % Math.floor(width) + 0.5, top + Math.floor(i / Math.floor(width)) + 0.5]));
      const seen = await seenColours(viewer, points);
      // A name of a region has the ink, and a count and the name of a node the softer one.
      expect(Math.min(...seen.flatMap((behind) => [contrast(ink, behind), contrast(soft, behind)])), stand).toBeGreaterThanOrEqual(4.5);
      // Firefox rounds the edge of the letters over the box by a level or two.
      if (stand === "outline") expect(Math.max(...seen.map((behind) => away(behind, token("--map-bg", theme)))), "the outline opens for its name").toBeLessThan(3);
      else expect(new Set(seen.map(String)).size, "each hue is behind one").toBeGreaterThan(9);
    }
  });
}

test("a name on a box is over the disc of its node; the pointer reaches the nodes under it, and sees them", async ({ viewer, server }) => {
  const canvas = token("--map-bg", "dark");
  const k = scaleOf(2);
  // The second node is under the end of the name of the first, 25 pixels from it.
  const [main, under] = [node(1, 1, 0.5, 0.5, { name: "WWWWWW", zOn: 0, zBelow: 12 }), node(2, 1, 0.5 + 25 / k, 0.5, { r: 6 / k, colour: 1, name: "b" })];
  const at = await made(viewer, server, "dark", { x: 0.5, y: 0.5, zoom: 2 }, { regions: [region(1, 0.5, 0.5, 0.3)], nodes: [main, under] });
  const [x, y] = at(main.x, main.y);
  const { left, top, width, height } = await viewer.evaluate(() => window.map.shown.labels[0]!);
  expect([left + width / 2, top + height / 2, height]).toEqual([expect.closeTo(x, 2), expect.closeTo(y, 2), 14]);
  expect(width / 2, "the name goes past the second node").toBeGreaterThan(31);
  // A corner of the box lies over the disc of the node itself.
  const corner = [x, top + 0.5] as const;
  const other = at(under.x, under.y);
  const [box, covered] = await seenColours(viewer, [corner, [other[0], top + 0.5]]);
  expect(away(box!, canvas)).toBeLessThan(3);
  expect(away(covered!, canvas)).toBeLessThan(3);
  const found = (x: number, y: number): Promise<unknown> => viewer.evaluate((point) => window.map.at(...point), [x, y] as const);
  expect(await found(...other)).toEqual({ kind: "node", id: 2 });
  expect(await found(left + 1, y), "the box, away from the discs").toEqual({ kind: "node", id: 1 });
  await viewer.evaluate(() => window.map.set({ pointer: { kind: "node", id: 2 } }, "move"));
  const [seen, still] = await seenColours(viewer, [other, corner]);
  expect(away(seen!, token("--d2", "dark"))).toBeLessThan(3);
  expect(away(still!, canvas), "the rest of the box stays").toBeLessThan(3);
  // Its own node opens no hole in its name.
  await viewer.evaluate(() => window.map.set({ pointer: { kind: "node", id: 1 } }, "move"));
  expect(away((await seenColours(viewer, [corner]))[0]!, canvas)).toBeLessThan(3);
});

test("a name goes from the box over its disc while it comes below it, at the quarter that the tile says", async ({ viewer, server }) => {
  const at = { x: 0.6, y: 0.6, zoom: 2.4 };
  const map = withMadeTiles(mapBytes("full.egmap"), 0, {
    regions: [region(1, 0.6, 0.6, 0.3), ...CORNERS], nodes: [node(1, 1, at.x, at.y, { name: "a", zOn: 4, zBelow: 10 })],
  });
  server.answer = (request, response) => answerRange(request, response, map);
  await viewer.clock.install();
  await drawn(viewer, server, "full", { motion: true });
  /** The top of each place of the name, from the middle of its disc, and how much of it is there. */
  const places = (): Promise<[number, number][]> => viewer.evaluate(() => {
    const { size, shown: { labels } } = window.map;
    return labels.filter(({ label }) => label.kind === "node").map(({ top, part }) => [top - size.height / 2, part]);
  });
  await moved(viewer, at);
  await viewer.clock.runFor(1000);
  expect(await places()).toEqual([[expect.closeTo(-7, 1), 1]]);
  await viewer.clock.pauseAt(Date.now() + 60_000);
  await viewer.evaluate((at) => window.map.set({ camera: { ...at, zoom: 2.5 } }, "move"), at);
  await viewer.clock.runFor(100);
  const [goes, comes] = await places();
  expect([goes![0], comes![0]]).toEqual([expect.closeTo(-7, 1), expect.closeTo(14, 1)]);
  expect(goes![1] + comes![1]).toBeCloseTo(1, 5);
  await viewer.clock.runFor(1000);
  expect(await places()).toEqual([[expect.closeTo(14, 1), 1]]);
});

/** What design/system/ measures its own palette with. */
const { contrast: contrastOf, deltaE } = await import("../../../design/system/tools/color.mjs" as string) as {
  contrast: (a: string, b: string) => number; deltaE: (a: string, b: string, vision?: string | null) => number;
};
const hexOf = (colour: Rgb): string => `#${Buffer.from(colour).toString("hex")}`;
const { maps: REAL } = JSON.parse(readFileSync(new URL("../shared/hues.json", import.meta.url), "utf8")) as { maps: { name: string; tops: [x: number, y: number, r: number, nodes: number, isNeutral: boolean][]; hues: number[] }[] };

for (const theme of ["dark", "light"] as const) for (const name of ["com-livejournal", "com-orkut"]) {
  test(`${theme}: the groups at the top of the map of ${name} that touch are told apart as they are drawn, by every reader`, async ({ viewer, server }) => {
    const { tops, hues } = REAL.find((map) => map.name === name)!;
    await serves(server, { nodes: 2 * tops.length, maxZoom: 8, links: [], regions: tops.map(([x, y, r, , isNeutral], i) => ({ parent: 0, x, y, r, from: 2 * i, to: 2 * i + 2, colour: hues[i]!, ...(isNeutral ? { kind: 2, merged: 2 } : {}) })) });
    await drawn(viewer, server, "meeting", { theme });
    const palette = HUES.map((hue) => token(hue, theme));
    const drawnIn: string[] = [];
    const { home, size: { width, height } } = await viewer.evaluate(() => ({ home: window.map.home, size: window.map.size }));
    for (const [i, [x, y, r]] of tops.entries()) {
      // Its outline goes through the middle of a pixel, at a zoom that the map can have.
      const wide = Math.max(Math.ceil(r * scaleOf(home.zoom)), 20) + 0.5;
      await moved(viewer, { x, y, zoom: Math.log2(wide / r / 256) });
      const seen = (await colours(viewer, [[width / 2 - wide, height / 2]]))[0]!;
      // Firefox rounds a colour by a level or two, and the palette has no more to spare than that.
      const hue = palette.find((hue) => away(hue, seen) < 3);
      expect(hue, `group ${i + 1} has a hue of the palette, not ${hexOf(seen)}`).toBeDefined();
      drawnIn.push(hexOf(hue!));
    }
    let touching = 0;
    for (const [i, a] of tops.entries()) {
      expect(contrastOf(drawnIn[i]!, hexOf(token("--map-bg", theme))), `the outline of group ${i + 1}, ${drawnIn[i]}`).toBeGreaterThanOrEqual(3);
      for (const [j, b] of tops.slice(0, i).entries()) {
        if (!touch({ x: a[0], y: a[1], r: a[2] }, { x: b[0], y: b[1], r: b[2] }) || (a[4] && b[4])) continue;
        touching++;
        for (const [vision, least] of [[null, 15], ["protan", 8], ["deutan", 8], ["tritan", 8]] as const) {
          expect(deltaE(drawnIn[i]!, drawnIn[j]!, vision), `${vision ?? "normal"}: groups ${i + 1} and ${j + 1}, ${drawnIn[i]} and ${drawnIn[j]}`).toBeGreaterThanOrEqual(least);
        }
      }
    }
    expect(touching).toBeGreaterThan(50);
  });
}
