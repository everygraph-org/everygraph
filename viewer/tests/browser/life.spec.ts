// SPDX-License-Identifier: Apache-2.0 OR MIT
// A map from its opening to its end: a server that is slow or silent, lines that come late, and
// what is given back.

import { expect, type Page } from "@playwright/test";
import type { IncomingMessage, ServerResponse } from "node:http";
import type { Line } from "../../src/links/line.ts";
import { toScreen } from "../../src/view/view.ts";
import * as words from "../../src/words.ts";
import { answerRange, mapBytes, type Server } from "../server.ts";
import { dumpOf } from "../unit/expected.ts";
import { tilesOfFile } from "./file.ts";
import { LABELS, atRest, back, captionIs, colours, drawn, lose, isEmpty, moved, shown, strips, text } from "./map.ts";
import { test } from "./page.ts";
import { said } from "./said.ts";

const FULL = `Distance is not a measurement · ${LABELS.given} · 47 nodes · 130 links`;
const fullWith = (said: string): string => FULL.replace(" · 47", ` · ${said} · 47`);

/** What the page has started and ended since this was called. */
interface Life { workers: { isEnded: boolean }[]; frames: number }
const watched = (page: Page): Promise<void> => page.evaluate(() => {
  const life: Life = { workers: [], frames: 0 };
  const { Worker: Real, requestAnimationFrame: ask } = window;
  window.Worker = class extends Real {
    isEnded = false;
    constructor(...from: ConstructorParameters<typeof Worker>) {
      super(...from);
      life.workers.push(this);
    }
    override terminate(): void {
      this.isEnded = true;
      super.terminate();
    }
  };
  window.requestAnimationFrame = (then) => {
    life.frames++;
    return ask.call(window, then);
  };
  Object.assign(window, { life });
});
const workers = (page: Page): Promise<boolean[]> =>
  page.evaluate(() => (window as unknown as { life: Life }).life.workers.map(({ isEnded }) => isEnded));

/** Starts to show a map, and does not wait for it. */
const begun = (page: Page, url: string, { isAborted = false } = {}): Promise<void> => page.evaluate(([url, isAborted]) => {
  const place = document.createElement("div");
  place.style.cssText = "width:900px;height:700px";
  document.body.replaceChildren(place);
  const stop = new AbortController();
  const ended = window.viewer.show(place, url, isAborted ? { signal: stop.signal } : {})
    .then((showing) => ({ map: showing.map !== null }), (e: Error) => ({ error: e.message }));
  Object.assign(window, { ended, stop });
}, [url, isAborted] as const);
const ended = (page: Page): Promise<unknown> => page.evaluate(() => (window as unknown as { ended: Promise<unknown> }).ended);

/** Holds back what asks for a tile that is not in `loaded`, until it is let go. */
function holding(server: Server, name: string) {
  const file = tilesOfFile(name);
  const loaded = new Set(["0/0/0"]);
  const held: { names: string[]; go: () => void }[] = [];
  server.answer = (request, response, map) => {
    const [, from, to] = /^bytes=(\d+)-(\d+)$/.exec(request.headers.range!)!;
    const names = file.within({ from: Number(from), to: Math.min(Number(to) + 1, map.length) });
    if (Number(from) === 0 || names.every((name) => loaded.has(name))) return answerRange(request, response, map);
    held.push({ names, go: () => answerRange(request, response, map) });
  };
  return { file, loaded, held };
}

test("while a server delays every tile, the nearest one that is there is on the screen, and never nothing", async ({ viewer, server }) => {
  const [map, { tiles }] = [await said("full"), (await dumpOf("full")) as unknown as { tiles: { [key: string]: bigint | bigint[][] }[] }];
  const inTile = new Map(tiles.map(({ z, x, y, regions, nodes }) => [`${z}/${x}/${y}`, {
    regions: (regions as bigint[][]).map(([id]) => Number(id)), nodes: (nodes as bigint[][]).map(([id]) => Number(id)),
  }]));
  const { file, loaded, held } = holding(server, "full");
  // With another width the map would ask again for what is held here.
  await shown(viewer, server, "full", { hasPanel: true });
  await captionIs(viewer, fullWith("loading"));
  let steps = 0;
  /** What the last picture must have: of each place of the view, what the nearest tile that is there says. */
  const check = async (what: string): Promise<void> => {
    const { camera, size } = await viewer.evaluate(() => ({ camera: window.map.state.goal, size: window.map.size }));
    const nearest = new Set(file.under(camera, size).map((names) => names.find((name) => loaded.has(name))!));
    const isSeen = ({ x, y, r, zmin, end = Infinity }: { x: number; y: number; r: number; zmin: number; end?: number }): boolean => {
      const [px, py] = toScreen(camera, size, x, y);
      const [dx, dy] = [Math.max(-px, px - size.width, 0), Math.max(-py, py - size.height, 0)];
      return Math.hypot(dx, dy) < r * 256 * 2 ** camera.zoom - 1 && camera.zoom >= zmin && camera.zoom < end - 0.5;
    };
    const want = [...nearest].flatMap((name) => [
      ...inTile.get(name)!.regions.filter((id) => isSeen(map.regions.get(id)!)).map((id) => `region ${id}`),
      ...inTile.get(name)!.nodes.filter((id) => isSeen({ ...map.nodes.get(id)!, r: Math.min(map.nodes.get(id)!.r, 14 / (256 * 2 ** camera.zoom)) }))
        .map((id) => `node ${id}`),
    ]);
    expect(want.length, what).toBeGreaterThan(0);
    await expect.poll(async () => {
      const got = new Set(await viewer.evaluate(() => {
        const { regions, nodes } = window.map.shown;
        return [...regions, ...nodes].map(({ kind, id }) => `${kind} ${id}`);
      }));
      return want.filter((one) => !got.has(one));
    }, `${what}: from ${[...nearest].join(" ")}`).toEqual([]);
    expect(await isEmpty(viewer), what).toBe(false);
    steps++;
  };
  // The upper edges of two communities, whose outlines are there at every zoom.
  const [a, b] = [...map.regions.values()].filter(({ depth }) => depth === 1).sort((a, b) => b.r - a.r);
  const edge = ({ x, y, r }: { x: number; y: number; r: number }, zoom: number) => ({ x, y: y - r, zoom });
  const home = await viewer.evaluate(() => window.map.home);
  for (const camera of [null, edge(a!, 3), edge(a!, file.maxZoom), edge(b!, 2), edge(b!, 3), home, edge(a!, 2)]) {
    if (camera !== null) await viewer.evaluate((camera) => window.map.set({ camera }, "move"), camera);
    const at = camera === null ? "the first view" : JSON.stringify(camera);
    await check(at);
    // One answer after the other.
    for (;;) {
      const isSettled = await viewer.evaluate(() => window.map.shown.isSettled);
      const next = held.shift();
      if (next === undefined) {
        if (isSettled) break;
        await viewer.evaluate(() => new Promise(requestAnimationFrame));
        continue;
      }
      next.go();
      for (const name of next.names) loaded.add(name);
      await check(`${at}, with ${next.names.join(" ")}`);
    }
  }
  expect(steps).toBeGreaterThan(10);
});

test("a map that loads says so; a server that is silent for 30 seconds is said to be, and nothing is left behind", async ({ viewer, server }) => {
  const { within } = tilesOfFile("full");
  await viewer.clock.install();
  await viewer.clock.pauseAt(Date.now() + 60_000);
  // Nothing at all; and the head and the tables, but no tile.
  for (const isOpen of [false, true]) {
    await watched(viewer);
    const silent: Server["asked"][number][] = [];
    server.answer = (request, response, map) => {
      const from = Number(/\d+/.exec(request.headers.range!)![0]);
      if (isOpen && (from === 0 || within({ from, to: from + 1 }).length === 0)) answerRange(request, response, map);
      else silent.push(server.asked.at(-1)!);
    };
    await begun(viewer, `${server.url}/maps/full.egmap`);
    await expect(viewer.getByRole("status")).toHaveText(words.OPENING.text);
    await expect.poll(() => silent.length).toBe(1);
    await viewer.clock.runFor(29_900);
    await expect(viewer.getByRole("status")).toHaveCount(1);
    await viewer.clock.runFor(200);
    const { title, text } = words.SILENT(30);
    await expect(viewer.getByRole("alert")).toHaveText(title + text);
    expect(await ended(viewer)).toEqual({ map: false });
    expect(await workers(viewer)).toEqual([true]);
    expect(await silent[0]!.done, "the browser went away").toBe(false);
  }
});

test("who shows a map can leave it while it loads", async ({ viewer, server }) => {
  await watched(viewer);
  server.answer = () => {};
  await begun(viewer, `${server.url}/maps/full.egmap`, { isAborted: true });
  await expect.poll(() => server.asked.length).toBe(1);
  await viewer.evaluate(() => (window as unknown as { stop: AbortController }).stop.abort(new Error("another page")));
  expect(await ended(viewer)).toEqual({ error: "another page" });
  expect(await workers(viewer)).toEqual([true]);
  expect(await viewer.evaluate(() => document.querySelector("div")!.shadowRoot!.childElementCount)).toBe(0);
  expect(await server.asked[0]!.done).toBe(false);
});

test("a map that is stopped gives back its worker, its graphics context and its requests, and draws no more", async ({ viewer, server }) => {
  const errors: Error[] = [];
  viewer.on("pageerror", (e) => errors.push(e));
  await watched(viewer);
  await drawn(viewer, server, "full");
  expect(await workers(viewer)).toEqual([false]);
  server.answer = () => {};
  const before = server.asked.length;
  await viewer.evaluate(() => window.map.set({ camera: { x: 0.8, y: 0.56, zoom: 4 } }, "move"));
  await expect.poll(() => server.asked.length).toBeGreaterThan(before);
  const isLost = await viewer.evaluate(async () => {
    // After the picture of the move: while one is on its way, no other is asked for.
    for (let i = 0; i < 2; i++) await new Promise(requestAnimationFrame);
    const gl = document.querySelector("div")!.shadowRoot!.querySelector<HTMLCanvasElement>("canvas.ground")!.getContext("webgl2")!;
    const { life } = window as unknown as { life: Life };
    window.showing.stop();
    life.frames = 0;
    return gl.isContextLost();
  });
  expect(isLost).toBe(true);
  expect(await workers(viewer)).toEqual([true]);
  for (const { done } of server.asked.slice(before)) expect(await done).toBe(false);
  await viewer.evaluate(() => new Promise((resolve) => setTimeout(resolve)));
  expect(await viewer.evaluate(() => (window as unknown as { life: Life }).life.frames), "no picture is asked for").toBe(0);
  expect(await viewer.evaluate(() => document.querySelector("div")!.shadowRoot!.childElementCount)).toBe(0);
  expect(errors).toEqual([]);
});

/** Answers what asks for the parents of the regions by `answer`, and the rest as it should. */
function withParents(server: Server, answer: (request: IncomingMessage, response: ServerResponse, map: Buffer) => void): void {
  const { offset, length } = tilesOfFile("full").array("regions.parent");
  server.answer = (request, response, map) => {
    const from = Number(/\d+/.exec(request.headers.range!)![0]);
    (from >= offset && from < offset + length ? answer : answerRange)(request, response, map);
  };
}

test("the tree of regions is asked for beside the top tile", async ({ viewer, server }) => {
  const { offset, length } = tilesOfFile("full").array("regions.parent");
  const held: number[] = [];
  // The map opens with two requests, and nothing after them is answered.
  server.answer = (request, response, map) => {
    if (server.asked.length <= 2) answerRange(request, response, map);
    else held.push(Number(/\d+/.exec(request.headers.range!)![0]));
  };
  await begun(viewer, `${server.url}/maps/full.egmap`);
  const isTree = (from: number): boolean => from >= offset && from < offset + length;
  await expect.poll(() => held.map(isTree).sort()).toEqual([false, true]);
});

test("a map that is stopped before it knows its tree draws no more", async ({ viewer, server }) => {
  await watched(viewer);
  let asked = 0;
  withParents(server, () => { asked++; });
  await shown(viewer, server, "full");
  await expect.poll(() => asked).toBeGreaterThan(0);
  await captionIs(viewer, fullWith("loading"));
  const frames = await viewer.evaluate(async () => {
    const { life } = window as unknown as { life: Life };
    // After the pictures that are on their way.
    await document.fonts.ready;
    await new Promise(requestAnimationFrame);
    window.showing.stop();
    life.frames = 0;
    await new Promise((resolve) => setTimeout(resolve));
    return life.frames;
  });
  expect(frames).toBe(0);
});

test("a tree that could not be read is said, and read with the next tiles", async ({ viewer, server }) => {
  // An error that may pass, and one that no try can change.
  for (const status of [503, 404]) {
    withParents(server, (_request, response) => void response.writeHead(status).end());
    await drawn(viewer, server, "full");
    await captionIs(viewer, fullWith("a part of the map could not be loaded"));
    withParents(server, answerRange);
    await moved(viewer, { x: 0.8, y: 0.56, zoom: 4 });
    await captionIs(viewer, FULL);
    await viewer.evaluate(() => window.showing.stop());
  }
});

/** What the caption said since this was called, each time that it changed. */
const sayings = (page: Page): Promise<void> => page.evaluate(() => {
  const caption = document.querySelector("div")!.shadowRoot!.querySelector(".caption")!;
  const said = [caption.textContent!];
  new MutationObserver(() => said.push(caption.textContent!)).observe(caption, { childList: true });
  Object.assign(window, { said });
});
const allSaid = (page: Page): Promise<string[]> => page.evaluate(() => (window as unknown as { said: string[] }).said);
const FAILED = fullWith("a part of the map could not be loaded");

test("when the network is back, what is missing comes without a move, and the caption says so until then", async ({ viewer, server }) => {
  await drawn(viewer, server, "full");
  await viewer.context().setOffline(true);
  await moved(viewer, { x: 0.8, y: 0.56, zoom: 4 });
  await captionIs(viewer, FAILED);
  const before = server.asked.length;
  await viewer.context().setOffline(false);
  // The first try, or one of the two after it.
  await expect.poll(() => text(viewer, ".caption"), { timeout: 60_000 }).toBe(FULL);
  expect(server.asked.length).toBeGreaterThan(before);
});

test("a map whose graphics the browser took says so, moves still, and is drawn as before when they come back, with nothing loaded again", async ({ viewer, server }) => {
  await drawn(viewer, server, "folded");
  await viewer.evaluate(() => window.map.set({ selection: [{ kind: "point", value: { kind: "region", id: 1 }, join: "or" }] }, "step"));
  await moved(viewer, { x: 0.5, y: 0.5, zoom: 2.5 });
  const { width, height } = await viewer.evaluate(() => window.map.size);
  const points = Array.from({ length: 400 }, (_, i) => [((i % 20) + 0.5) * width / 20, (Math.floor(i / 20) + 0.5) * height / 20] as const);
  const [before, asked] = [await colours(viewer, points), server.asked.length];
  expect(new Set(before.map(String)).size, "there is a picture").toBeGreaterThan(5);
  // More than once: a map holds nothing of the graphics that went.
  for (let i = 0; i < 2; i++) {
    await lose(viewer);
    await expect(viewer.locator(".notices .empty")).toHaveText(words.NOTICE.lost);
    // What is under a click is not known then, so it says nothing of the selection.
    const { x, y } = (await viewer.locator(".gestures").boundingBox())!;
    await viewer.mouse.click(x + 20, y + height - 20);
    expect(await viewer.evaluate(() => window.map.state.selection.length)).toBe(1);
    await moved(viewer, { x: 0.52, y: 0.5, zoom: 2.5 });
    await moved(viewer, { x: 0.5, y: 0.5, zoom: 2.5 });
    await back(viewer);
    await expect(viewer.locator(".notices .empty")).toHaveCount(0);
    expect(await colours(viewer, points)).toEqual(before);
  }
  expect(server.asked.length).toBe(asked);
});

test("what failed is asked for a few times, and again when the page is online or seen; a map that was stopped asks nothing", async ({ viewer, server }) => {
  await viewer.clock.install();
  const refuse: Server["answer"] = (_, response) => void response.writeHead(503).end();
  const seen = (state: "visible" | "hidden"): Promise<void> => viewer.evaluate((state) => {
    Object.defineProperty(document, "visibilityState", { value: state, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
  }, state);
  const online = (): Promise<unknown> => viewer.evaluate(() => window.dispatchEvent(new Event("online")));
  /** How many requests come of this, and of the longest wait again and again. */
  const asked = async (event: () => Promise<unknown>): Promise<number> => {
    const before = server.asked.length;
    await event();
    for (let i = 0; i < 6; i++) {
      await viewer.clock.fastForward(16_000);
      await atRest(viewer);
    }
    return server.asked.length - before;
  };
  // The tiles and the tree, then the tree alone.
  for (const isAll of [true, false]) {
    if (!isAll) withParents(server, refuse);
    await drawn(viewer, server, "full");
    if (isAll) {
      server.answer = refuse;
      await moved(viewer, { x: 0.8, y: 0.56, zoom: 4 });
    }
    await captionIs(viewer, FAILED);
    await sayings(viewer);
    await asked(async () => {});
    expect(await asked(async () => {}), "no try is left").toBe(0);
    const tries = await asked(() => seen("visible"));
    expect(tries).toBeGreaterThan(0);
    expect(tries % 3).toBe(0);
    expect(await asked(online)).toBe(tries);
    expect(await asked(() => seen("hidden"))).toBe(0);
    expect(await allSaid(viewer), "it is missing all the time").toEqual([FAILED]);
    await moved(viewer, { x: 0.3, y: 0.4, zoom: 4 });
    expect(await asked(async () => {}), "a move begins the count again").toBeGreaterThan(0);
    expect(await asked(async () => {}), "and it ends again").toBe(0);
    server.answer = answerRange;
    await asked(online);
    // Here is no name of a group.
    await captionIs(viewer, "Distance is not a measurement · 47 nodes · 130 links");
    expect(await asked(() => seen("visible")), "nothing is missing").toBe(0);
    await viewer.evaluate(() => window.showing.stop());
  }

  withParents(server, refuse);
  await drawn(viewer, server, "full");
  await captionIs(viewer, FAILED);
  await watched(viewer);
  await viewer.evaluate(() => {
    window.showing.stop();
    (window as unknown as { life: Life }).life.frames = 0;
  });
  const before = server.asked.length;
  for (const event of [online, () => seen("visible")]) {
    await event();
    await viewer.clock.fastForward(16_000);
  }
  expect(await viewer.evaluate(() => (window as unknown as { life: Life }).life.frames)).toBe(0);
  expect(server.asked.length).toBe(before);
});

test("a map keeps its picture while twenty others come and go beside it", async ({ viewer, server }) => {
  await drawn(viewer, server, "one-node", { width: 300, height: 300 });
  const lost = await viewer.evaluate(async (url) => {
    const gl = document.querySelector("div")!.shadowRoot!.querySelector<HTMLCanvasElement>("canvas.ground")!.getContext("webgl2")!;
    const place = document.createElement("div");
    place.style.cssText = "width:200px;height:200px";
    document.body.append(place);
    for (let i = 0; i < 20; i++) (await window.viewer.show(place, url)).stop();
    return gl.isContextLost();
  }, `${server.url}/maps/one-node.egmap`);
  expect(lost).toBe(false);
});

test("no worker stays of a file that is refused, nor one that does not start, which is said", async ({ viewer, server }) => {
  await watched(viewer);
  server.answer = (request, response) => answerRange(request, response, mapBytes("refused-not-json.egmap"));
  await begun(viewer, `${server.url}/maps/full.egmap`);
  expect(await ended(viewer)).toEqual({ map: false });
  await viewer.evaluate(() => {
    const { createObjectURL } = URL;
    URL.createObjectURL = () => createObjectURL.call(URL, new Blob(["throw new Error('no such luck')"], { type: "text/javascript" }));
  });
  await begun(viewer, `${server.url}/maps/full.egmap`);
  expect(await ended(viewer)).toEqual({ map: false });
  await expect(viewer.getByRole("alert")).toContainText("Something in this page failed");
  await expect(viewer.getByRole("alert")).toContainText("no such luck");
  expect(await workers(viewer)).toEqual([true, true]);
});

test("lines that come from an array are drawn when it is there; until then the map loads, and it says when none come", async ({ viewer, server }) => {
  const { offset, length } = tilesOfFile("full").array("adjacency.offsets");
  const line: Line = {
    ends: [{ kind: "node", id: 1, x: 0.52, y: 0.15, r: 0.001, isNode: true }, { kind: "node", id: 2, x: 0.72, y: 0.15, r: 0.001, isNode: true }],
    bow: 0, width: 6, ink: 0.8, depth: 0, first: 0, last: 255, marks: ["none", "none"], isDash: false, amount: 1n,
  };
  for (const isGiven of [true, false]) {
    const waiting: (() => void)[] = [];
    let isHeld = true;
    server.answer = (request, response, map) => {
      const answer = (): void => (isGiven ? answerRange(request, response, map) : void response.writeHead(503).end());
      const from = Number(/\d+/.exec(request.headers.range!)![0]);
      if (from < offset || from >= offset + length) answerRange(request, response, map);
      else if (isHeld) waiting.push(answer);
      else answer();
    };
    await viewer.evaluate(async ([url, line]) => {
      const place = document.createElement("div");
      place.style.cssText = "width:900px;height:700px";
      document.body.replaceChildren(place);
      const own = { lines: [] as Line[], isSettled: false, failure: undefined as unknown, stops: 0 };
      window.showing = await window.viewer.show(place, url, {
        links: (source, changed) => {
          void source.values("adjacency.offsets", 0, 2)
            .then(() => { own.lines = [line]; }, (e: unknown) => { own.failure = e; })
            .finally(() => { own.isSettled = true; changed(); });
          return Object.assign(own, { of: () => ({ lines: own.lines, bandsEnd: new Map(), loops: [] }), isMissing: false, lit: () => null, painted: () => undefined, key: () => null, finders: [], sums: () => null, called: () => undefined, homeOf: () => undefined, mains: () => undefined, split: () => undefined, way: () => [], thing: () => undefined, together: () => undefined, next: async () => null, beside: async () => [], find: async () => null, overview: null, retry() {}, begin() {}, sweep: () => false, stop: () => { own.stops++; } });
        },
      });
      Object.assign(window, { map: window.showing.map, own });
    }, [`${server.url}/maps/full.egmap`, line] as const);
    await expect.poll(() => waiting.length).toBeGreaterThan(0);
    await captionIs(viewer, fullWith("loading"));
    isHeld = false;
    for (const answer of waiting) answer();
    await atRest(viewer);
    await captionIs(viewer, isGiven ? FULL : fullWith("a part of the map could not be loaded"));
    const camera = await moved(viewer, { x: 0.62, y: 0.15, zoom: 3 });
    const size = { width: 900, height: 700 - await strips(viewer) };
    const [seen, ground] = await colours(viewer, [toScreen(camera, size, 0.62, 0.15), toScreen(camera, size, 0.62, 0.17)]);
    expect(seen!.join() !== ground!.join(), "the line").toBe(isGiven);
    expect(await viewer.evaluate(() => {
      window.showing.stop();
      return (window as unknown as { own: { stops: number } }).own.stops;
    })).toBe(1);
  }
});
