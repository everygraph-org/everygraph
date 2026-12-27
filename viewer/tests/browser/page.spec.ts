// SPDX-License-Identifier: Apache-2.0 OR MIT
// The page around the map: what it says, what it asks the server for, when it draws, and how
// it is moved.

import { expect, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { gunzipSync } from "node:zlib";
import { find, readDirectory, readHeader, tileId } from "../../src/format/directory.ts";
import { toMap, type Camera } from "../../src/view/view.ts";
import * as words from "../../src/words.ts";
import { withMadeTiles } from "../made.ts";
import { answerRange, mapBytes } from "../server.ts";
import { atRest, captionIs, colours, drawn, moved, text } from "./map.ts";
import { test } from "./page.ts";

const DIST = new URL("../../dist/", import.meta.url);

test("the smallest maps are drawn whole, and each says what it has", async ({ viewer, server }) => {
  const first = "Distance is not a measurement · ";
  for (const [name, caption, nodes] of [
    ["empty", "0 nodes · 0 edges", 0], ["one-node", "1 node · 0 edges", 1], ["two-nodes", "2 nodes · 1 edge", 2],
    ["no-edge", "3 nodes · 0 edges", 3], ["many", "9 nodes · 0 edges · 9 nodes too small to draw", 0],
    ["summary", "47 nodes · 130 edges · groups of fewer than 5 nodes are merged", 0],
  ] as const) {
    await drawn(viewer, server, name);
    await captionIs(viewer, first + caption);
    expect(await viewer.evaluate(() => window.map.shown.nodes.length), name).toBe(nodes);
    expect(await text(viewer, ".empty"), name).toBe(name === "empty" ? "This graph has no nodes." : null);
  }
});

test("a node of a small graph is at most 14 px in radius, with no ring around it nor around all", async ({ viewer, server }) => {
  for (const name of ["one-node", "two-nodes", "no-edge"]) {
    await drawn(viewer, server, name);
    const home = await viewer.evaluate(() => window.map.home);
    for (const by of [0, 1.5, 4]) {
      await moved(viewer, { ...home, zoom: home.zoom + by });
      const { size, nodes } = await viewer.evaluate(() => ({ size: window.map.size, nodes: window.map.shown.nodes }));
      const points = Array.from({ length: 90 * 70 }, (_, i): [number, number] => [(i % 90) * 10 + 0.5, Math.floor(i / 90) * 10 + 0.5])
        .filter(([, y]) => y < size.height);
      const seen = await colours(viewer, points);
      const canvas = String(seen[0]);
      const wrong = points.filter(([x, y], i) => {
        const away = Math.min(...nodes.map((node) => Math.hypot(node.x - x, node.y - y)));
        const isCanvas = String(seen[i]) === canvas;
        return (away > 15.5 && !isCanvas) || (away < 12 && isCanvas);
      });
      expect(wrong, `${name}, zoom ${by} in`).toEqual([]);
    }
  }
});

test("nodes without an edge lie on a grey hatched area that stays, with the rest beside it", async ({ viewer, server }) => {
  const node = (id: number, region: number, x: number, degree: number) => ({ id, region, x, y: 0.5, r: 0.02, degree });
  const region = (id: number, kind: number, x: number, nodes: number) => ({ id, kind, x, y: 0.5, r: 0.2, nodes, depth: 1 });
  // The community of three nodes with links, and the aggregate of four without one.
  const map = withMadeTiles(mapBytes("crowd.egmap"), 0, {
    regions: [region(1, 0, 0.25, 3), region(2, 2, 0.75, 4)],
    nodes: [...[0, 1, 2].map((i) => node(i, 1, 0.15 + 0.1 * i, 2)), ...[3, 4, 5, 6].map((i) => node(i, 2, 0.6 + 0.1 * (i - 3), 0))],
  });
  server.answer = (request, response) => answerRange(request, response, map);
  await drawn(viewer, server, "crowd");
  const at = await viewer.evaluate(() => window.map.shown.regions.map(({ id, x, y, r }) => ({ id, x, y, r })));
  const stripes = async (id: number): Promise<number> => {
    const { x, y, r } = at.find((one) => one.id === id)!;
    const row = await colours(viewer, Array.from({ length: 60 }, (_, i) => [x - 30 + i, y - 0.6 * r]));
    return new Set(row.map(String)).size;
  };
  expect(await stripes(1), "one tint").toBe(1);
  expect(await stripes(2), "stripes").toBeGreaterThan(1);
});

test("an animated zoom asks only for the tiles of its goal, and leaves those of the goal before", async ({ viewer, server }) => {
  const name = "placed.egmap";
  const file = mapBytes(name);
  const header = readHeader(file.subarray(0, 16384), file.length);
  const directory = readDirectory(gunzipSync(file.subarray(127, 127 + header.root.length)), "root");
  /** Where the tiles of a view are in the file, those of the nearest whole zoom that it meets. */
  const spansOf = async (goal: Camera): Promise<Set<string>> => {
    const size = await viewer.evaluate(() => window.map.size);
    const [z, spans] = [Math.min(Math.round(goal.zoom), header.maxZoom), new Set<string>()];
    const [[left, top], [right, bottom]] = [toMap(goal, size, 0, 0), toMap(goal, size, size.width, size.height)];
    for (let x = 0; x < 2 ** z; x++) {
      for (let y = 0; y < 2 ** z; y++) {
        if (x / 2 ** z >= right || (x + 1) / 2 ** z <= left || y / 2 ** z >= bottom || (y + 1) / 2 ** z <= top) continue;
        // Where the map has no tile, the nearest one above it says what covers the place.
        for (let up = 0; up <= z; up++) {
          const found = find({ directory, level: 0, idsEnd: 0n, leavesEnd: 0 }, tileId(z - up, x >> up, y >> up));
          if (found === null || !("tile" in found)) continue;
          spans.add(`${found.tile.offset} ${found.tile.offset + found.tile.length}`);
          break;
        }
      }
    }
    return spans;
  };
  /** Each request is one or more of these spans, end to end. */
  const isMadeOf = ({ from, to }: { from: number; to: number }, spans: Set<string>): boolean => {
    let at = from - header.tiles.offset;
    for (const [start, end] of [...spans].map((span) => span.split(" ").map(Number)).sort((a, b) => a[0]! - b[0]!)) {
      if (start === at && at < to - header.tiles.offset) at = end!;
    }
    return at === to - header.tiles.offset;
  };

  await viewer.clock.install();
  await drawn(viewer, server, "placed", { motion: true });
  await viewer.clock.pauseAt(Date.now() + 60_000);
  const opened = server.asked.length;
  const goal = { x: 0.3, y: 0.16, zoom: 4 };
  await viewer.evaluate((goal) => window.map.set({ goal }, "step"), goal);
  const zooms = new Set<number>();
  for (let zoom = -1; zoom !== goal.zoom;) {
    await viewer.clock.runFor(40);
    zoom = await viewer.evaluate(() => window.map.state.camera.zoom);
    zooms.add(zoom);
  }
  expect(zooms.size, "it went through the zooms between").toBeGreaterThan(5);
  await viewer.clock.resume();
  await atRest(viewer);
  const spans = await spansOf(goal);
  const asked = server.asked.slice(opened);
  expect(asked.length).toBeGreaterThan(0);
  for (const range of asked) expect(isMadeOf(range, spans), JSON.stringify(range)).toBe(true);

  // Two flights in a row, while the server says nothing: the first one's tiles are left.
  const before = server.asked.length;
  server.answer = () => {};
  const [one, two] = [{ x: 0.33, y: 0.72, zoom: 4 }, { x: 0.85, y: 0.85, zoom: 4 }];
  await viewer.evaluate((goal) => window.map.set({ goal }, "step"), one);
  await expect.poll(() => server.asked.length).toBeGreaterThan(before);
  await viewer.evaluate((goal) => window.map.set({ goal }, "step"), two);
  const [ours, theirs] = [await spansOf(one), await spansOf(two)];
  const isOfTwo = (range: { from: number; to: number }): boolean => isMadeOf(range, theirs);
  await expect.poll(() => server.asked.slice(before).some(isOfTwo)).toBe(true);
  const left = server.asked.slice(before).filter((range) => !isOfTwo(range));
  expect(left.length).toBeGreaterThan(0);
  for (const range of left) {
    expect(isMadeOf(range, ours), JSON.stringify(range)).toBe(true);
    expect(await range.done, "the browser went away").toBe(false);
  }
});

test("while a tile is not there the caption says so, and says it when one fails", async ({ viewer, server }) => {
  await drawn(viewer, server, "full");
  const held: Parameters<typeof server.answer>[] = [];
  server.answer = (...args) => void held.push(args);
  await viewer.evaluate(() => window.map.set({ camera: { x: 0.8, y: 0.56, zoom: 4 } }, "move"));
  await expect.poll(() => held.length).toBeGreaterThan(0);
  const said = "Distance is not a measurement · 47 nodes · 130 edges";
  await captionIs(viewer, `${said} · loading`);
  server.answer = (_, response) => void response.writeHead(503).end();
  for (const [, response] of held) response.writeHead(503).end();
  await captionIs(viewer, `${said} · a part of the map could not be loaded`);
  // The next view asks again.
  server.answer = answerRange;
  await viewer.evaluate(() => window.map.set({ camera: { x: 0.801, y: 0.56, zoom: 4 } }, "move"));
  await captionIs(viewer, said);
});

/** 700 nodes in rows, one region around all but the last. */
const crowd = (): Buffer => {
  const nodes = Array.from({ length: 700 }, (_, id) => ({
    id, region: 1, x: 0.12 + 0.025 * (id % 28), y: 0.18 + 0.025 * Math.floor(id / 28), r: 0.01, degree: 1 + (id % 7),
  }));
  return withMadeTiles(mapBytes("crowd.egmap"), 0, { regions: [{ id: 1, x: 0.5, y: 0.5, r: 0.49, nodes: 700, kind: 0, depth: 1 }], nodes });
};

test("without a graphics card a picture has 600 nodes, the caption counts the rest, and a notice says why", async ({ viewer, server }) => {
  const map = crowd();
  server.answer = (request, response) => answerRange(request, response, map);
  await drawn(viewer, server, "crowd");
  expect(await text(viewer, ".software")).toBe(words.SOFTWARE);
  const ids = await viewer.evaluate(() => window.map.shown.nodes.map(({ id }) => id));
  expect(ids).toHaveLength(600);
  expect(await text(viewer, ".caption")).toContain(" · 100 nodes here not drawn");
  // Of one first zoom those of the least degree are left out, and of these the last ids.
  const least = Array.from({ length: 700 }, (_, id) => id).filter((id) => id % 7 === 0);
  expect(Array.from({ length: 700 }, (_, id) => id).filter((id) => !ids.includes(id))).toEqual(least);
});

test("with a graphics card every node is drawn, and nothing is said of it", async ({ viewer, server }) => {
  // The renderer of the test says that it is another one.
  await viewer.evaluate(() => {
    const ask = WebGL2RenderingContext.prototype.getParameter;
    WebGL2RenderingContext.prototype.getParameter = function (this: WebGL2RenderingContext, name: number) {
      const said = ask.call(this, name) as unknown;
      return typeof said === "string" ? "A graphics card" : said;
    };
  });
  const map = crowd();
  server.answer = (request, response) => answerRange(request, response, map);
  await drawn(viewer, server, "crowd");
  expect(await viewer.evaluate(() => window.map.shown.nodes.length)).toBe(700);
  expect(await text(viewer, ".software")).toBeNull();
  expect(await text(viewer, ".caption")).not.toContain("not drawn");
  // Nor is a moving view drawn at half the size.
  await viewer.evaluate(() => {
    const { viewport } = WebGL2RenderingContext.prototype;
    WebGL2RenderingContext.prototype.viewport = function (...size) {
      sizes.add(size[2]);
      viewport.apply(this, size);
    };
    const sizes = new Set<number>();
    Object.assign(window, { sizes });
  });
  await moved(viewer, { x: 0.4, y: 0.5, zoom: 2 });
  expect(await viewer.evaluate(() => [...(window as unknown as { sizes: Set<number> }).sizes])).toEqual([900]);
});

test("no picture is drawn while nothing changes, and a moving view is drawn at half the size", async ({ viewer, server }) => {
  await viewer.evaluate(() => {
    const [ask, end] = [window.requestAnimationFrame.bind(window), window.cancelAnimationFrame.bind(window)];
    const waiting = new Set<number>();
    window.requestAnimationFrame = (then) => {
      const id = ask((now) => {
        waiting.delete(id);
        then(now);
      });
      waiting.add(id);
      return id;
    };
    window.cancelAnimationFrame = (id) => {
      waiting.delete(id);
      end(id);
    };
    const drawn: string[] = [];
    const { viewport } = WebGL2RenderingContext.prototype;
    WebGL2RenderingContext.prototype.viewport = function (...size) {
      drawn.push(size.slice(2).join(" "));
      viewport.apply(this, size);
    };
    Object.assign(window, { waiting, drawn });
  });
  type Told = Window & { waiting: Set<number>; drawn: string[] };
  await drawn(viewer, server, "full");
  const { width, height } = await viewer.evaluate(() => window.map.size);
  // The size of what comes before the screen in each picture: the buffers of the discs and the lines.
  const sizes = (): Promise<string[]> => viewer.evaluate(() => (window as unknown as Told).drawn.splice(0));
  const [full, half] = [[width, height], [width / 2, height / 2]].map((size) => size.map(Math.ceil).join(" "));
  await expect.poll(sizes).toEqual([]);
  // One move: a picture of the moving view, then one at rest.
  await viewer.evaluate(() => {
    const { camera } = window.map.state;
    window.map.set({ camera: { ...camera, zoom: camera.zoom + 0.1 } }, "move");
  });
  const pictures: string[] = [];
  await expect.poll(async () => pictures.push(...await sizes())).toBeGreaterThanOrEqual(4);
  expect(pictures).toEqual([half, full, full, full]);
  for (let i = 0; i < 3; i++) {
    await viewer.evaluate(() => fetch("/").then((r) => r.text()));
    expect(await viewer.evaluate(() => (window as unknown as Told).waiting.size), "no picture is asked for").toBe(0);
  }
  // Nor by a change that changes nothing.
  await viewer.evaluate(() => {
    const { map } = window;
    map.set({ camera: { ...map.state.camera }, pointer: map.state.pointer }, "move");
    map.set({ goal: { ...map.state.goal } }, "step");
  });
  expect(await sizes()).toEqual([]);
});

test("the view goes with the wheel, a drag, two fingers and a double click", async ({ viewer, server, browserName }) => {
  await drawn(viewer, server, "full");
  const top = await viewer.evaluate(() => document.querySelector("div")!.shadowRoot!.querySelector(".stage")!.getBoundingClientRect().top);
  const state = (): Promise<{ camera: Camera; size: { width: number; height: number } }> =>
    viewer.evaluate(() => ({ camera: window.map.state.camera, size: window.map.size }));
  const under = async (x: number, y: number): Promise<[number, number]> => {
    const { camera, size } = await state();
    return toMap(camera, size, x, y - top);
  };
  const close = (a: readonly number[], b: readonly number[], by = 1e-3): void => {
    for (const [i, v] of a.entries()) expect(Math.abs(v - b[i]!)).toBeLessThan(by);
  };
  const [x, y] = [600, 300];
  await viewer.mouse.move(x, y);
  const start = await under(x, y);
  const { camera } = await state();
  await viewer.mouse.wheel(0, -300);
  await expect.poll(async () => (await state()).camera.zoom).toBeCloseTo(camera.zoom + 1, 5);
  close(await under(x, y), start);
  await viewer.mouse.down();
  await viewer.mouse.move(x - 80, y + 40);
  await viewer.mouse.up();
  close(await under(x - 80, y + 40), start);
  await viewer.mouse.move(x, y);
  expect((await state()).camera.zoom, "the button is up").toBeCloseTo(camera.zoom + 1, 5);

  const [here, { camera: { zoom } }] = [await under(x, y), await state()];
  await viewer.mouse.dblclick(x, y);
  await atRest(viewer);
  expect((await state()).camera.zoom).toBeCloseTo(zoom + 1, 5);
  close(await under(x, y), here);

  await viewer.keyboard.down("Shift");
  await viewer.mouse.dblclick(x, y);
  await viewer.keyboard.up("Shift");
  await atRest(viewer);
  expect((await state()).camera.zoom).toBeCloseTo(zoom, 5);
  // Another button moves nothing.
  await viewer.mouse.down({ button: "right" });
  await viewer.mouse.move(x + 50, y);
  await viewer.mouse.up({ button: "right" });
  await viewer.mouse.move(x, y);
  close(await under(x, y), here);
  // A pinch on a trackpad is a wheel in small steps, with the control key.
  await viewer.keyboard.down("Control");
  await viewer.mouse.wheel(0, 40);
  await viewer.keyboard.up("Control");
  await expect.poll(async () => (await state()).camera.zoom).toBeCloseTo(zoom - 0.5, 5);
  close(await under(x, y), here);

  // As far out as the whole map, and no further.
  for (let i = 0; i < 12; i++) await viewer.mouse.wheel(0, 300);
  await expect.poll(async () => (await state()).camera.zoom).toBe(await viewer.evaluate(() => window.map.home.zoom));

  if (browserName !== "chromium") return;
  const touch = await viewer.context().newCDPSession(viewer);
  const fingers = (type: string, ...points: [number, number][]): Promise<unknown> =>
    touch.send("Input.dispatchTouchEvent", { type: type as "touchStart", touchPoints: points.map(([x, y], id) => ({ x, y, id })) });
  const before = await state();
  const middle = await under(450, 300);
  await fingers("touchStart", [400, 300], [500, 300]);
  await fingers("touchMove", [380, 340], [580, 340]);
  await fingers("touchEnd");
  const after = await state();
  expect(after.camera.zoom).toBeCloseTo(before.camera.zoom + 1, 2);
  close(await under(480, 340), middle, 5e-3);
});

test("what is under the pointer gets a ring, and a point of a label is its entity", async ({ viewer, server }) => {
  await drawn(viewer, server, "full");
  const { node, label, top } = await viewer.evaluate(() => {
    const { nodes, labels } = window.map.shown;
    const top = document.querySelector("div")!.shadowRoot!.querySelector(".stage")!.getBoundingClientRect().top;
    const isFree = ({ x, y }: { x: number; y: number }): boolean =>
      labels.every(({ left, top, width, height }) => x < left || x > left + width || y < top || y > top + height);
    return { node: nodes.find(isFree)!, label: labels.find(({ label }) => label.kind === "region")!, top };
  });
  const pointer = (): Promise<unknown> => viewer.evaluate(() => window.map.state.pointer);
  await viewer.mouse.move(node.x, node.y + top);
  await expect.poll(pointer).toEqual({ kind: "node", id: node.id });
  const r = node.r + 2;
  const [ring] = await colours(viewer, [[node.x + r, node.y]]);
  await viewer.mouse.move(label.left + 2, label.top + 2 + top);
  await expect.poll(pointer).toEqual({ kind: "region", id: label.label.id });
  expect((await colours(viewer, [[node.x + r, node.y]]))[0]).not.toEqual(ring);
  // Beside the map nothing is under the pointer.
  await viewer.mouse.move(5, 699);
  await expect.poll(pointer).toBeNull();
});

test("a map in an element that changes its size stays whole", async ({ viewer, server }) => {
  await drawn(viewer, server, "full");
  await viewer.evaluate(() => new Promise<void>((resolve) => {
    const stop = window.map.on(() => {
      if (window.map.size.width !== 500) return;
      stop();
      resolve();
    });
    document.querySelector("div")!.style.width = "500px";
  }));
  const { camera, home } = await viewer.evaluate(() => ({ camera: window.map.state.camera, home: window.map.home }));
  expect(camera).toEqual(home);
});

test("without WebGL 2 the decided sentence stands in the place of the map", async ({ playwright, browserName, server }) => {
  const browser = await playwright[browserName].launch(browserName === "firefox"
    ? { firefoxUserPrefs: { "webgl.disabled": true } } : { args: ["--disable-3d-apis"] });
  const page = await browser.newPage();
  await page.goto(`${server.url}/viewer.html?map=maps/full.egmap`);
  await expect(page.getByRole("alert")).toHaveText(words.NO_WEBGL);
  await expect(page.locator("canvas")).toHaveCount(0);
  await browser.close();
});

const alert = (page: Page, { title, text }: words.Notice) => expect(page.getByRole("alert")).toContainText(title + text);

test("a map that cannot be shown says why in its place", async ({ page, server }) => {
  const file = mapBytes("full.egmap");
  for (const [map, notice, answer] of [
    ["full.egmap", words.NOT_WHOLE("full.egmap"), (...[request, response]) => answerRange(request, response, file.subarray(0, 20000))],
    ["refused-version-1.egmap", words.OTHER_FORMAT("1.0"), answerRange],
    ["full.egmap", words.NO_RANGES, (_, response, map) => void response.writeHead(200).end(map)],
    ["full.egmap", words.UNREACHABLE("the server answered with status 404"), (_, response) => void response.writeHead(404).end()],
  ] as [string, words.Notice, typeof server.answer][]) {
    server.answer = answer;
    await page.goto(`${server.url}/viewer.html?map=maps/${map}`);
    await alert(page, notice);
  }
  await page.goto(`${server.url}/viewer.html`);
  await alert(page, words.NO_MAP);
});

test("viewer.html shows a map from its address, and opened from a disk one that the user chooses", async ({ page, server }) => {
  const caption = "Distance is not a measurement · 47 nodes · 130 edges";
  await page.goto(`${server.url}/viewer.html?map=maps/full.egmap`);
  await expect(page.locator(".caption")).toHaveText(caption);
  const asked: string[] = [];
  page.on("request", (request) => asked.push(request.url()));
  await page.goto(new URL("viewer.html", DIST).href);
  await alert(page, words.FOLDER);
  await page.locator("input").setInputFiles(fileURLToPath(new URL("../out/maps/full.egmap", DIST)));
  await expect(page.locator(".caption")).toHaveText(caption);
  const isInside = await page.evaluate(() => document.fonts.ready.then((fonts) => [...fonts].map(({ family, status }) => `${family} ${status}`)));
  expect(isInside.map((font) => font.replaceAll('"', ""))).toEqual(["Inter loaded", "JetBrains Mono loaded"]);
  expect(asked.filter((url) => !/^(?:file|blob|data):/.test(url)), "it needs nothing from a server").toEqual([]);
});

test("the fonts of the page go with their licences", () => {
  const page = readFileSync(new URL("viewer.html", DIST), "utf8");
  for (const name of ["Inter-LICENSE.txt", "JetBrainsMono-OFL.txt"]) {
    expect(page).toContain(readFileSync(new URL(`fonts/${name}`, DIST), "utf8"));
  }
  expect(page).not.toMatch(/\/\* [A-Z]+ \*\/|FONT_\d/);
});

test("a map with nothing between its top and zoom 10 asks for the top alone, until one is there", async ({ viewer, server }) => {
  await drawn(viewer, server, "leaves");
  // The head, the tables, one tile, and the leaves that say that there is no other.
  expect(server.asked.length).toBeLessThan(8);
  const [x, y] = await viewer.evaluate(async () => [...(await window.map.source.values("positions", 0, 2))].map(Number) as [number, number]);
  await moved(viewer, { x, y, zoom: 9.4 });
  expect(await viewer.evaluate(() => window.map.shown.nodes.length)).toBe(0);
  await moved(viewer, { x, y, zoom: 10 });
  expect(await viewer.evaluate(() => window.map.shown.nodes.length)).toBeGreaterThan(0);
});
