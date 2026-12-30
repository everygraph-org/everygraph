// SPDX-License-Identifier: Apache-2.0 OR MIT
// The first minutes with a map: by pointer, by keyboard and by touch.

import { expect, type Page } from "@playwright/test";
import { BAR, NOTICE } from "../../src/words.ts";
import { atRest, drawn, moved, select, selection } from "./map.ts";
import { test } from "./page.ts";
import { pointOf, serves, TREE } from "./tree.ts";

const goal = (viewer: Page) => viewer.evaluate(() => window.map.state.goal);
const focused = (viewer: Page) => viewer.evaluate(() => window.map.state.pointer);
const tag = (viewer: Page) => viewer.locator(".tag");
const press = async (viewer: Page, ...keys: readonly string[]): Promise<void> => {
  for (const key of keys) {
    const before = JSON.stringify(await focused(viewer));
    await viewer.keyboard.press(key);
    // The next thing may have to be read.
    if (/^(Arrow|Home|End|Escape)/.test(key)) await expect.poll(async () => JSON.stringify(await focused(viewer)), key).not.toBe(before);
  }
  await atRest(viewer);
};

test("three buttons and three keys go nearer, further and to the whole map, and no key does while something else has the focus", async ({ viewer, server }) => {
  await serves(server, TREE);
  await drawn(viewer, server, "meeting", { hasOwnLines: true });
  const { home, limits } = await viewer.evaluate(() => ({ home: window.map.home, limits: window.map.limits }));
  const [nearer, further, all] = [BAR.nearer, BAR.further, BAR.all].map((name) => viewer.getByRole("button", { name, exact: true })) as [ReturnType<Page["locator"]>, ReturnType<Page["locator"]>, ReturnType<Page["locator"]>];
  const map = viewer.getByRole("application");
  for (const [near, far, whole] of [
    [() => nearer.click(), () => further.click(), () => all.click()],
    [() => map.press("+"), () => map.press("-"), () => map.press("0")],
    [() => map.press("="), () => map.press("-"), () => map.press("0")],
  ] as const) {
    await near();
    await near();
    expect(await goal(viewer)).toEqual({ ...home, zoom: home.zoom + 2 });
    await far();
    expect((await goal(viewer)).zoom).toBeCloseTo(home.zoom + 1, 9);
    await whole();
    await atRest(viewer);
    expect(await goal(viewer)).toEqual(home);
  }
  await expect(further).toHaveAttribute("aria-disabled", "true");
  await expect(nearer).toHaveAttribute("aria-disabled", "false");
  await moved(viewer, { ...home, zoom: limits.most });
  await expect(nearer).toHaveAttribute("aria-disabled", "true");
  const closest = await goal(viewer);
  await viewer.locator(".toggle").focus();
  for (const key of ["+", "-", "0", "ArrowDown", "Shift+ArrowLeft"]) await viewer.keyboard.press(key);
  // The keys of the browser are its own.
  await map.focus();
  for (const key of ["Control+-", "Control+0", "Alt+ArrowUp", "Meta+="]) await viewer.keyboard.press(key);
  await atRest(viewer);
  expect(await goal(viewer)).toEqual(closest);
  expect(await focused(viewer)).toBeNull();
});

test("the arrows go through the groups and their nodes, the tag says where one is, and the view follows only when it must", async ({ viewer, server }) => {
  await serves(server, TREE);
  await drawn(viewer, server, "meeting", { hasOwnLines: true });
  const home = await goal(viewer);
  await viewer.getByRole("application").focus();
  // What the graph says is there, by its name, its nodes and its place among those beside it.
  for (const [key, said] of [
    ["ArrowDown", "Group of 0 · 30 nodes · 1 of 3"], ["ArrowRight", "Group of 30 · 20 nodes · 2 of 3"], ["ArrowRight", "Nodes in no group · 10 nodes · 3 of 3"],
    ["ArrowDown", "node 50 · 1 of 10"], ["End", "node 59 · 10 of 10"], ["ArrowUp", "Nodes in no group · 10 nodes · 3 of 3"],
    ["Home", "Group of 0 · 30 nodes · 1 of 3"], ["ArrowDown", "Group of 0 · 20 nodes · 1 of 4"], ["ArrowRight", "Group of 20 · 8 nodes · 2 of 4"], ["ArrowLeft", "Group of 0 · 20 nodes · 1 of 4"],
    ["ArrowUp", "Group of 0 · 30 nodes · 1 of 3"], ["ArrowRight", "Group of 30 · 20 nodes · 2 of 3"],
    // Also into what the map does not draw.
    ["ArrowDown", "Group of 30 · 19 nodes · 1 of 2"], ["ArrowDown", "Group of 30 · 10 nodes · 1 of 10"],
  ] as const) {
    await press(viewer, key);
    await expect(tag(viewer), key).toHaveText(said);
  }
  // All of it was in the view.
  expect(await goal(viewer)).toEqual(home);
  // Beside the ring, whole on the map.
  const [box, stage] = [(await tag(viewer).boundingBox())!, (await viewer.locator(".stage").boundingBox())!];
  expect(box.x >= stage.x && box.y >= stage.y && box.x + box.width <= stage.x + stage.width && box.y + box.height <= stage.y + stage.height).toBe(true);
  const [x, y] = await pointOf(viewer, 0.72, 0.5);
  const r = 0.07 * 256 * 2 ** home.zoom;
  const away = Math.hypot(Math.max(box.x - x, x - box.x - box.width, 0), Math.max(box.y - y, y - box.y - box.height, 0));
  expect(away).toBeGreaterThan(r + 7);

  // Shift pans, and what has the focus keeps it.
  const pointer = await focused(viewer);
  await press(viewer, "Shift+ArrowRight", "Shift+ArrowDown");
  const there = await goal(viewer);
  expect([there.x > home.x, there.y > home.y, there.zoom === home.zoom]).toEqual([true, true, true]);
  expect(await focused(viewer)).toEqual(pointer);
  // From a view that does not have the next one, the map goes to where it is.
  await moved(viewer, { x: 0.05, y: 0.05, zoom: 5 });
  await press(viewer, "ArrowRight");
  await expect(tag(viewer)).toHaveText("node 40 · 2 of 10");
  const [nx, ny] = await pointOf(viewer, ...TREE.place!(40) as [number, number]);
  expect(nx > stage.x && ny > stage.y && nx < stage.x + stage.width && ny < stage.y + stage.height).toBe(true);
  expect(await selection(viewer), "nothing was selected on the way").toBeNull();

  // Enter selects, then goes nearer; Esc goes up, and above the top it is a key of the page.
  await press(viewer, "Escape", "Enter");
  expect(await selection(viewer)).toEqual({ kind: "region", id: 6 });
  const near = await goal(viewer);
  await press(viewer, "-", "-");
  expect((await goal(viewer)).zoom).toBeLessThan(near.zoom);
  await press(viewer, "Enter");
  expect(await goal(viewer)).toEqual(near);
  await press(viewer, "Escape", "Escape");
  expect(await focused(viewer)).toBeNull();
  const passed = await viewer.evaluateHandle(() => ({
    key: new Promise<boolean>((resolve) => document.addEventListener("keydown", (event) => resolve(!event.defaultPrevented), { once: true })),
  }));
  await viewer.keyboard.press("Escape");
  expect(await passed.evaluate(({ key }) => key)).toBe(true);
  // The Tab key leaves the map, and nothing on it seems to have the focus then.
  await press(viewer, "ArrowDown");
  await viewer.keyboard.press("Tab");
  await expect(viewer.getByRole("application")).not.toBeFocused();
  expect(await focused(viewer)).toBeNull();
});

test("a mouse that moves leaves the focus of the keyboard where it is, and one that clicks takes over", async ({ viewer, server }) => {
  await serves(server, TREE);
  await drawn(viewer, server, "meeting", { hasOwnLines: true });
  const over = async (id: number, x: number, y: number): Promise<void> => {
    await viewer.mouse.move(...await pointOf(viewer, x, y));
    await expect.poll(() => focused(viewer)).toEqual({ kind: "region", id });
  };
  await over(1, 0.3, 0.66);
  await viewer.getByRole("application").focus();
  await press(viewer, "ArrowRight");
  const reached = { kind: "region", id: 2 };
  expect(await focused(viewer)).toEqual(reached);
  // Over a group and over nothing, and out of the map.
  for (const [x, y] of [await pointOf(viewer, 0.3, 0.66), await pointOf(viewer, 0.55, 0.05), [5, 2]] as const) {
    await viewer.mouse.move(x, y);
    await atRest(viewer);
    expect([await focused(viewer), await viewer.evaluate(() => window.map.state.isFocus)]).toEqual([reached, true]);
  }
  await expect(tag(viewer)).toHaveText("Group of 30 · 20 nodes · 2 of 3");
  await viewer.mouse.click(...await pointOf(viewer, 0.3, 0.66));
  await atRest(viewer);
  expect([await selection(viewer), await viewer.evaluate(() => window.map.state.isFocus)]).toEqual([{ kind: "region", id: 1 }, false]);
  await over(1, 0.3, 0.67);
});

test("a view with nothing in it says so and offers the group around it, or the whole map, and goes nowhere by itself", async ({ viewer, server }) => {
  await serves(server, TREE);
  await drawn(viewer, server, "meeting", { hasOwnLines: true });
  const nothing = viewer.locator(".nothing");
  for (const [at, says, region] of [
    // Between the groups of the first one, in the one that is not drawn, and beside everything.
    [{ x: 0.3, y: 0.36, zoom: 6 }, "Show Group of 0, 30 nodes", 0], [{ x: 0.8, y: 0.4, zoom: 7 }, "Show Group of 30, 20 nodes", 1], [{ x: 0.95, y: 0.05, zoom: 5 }, BAR.all, null],
  ] as const) {
    for (const isByKey of [false, true]) {
      const there = await moved(viewer, at);
      await expect(nothing).toBeVisible();
      await expect(nothing).toHaveText(NOTICE.nothing + says);
      expect(await goal(viewer)).toEqual(there);
      const way = nothing.getByRole("button");
      if (isByKey) await way.press("Enter");
      else await way.click();
      await atRest(viewer);
      await expect(nothing).toHaveCount(0);
      if (region === null) expect(await goal(viewer)).toEqual(await viewer.evaluate(() => window.map.home));
      else {
        const { x, y } = TREE.regions[region]!;
        const camera = await goal(viewer);
        expect([camera.x, camera.y]).toEqual([expect.closeTo(x, 6), expect.closeTo(y, 6)]);
      }
      // The button went away under the keyboard, which is on the map then.
      if (isByKey) await expect(viewer.getByRole("application")).toBeFocused();
    }
  }
  // One node is something, and so is the middle of a group.
  await moved(viewer, { x: 0.95, y: 0.05, zoom: 5 });
  await expect(nothing).toBeVisible();
  await moved(viewer, { x: TREE.place!(50)[0], y: 0.89, zoom: 7 });
  await expect(nothing).toHaveCount(0);
});

test("a node and a group say their name under the pointer and under the focus where the map draws none", async ({ viewer, server }) => {
  const names = ["Ada", "Grace Hopper of the United States Navy", "Emmy", "1,000"];
  // Groups of four nodes.
  await serves(server, {
    nodes: 8, maxZoom: 3, regions: [0.25, 0.75].map((x, i) => ({ parent: 0, x, y: 0.5, r: 0.2, from: 4 * i, to: 4 * i + 4 })),
    links: [[0, 1], [0, 2], [0, 3], [4, 5], [3, 4]], place: (node) => [node < 4 ? 0.13 + 0.08 * node : 0.63 + 0.08 * (node - 4), 0.5],
  }, { node: (id) => names[id] ?? String(id) });
  await drawn(viewer, server, "meeting", { hasOwnLines: true });
  expect(await viewer.evaluate(() => window.map.shown.labels.filter(({ label }) => label.kind === "node").length), "no node has its name").toBe(0);
  for (const [node, name] of names.entries()) {
    await viewer.mouse.move(...await pointOf(viewer, 0.13 + 0.08 * node, 0.5));
    await expect(tag(viewer)).toHaveText(name);
  }
  // Of a group whose name is drawn nothing is said twice.
  await viewer.mouse.move(...await pointOf(viewer, 0.25, 0.4));
  await expect.poll(() => focused(viewer)).toEqual({ kind: "region", id: 1 });
  await expect(tag(viewer)).toHaveCount(0);
  await viewer.mouse.move(...await pointOf(viewer, 0.5, 0.02));
  await expect.poll(() => focused(viewer)).toBeNull();
  await viewer.getByRole("application").focus();
  await press(viewer, "ArrowDown", "ArrowDown", "ArrowRight");
  await expect(tag(viewer)).toHaveText(`${names[1]} · 2 of 4`);
});

for (const [zoom, width, height] of [[200, 640, 450], [400, 320, 225]] as const) {
  test(`at a zoom of ${zoom} % of the browser the tag has the whole name and the count, and lies whole in the view`, async ({ viewer, server }) => {
    // The browser gives a window of 1280 by 900 so many pixels then, and draws each larger.
    const name = "An organisation with a name that is longer than the view is wide";
    await serves(server, TREE, { node: (id) => (id === 0 ? name : String(id)) });
    await drawn(viewer, server, "meeting", { hasOwnLines: true, width, height });
    await viewer.getByRole("application").focus();
    for (const [key, said] of [["ArrowDown", `${name} · 30 nodes · 1 of 3`], ["ArrowRight", "Group of 30 · 20 nodes · 2 of 3"], ["End", "Nodes in no group · 10 nodes · 3 of 3"]] as const) {
      await press(viewer, key);
      await expect(tag(viewer)).toHaveText(said);
      const { text, isWhole } = await tag(viewer).evaluate((one) => {
        const [box, stage] = [one.getBoundingClientRect(), one.parentElement!.getBoundingClientRect()];
        return {
          text: one.scrollWidth <= one.clientWidth + 1 && one.scrollHeight <= one.clientHeight + 1,
          isWhole: box.left >= stage.left && box.top >= stage.top && box.right <= stage.right && box.bottom <= stage.bottom,
        };
      });
      expect([text, isWhole], said).toEqual([true, true]);
    }
    await press(viewer, "Home", "ArrowDown", "ArrowDown");
    await expect(tag(viewer)).toHaveText(`${name} · 1 of 20`);
  });
}

test("by touch alone, on a phone: a tap selects and says all that a pointer shows, one finger moves and two zoom", async ({ browser, server, browserName }) => {
  await serves(server, TREE);
  const context = await browser.newContext({ hasTouch: true, viewport: { width: 390, height: 700 } });
  const page = await context.newPage();
  await page.goto(server.url);
  await page.evaluate(async () => { window.viewer = await import("/viewer.js" as string) as typeof window.viewer; });
  await drawn(page, server, "meeting", { hasOwnLines: true, width: 390, height: 700 });
  const near = { x: 0.36, y: 0.6, zoom: 3.5 };
  await moved(page, near);
  const shown = () => page.evaluate(() => {
    const { shown: { degree, plates, selected }, state: { selection, pointer } } = window.map;
    return { degree, plates: plates.map(({ text }) => text), lines: selected?.lines.length, selection: selection.length, pointer };
  });
  const at = await pointOf(page, ...TREE.place!(28) as [number, number]);
  await page.touchscreen.tap(...at);
  await atRest(page);
  expect(await selection(page)).toEqual({ kind: "node", id: 28 });
  expect(await shown()).toMatchObject({ pointer: null, selection: 1 });
  await expect(page.locator(".tag")).toHaveText("node 28");
  await expect(page.locator(".caption")).toContainText("One node selected");
  // Of a group the lines and their amounts are those that a pointer has.
  await moved(page, await page.evaluate(() => window.map.home));
  await page.touchscreen.tap(...await pointOf(page, 0.3, 0.66));
  await atRest(page);
  expect(await selection(page)).toEqual({ kind: "region", id: 1 });
  const tapped = await shown();
  await select(page, null);
  await page.evaluate(() => window.map.set({ pointer: { kind: "region", id: 1 } }, "move"));
  await atRest(page);
  expect(tapped.plates).toEqual((await shown()).plates);
  expect(tapped.plates.length).toBeGreaterThan(0);
  await page.locator(".toggle").tap();
  await page.locator(".panel .row").first().tap();
  await atRest(page);
  expect(await selection(page)).not.toBeNull();

  // Fingers that move are of the protocol of Chromium.
  if (browserName === "chromium") {
    await page.locator(".toggle").tap();
    await moved(page, near);
    const touch = await context.newCDPSession(page);
    const fingers = (type: "touchStart" | "touchMove" | "touchEnd", ...points: readonly (readonly [number, number])[]) =>
      touch.send("Input.dispatchTouchEvent", { type, touchPoints: points.map(([x, y], id) => ({ x, y, id })) });
    const chosen = await selection(page);
    const k = 256 * 2 ** near.zoom;
    await fingers("touchStart", [200, 300]);
    await fingers("touchMove", [240, 330]);
    await fingers("touchEnd");
    const { x, y, zoom } = await page.evaluate(() => window.map.state.camera);
    expect([x, y, zoom]).toEqual([expect.closeTo(near.x - 40 / k, 6), expect.closeTo(near.y - 30 / k, 6), near.zoom]);
    await fingers("touchStart", [150, 300], [250, 300]);
    await fingers("touchMove", [100, 300], [300, 300]);
    await fingers("touchEnd");
    expect((await page.evaluate(() => window.map.state.camera)).zoom).toBeCloseTo(near.zoom + 1, 5);
    expect(await selection(page), "no finger that moves selects").toEqual(chosen);
  }
  await context.close();
});
