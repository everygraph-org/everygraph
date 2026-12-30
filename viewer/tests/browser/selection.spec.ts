// SPDX-License-Identifier: Apache-2.0 OR MIT
// What is selected, and what is under the pointer: its lines, its markers on the border, the
// caption and the panel, each amount against the file.

import { expect, type Page } from "@playwright/test";
import { contrast } from "../../src/draw/contrast.ts";
import { overlap, type Box } from "../../src/draw/markers.ts";
import type { Entity, LinkChoice, ViewState } from "../../src/view/view.ts";
import { BAR, CAPTION, PANEL, written } from "../../src/words.ts";
import { graphFile } from "../graph-file.ts";
import { answerRange, type Server } from "../server.ts";
import { counted } from "../unit/expected.ts";
import type { Graph } from "../unit/graph.ts";
import { atRest, colours, drawn, moved, select, selection, text } from "./map.ts";
import { test } from "./page.ts";
import { serves } from "./tree.ts";

/** Any map of the server is then this file. */
const answersWith = (server: Server, map: Buffer): void => {
  server.answer = (request, response) => answerRange(request, response, map);
};
/** The part of the element, which is in a shadow root that the locators of Playwright look into. */
const PANEL_OF = ".panel";

/** Selects, and waits until the names of what it is joined to are there, and the panel. */
async function selected(viewer: Page, entity: Entity | null): Promise<void> {
  await select(viewer, entity);
  if (entity !== null) {
    const panel = viewer.locator(PANEL_OF);
    if (!(await panel.isVisible())) await viewer.locator(".toggle").click();
    await expect(panel).toBeVisible();
  }
  await atRest(viewer);
}
interface End { name: string; isNode: boolean; where: string; amount: string; part: number }
interface Found {
  isHere: boolean; total: string; unlisted: string; dashes: number; lines: number;
  ends: End[];
  markers: (Box & { text: string; name: string; called: string | null; amount: string })[];
  width: number; height: number;
}
const found = (viewer: Page): Promise<Found> => viewer.evaluate(() => {
  const { shown: { selected }, size } = window.map;
  const { isHere, total, unlisted, dashes, lines, ends, markers } = selected!;
  const nameOf = ({ kind, id }: { kind: string; id: number }): string => `${kind} ${id}`;
  return {
    isHere, total: String(total?.amount), unlisted: String(unlisted.amount), dashes, lines: lines.length, ...size,
    ends: ends.map(({ name, isNode, where, amount, part }) => ({ name: nameOf(name), isNode, where, amount: String(amount), part })),
    markers: markers!.map(({ entity, called, end, text, left, top, width, height }) => ({
      text, left, top, width, height, name: nameOf(entity), called: called.name, amount: String(end?.amount),
    })),
  };
});
/** Of whole numbers. */
const sum = (amounts: readonly string[]): number => amounts.reduce((sum, amount) => sum + Number(amount), 0);
const rows = async (viewer: Page): Promise<[string, string][]> =>
  (await viewer.locator(`${PANEL_OF} .row`).all()).reduce<Promise<[string, string][]>>(async (all, row) =>
    [...await all, [await row.locator(".name").innerText(), await row.locator(".amount").innerText()]], Promise.resolve([]));

const FAR = 60;
/** How many links the hub has to each of the regions around it: no two of the first ones alike. */
const linksTo = (i: number): number => 1 + ((i * 7) % 40);
/** A region of ten nodes in the middle, joined to sixty of four nodes around it; the first node of it has links to all of them. */
const WHEEL: Graph = {
  nodes: 10 + 4 * FAR, maxZoom: 6,
  regions: [
    { parent: 0, x: 0.5, y: 0.5, r: 0.05, from: 0, to: 10 },
    ...Array.from({ length: FAR }, (_, i) => {
      const [t, away] = [2 * Math.PI * i / FAR, i % 2 === 0 ? 0.3 : 0.4];
      return { parent: 0, x: 0.5 + away * Math.cos(t), y: 0.5 + away * Math.sin(t), r: 0.014, from: 10 + 4 * i, to: 14 + 4 * i };
    }),
  ],
  // Each node of the region with one of the next one, until there are as many as are asked for.
  links: Array.from({ length: FAR }, (_, i) => Array.from({ length: linksTo(i) }, (_, n) => [Math.floor(n / 4), 10 + 4 * i + (n % 4)] as const)).flat(),
  place(node) {
    if (node < 10) return [0.5 + 0.03 * Math.cos(node), 0.5 + 0.03 * Math.sin(node)];
    const { x, y } = WHEEL.regions[1 + Math.floor((node - 10) / 4)]!;
    return [x + 0.007 * Math.cos(node * Math.PI / 2), y + 0.007 * Math.sin(node * Math.PI / 2)];
  },
};
const TOTAL = Array.from({ length: FAR }, (_, i) => linksTo(i)).reduce((a, b) => a + b);

test("the ends of a selection outside the view have markers on the border, at most one for each 320 px, and all amounts add up", async ({ viewer, server }) => {
  await serves(server, WHEEL);
  for (const [width, height, zoom] of [[900, 700, 3], [1500, 900, 3.6], [420, 760, 3], [1300, 820, 2.1]] as const) {
    await drawn(viewer, server, "meeting", { hasOwnLines: true, width, height });
    for (const [entity, total] of [
      [{ kind: "region", id: 1 }, TOTAL], [{ kind: "node", id: 0 }, Array.from({ length: FAR }, (_, i) => Math.min(linksTo(i), 4)).reduce((a, b) => a + b)],
    ] as const) {
      await selected(viewer, entity);
      await moved(viewer, { x: 0.5, y: 0.5, zoom });
      const all = await found(viewer);
      const what = `${entity.kind} at ${width} x ${height}`;
      const { markers, ends, width: wide, height: high } = all;
      expect(all.total, what).toBe(String(total));
      const [here, away] = ["here", "away"].map((where) => ends.filter((end) => end.where === where)) as [End[], End[]];
      expect(away.length, what).toBeGreaterThan(markers.length);
      // As many as there is room for, the strongest first; near by all but 5 % is in the view.
      expect(markers.length, what).toBeGreaterThan(0);
      expect(markers.length, what).toBeLessThanOrEqual(Math.floor(2 * (wide + high) / 320));
      expect(markers.map(({ amount }) => amount), what).toEqual(away.slice(0, markers.length).map(({ amount }) => amount));
      const said = sum([...here, ...away.slice(0, markers.length)].map(({ amount }) => amount));
      if (markers.length < Math.floor(2 * (wide + high) / 320)) expect(said / total).toBeGreaterThanOrEqual(0.95);
      // Each at the border and whole, and none on another one.
      for (const [i, box] of markers.entries()) {
        const { left, top, width, height, text, called, amount } = box;
        expect(Math.min(left, top, wide - left - width, high - top - height), `${what}: ${text}`).toBeCloseTo(8, 3);
        expect(text).toBe(`${called}  ${written(BigInt(amount))}`);
        expect(markers.slice(0, i).some((other) => overlap(box, other)), `${what}: ${text}`).toBe(false);
      }
      // What is drawn, at the border and in the panel alone is all of it.
      const [drawnSum, marked] = [sum(here.map(({ amount }) => amount)), sum(markers.map(({ amount }) => amount))];
      const amounts = [
        `${CAPTION.first} · One ${entity.kind === "node" ? "node" : "group"} selected${CAPTION.leaving(`${written(total)} links`, false)}`,
        ...(here.length > 0 ? [CAPTION.here(written(drawnSum), drawnSum === 1, here.filter(({ isNode }) => !isNode).length, here.filter(({ isNode }) => isNode).length)] : []),
        CAPTION.markers(markers.length, written(marked)), CAPTION.listed(written(total - drawnSum - marked)),
      ];
      expect((await text(viewer, ".caption"))!.startsWith(amounts.join(" · ")), `${what}: ${await text(viewer, ".caption")}`).toBe(true);
      expect(all.lines, what).toBe(here.length);
      expect(sum(ends.map(({ amount }) => amount)), what).toBe(total);

      // The panel has the strongest ones first, and the rest after some clicks.
      const listed = (await rows(viewer)).slice(entity.kind === "region" ? 1 : 0);
      expect(listed.map(([, amount]) => amount), what).toEqual(ends.slice(0, 10).map(({ amount }) => written(BigInt(amount))));
      await selected(viewer, null);
    }
  }
});

test("the panel lists everything that a region is joined to, and a row goes there", async ({ viewer, server }) => {
  await serves(server, WHEEL);
  await drawn(viewer, server, "meeting", { hasOwnLines: true, width: 1300 });
  await selected(viewer, { kind: "region", id: 1 });
  const panel = viewer.locator(PANEL_OF);
  await expect(panel.locator("h2")).toHaveText("Group of 0");
  await expect(panel.locator(".kind")).toHaveText("Group");
  await expect(panel.locator(".stat")).toHaveText([`${PANEL.within}00 %`, `${PANEL.toOutside}${written(TOTAL)}100 %`]);
  // Its main node is the first row, before those that it is joined to.
  const joined = panel.locator("section", { hasText: PANEL.strongest });
  for (const count of [30, 50, 60]) {
    await panel.locator(".more").click();
    await expect(joined.locator(".row")).toHaveCount(count);
  }
  await expect(panel.locator(".more")).toHaveCount(0);
  await expect(panel.locator(".shown")).toHaveText("Showing 60 of 60 · 100 % of the links");
  const all = (await rows(viewer)).slice(1);
  expect(all.reduce((sum, [, amount]) => sum + Number(amount), 0)).toBe(TOTAL);
  // The strongest of all is the one with 40 links.
  const strongest = Array.from({ length: FAR }, (_, i) => i).find((i) => linksTo(i) === 40)!;
  expect(all[0]).toEqual([String(10 + 4 * strongest), "40"]);
  await joined.locator(".row").first().click();
  await atRest(viewer);
  const { camera } = await viewer.evaluate(() => window.map.state);
  expect(await selection(viewer)).toEqual({ kind: "region", id: strongest + 2 });
  expect(Math.hypot(camera.x - WHEEL.regions[strongest + 1]!.x, camera.y - WHEEL.regions[strongest + 1]!.y)).toBeLessThan(1e-3);
  await panel.locator(".clear").click();
  await expect.poll(() => selection(viewer)).toBeNull();
  await expect(panel.locator(".kind")).toHaveText(PANEL.overview);
});

test("a marker has the name and the amount, and the pointer over it says what it is", async ({ viewer, server }) => {
  const nested: Graph = {
    nodes: 12, maxZoom: 6,
    regions: [
      { parent: 0, x: 0.25, y: 0.5, r: 0.2, from: 0, to: 8 }, { parent: 0, x: 0.75, y: 0.5, r: 0.15, from: 8, to: 12 },
      { parent: 1, x: 0.15, y: 0.5, r: 0.08, from: 0, to: 4 }, { parent: 1, x: 0.35, y: 0.5, r: 0.08, from: 4, to: 8 },
    ],
    links: [[0, 4], [0, 5], [1, 8]], place: (node) => [node < 4 ? 0.15 : node < 8 ? 0.35 : 0.75, 0.45 + 0.02 * (node % 4)],
  };
  await serves(server, nested);
  await drawn(viewer, server, "meeting", { hasOwnLines: true });
  await selected(viewer, { kind: "region", id: 3 });
  await moved(viewer, { x: 0.15, y: 0.5, zoom: 4 });
  const { markers } = await found(viewer);
  expect(markers.map(({ text }) => text)).toEqual(["4  2", "8  1"]);
  const box = await viewer.locator(".gestures").boundingBox();
  const { left, top, width, height } = markers[0]!;
  await viewer.mouse.move(box!.x + left + width / 2, box!.y + top + height / 2);
  await expect(viewer.locator(".gestures")).toHaveAttribute("title", "The group of 4");
  expect((await rows(viewer)).slice(1)).toEqual([["4", "2"], ["8", "1"]]);
  // A name is cut where it has more than 24 characters, whichever way it is read.
  for (const [name, says] of [["\u05d0".repeat(24), "\u05d0".repeat(24)], ["\u05d0".repeat(25), `${"\u05d0".repeat(6)}…${"\u05d0".repeat(4)}`], ["a".repeat(24), null]] as const) {
    await serves(server, nested, { node: (id) => (id === 4 ? name : String(id)) });
    await drawn(viewer, server, "meeting", { hasOwnLines: true });
    await selected(viewer, { kind: "region", id: 3 });
    await moved(viewer, { x: 0.15, y: 0.5, zoom: 4 });
    expect((await found(viewer)).markers[0]!.text).toBe(says === null ? `${name}  2` : `\u2068${says}\u2069  2`);
  }
  // Out of the view, what is selected is itself at the border.
  await moved(viewer, { x: 0.75, y: 0.5, zoom: 4 });
  expect((await found(viewer)).markers.map(({ text }) => text)).toEqual(["0"]);
  expect(await text(viewer, ".caption")).toContain(CAPTION.outside);
});

test("a node has at most 105 lines around it, each other leaf a dash, and the caption says how many", async ({ viewer, server }) => {
  for (const [leaves, shown] of [[60, 60], [106, 106], [300, 300], [100_000, 300]] as const) {
    const star: Graph = {
      nodes: leaves + 1, maxZoom: 6, regions: [{ parent: 0, x: 0.5, y: 0.5, r: 0.45, from: 0, to: leaves + 1 }],
      links: Array.from({ length: leaves }, (_, i) => [0, i + 1] as const),
      place: (node) => (node === 0 ? [0.5, 0.5] : [0.5 + 0.4 * Math.cos(2 * Math.PI * node / shown), 0.5 + 0.4 * Math.sin(2 * Math.PI * node / shown)]),
    };
    // The tiles of a large star have the first of its leaves alone.
    answersWith(server, await graphFile(star, Array(shown + 1).keys()));
    await drawn(viewer, server, "meeting", { hasOwnLines: true, width: 1300 });
    await selected(viewer, { kind: "node", id: 0 });
    const { total, lines, dashes, ends, isHere } = await found(viewer);
    expect([isHere, total, ends.length, lines, dashes], `${leaves} leaves`).toEqual([true, String(leaves), leaves, shown, Math.max(shown - 105, 0)]);
    const caption = (await text(viewer, ".caption"))!;
    expect(caption).toContain(`One node selected: ${written(leaves)} links leave it · ${CAPTION.here(written(shown), false, 0, shown)}`);
    if (shown > 105) expect(caption).toContain(CAPTION.dashes(shown - 105));
    else expect(caption).not.toContain("dash");
    if (leaves > shown) expect(caption).toContain(CAPTION.listed(written(leaves - shown)));
    // One leaf has a whole line, and one that is over has it only beside itself.
    if (shown <= 105) continue;
    const [camera, size] = await viewer.evaluate(() => [window.map.state.camera, window.map.size] as const);
    const k = 256 * 2 ** camera.zoom;
    /** In the middle of the way to a leaf, where the curve is 12 % of it to the right. */
    const inkAt = async (node: number): Promise<number> => {
      const [x, y] = star.place!(node);
      const at = [0.5 + 0.5 * (x - 0.5) - 0.12 * (y - 0.5), 0.5 + 0.5 * (y - 0.5) + 0.12 * (x - 0.5)] as const;
      const [px, py] = [size.width / 2 + (at[0] - camera.x) * k, size.height / 2 + (at[1] - camera.y) * k];
      return (await colours(viewer, [[px, py]]))[0]![0]!;
    };
    const names = ends.map(({ name }) => Number(name.split(" ")[1])).filter((id) => id <= shown);
    for (const [node, isLine] of [[names[0]!, true], [names[104]!, true], [names[105]!, false], [names.at(-1)!, false]] as const) {
      expect(await inkAt(node) > 90, `${node} of ${leaves}`).toBe(isLine);
    }
  }
});

test("the panel lists the links of a node with 262,144 of them", async ({ viewer, server }) => {
  const leaves = 262_144;
  const star: Graph = {
    nodes: leaves + 1, maxZoom: 6, regions: [{ parent: 0, x: 0.5, y: 0.5, r: 0.45, from: 0, to: leaves + 1 }],
    links: Array.from({ length: leaves }, (_, i) => [0, i + 1] as const), place: (node) => (node === 0 ? [0.5, 0.5] : [0.5 + 0.4 * Math.cos(node), 0.5 + 0.4 * Math.sin(node)]),
  };
  const failed: string[] = [];
  viewer.on("pageerror", ({ message }) => failed.push(message));
  answersWith(server, await graphFile(star, Array(100).keys()));
  await drawn(viewer, server, "meeting", { hasOwnLines: true, width: 1300 });
  await selected(viewer, { kind: "node", id: 0 });
  const panel = viewer.locator(PANEL_OF);
  await expect(panel.locator(".stat")).toHaveText([`${PANEL.all}${written(leaves)}`]);
  await expect(panel.locator(".row")).toHaveCount(10);
  await expect(panel.locator(".shown")).toHaveText(`Showing 10 of ${written(leaves)} · under 1 % of the links`);
  await expect(panel.locator(".row .bar i").first()).toHaveAttribute("style", "width: 100%;");
  expect(failed).toEqual([]);
});

test("what the panel, the lines and the markers say of fixtures is what a recount of the file says", async ({ viewer, server }) => {
  const maps = await counted();
  let seen = 0;
  for (const name of ["full", "directed-pairs", "grouped", "uneven"]) {
    const { overview, views } = maps.get(`${name}.egmap`)!;
    await drawn(viewer, server, name, { hasOwnLines: true });
    await viewer.locator(".toggle").click();
    await atRest(viewer);
    const top = await viewer.evaluate(() => {
      const { groups, links } = window.map.overview!;
      const { inside, between, strongest } = links!;
      const nameOf = ({ name: { kind, id } }: (typeof groups)[number] | (typeof strongest)[number]["ends"][number]): string => `${kind} ${id}`;
      return {
        groups: groups.map((group) => [nameOf(group), group.nodes]), inside: String(inside.amount), between: String(between.amount),
        most: strongest.map(({ ends: [a, b] }) => [nameOf(a), nameOf(b)]),
      };
    });
    const { groups, inside, between, most } = overview;
    expect(top, name).toEqual({ groups, inside, between, most: most.map(([a, b]) => [a, b]) });
    await expect(viewer.locator(`${PANEL_OF} .row`)).toHaveCount(Math.min(groups.length, 6) + most.length);
    for (const { view: { x, y, zoom }, things } of views.filter(({ view, things }) => things !== undefined && view.width === 900).slice(0, 3)) {
      for (const { thing, total, unlisted, ends } of things!) {
        const [kind, id] = thing.split(" ") as ["region" | "node", string];
        await selected(viewer, { kind, id: Number(id) });
        await moved(viewer, { x, y, zoom });
        const is = await found(viewer);
        expect([is.total, is.unlisted], `${name}, ${thing}`).toEqual([total, unlisted]);
        // The view is another one with the panel, and what the links lead to depends on it for a node.
        if (kind === "region") {
          const order = (a: readonly string[], b: readonly string[]): number => (a[0]! < b[0]! ? -1 : 1);
          expect(is.ends.map(({ name, amount }) => [name, amount]).sort(order)).toEqual(ends.map(([name, , amount]) => [name, String(amount)]).sort(order));
        } else expect(is.ends.reduce((sum, { amount }) => sum + BigInt(amount), 0n)).toBe(BigInt(total));
        seen++;
      }
    }
    await selected(viewer, null);
  }
  expect(seen).toBeGreaterThan(20);
});

test("links are drawn always, for the selection only, or not at all, and the caption says which", async ({ viewer, server }) => {
  await drawn(viewer, server, "grouped", { hasOwnLines: true, width: 1300 });
  const lines = (): Promise<number> => viewer.evaluate(() => window.map.shown.lines.length);
  await viewer.locator(".toggle").click();
  await atRest(viewer);
  const all = await lines();
  expect(all).toBeGreaterThan(0);
  const drawnFor = async (choice: LinkChoice, entity: Entity | null) => {
    await viewer.getByLabel(BAR.links).selectOption(BAR.choices[choice]);
    await selected(viewer, entity);
    return { lines: await lines(), plates: await viewer.evaluate(() => window.map.shown.plates.length), caption: (await text(viewer, ".caption"))! };
  };
  const region = { kind: "region", id: 1 } as const;
  const none = await drawnFor("none", null);
  expect([none.lines, none.plates]).toEqual([0, 0]);
  expect(none.caption).toMatch(new RegExp(` · ${CAPTION.hidden} · [\\d,]+ nodes · [\\d,]+ links$`));
  const hidden = await drawnFor("none", region);
  expect([hidden.lines, hidden.plates]).toEqual([0, 0]);
  expect(hidden.caption).toContain("One group selected: ");
  expect(hidden.caption).toMatch(new RegExp(` · ${CAPTION.hidden} · [\\d,]+ nodes · [\\d,]+ links$`));
  const waiting = await drawnFor("selection", null);
  expect(waiting.lines).toBe(0);
  expect(waiting.caption).toMatch(new RegExp(` · ${CAPTION.untilSelected} · [\\d,]+ nodes · [\\d,]+ links$`));
  const own = await drawnFor("selection", region);
  expect(own.lines).toBe(0);
  expect(own.plates).toBeGreaterThan(0);
  expect(own.caption).toContain("on the screen");
  expect(await drawnFor("automatic", null)).toMatchObject({ lines: all });
});

test("the choice of links is in the address of the page", async ({ page, server }) => {
  const url = `${server.url}/viewer.html?map=maps/grouped.egmap`;
  const caption = page.locator(".caption");
  await page.goto(`${url}#links=none`);
  await expect(caption).toContainText(CAPTION.hidden);
  const choice = page.getByLabel(BAR.links);
  await expect(choice).toHaveValue("none");
  await choice.selectOption("selection");
  await expect(caption).toContainText(CAPTION.untilSelected);
  await expect(page).toHaveURL(`${url}#links=selection`);
  await choice.selectOption("automatic");
  await expect(caption).toContainText("connected pairs drawn");
  await expect(page).toHaveURL(url);
  // As when the reader changes the address, or goes back to one.
  await page.evaluate(() => { location.hash = "links=none"; });
  await expect(caption).toContainText(CAPTION.hidden);
});

test("a click selects what is there, and beside everything it clears the selection; a drag and a double click leave it", async ({ viewer, server }) => {
  await serves(server, WHEEL);
  await viewer.clock.install();
  // The panel is closed, and nobody closed it: the map was narrow at first.
  await drawn(viewer, server, "meeting", { hasOwnLines: true, width: 720 });
  await viewer.setViewportSize({ width: 1300, height: 700 });
  await viewer.evaluate(() => { document.querySelector("div")!.style.width = "1300px"; });
  await atRest(viewer);
  const top = (await viewer.locator(".gestures").boundingBox())!.y;
  /** Where a place of the map is on the page. */
  const at = async (x: number, y: number): Promise<[number, number]> => {
    const [camera, size] = await viewer.evaluate(() => [window.map.state.camera, window.map.size] as const);
    const k = 256 * 2 ** camera.zoom;
    return [size.width / 2 + (x - camera.x) * k, top + size.height / 2 + (y - camera.y) * k];
  };
  const zoom = await viewer.evaluate(() => window.map.state.camera.zoom);
  const width = await viewer.evaluate(() => window.map.size.width);
  const middle = await at(0.5, 0.5);
  // Slowly, and the map stays where it is until the second click. The page's clock stands still between
  // the two, and until the panel would have come, so that a busy machine does not make them slower.
  await viewer.clock.pauseAt(await viewer.evaluate(() => Date.now() + 1000));
  await viewer.mouse.click(...middle);
  expect(await selection(viewer)).not.toBeNull();
  await viewer.clock.runFor(250);
  await expect(viewer.locator(PANEL_OF)).toBeHidden();
  await viewer.mouse.down({ clickCount: 2 });
  await viewer.mouse.up({ clickCount: 2 });
  await viewer.clock.runFor(500);
  await expect(viewer.locator(PANEL_OF)).toBeHidden();
  await viewer.clock.resume();
  await atRest(viewer);
  expect(await selection(viewer)).toBeNull();
  expect(await viewer.evaluate(() => window.map.state.camera.zoom)).toBeCloseTo(zoom + 1, 5);
  await viewer.evaluate(() => window.map.set({ camera: window.map.home }, "move"));
  await atRest(viewer);
  await viewer.mouse.move(...middle);
  await viewer.mouse.down();
  await viewer.mouse.move(middle[0] + 30, middle[1]);
  await viewer.mouse.up();
  await atRest(viewer);
  expect(await selection(viewer)).toBeNull();
  const { x, y } = WHEEL.regions[5]!;
  await viewer.mouse.click(...await at(x, y));
  expect(await selection(viewer)).toMatchObject({ kind: "region", id: 6 });
  // The panel comes after the time of a second click, and what was in the view stays in it.
  await expect(viewer.locator(PANEL_OF)).toBeVisible();
  await expect.poll(() => viewer.evaluate(() => window.map.size.width)).toBeLessThan(width);
  await atRest(viewer);
  // A double click whose first one moved leaves what is selected then, not what was before an earlier click.
  await select(viewer, { kind: "region", id: 1 });
  await viewer.mouse.move(...await at(x, y));
  const [left, over] = await at(x, y);
  await viewer.mouse.down();
  await viewer.mouse.move(left + 30, over);
  await viewer.mouse.move(left, over);
  await viewer.mouse.up();
  await viewer.mouse.down({ clickCount: 2 });
  await viewer.mouse.up({ clickCount: 2 });
  await atRest(viewer);
  expect(await selection(viewer)).toMatchObject({ kind: "region", id: 1 });
  await viewer.evaluate(() => window.map.set({ camera: window.map.home }, "move"));
  await atRest(viewer);
  await viewer.mouse.click(...await at(0.86, 0.14));
  expect(await selection(viewer)).toBeNull();
});

test("in a narrow map the panel does not come over what was selected, but when it is asked for", async ({ viewer, server }) => {
  await serves(server, WHEEL);
  await viewer.clock.install();
  await drawn(viewer, server, "meeting", { hasOwnLines: true, width: 720 });
  await select(viewer, { kind: "region", id: 1 });
  await viewer.clock.runFor(1000);
  await expect(viewer.locator(PANEL_OF)).toBeHidden();
  await viewer.locator(".toggle").click();
  await expect(viewer.locator(`${PANEL_OF} h2`)).toHaveText("Group of 0");
  expect(await viewer.evaluate(() => window.map.size.width)).toBe(720);
});

test("the panel leaves the view where the reader brought it: later, when the map gets another width, and at the end of a flight", async ({ viewer, server }) => {
  await serves(server, WHEEL);
  await drawn(viewer, server, "meeting", { hasOwnLines: true, width: 600 });
  const toggle = viewer.locator(".toggle");
  await moved(viewer, { x: 0.5, y: 0.5, zoom: 2 });
  // Here the panel lies over the map, which keeps its width.
  for (let i = 0; i < 2; i++) await toggle.click();
  const there = await moved(viewer, { x: 0.3, y: 0.3, zoom: 3 });
  await viewer.evaluate(() => { document.querySelector("div")!.style.width = "640px"; });
  await atRest(viewer);
  expect(await viewer.evaluate(() => [window.map.size.width, window.map.state.camera] as const)).toEqual([640, there]);

  const isAt = async (x: number, y: number, zoom: number): Promise<void> => {
    await atRest(viewer);
    const camera = await viewer.evaluate(() => window.map.state.camera);
    for (const [is, told] of [[camera.x, x], [camera.y, y], [camera.zoom, zoom]] as const) expect(is).toBeCloseTo(told, 6);
  };
  // The page's clock stands still in the flight, so that a slow machine is not over it before the button.
  await viewer.clock.install();
  await drawn(viewer, server, "meeting", { hasOwnLines: true, width: 1300, motion: true });
  const width = await viewer.evaluate(() => window.map.size.width);
  await viewer.clock.pauseAt(await viewer.evaluate(() => Date.now() + 1000));
  await viewer.evaluate(() => window.map.set({ goal: { x: 0.3, y: 0.3, zoom: 4 } }, "step"));
  await viewer.clock.runFor(50);
  await viewer.evaluate(() => {
    if (window.map.state.camera.zoom === 4) throw new Error("the flight is over");
    document.querySelector("div")!.shadowRoot!.querySelector<HTMLElement>(".toggle")!.click();
  });
  await viewer.clock.resume();
  const narrow = 4 + Math.log2((width - 360) / width);
  await isAt(0.3, 0.3, narrow);
  // Twice at once is as if it never was, and once more has the view of before.
  await viewer.evaluate(() => { for (let i = 0; i < 2; i++) document.querySelector("div")!.shadowRoot!.querySelector<HTMLElement>(".toggle")!.click(); });
  await isAt(0.3, 0.3, narrow);
  await toggle.click();
  await isAt(0.3, 0.3, 4);
});

test("under the pointer a region, a node and a band have their links lit, with the amounts of the eight strongest", async ({ viewer, server }) => {
  await serves(server, WHEEL);
  await drawn(viewer, server, "meeting", { hasOwnLines: true });
  const plates = async (pointer: object | null): Promise<string[]> => {
    await viewer.evaluate((pointer) => window.map.set({ pointer } as never, "move"), pointer);
    await atRest(viewer);
    return viewer.evaluate(() => window.map.shown.plates.map(({ text }) => text));
  };
  const strongest = (most: number): string[] => Array.from({ length: FAR }, (_, i) => Math.min(linksTo(i), most)).sort((a, b) => b - a).slice(0, 8).map(String);
  expect(await plates({ kind: "region", id: 1 })).toEqual(strongest(40));
  expect(await plates({ kind: "node", id: 0 })).toEqual(strongest(4));
  // The band that the pointer is on has its own.
  const [line, at] = await viewer.evaluate(() => {
    const { shown: { lines }, state: { camera }, size } = window.map;
    const { ends: [a, b], bow, amount } = lines.at(-1)!;
    const k = 256 * 2 ** camera.zoom;
    const [x, y] = [(a.x + b.x) / 2 - bow * (b.y - a.y), (a.y + b.y) / 2 + bow * (b.x - a.x)];
    return [{ a: a.id, b: b.id, amount: String(amount) }, [size.width / 2 + (x - camera.x) * k, size.height / 2 + (y - camera.y) * k]] as const;
  });
  expect([line.a, Number(line.amount)]).toEqual([1, linksTo(line.b - 2)]);
  await plates(null);
  await viewer.mouse.move(at[0], at[1] + await viewer.evaluate(() => document.querySelector("div")!.shadowRoot!.querySelector(".stage")!.getBoundingClientRect().top));
  await expect.poll(() => viewer.evaluate(() => window.map.shown.plates.map(({ text }) => text))).toEqual([line.amount]);
});

test("no two texts lie on each other: a name under an amount or a marker is not drawn", async ({ viewer, server }) => {
  await serves(server, WHEEL);
  await drawn(viewer, server, "meeting", { hasOwnLines: true, width: 1300 });
  let covered = 0;
  const read = () => viewer.evaluate(() => {
    const { labels, plates } = window.map.shown;
    const box = ({ left, top, width, height }: Box) => ({ left, top, width, height });
    return { labels: labels.map((label) => ({ name: `${label.label.kind} ${label.label.id}`, ...box(label) })), plates: plates.map(box) };
  });
  for (const id of [1, 5, 20]) {
    for (const zoom of [1.2, 2, 3]) {
      await selected(viewer, null);
      const { x, y } = await moved(viewer, { x: 0.5, y: 0.45, zoom });
      const before = await read();
      await selected(viewer, { kind: "region", id });
      await moved(viewer, { x, y, zoom });
      const { labels, plates } = await read();
      for (const [i, plate] of plates.entries()) {
        expect(labels.filter((label) => overlap(label, plate))).toEqual([]);
        expect(plates.slice(0, i).filter((other) => overlap(other, plate))).toEqual([]);
      }
      covered += before.labels.filter((label) => plates.some((plate) => overlap(label, plate))).length;
    }
  }
  expect(covered, "names that an amount or a marker took the place of").toBeGreaterThan(0);
});

test("a selection and a pan read the rows that they need alone, and no list of links whole", async ({ viewer, server }) => {
  const [TOPS, PARTS, NODES] = [40, 10, 20];
  const placeOf = (i: number, n: number, x: number, y: number, r: number): [number, number] => {
    const wide = Math.ceil(Math.sqrt(n));
    return [x + r * (((i % wide) + 0.5) / wide - 0.5) * 1.3, y + r * ((Math.floor(i / wide) + 0.5) / wide - 0.5) * 1.3];
  };
  const tops = Array.from({ length: TOPS }, (_, i) => {
    const [x, y] = placeOf(i, TOPS, 0.5, 0.5, 0.7);
    return { parent: 0, x, y, r: 0.028, from: i * PARTS * NODES, to: (i + 1) * PARTS * NODES };
  });
  const parts = Array.from({ length: TOPS * PARTS }, (_, i) => {
    const top = Math.floor(i / PARTS);
    const [x, y] = placeOf(i % PARTS, PARTS, tops[top]!.x, tops[top]!.y, 0.028);
    return { parent: top + 1, x, y, r: 0.0035, from: i * NODES, to: (i + 1) * NODES };
  });
  const nodes = TOPS * PARTS * NODES;
  const joined = new Set<string>();
  // A sequence that repeats, and joins any two regions.
  for (let i = 0, at = 1; i < 60_000; i++) {
    const a = at = (at * 48_271) % 2_147_483_647;
    const b = at = (at * 48_271) % 2_147_483_647;
    const [u, v] = [a % nodes, i % 3 === 0 ? (a % nodes) + 1 + (b % 30) : b % nodes].sort((a, b) => a - b) as [number, number];
    if (u !== v && v < nodes) joined.add(`${u} ${v}`);
  }
  const graph: Graph = {
    nodes, maxZoom: 6, regions: [...tops, ...parts], links: [...joined].map((pair) => pair.split(" ").map(Number) as [number, number]),
    place: (node) => {
      const { x, y } = parts[Math.floor(node / NODES)]!;
      return placeOf(node % NODES, NODES, x, y, 0.003);
    },
  };
  answersWith(server, await graphFile(graph, Array(200).keys()));
  await drawn(viewer, server, "meeting", { hasOwnLines: true, width: 1300 });
  const arrays = await viewer.evaluate(() => [...window.map.source.about.arrays.values()].map(({ name, offset, length, chunk, count }) => ({ name, offset, length, chunk, count })));
  /** Where each chunk of an array is, from the file. */
  const chunksOf = await viewer.evaluate(async (arrays) => {
    const at = new Map<string, number[]>();
    for (const { name, offset, length, chunk, count } of arrays) {
      const size = 8 * (Math.ceil(count / chunk) + 1);
      const answer = await fetch("/maps/meeting.egmap", { headers: { range: `bytes=${offset + length - size}-${offset + length - 1}` } });
      at.set(name, [...new BigUint64Array(await answer.arrayBuffer())].map((from) => offset + Number(from)));
    }
    return [...at];
  }, arrays).then((all) => new Map(all));
  let last = 0;
  /** Of each array, the chunks that the requests since the last call have a part of. */
  const read = (): Map<string, Set<number>> => {
    const found = new Map<string, Set<number>>();
    for (const { from, to } of server.asked.slice(last)) {
      for (const [name, at] of chunksOf) {
        for (let i = 0; i + 1 < at.length; i++) if (from < at[i + 1]! && at[i]! < to) found.set(name, (found.get(name) ?? new Set()).add(i));
      }
    }
    last = server.asked.length;
    return found;
  };
  /** The chunks that have the row of a list. */
  const rowsOf = async (offsets: string, values: string, row: number): Promise<Set<number>> => {
    const [from, to] = await viewer.evaluate(async ([name, row]) => Array.from(await window.map.source.values(name, row, row + 2), Number), [offsets, row] as const) as [number, number];
    const { chunk } = arrays.find(({ name }) => name === values)!;
    return new Set(Array.from({ length: Math.ceil(to / chunk) - Math.floor(from / chunk) }, (_, i) => Math.floor(from / chunk) + i));
  };
  const all = new Map<string, Set<number>>();
  const LISTS = [["outer.offsets", "outer.regions", "measures.m1.outer"], ["matrix.offsets", "matrix.pairs", "measures.m1.matrix"], ["adjacency.offsets", "adjacency.targets"]] as const;
  const step = async (needed: Partial<Record<string, readonly number[]>>, act: () => Promise<unknown>): Promise<void> => {
    await act();
    const found = read();
    for (const [name, chunks] of found) all.set(name, new Set([...all.get(name) ?? [], ...chunks]));
    for (const [offsets, ...lists] of LISTS) {
      for (const name of lists) {
        const may = new Set<number>();
        for (const row of needed[offsets] ?? []) for (const chunk of await rowsOf(offsets, name, row)) may.add(chunk);
        expect([...found.get(name) ?? []].filter((chunk) => !may.has(chunk)), name).toEqual([]);
      }
    }
    last = server.asked.length;
  };
  // The home view has the matrix of the top, from which it is there.
  await step({ "matrix.offsets": [0], "outer.offsets": [1], "adjacency.offsets": [0] }, () => atRest(viewer));
  const region = TOPS + 1 + 57;
  await step({ "outer.offsets": [region], "matrix.offsets": [6] }, () => selected(viewer, { kind: "region", id: region }));
  expect(all.get("outer.regions")?.size, "its outer row was read").toBeGreaterThan(0);
  const { x, y } = tops[5]!;
  // Near by the regions around that place are open.
  const near = tops.flatMap((top, i) => (Math.hypot(top.x - x, top.y - y) < 0.3 ? [i + 1] : []));
  await step({ "matrix.offsets": near }, () => moved(viewer, { x, y, zoom: 4 }));
  await step({ "matrix.offsets": near }, () => moved(viewer, { x: x + 0.05, y, zoom: 4 }));
  await step({ "matrix.offsets": near, "adjacency.offsets": [100] }, () => selected(viewer, { kind: "node", id: 100 }));
  expect(all.get("adjacency.targets")?.size, "its links were read").toBeGreaterThan(0);
  const large = LISTS.flatMap(([, ...names]) => names).map((name) => [name, all.get(name)?.size ?? 0, chunksOf.get(name)!.length - 1] as const);
  for (const [name, chunks, whole] of large) {
    expect(whole, `${name} has many chunks`).toBeGreaterThanOrEqual(8);
    expect(chunks, `${name}: ${chunks} of ${whole} chunks`).toBeLessThan(whole);
  }
});

test("lines, markers and bars that say something have a contrast of 3 to 1, and with more contrast asked for every line has", async ({ viewer, server }) => {
  const map = await graphFile(WHEEL);
  for (const theme of ["dark", "light"] as const) {
    for (const asked of ["no-preference", "more"] as const) {
      await viewer.emulateMedia({ contrast: asked });
      answersWith(server, map);
      await drawn(viewer, server, "meeting", { hasOwnLines: true, width: 1300, height: 750, theme });
      /** The least contrast to the canvas of these lines, each in the middle of its way. */
      const least = async (which: "lines" | "lit"): Promise<number> => {
        const [canvas, at] = await viewer.evaluate((which) => {
          const { shown: { lines, selected }, state: { camera }, size } = window.map;
          const k = 256 * 2 ** camera.zoom;
          return [[2, 2] as const, (which === "lit" ? selected!.lines : lines).map(({ ends: [a, b], bow }): [number, number] =>
            [size.width / 2 + ((a.x + b.x) / 2 - bow * (b.y - a.y) - camera.x) * k, size.height / 2 + ((a.y + b.y) / 2 + bow * (b.x - a.x) - camera.y) * k])] as const;
        }, which);
        expect(at.length).toBe(FAR);
        // A thin line has its whole ink in one of the pixels around that point.
        const around = at.flatMap(([x, y]) => Array.from({ length: 25 }, (_, i): [number, number] => [x + (i % 5) - 2, y + Math.floor(i / 5) - 2]));
        const [ground, ...all] = (await colours(viewer, [canvas, ...around])).map((colour) => colour.map((c) => c / 255));
        return Math.min(...at.map((_, i) => Math.max(...all.slice(25 * i, 25 * i + 25).map((colour) => contrast(colour, ground!)))));
      };
      const [rest, what] = [await least("lines"), `${theme}, ${asked}`];
      // What is under 3 is the rounding of a colour to 8 bits.
      if (asked === "more") expect(rest, what).toBeGreaterThan(2.9);
      else expect(rest, `${what}: a weak line recedes`).toBeLessThan(2.5);
      await selected(viewer, { kind: "region", id: 1 });
      expect(await least("lit"), what).toBeGreaterThan(2.9);

      // With one of them lit, the others are taken back.
      await selected(viewer, { kind: "region", id: 2 });
      const back = await least("lines");
      if (asked === "more") expect(back, what).toBeGreaterThan(2.9);
      else expect(back, `${what}: the others recede more`).toBeLessThan(rest);

      const [bar, behind, surface, plate, canvas] = await viewer.evaluate(() => {
        const root = document.querySelector("div")!.shadowRoot!;
        const pixel = document.createElement("canvas").getContext("2d", { willReadFrequently: true })!;
        const rgb = (colour: string): number[] => {
          pixel.fillStyle = colour;
          pixel.fillRect(0, 0, 1, 1);
          return [...pixel.getImageData(0, 0, 1, 1).data.slice(0, 3)].map((c) => c / 255);
        };
        const ground = (selector: string): number[] => rgb(getComputedStyle(root.querySelector(selector)!).backgroundColor);
        const token = (name: string): number[] => rgb(getComputedStyle(root.querySelector(".map")!).getPropertyValue(name));
        return [ground(".bar i"), ground(".bar"), ground(".panel"), token("--map-ink"), token("--map-bg")];
      });
      expect(contrast(bar!, behind!), `${what}: the bar`).toBeGreaterThan(3);
      expect(contrast(bar!, surface!), `${what}: the bar`).toBeGreaterThan(3);
      expect(contrast(plate!, canvas!), `${what}: a marker`).toBeGreaterThan(3);
    }
  }
});

test("the caption counts the weak splits when it knows all of them, and no part of them before", async ({ viewer, server }) => {
  await drawn(viewer, server, "full", { hasOwnLines: true, hasPanel: true, width: 1440 });
  await viewer.evaluate(() => {
    const caption = document.querySelector("div")!.shadowRoot!.querySelector(".caption")!;
    const said = [caption.textContent!];
    new MutationObserver(() => void said.push(caption.textContent!)).observe(caption, { childList: true });
    Object.assign(window, { said });
  });
  // The panel knows that of what is selected before the caption asks for the others.
  for (const id of [1, 2, 3]) {
    await select(viewer, { kind: "region", id });
    await atRest(viewer);
  }
  const counts = (await viewer.evaluate(() => (window as unknown as { said: string[] }).said)).flatMap((text) => /\d+ groups? on the screen ha(?:s|ve) a weak split/.exec(text) ?? []);
  expect([...new Set(counts)]).toEqual([CAPTION.weak(5)]);
});

/** Each node of a region with each other one: their lists are in several reads, and no line of the picture needs them while the region is so small. */
const DENSE: Graph = {
  nodes: 64, maxZoom: 6,
  regions: [{ parent: 0, x: 0.3, y: 0.5, r: 0.008, from: 0, to: 60 }, { parent: 0, x: 0.7, y: 0.5, r: 0.2, from: 60, to: 64 }],
  links: Array.from({ length: 60 }, (_, a) => Array.from({ length: a }, (_, b) => [b, a] as const)).flat(),
  place: (node) => (node < 60 ? [0.3 + 0.006 * Math.cos(node), 0.5 + 0.006 * Math.sin(node)] : [0.7 + 0.1 * Math.cos(node), 0.5 + 0.1 * Math.sin(node)]),
};
for (const [entity, graph] of [[{ kind: "region", id: 1 }, WHEEL], [{ kind: "region", id: 40 }, WHEEL], [{ kind: "node", id: 30 }, DENSE]] as const) {
  test(`what one leaves is not waited for, whatever of it never comes: ${entity.kind} ${entity.id}`, async ({ viewer, server }) => {
    const map = await graphFile(graph);
    /** Whether something of it was asked for after so many answers, and got none or an error; then it is left. */
    const isLeft = async (answered: number, there: Partial<ViewState>, gone: Partial<ViewState>, isError: boolean): Promise<boolean> => {
      answersWith(server, map);
      await drawn(viewer, server, "meeting", { hasOwnLines: true, width: 1300 });
      const before = await text(viewer, ".caption");
      const isHeld = new Promise<boolean>((resolve) => {
        server.answer = (request, response) => {
          if (answered-- > 0) return answerRange(request, response, map);
          if (isError) response.writeHead(404).end();
          resolve(true);
        };
      });
      await viewer.evaluate((state) => window.map.set(state, "move"), there);
      if (!await Promise.race([isHeld, atRest(viewer).then(() => new Promise<boolean>((resolve) => { setTimeout(resolve, 0, false); }))])) return false;
      await expect.poll(() => text(viewer, ".caption")).toContain(isError ? CAPTION.failed : CAPTION.loading);
      await viewer.evaluate((state) => window.map.set(state, "move"), gone);
      await expect.poll(() => text(viewer, ".caption")).toBe(before);
      return true;
    };
    for (const isError of [false, true]) {
      expect(await isLeft(0, { selection: [{ kind: "point", value: entity, join: "or" }] }, { selection: [] }, isError)).toBe(true);
      // An answer can ask for another: each time one more comes, until all of them do.
      let answered = 0;
      while (await test.step(`${answered} answers`, () => isLeft(answered, { pointer: entity }, { pointer: null }, isError))) answered++;
      expect(answered).toBeGreaterThan(0);
    }
  });
}

test("what is no longer asked for is not waited for: the caption says that it loads no more, though no answer ever comes", async ({ viewer, server }) => {
  const map = await graphFile(WHEEL);
  // Without lines the name is asked for alone; with them, what the region is joined to as well.
  for (const [links, other] of [["none", "selection"], ["automatic", "none"]] as const) {
    answersWith(server, map);
    await drawn(viewer, server, "meeting", { hasOwnLines: true, width: 1300 });
    const change = (state: Pick<ViewState, "links" | "pointer">): Promise<void> => viewer.evaluate((state) => {
      window.map.set(state, "move");
      return new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
    }, state);
    await change({ links, pointer: null });
    const before = await text(viewer, ".caption");
    server.answer = () => {};
    await change({ links, pointer: { kind: "region", id: 40 } });
    await expect.poll(() => text(viewer, ".caption"), links).toContain(CAPTION.loading);
    // Of two new pictures the second leaves what the first did not ask for, and no other one comes after it.
    for (const now of [other, links]) await change({ links: now, pointer: null });
    await expect.poll(() => text(viewer, ".caption"), links).toBe(before);
  }
});

test("the caption does not flicker while a pointer goes over regions, of which each asks for its own links", async ({ viewer, server }) => {
  const map = await graphFile(WHEEL);
  answersWith(server, map);
  await drawn(viewer, server, "meeting", { hasOwnLines: true, width: 1300 });
  const before = await text(viewer, ".caption");
  server.answer = (request, response) => void setTimeout(() => answerRange(request, response, map), 20);
  // A busy host answers later: so the time is that since something is asked for, and not that of the test.
  const { early, loads } = await viewer.evaluate(async () => {
    const caption = document.querySelector("div")!.shadowRoot!.querySelector(".caption")!;
    const early: { text: string; after: number }[] = [];
    let [since, loads]: [number | null, number] = [null, 0];
    const end = window.map.on(() => {
      if (window.map.shown.isSettled) since = null;
      else if (since === null) [since, loads] = [performance.now(), loads + 1];
    });
    const watch = new MutationObserver(() => {
      const after = since === null ? Infinity : performance.now() - since;
      if (after < 190) early.push({ text: caption.textContent!, after });
    });
    watch.observe(caption, { childList: true });
    for (const id of [2, 10, 20, 30, 40]) {
      window.map.set({ pointer: { kind: "region", id } }, "move");
      await new Promise((resolve) => setTimeout(resolve, 80));
    }
    window.map.set({ pointer: null }, "move");
    await new Promise((resolve) => setTimeout(resolve, 100));
    watch.disconnect();
    end();
    return { early, loads };
  });
  expect(early).toEqual([]);
  expect(loads).toBeGreaterThan(0);
  await expect.poll(() => text(viewer, ".caption")).toBe(before);
});
