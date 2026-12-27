// SPDX-License-Identifier: Apache-2.0 OR MIT
// What the renderer draws, by the colours at places that the test computes from the fixtures.

import { expect } from "@playwright/test";
import { ABOVE, type End, type Line } from "../../src/links/line.ts";
import { scaleOf, toScreen } from "../../src/view/view.ts";
import { colours, drawn, moved } from "./map.ts";
import { test } from "./page.ts";

const SIZE = { width: 900, height: 700 };
const [CANVAS, INK] = [[0x13, 0x12, 0x10], [0xec, 0xe8, 0xdd]];

const end = (kind: End["kind"], x: number, y: number, r = 0.001, id = 0): End => ({ kind, id, x, y, r });
const line = (a: End, b: End, more: Partial<Line> = {}): Line =>
  ({ ends: [a, b], bow: 0, width: 6, ink: 0.8, depth: 0, first: 0, last: 255, ...more });

/** The part of the ink in a colour that lies over `ground`. */
const inkOf = (colour: readonly number[], ground: readonly number[]): number =>
  colour.reduce((sum, c, i) => sum + (c - ground[i]!) / (INK[i]! - ground[i]!), 0) / 3;

// Regions 1 and 6 of full.egmap, of depths 1 and 2, and a place in region 1 alone.
const FULL = { one: { x: 0.7097, y: 0.4752, r: 0.182 }, five: { x: 0.6248, y: 0.3935, r: 0.0559 } };
const CAMERA = { x: 0.68, y: 0.42, zoom: 2.6 };

test("ink never adds up: at a crossing it is that of the stronger line, with its halo", async ({ viewer, server }) => {
  // Beside every region.
  const [x, y] = [0.62, 0.15];
  const lines = [
    line(end("node", x - 0.1, y), end("node", x + 0.1, y), { ink: 0.3 }),
    line(end("node", x, y - 0.05), end("node", x, y + 0.05), { ink: 0.8 }),
  ];
  await drawn(viewer, server, "full", { lines });
  const camera = await moved(viewer, { x, y, zoom: 3 });
  const [px, py] = toScreen(camera, { ...SIZE, height: SIZE.height - await strips(viewer) }, x, y);
  const [weak, strong, cross, halo, beside] = await colours(viewer, [
    [px + 30, py], [px, py + 30], [px, py], [px + 3, py], [px + 30, py + 8],
  ]);
  expect(beside).toEqual(CANVAS);
  expect(inkOf(weak!, CANVAS)).toBeCloseTo(0.3, 2);
  expect(inkOf(strong!, CANVAS)).toBeCloseTo(0.8, 2);
  expect(cross).toEqual(strong);
  expect(halo, "between the edge of the strong line, at 3 px, and 1.5 px further").toEqual(CANVAS);
});

/** The height of what stands above and below the map. */
const strips = (viewer: Parameters<typeof drawn>[0]): Promise<number> => viewer.evaluate(() => {
  const root = document.querySelector("div")!.shadowRoot!;
  return root.querySelector(".map")!.clientHeight - root.querySelector(".stage")!.clientHeight;
});

test("a disc over a line lets a quarter of its ink through, and two a sixteenth; its outline none", async ({ viewer, server }) => {
  const { one, five } = FULL;
  const y = five.y - 0.6 * five.r;
  const across = (depth: number): Line => line(end("node", 0.45, y), end("node", 0.95, y), { ink: 1, depth });
  const inFive = five.x + 0.3 * five.r;
  const inOne = five.x + five.r * 1.4;
  const edge = one.x + Math.sqrt(one.r ** 2 - (y - one.y) ** 2);
  const size = { ...SIZE, height: SIZE.height };
  const read = async (lines: Line[]): Promise<number[][]> => {
    await drawn(viewer, server, "full", { lines });
    size.height = SIZE.height - await strips(viewer);
    const camera = await moved(viewer, CAMERA);
    return colours(viewer, [inFive, inOne, edge].map((x) => toScreen(camera, size, x, y)));
  };
  const ground = await read([]);
  for (const [depth, inside, between] of [[0, 1 / 16, 1 / 4], [1, 1 / 4, 1], [2, 1, 1], [ABOVE, 1, 1]] as const) {
    const [five, one, outline] = await read([across(depth)]);
    expect(Math.abs(inkOf(five!, ground[0]!) - inside), `depth ${depth}, under region 5`).toBeLessThan(0.02);
    expect(Math.abs(inkOf(one!, ground[1]!) - between), `depth ${depth}, under region 1`).toBeLessThan(0.02);
    if (depth === 0) expect(outline, "on the outline of region 1").toEqual(ground[2]);
  }
});

test("a line comes from its first zoom, goes at its last, is a curve, stops at its ends and is picked", async ({ viewer, server }) => {
  const [a, b] = [end("region", 0.55, 0.15, 0.01, 41), end("node", 0.75, 0.15, 0.01, 42)];
  await drawn(viewer, server, "full", { lines: [line(a, b, { bow: 0.2, first: 3, last: 5 })] });
  const size = { ...SIZE, height: SIZE.height - await strips(viewer) };
  for (const [zoom, there] of [[2.5, 0], [2.75, 0.4], [3, 0.8], [4, 0.8], [4.75, 0.4], [5, 0]] as const) {
    const camera = await moved(viewer, { x: 0.65, y: 0.17, zoom });
    // The middle of the curve is half as far from the straight line as its control point.
    const middle = toScreen(camera, size, 0.65, 0.15 + 0.2 * 0.2 / 2);
    const [ink] = await colours(viewer, [middle]);
    expect(Math.abs(inkOf(ink!, CANVAS) - there), `zoom ${zoom}`).toBeLessThan(0.02);
    const at = await viewer.evaluate((point) => window.map.at(...point), [middle[0], middle[1] + 3.5] as const);
    if (there > 0.5) expect(at).toMatchObject({ ends: [{ id: 41 }, { id: 42 }] });
    if (there === 0) expect(at).toBeNull();
  }
  const camera = await moved(viewer, { x: 0.65, y: 0.17, zoom: 4 });
  const k = scaleOf(4);
  // Along its first and its last direction, inside each end and past it. A node is at most 14 px.
  const way = (from: End, sign: number, px: number): [number, number] => {
    const [x, y] = toScreen(camera, size, from.x, from.y);
    const [dx, dy] = [sign, 0.4].map((v) => v / Math.hypot(1, 0.4)) as [number, number];
    return [x + dx * px, y + dy * px];
  };
  const inks = (await colours(viewer, [way(a, 1, 0.01 * k - 3), way(a, 1, 0.01 * k + 3), way(b, -1, 11), way(b, -1, 17)]))
    .map((colour) => Math.round(10 * inkOf(colour, CANVAS)));
  expect(inks).toEqual([0, 8, 0, 8]);
});

test("a line that is ten thousand times the view is where it should be", async ({ viewer, server }) => {
  const [a, b] = [end("node", 0.01, 0.02), end("node", 0.97, 0.9)];
  await drawn(viewer, server, "placed", { lines: [line(a, b, { bow: 0.1, depth: ABOVE })] });
  const size = { ...SIZE, height: SIZE.height - await strips(viewer) };
  for (const t of [0.2, 0.5, 0.83]) {
    const [dx, dy] = [b.x - a.x, b.y - a.y];
    const control = [(a.x + b.x) / 2 - 0.1 * dy, (a.y + b.y) / 2 + 0.1 * dx] as const;
    const on = (from: number, by: number, to: number): number => (1 - t) ** 2 * from + 2 * t * (1 - t) * by + t * t * to;
    const [x, y] = [on(a.x, control[0], b.x), on(a.y, control[1], b.y)];
    const camera = await moved(viewer, { x, y, zoom: 8 });
    const [ink] = await colours(viewer, [toScreen(camera, size, x, y)]);
    expect(inkOf(ink!, CANVAS), `at ${t}`).toBeGreaterThan(0.75);
  }
});

test("a community keeps its outline; a subdivision has one while it is closed, or under the pointer", async ({ viewer, server }) => {
  const [community, part] = [{ x: 0.33, y: 0.33, r: 0.16 }, { x: 0.26, y: 0.26, r: 0.045 }];
  const around = async (disc: typeof part, size: typeof SIZE): Promise<number> => {
    const camera = await viewer.evaluate(() => window.map.state.camera);
    const height = size.height - await strips(viewer);
    const [x, y] = toScreen(camera, { ...size, height }, disc.x, disc.y);
    const r = disc.r * scaleOf(camera.zoom);
    // Every pixel of the ring, against the tint inside it, between the nodes.
    const ring = Array.from({ length: 360 }, (_, i): [number, number] =>
      [x + r * Math.cos(i * Math.PI / 180), y + r * Math.sin(i * Math.PI / 180)]);
    const [inside, ...on] = await colours(viewer, [[x + 0.8 * r, y + 0.3 * r], ...ring]);
    return on.filter((colour) => colour.some((c, i) => Math.abs(c - inside![i]!) > 25)).length / 360;
  };
  await drawn(viewer, server, "grid", SIZE);
  expect(await around(community, SIZE)).toBeGreaterThan(0.95);
  expect(await around(part, SIZE), "its nodes are drawn").toBeLessThan(0.05);
  await viewer.evaluate(() => window.map.set({ pointer: { kind: "region", id: 5 } }, "move"));
  const under = await around(part, SIZE);
  expect(under, "dashes, 4 px on and 3 off").toBeGreaterThan(0.4);
  expect(under).toBeLessThan(0.8);

  // So small that the nodes are not there.
  const small = { width: 270, height: 290 };
  await drawn(viewer, server, "grid", small);
  expect(await viewer.evaluate(() => window.map.shown.nodes.length)).toBe(0);
  expect(await around(community, small)).toBeGreaterThan(0.95);
  const closed = await around(part, small);
  expect(closed).toBeGreaterThan(0.3);
});
