// SPDX-License-Identifier: Apache-2.0 OR MIT
// The view saved as a figure, as an SVG and as a picture of it, against what is on the screen.

import { readFile } from "node:fs/promises";
import { expect, type Page, type Route } from "@playwright/test";
import { CAPTION, COLOUR, FIGURE, NOTICE } from "../../src/words.ts";
import { dumpOf } from "../unit/expected.ts";
import type { Graph } from "../unit/graph.ts";
import { atRest, drawn, moved, select, selection } from "./map.ts";
import { test } from "./page.ts";
import { serves } from "./tree.ts";

const open = { hasOwnLines: true, hasPanel: true, width: 1200, height: 760 } as const;
const summary = (viewer: Page) => viewer.locator(".save summary");

/** The file that a choice of the button gives. */
async function saved(viewer: Page, kind: "png" | "svg"): Promise<{ name: string; bytes: Buffer }> {
  await summary(viewer).click();
  const [download] = await Promise.all([viewer.waitForEvent("download"), viewer.getByRole("button", { name: FIGURE.kinds[kind] }).click()]);
  return { name: download.suggestedFilename(), bytes: await readFile(await download.path()) };
}

/** What a program reads of an SVG: its circles, texts and lines, each at its place in the picture or on the sheet. */
const readSvg = (viewer: Page, svg: string) => viewer.evaluate((svg) => {
  const file = new DOMParser().parseFromString(svg, "image/svg+xml");
  if (file.querySelector("parsererror") !== null) throw new Error(file.documentElement.textContent);
  const root = file.documentElement as unknown as SVGSVGElement;
  const numbers = (one: Element, ...names: string[]): number[] => names.map((name) => Number(one.getAttribute(name)));
  const picture = root.querySelector("svg")!;
  const isSeen = (one: Element): boolean => Number(one.getAttribute("opacity") ?? 1) >= 0.5;
  const texts = [...root.children].filter(({ tagName }) => tagName === "text").map((one) => {
    const [x, y, wide] = numbers(one, "x", "y", "textLength") as [number, number, number];
    return { text: one.textContent, from: x - wide / 2, to: x + wide / 2, y };
  });
  return {
    size: numbers(root, "width", "height"), ground: root.querySelector("rect")!.getAttribute("fill"), title: root.querySelector("title")!.textContent,
    picture: numbers(picture, "x", "y", "width", "height"),
    // What is less than half there on its way to another zoom is not counted as seen.
    regions: [...picture.querySelectorAll(".regions > g")].filter(isSeen).map(({ lastElementChild: one }) =>
      ({ at: numbers(one!, "cx", "cy", "r"), stroke: one!.getAttribute("stroke")!, isPlain: Number(one!.getAttribute("stroke-width")) > 1.4 && !one!.hasAttribute("stroke-dasharray") })),
    nodes: [...picture.querySelectorAll(".nodes > circle")].filter(isSeen).map((one) => numbers(one, "cx", "cy", "r")),
    // Also those that are nearly gone: a line can end there.
    edges: [...picture.querySelectorAll(".regions > g"), ...picture.querySelectorAll(".nodes > circle")].map((one) => numbers(one.lastElementChild ?? one, "cx", "cy", "r")) as [number, number, number][],
    lines: [...picture.querySelectorAll(".lines path[stroke-width]")].map((one) => one.getAttribute("d")!.match(/-?[\d.]+/g)!.map(Number)),
    labels: [...picture.querySelectorAll(".labels > g")].map((one) => [...one.children].filter(({ tagName }) => tagName === "text").map(({ textContent }) => textContent)),
    places: [...picture.querySelectorAll(".labels text")].map((one) => numbers(one, "x", "y")),
    amounts: [...picture.querySelectorAll(".amounts text")].map(({ textContent }) => textContent.replaceAll("\u00a0", " ")),
    texts, marks: [...root.children].filter(({ tagName }) => tagName === "circle").map((one) => ({ at: numbers(one, "cx", "cy", "r"), fill: one.getAttribute("fill") })),
  };
}, svg);
/** The texts of a sheet as one, whatever its lines are. */
const said = (texts: readonly { readonly text: string }[]): string => texts.map(({ text }) => text).join(" ");
const near = (a: readonly number[], b: readonly number[], by = 0.02): boolean => a.length === b.length && a.every((value, i) => Math.abs(value - b[i]!) <= by);

test("the figure has the groups, the nodes, the names and the counts that are on the screen, and the whole caption, black on white in a dark viewer", async ({ viewer, server }) => {
  for (const [name, entity, theme] of [["full", null, "dark"], ["full", { kind: "region", id: 1 }, "dark"], ["meeting", null, "light"], ["directed", { kind: "region", id: 2 }, "dark"]] as const) {
    await drawn(viewer, server, name, { ...open, theme });
    await select(viewer, entity);
    await atRest(viewer);
    const what = `${name}, ${entity?.id ?? "all"}, ${theme}`;
    const screen = await viewer.evaluate(() => {
      const { regions, nodes, labels, plates, lines, selected } = window.map.shown;
      return { size: window.map.size, title: window.map.source.about.metadata.name, regions, nodes, labels: labels.map(({ says }) => says), plates: plates.map(({ text }) => text), lines: lines.length, rings: selected === null ? 0 : 1 };
    });
    const caption = (await viewer.locator(".caption").textContent())!;
    const { name: file, bytes } = await saved(viewer, "svg");
    expect(file, what).toMatch(/^[\w.-]+-map\.svg$/);
    const figure = await readSvg(viewer, bytes.toString());
    expect(figure.title, what).toBe(screen.title);
    expect(figure.ground, what).toBe("#ffffff");
    expect(figure.picture.slice(2), what).toEqual([screen.size.width, screen.size.height]);
    // Each disc of the screen is one of the figure, at its place and of its size, and there is no other one.
    for (const { id, x, y, r } of screen.regions) expect(figure.regions.some(({ at }) => near(at, [x, y, r])), `${what}: region ${id} at ${[x, y, r].join()}`).toBe(true);
    expect(figure.regions.length, what).toBe(screen.regions.length);
    for (const { id, x, y } of screen.nodes) expect(figure.nodes.some(([cx, cy]) => near([cx!, cy!], [x, y])), `${what}: node ${id}`).toBe(true);
    expect(figure.nodes.length, what).toBe(screen.nodes.length);
    expect(figure.labels, what).toEqual(screen.labels);
    expect(figure.amounts, what).toEqual(screen.plates);
    if (entity === null) {
      expect(figure.lines.length, what).toBeGreaterThanOrEqual(screen.lines);
      // A line goes from an edge to an edge, never from a middle.
      for (const [x, y] of figure.lines) expect(Math.min(...figure.edges.map(([cx, cy, r]) => Math.abs(Math.hypot(x! - cx, y! - cy) - r))), `${what}: a line from ${x}, ${y}`).toBeLessThan(0.1);
    }
    // The whole caption, also what the narrow line of the screen cuts; the colour is said here, since no choice is beside it.
    const text = said(figure.texts).replace(/ ·( |$)/g, "$1");
    for (const part of caption.split(" · ")) if (!part.startsWith("the panel lists")) expect(text, what).toContain(part);
    expect(text, what).toContain(CAPTION.level(1));
    // All words are inside the sheet, one under the other.
    for (const { text, from, to, y } of figure.texts) expect(from >= 0 && to <= figure.size[0]! && y <= figure.size[1]!, `${what}: ${text}`).toBe(true);
    for (const colour of bytes.toString().match(/#[0-9a-f]{3,6}\b/g)!) expect(colour, "a hue of the light theme, or black and white").toMatch(/^#(?:000|fff|000000|ffffff|[0-9a-f]{6})$/);
  }
});

test("the key of the colour is in the figure with the counts of the panel, and names that a file could turn into elements stay text", async ({ viewer, server }) => {
  const { arrays } = await dumpOf("full") as unknown as { arrays: Record<string, bigint[]> };
  await drawn(viewer, server, "full", open);
  // A layer of numbers has its unit, and its counts are no part of its steps.
  await viewer.getByRole("combobox", { name: COLOUR.choice }).selectOption({ label: COLOUR.layer("layer l1") });
  await atRest(viewer);
  const ofNumbers = said((await readSvg(viewer, (await saved(viewer, "svg")).bytes.toString())).texts);
  expect(ofNumbers).toContain("Colour: layer l1 (EUR), nodes of the whole map: 0 to 9: 4 (9 %) 10 to 94: 23 (49 %) from 95: 20 (43 %)");
  await viewer.getByRole("combobox", { name: COLOUR.choice }).selectOption({ label: COLOUR.layer("layer l11") });
  for (const id of [0, 2]) {
    await select(viewer, id === 0 ? null : { kind: "region", id });
    await atRest(viewer);
    const { texts, marks } = await readSvg(viewer, (await saved(viewer, "svg")).bytes.toString());
    const text = said(texts);
    expect(text).toContain(FIGURE.key(COLOUR.layer("layer l11"), undefined, id !== 0));
    const [bank, exchange, empty] = [0, 1, 2].map((kind) => Number(arrays["layers.l11.hist"]![3 * id + kind]));
    for (const [name, count] of [["bank", bank], ["exchange", exchange], [COLOUR.noName, empty], [COLOUR.none, Number(arrays["regions.nodes"]![id]) - Number(arrays["layers.l11.region.count"]![id])]]) expect(text).toContain(`${name}: ${count} (`);
    expect(marks.map(({ fill }) => fill === "none")).toEqual([false, false, false, true]);
    expect(new Set(marks.map(({ fill }) => fill)).size).toBe(4);
  }

  await serves(server, GROUPS, { map: "<b>&\u202e]]> \u0001 x\ufffe\uffff", groups: { 1: "<script>alert(1)</script>", 2: '"&amp;"', 3: "a\uffffb" } });
  await drawn(viewer, server, "meeting", open);
  const { name, bytes } = await saved(viewer, "svg");
  expect(name).toBe("b-x-map.svg");
  const { labels, title } = await readSvg(viewer, bytes.toString());
  expect(labels.flat()).toEqual(expect.arrayContaining(["<scrip…ipt>", '"&amp;"']));
  expect(title).toContain("<b>&");
  // What XML cannot have is another character, and the file opens.
  expect(title).toContain("x\ufffd\ufffd");
});

/** Groups whose areas are as their nodes, as a layout makes them, and in the largest one two more. */
const AREA = 0.2 ** 2 / 4_000;
const GROUPS: Graph = {
  nodes: 5_250, maxZoom: 6,
  regions: [
    { parent: 0, x: 0.3, y: 0.5, r: 0.2, from: 0, to: 4_000 }, { parent: 0, x: 0.65, y: 0.5, r: Math.sqrt(1_000 * AREA), from: 4_000, to: 5_000 }, { parent: 0, x: 0.85, y: 0.5, r: Math.sqrt(250 * AREA), from: 5_000, to: 5_250 },
    { parent: 1, x: 0.22, y: 0.5, r: 0.08, from: 0, to: 2_000 }, { parent: 1, x: 0.4, y: 0.5, r: 0.04, from: 2_000, to: 2_500 },
  ],
  links: [[0, 4_000], [1, 5_000], [2_000, 1]],
};

test("the scale has the area of a group for its nodes, of the groups that one looks at, and a map with other areas has none", async ({ viewer, server }) => {
  await serves(server, GROUPS);
  await drawn(viewer, server, "meeting", { ...open, height: 900 });
  const scaleNow = async (): Promise<{ text: string; circles: { r: number; nodes: number }[]; k: number }> => {
    const { texts, marks } = await readSvg(viewer, (await saved(viewer, "svg")).bytes.toString());
    const amounts = texts.map(({ text }) => /^([\d,]+) nodes$/.exec(text)?.[1]).filter((n) => n !== undefined).map((n) => Number(n.replaceAll(",", "")));
    // The first count is that of the whole map, at the end of the caption or alone.
    return { text: said(texts), circles: marks.map(({ at: [, , r] }, i) => ({ r: r!, nodes: amounts[i]! })), k: await viewer.evaluate(() => 256 * 2 ** window.map.state.camera.zoom) };
  };
  const top = await scaleNow();
  expect(top.text).toContain(FIGURE.scale(null));
  expect(top.circles.length).toBe(2);
  for (const { r, nodes } of top.circles) expect(r).toBeCloseTo(Math.sqrt(nodes * AREA) * top.k, 1);
  // Inside a group a circle of the same size has other nodes.
  await moved(viewer, { x: 0.3, y: 0.5, zoom: 3 });
  const inside = await scaleNow();
  expect(inside.text).toContain("Size of the groups in the group of 0:");
  for (const { r, nodes } of inside.circles) expect(r).toBeCloseTo(Math.sqrt(nodes * 0.08 ** 2 / 2_000) * inside.k, 1);

  await serves(server, { ...GROUPS, regions: GROUPS.regions.map((one, i) => (i === 2 ? { ...one, r: 1.1 * one.r } : one)) });
  await drawn(viewer, server, "meeting", { ...open, height: 900 });
  expect((await scaleNow()).text).not.toContain("Size of the groups");
});

test("what is said of a picture is that of its own view, however the map moves until the picture is made", async ({ viewer, server }) => {
  await serves(server, GROUPS);
  await drawn(viewer, server, "meeting", { ...open, height: 900 });
  await viewer.evaluate(() => {
    const create = URL.createObjectURL.bind(URL);
    Object.assign(window, { made: [] as Promise<string>[] });
    URL.createObjectURL = (blob: Blob) => {
      if (blob.type === "image/svg+xml") (window as unknown as { made: Promise<string>[] }).made.push(blob.text());
      return create(blob);
    };
  });
  const lastMade = (): Promise<string> => viewer.evaluate(() => (window as unknown as { made: Promise<string>[] }).made.at(-1)!);
  /** The sheet of the view as it is at rest now. */
  const atThisView = async (): ReturnType<typeof readSvg> => {
    await atRest(viewer);
    return readSvg(viewer, (await saved(viewer, "svg")).bytes.toString());
  };
  // The view moves while the fonts are read.
  const fonts = Promise.withResolvers<void>();
  const isAsked = Promise.withResolvers<void>();
  await viewer.route("**/*.woff2", async (route) => {
    isAsked.resolve();
    await fonts.promise;
    await route.continue();
  });
  const first = await atThisView();
  await summary(viewer).click();
  const downloading = viewer.waitForEvent("download");
  await viewer.getByRole("button", { name: FIGURE.kinds.png }).click();
  await isAsked.promise;
  await moved(viewer, { x: 0.3, y: 0.5, zoom: 3 });
  fonts.resolve();
  await downloading;
  const later = await readSvg(viewer, await lastMade());
  expect(later).not.toEqual(first);
  expect(later).toEqual(await atThisView());

  // The view moved, and its picture is not there yet: to other tiles, and to a place of the same ones.
  for (const camera of [{ x: 0.4, y: 0.5, zoom: 2.5 }, { x: 0.41, y: 0.5, zoom: 2.5 }]) {
    const [download] = await Promise.all([viewer.waitForEvent("download"), viewer.evaluate(([name, camera]) => {
      window.map.set({ camera }, "move");
      [...document.querySelector("div")!.shadowRoot!.querySelectorAll<HTMLButtonElement>(".save button")].find(({ textContent }) => textContent === name)!.click();
    }, [FIGURE.kinds.svg, camera] as const)]);
    expect(await readSvg(viewer, (await readFile(await download.path())).toString())).toEqual(await atThisView());
  }
});

test("a font that could not be read is read again by the next picture, and a drawing that fails is said to be so", async ({ viewer, server }) => {
  await drawn(viewer, server, "full", open);
  for (const fails of [(route: Route) => route.abort(), (route: Route) => route.fulfill({ status: 503, body: "no font" })]) {
    await viewer.route("**/*.woff2", fails);
    await summary(viewer).click();
    await viewer.getByRole("button", { name: FIGURE.kinds.png }).click();
    await expect(viewer.locator(".notices .said")).toContainText(NOTICE.unread);
    await viewer.evaluate(() => window.map.set({ notice: null }, "move"));
    await expect(viewer.locator(".notices .said")).toHaveCount(0);
    await viewer.unroute("**/*.woff2", fails);
  }
  await viewer.evaluate(() => { window.map.figure = () => { throw new Error("no drawing"); }; });
  await summary(viewer).click();
  const [logged] = await Promise.all([viewer.waitForEvent("console", (message) => message.type() === "error"), viewer.getByRole("button", { name: FIGURE.kinds.svg }).click()]);
  expect(await logged.args()[0]!.evaluate((e: Error) => e.message)).toBe("no drawing");
  await expect(viewer.locator(".notices .said")).toContainText(NOTICE.noFigure);
  await viewer.evaluate(() => { delete (window.map as Partial<typeof window.map>).figure; });
  expect((await saved(viewer, "png")).name).toBe("test-graph-map.png");
});

test("the picture is the drawing at twice its size, with the fonts of the page in it, and a view that moves is saved where it comes to rest", async ({ viewer, server }) => {
  await drawn(viewer, server, "full", { ...open, motion: true });
  await viewer.evaluate(() => {
    const create = URL.createObjectURL.bind(URL);
    Object.assign(window, { made: [] as Promise<string>[] });
    URL.createObjectURL = (blob: Blob) => {
      if (blob.type === "image/svg+xml") (window as unknown as { made: Promise<string>[] }).made.push(blob.text());
      return create(blob);
    };
  });
  // The choice comes while the view flies.
  await summary(viewer).click();
  const [download] = await Promise.all([viewer.waitForEvent("download"), viewer.evaluate((name) => {
    window.map.set({ goal: { x: 0.4, y: 0.4, zoom: 2.2 } }, "step");
    [...document.querySelector("div")!.shadowRoot!.querySelectorAll<HTMLButtonElement>(".save button")].find(({ textContent }) => textContent === name)!.click();
  }, FIGURE.kinds.png)]);
  expect(download.suggestedFilename()).toBe("test-graph-map.png");
  const png = await readFile(await download.path());
  const svg = await viewer.evaluate(async () => (window as unknown as { made: Promise<string>[] }).made[0]!);
  expect(svg.match(/@font-face\{font-family:"(Inter|JetBrains Mono)";[^}]*url\(data:[^)]{10000,}\)/g)).toHaveLength(2);
  const { size, picture, regions } = await readSvg(viewer, svg);
  expect(regions.length).toBeGreaterThan(0);
  const seen = await viewer.evaluate(() => window.map.shown.regions.map(({ x, y, r }) => [x, y, r]));
  for (const at of seen) expect(regions.some((one) => near(one.at, at))).toBe(true);
  // The outline of each group is in the picture, in its colour.
  const points = regions.filter(({ isPlain }) => isPlain).map(({ at: [x, y, r], stroke }) => ({ at: [2 * (picture[0]! + x! - r!), 2 * (picture[1]! + y!)] as [number, number], stroke }))
    .filter(({ at: [x] }) => x > 2 * picture[0]! + 4 && x < 2 * size[0]!);
  expect(points.length).toBeGreaterThan(0);
  const read = await viewer.evaluate(async ([png, points]) => {
    const image = await createImageBitmap(await (await fetch(`data:image/png;base64,${png}`)).blob());
    const on = new OffscreenCanvas(image.width, image.height).getContext("2d")!;
    on.drawImage(image, 0, 0);
    return { size: [image.width, image.height], corner: [...on.getImageData(2, 2, 1, 1).data], colours: points.map(([x, y]) => [...on.getImageData(Math.round(x), Math.round(y), 1, 1).data]) };
  }, [png.toString("base64"), points.map(({ at }) => at)] as const);
  expect(read.size).toEqual(size.map((side) => Math.ceil(2 * side)));
  expect(read.corner).toEqual([255, 255, 255, 255]);
  const isHue = ({ stroke }: { stroke: string }, i: number): boolean => near(read.colours[i]!.slice(0, 3), [1, 3, 5].map((from) => parseInt(stroke.slice(from, from + 2), 16)), 25);
  // One may lie under a label or a line.
  expect(points.filter(isHue).length).toBeGreaterThanOrEqual(Math.ceil(0.7 * points.length));
});

test("the button is used by the keyboard alone, and a figure that cannot be made is said to be so", async ({ viewer, server }) => {
  await drawn(viewer, server, "full", open);
  const menu = viewer.locator(".save");
  await summary(viewer).focus();
  await viewer.keyboard.press("Enter");
  await expect(menu).toHaveAttribute("open", "");
  await viewer.keyboard.press("Tab");
  await expect(viewer.getByRole("button", { name: FIGURE.kinds.png })).toBeFocused();
  await viewer.keyboard.press("Escape");
  await expect(menu).not.toHaveAttribute("open");
  await expect(summary(viewer)).toBeFocused();
  // Esc closed the menu, and not what is selected.
  await select(viewer, { kind: "region", id: 1 });
  await summary(viewer).click();
  await viewer.locator(".panel h2").click();
  await expect(menu).not.toHaveAttribute("open");
  expect(await selection(viewer)).toEqual({ kind: "region", id: 1 });

  await viewer.evaluate(() => { HTMLCanvasElement.prototype.toBlob = (back) => back(null); });
  await summary(viewer).click();
  await viewer.getByRole("button", { name: FIGURE.kinds.png }).click();
  await expect(viewer.locator(".notices .said")).toContainText(NOTICE.noFigure);
  // The drawing needs no picture.
  expect((await saved(viewer, "svg")).name).toBe("test-graph-map.svg");
});
