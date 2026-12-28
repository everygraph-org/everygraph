// SPDX-License-Identifier: Apache-2.0 OR MIT
// What the renderer draws, by the colours at places that the test computes from the fixtures.

import type { LinkCount } from "../../src/words.ts";
import { expect, type Page } from "@playwright/test";
import { readdirSync } from "node:fs";
import { ABOVE, type End, type Line, type Lit } from "../../src/links/line.ts";
import { scaleOf, toScreen, type Size } from "../../src/view/view.ts";
import { withMadeTiles, type MadeTile } from "../made.ts";
import { answerRange, mapBytes, type Server } from "../server.ts";
import { OUT } from "../unit/expected.ts";
import { atRest, colours, drawn, isEmpty, moved, strips, type Drawing } from "./map.ts";
import { test } from "./page.ts";
import { said } from "./said.ts";

const SIZE = { width: 900, height: 700 };
const [CANVAS, INK] = [[0x13, 0x12, 0x10], [0xec, 0xe8, 0xdd]];

const end = (kind: End["kind"], x: number, y: number, r = 0.001, id = 0): End => ({ kind, id, x, y, r, isNode: kind === "node" });
const line = (a: End, b: End, more: Partial<Line> = {}): Line =>
  ({ ends: [a, b], bow: 0, width: 6, ink: 0.8, depth: 0, first: 0, last: 255, marks: ["none", "none"], isDash: false, amount: 1n, ...more });
/** What is lit, with nothing in it. */
const LIT: Lit = {
  degree: null, me: null, isHere: true, lines: [], dashes: 0, amounts: [], ends: [], total: null, unlisted: { links: 0n as LinkCount, amount: 0n }, isShared: true,
  measure: { name: "pairs", kind: "pairs", type: "uint64", between_regions: null, between_nodes: null },
};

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
  await drawn(viewer, server, "full", { lines: [line(a, b, { bow: 0.1, first: 3, last: 4 })] });
  const size = { ...SIZE, height: SIZE.height - await strips(viewer) };
  for (const [zoom, there] of [[2.5, 0], [2.75, 0.4], [3, 0.8], [3.25, 0.8], [3.75, 0.4], [4, 0]] as const) {
    const camera = await moved(viewer, { x: 0.65, y: 0.17, zoom });
    const middle = toScreen(camera, size, 0.65, 0.15 + 0.1 * 0.2);
    const [ink] = await colours(viewer, [middle]);
    expect(Math.abs(inkOf(ink!, CANVAS) - there), `zoom ${zoom}`).toBeLessThan(0.02);
    const at = await viewer.evaluate((point) => window.map.at(...point), [middle[0], middle[1] + 3.5] as const);
    if (there > 0.5) expect(at).toMatchObject({ ends: [{ id: 41 }, { id: 42 }] });
    if (there === 0) expect(at).toBeNull();
  }
  const camera = await moved(viewer, { x: 0.65, y: 0.17, zoom: 3.25 });
  const k = scaleOf(3.25);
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
  const [a, b] = [{ x: 0.01, y: 0.02 }, { x: 0.97, y: 0.9 }];
  for (const t of [0.2, 0.5, 0.83]) {
    const [dx, dy] = [b.x - a.x, b.y - a.y];
    const control = [(a.x + b.x) / 2 - 0.1 * dy, (a.y + b.y) / 2 + 0.1 * dx] as const;
    const on = (from: number, by: number, to: number): number => (1 - t) ** 2 * from + 2 * t * (1 - t) * by + t * t * to;
    const [x, y] = [on(a.x, control[0], b.x), on(a.y, control[1], b.y)];
    // Two discs that come near to the point from both sides, so that both are in the view.
    const ends = [a, b].map((at) => end("region", at.x, at.y, Math.hypot(at.x - x, at.y - y) - 60 / scaleOf(8))) as [End, End];
    await drawn(viewer, server, "placed", { lines: [line(...ends, { bow: 0.05, depth: ABOVE })] });
    const size = { ...SIZE, height: SIZE.height - await strips(viewer) };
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

test("what is seen on top is picked: a deeper disc over a line, and a line over a disc of its depth", async ({ viewer, server }) => {
  const { one, five } = FULL;
  // Across region 1 and out of it, where neither has a node or another region.
  const y = five.y - 0.6 * five.r;
  const [inside, outside] = [five.x + five.r * 1.4, 0.93];
  for (const [depth, over] of [[0, false], [1, true]] as const) {
    await drawn(viewer, server, "full", { lines: [line(end("node", 0.45, y, 0.001, 41), end("node", 0.96, y, 0.001, 42), { depth })] });
    const camera = await moved(viewer, CAMERA);
    const size = { ...SIZE, height: SIZE.height - await strips(viewer) };
    const at = (x: number, to = y): Promise<unknown> => viewer.evaluate((point) => window.map.at(...point), toScreen(camera, size, x, to));
    expect(await at(five.x - 0.75 * five.r, five.y - 0.2 * five.r), `depth ${depth}, a deeper disc`).toEqual({ kind: "region", id: 5 });
    expect(await at(outside), `depth ${depth}, beside region 1`).toMatchObject({ ends: [{ id: 41 }, { id: 42 }] });
    if (over) expect(await at(inside), `depth ${depth}`).toMatchObject({ ends: [{ id: 41 }, { id: 42 }] });
    else expect(await at(inside), `depth ${depth}`).toEqual({ kind: "region", id: 1 });
  }
  expect(outside).toBeGreaterThan(one.x + one.r);
});

test("lines between the depths change nothing of the discs", async ({ viewer, server }) => {
  const grid = Array.from({ length: 90 * 60 }, (_, i): [number, number] => [(i % 90) * 10, Math.floor(i / 90) * 10]);
  const unseen = [0, 1, 2].map((depth) => line(end("node", 0.1, 0.1), end("node", 0.9, 0.1), { width: 0, ink: 0, depth, first: 200 }));
  const pictures: number[][][] = [];
  for (const lines of [[], unseen]) {
    await drawn(viewer, server, "full", { lines });
    await moved(viewer, CAMERA);
    pictures.push(await colours(viewer, grid));
  }
  expect(pictures[1]).toEqual(pictures[0]);
});

const node = (id: number, x: number, y: number, r: number, region = 1) => ({ id, region, x, y, r, degree: 1 });
/** One of depth 2 is in region 1. */
const region = (id: number, x: number, y: number, r: number, depth: number, nodes = 5, kind = 0) =>
  ({ id, x, y, r, nodes, kind, depth, parent: depth === 1 ? 0 : 1 });

/** Draws a map that has these tiles alone. */
async function made(viewer: Page, server: Server, maxZoom: number, ...tiles: MadeTile[]): Promise<Size> {
  const map = withMadeTiles(mapBytes("full.egmap"), maxZoom, ...tiles);
  server.answer = (request, response) => answerRange(request, response, map);
  await drawn(viewer, server, "full");
  return { ...SIZE, height: SIZE.height - await strips(viewer) };
}

test("the deepest view goes by single pixels, and a region that covers the view has no tint", async ({ viewer, server }) => {
  const at = { x: 0.7500001, y: 0.6 };
  const { width, height } = await made(viewer, server, 16, { regions: [region(1, 0.5, 0.5, 0.45, 1)], nodes: [node(1, at.x, at.y, 0.001)] });
  // One pixel is a hundredth of the step of a binary32 number here.
  const x = Math.fround(at.x);
  for (const px of [0, 1, 7, 40]) {
    const camera = await moved(viewer, { x: x + px / scaleOf(20), y: Math.fround(at.y), zoom: 20 });
    expect(camera.zoom).toBe(20);
    const [left, inside, middle, right] = await colours(viewer,
      [-15.5, -12, 12, 15.5].map((by): [number, number] => [width / 2 - px + by, height / 2]));
    expect(left, `${px} px`).toEqual(CANVAS);
    expect(right, `${px} px`).toEqual(CANVAS);
    expect(inside, `${px} px`).toEqual(middle);
    expect(inside).not.toEqual(CANVAS);
  }
});

test("of two small nodes the nearer one is picked", async ({ viewer, server }) => {
  const [a, b] = [node(1, 0.4, 0.5, 0.0002), node(2, 0.4 + 10 / scaleOf(6), 0.5, 0.0002)];
  const { width, height } = await made(viewer, server, 6, { regions: [region(1, 0.5, 0.5, 0.45, 1)], nodes: [a, b] });
  await moved(viewer, { x: 0.4, y: 0.5, zoom: 6 });
  const ids = await viewer.evaluate(([x, y]) => [-4, 3, 7, 14].map((by) => window.map.at(x + by, y)), [width / 2, height / 2] as const);
  expect(ids.map((found) => found && "id" in found && found.id)).toEqual([1, 1, 2, 2]);
});

test("where the map has no tile, the discs of the one above say where one is, and nothing is drawn twice", async ({ viewer, server }) => {
  // Region 1 has region 2 in it, and the only deeper tile is at the lower right, with a node that both tiles have.
  const [outer, inner] = [region(1, 0.5, 0.5, 0.49, 1, 9), region(2, 0.45, 0.45, 0.3, 2)];
  const both = node(7, 0.505, 0.505, 0.01);
  const { width, height } = await made(viewer, server, 3,
    { regions: [outer, inner], nodes: [node(3, 0.35, 0.35, 0.01, 2), both] },
    { at: [1, 1, 1], regions: [outer, inner], nodes: [both, node(8, 0.6, 0.6, 0.005)] });
  // Deep inside region 2, where every tile is absent: the top one is covered by no region.
  await moved(viewer, { x: 0.4, y: 0.42, zoom: 3 });
  const at = (): Promise<unknown> => viewer.evaluate(([x, y]) => window.map.at(x, y), [width / 2, height / 2] as const);
  expect(await at()).toEqual({ kind: "region", id: 2 });
  // Over the border of the two tiles: each is there, and each disc once.
  await moved(viewer, { x: 0.52, y: 0.52, zoom: 1 });
  const { regions, nodes } = await viewer.evaluate(() => window.map.shown);
  expect(regions.map(({ id }) => id)).toEqual([1, 2]);
  expect(nodes.map(({ id }) => id).sort()).toEqual([3, 7, 8]);
});

test("a small subdivision has a whole outline with less ink, a larger one dashes", async ({ viewer, server }) => {
  const k = scaleOf(3);
  const discs = [region(2, 0.4, 0.5, 6 / k, 2, 5, 1), region(3, 0.45, 0.5, 30 / k, 2, 5, 1), region(4, 0.5, 0.5, 6 / k, 2)];
  const { width, height } = await made(viewer, server, 3, { regions: [region(1, 0.5, 0.5, 0.45, 1, 20), ...discs] });
  await moved(viewer, { x: 0.45, y: 0.5, zoom: 3 });
  // How far each point of the outline is from the canvas.
  const around = async ({ x, r }: { x: number; r: number }): Promise<number[]> => {
    const ring = Array.from({ length: 120 }, (_, i): [number, number] =>
      [width / 2 + (x - 0.45) * k + r * k * Math.cos(i * Math.PI / 60), height / 2 + r * k * Math.sin(i * Math.PI / 60)]);
    return (await colours(viewer, ring)).map((colour) => colour.reduce((sum, c, i) => sum + c - CANVAS[i]!, 0));
  };
  const [small, large, community] = [await around(discs[0]!), await around(discs[1]!), await around(discs[2]!)];
  const mean = (all: number[]): number => all.reduce((sum, v) => sum + v, 0) / all.length;
  expect(Math.min(...small), "no gap").toBeGreaterThan(0.3 * mean(small));
  expect(Math.min(...large), "gaps").toBeLessThan(0.3 * mean(large));
  expect(mean(small)).toBeLessThan(0.75 * mean(community));
});

for (const name of readdirSync(new URL("maps/", OUT)).filter((name) => /^(?!refused).*\.egmap$/.test(name)).map((name) => name.slice(0, -6))) {
  test(`${name}: at each quarter of a zoom something is drawn, if the map has anything`, async ({ viewer, server }) => {
    const { nodes, regions, zooms } = await said(name);
    const [disc] = [...nodes.values(), ...regions.values()].sort((a, b) => a.zmin - b.zmin);
    test.skip(disc === undefined, "no tile has a node or a region");
    await drawn(viewer, server, name, { width: 500, height: 400 });
    const home = await viewer.evaluate(() => window.map.home);
    if (disc!.zmin === 0) expect(await isEmpty(viewer), "the first view").toBe(false);
    // Where to look: at the first node, and at the upper edge of the largest regions.
    const places = [
      ...[...nodes.values()].sort((a, b) => a.zmin - b.zmin).slice(0, 1),
      ...[...regions.values()].sort((a, b) => b.r - a.r).slice(0, 8).map(({ x, y, r }) => ({ x, y: y - r })),
    ];
    for (let q = Math.ceil(4 * Math.max(home.zoom, disc!.zmin)); q <= 4 * Math.max(...zooms); q++) {
      let isNothing = true;
      for (const { x, y } of places) {
        await moved(viewer, { x, y, zoom: q / 4 });
        isNothing = await isEmpty(viewer);
        if (!isNothing) break;
      }
      expect(isNothing, `zoom ${q / 4}`).toBe(false);
    }
  });
}

/** The camera of the tests of single lines, in a map of which that place is empty. */
const BESIDE = { x: 0.5, y: 0.5, zoom: 2 };
const K = scaleOf(BESIDE.zoom);
/** The parts of ink at places around the middle of the view, in pixels, with these lines. */
async function inkAt(
  viewer: Page, server: Server, lines: readonly Line[], places: readonly (readonly [number, number])[], more: Drawing = {},
): Promise<number[]> {
  await drawn(viewer, server, "empty", { lines, ...more });
  const size = { ...SIZE, height: SIZE.height - await strips(viewer) };
  const camera = await moved(viewer, BESIDE);
  const [x, y] = toScreen(camera, size, BESIDE.x, BESIDE.y);
  return (await colours(viewer, places.map(([dx, dy]) => [x + dx, y + dy] as const))).map((colour) => inkOf(colour, CANVAS));
}
/** An end so many pixels from the middle of the view. */
const away = (dx: number, dy = 0, kind: End["kind"] = "node", r = 1, id = 0): End => end(kind, 0.5 + dx / K, 0.5 + dy / K, r / K, id);

test("an arrow is wider than its line at its head and has none at the other end; a dot is at both", async ({ viewer, server }) => {
  const beside = [[-88, 3], [88, 3], [0, 3], [0, 0]] as const;
  const read = (marks: Line["marks"], width: number): Promise<number[]> =>
    inkAt(viewer, server, [line(away(-100), away(100), { width, ink: 0.6, marks })], beside);
  // The head of a line of 4 px is 13.8 px long and at most 6.1 px to each side.
  const [left, right, middle, on] = await read(["none", "head"], 4);
  expect(left).toBeCloseTo(0, 1);
  expect(right, "the ink of a head is 1.3 times that of the line").toBeCloseTo(0.78, 1);
  expect(middle).toBeCloseTo(0, 1);
  expect(on).toBeCloseTo(0.6, 1);
  expect((await read(["head", "head"], 4))[0]).toBeCloseTo(0.78, 1);
  const dots = await inkAt(viewer, server, [line(away(-100), away(100), { width: 2.6, ink: 0.6, marks: ["dot", "dot"] })], [[-99, 1], [98, 1], [-80, 1]]);
  expect(dots[0], "the ink of a dot is 1.15 times that of the line").toBeGreaterThan(0.62);
  expect(dots[1]).toBeGreaterThan(0.62);
  expect(dots[2]).toBeLessThan(0.55);
});

test("at rest a line that ends at a circle has no mark, and one between two nodes has its own; with the pointer on it each has", async ({ viewer, server }) => {
  /** Beside the two ends of a line, the ink that a head or a dot has and the line has not. */
  const inks = async (marks: Line["marks"], other: End["kind"], isLit: boolean): Promise<boolean[]> => {
    // Of a circle of 20 px the line ends at its edge, 80 px from the middle of the view.
    const one = line(away(-100, 0, "region", 20), away(100, 0, other, other === "region" ? 20 : 1), { width: marks[0] === "dot" ? 2.6 : 4, ink: 0.6, marks });
    const both = other === "node" ? { ...one, ends: [away(-100), one.ends[1]] as const } : one;
    await drawn(viewer, server, "empty", { lines: [both], lit: { ...LIT, lines: [both] } });
    const size = { ...SIZE, height: SIZE.height - await strips(viewer) };
    const camera = await moved(viewer, BESIDE);
    if (isLit) await viewer.evaluate(() => window.map.set({ selection: { kind: "region", id: 1 } }, "step"));
    await atRest(viewer);
    const [x, y] = toScreen(camera, size, BESIDE.x, BESIDE.y);
    const edge = other === "region" ? 80 : 100;
    // A head is wider than the line beside it, and a dot has more ink where the line ends.
    const [places, beside, least] = marks[1] === "head" ? [[-edge + 12, edge - 12], 3, 0.3] : [[-edge + 1, edge - 2], 1, 0.62];
    return (await colours(viewer, places.map((dx) => [x + dx, y + beside] as const))).map((colour) => inkOf(colour, CANVAS) > least);
  };
  expect(await inks(["head", "head"], "region", false)).toEqual([false, false]);
  expect(await inks(["head", "head"], "region", true)).toEqual([true, true]);
  expect(await inks(["none", "head"], "region", true)).toEqual([false, true]);
  expect(await inks(["dot", "dot"], "region", false)).toEqual([false, false]);
  expect(await inks(["dot", "dot"], "region", true)).toEqual([true, true]);
  expect(await inks(["none", "head"], "node", false)).toEqual([false, true]);
});

test("a dash has the first 6 px of its way", async ({ viewer, server }) => {
  const [first, last, middle, end] = await inkAt(viewer, server, [line(away(-100, 0, "region", 10), away(100), { ink: 0.6, isDash: true })],
    [[-88, 0], [-82, 0], [0, 0], [98, 0]]);
  expect(first).toBeCloseTo(0.6, 1);
  for (const [i, ink] of [last, middle, end].entries()) expect(ink, `${i}`).toBeCloseTo(0, 1);
});

test("a line is there while both its ends are in the view: a disc that meets it, and of a node its point", async ({ viewer, server }) => {
  const half = SIZE.width / 2;
  for (const [far, ink] of [
    [away(half - 5), 0.6], [away(half + 5, 0, "node", 14), 0], [away(half + 5, 0, "region", 14), 0.6], [away(half + 20, 0, "region", 14), 0],
  ] as const) {
    const [middle] = await inkAt(viewer, server, [line(away(-100), far, { ink: 0.6 })], [[0, 0]]);
    expect(middle, JSON.stringify(far)).toBeCloseTo(ink, 1);
  }
});

test("under the pointer its lines lie above every disc, the others keep 30 % of their ink, and no name lies on an amount", async ({ viewer, server }) => {
  const [weak, strong] = [line(away(-100, -40), away(100, -40), { ink: 0.8 }), line(away(-100, 40), away(100, 40), { ink: 0.9 })];
  const lit = { ...LIT, lines: [strong], amounts: [{ at: { x: 0.5, y: 0.5 + 40 / K, r: 0 }, isNode: false, text: "1,234" }] };
  await drawn(viewer, server, "empty", { lines: [weak], lit });
  const size = { ...SIZE, height: SIZE.height - await strips(viewer) };
  const camera = await moved(viewer, BESIDE);
  const [x, y] = toScreen(camera, size, 0.5, 0.5);
  const read = async (): Promise<number[]> =>
    (await colours(viewer, [[x, y - 40], [x - 80, y + 40]])).map((colour) => inkOf(colour, CANVAS));
  const near = (is: number[], want: number[]): void => want.forEach((v, i) => expect(is[i]).toBeCloseTo(v, 1));
  near(await read(), [0.8, 0]);
  await viewer.evaluate(() => window.map.set({ pointer: { kind: "region", id: 1 } }, "move"));
  near(await read(), [0.24, 0.9]);
  await viewer.evaluate(() => window.map.set({ pointer: null }, "move"));
  near(await read(), [0.8, 0]);

  // Where a name is, an amount takes its place.
  await drawn(viewer, server, "full");
  const labels = (): Promise<{ id: number; kind: string; left: number; top: number; width: number; height: number }[]> =>
    viewer.evaluate(() => window.map.shown.labels.map(({ label: { id, kind }, left, top, width, height }) => ({ id, kind, left, top, width, height })));
  const [name] = await labels();
  const at = await viewer.evaluate(([px, py]) => {
    const { state: { camera }, size } = window.map;
    const k = 256 * 2 ** camera.zoom;
    return { x: camera.x + (px - size.width / 2) / k, y: camera.y + (py - size.height / 2) / k, r: 0 };
  }, [name!.left + name!.width / 2, name!.top + name!.height / 2] as const);
  await drawn(viewer, server, "full", { lit: { ...LIT, amounts: [{ at, isNode: false, text: "5,578" }] } });
  expect((await labels()).map(({ kind, id }) => `${kind} ${id}`)).toContain(`${name!.kind} ${name!.id}`);
  await viewer.evaluate(() => window.map.set({ pointer: { kind: "region", id: 1 } }, "move"));
  await expect.poll(async () => (await labels()).map(({ kind, id }) => `${kind} ${id}`)).not.toContain(`${name!.kind} ${name!.id}`);
});
