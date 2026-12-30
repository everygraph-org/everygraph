// SPDX-License-Identifier: Apache-2.0 OR MIT
// The search: what it finds, what a hit says, and where it leads, by the keyboard and by the pointer.

import { expect, type Locator, type Page } from "@playwright/test";
import { FIND, NODES } from "../../src/words.ts";
import { dumpOf } from "../unit/expected.ts";
import { atRest, drawn, seenColours, select, selection } from "./map.ts";
import { test } from "./page.ts";
import { NAMED, serves, TREE } from "./tree.ts";

const open = { hasOwnLines: true, width: 1200, height: 700 } as const;
const field = (viewer: Page): Locator => viewer.getByRole("combobox", { name: /^Find/ });
const map = (viewer: Page): Locator => viewer.getByRole("application");
/** Each hit: its name, how large the group is, and where it is. */
const hits = (viewer: Page): Promise<string[][]> => viewer.locator(".hits").getByRole("option").evaluateAll((rows) =>
  rows.map((row) => [".name", ".amount", "small"].map((part) => row.querySelector(part)!.textContent)));
/** Waits for all that a hit says beside its name, also for the names of the groups around it. */
const areRead = (viewer: Page): Promise<void> => expect.poll(async () => (await hits(viewer)).join().includes("…")).toBe(false);
const status = (viewer: Page): Locator => viewer.locator(".hits [role=status]");
const isInView = (viewer: Page, { x, y, r }: { x: number; y: number; r: number }): Promise<boolean> => viewer.evaluate(([x, y, r]) => {
  const { state: { camera }, size } = window.map;
  const k = 256 * 2 ** camera.zoom;
  return Math.abs(x - camera.x) * k + r * k <= size.width / 2 && Math.abs(y - camera.y) * k + r * k <= size.height / 2;
}, [x, y, r] as const);

test("a group is found by its name, drawn or not, and by the keyboard alone one goes there and has it selected", async ({ viewer, server }) => {
  await serves(server, TREE, NAMED);
  await drawn(viewer, server, "meeting", open);
  await map(viewer).focus();
  await viewer.keyboard.press("/");
  await expect(field(viewer)).toBeFocused();
  await expect(field(viewer), "the key itself is not typed").toHaveValue("");
  await viewer.keyboard.type("HARBOUR");
  await expect(status(viewer)).toHaveText("4 found.");
  // The same name first, then those that begin so, then the others: the larger group before the smaller one.
  // What a group is comes after its name.
  await expect.poll(() => hits(viewer)).toEqual([
    ["Harbour", "30 nodes", "at the top"], ["harbour", "8 nodes", "in Harbour"], ["Harbour east", "20 nodes", "in Harbour"],
    ["The old Harbour", "19 nodes", "in Old town · not drawn: it fills the circle around it"],
  ]);
  await expect(viewer.locator(".hits").getByRole("option", { selected: true })).toHaveText(/^Harbour30/);
  await expect(viewer.locator(".hits b")).toHaveText(["Harbour", "harbour", "Harbour", "Harbour"]);
  // Down goes round to the first one, and Up back to the last.
  for (const key of ["ArrowDown", "ArrowDown", "ArrowDown", "ArrowDown", "ArrowUp"]) await viewer.keyboard.press(key);
  const last = viewer.locator(".hits").getByRole("option", { selected: true });
  await expect(last).toHaveText(/^The old Harbour/);
  expect(await field(viewer).getAttribute("aria-activedescendant")).toBe(await last.getAttribute("id"));

  const disc = TREE.regions[5]!;
  /** The colour of its ring, which is 3 pixels outside it. */
  const ringOf = async (): Promise<number[]> => (await seenColours(viewer, [await viewer.evaluate(({ x, y, r }) => {
    const { state: { camera }, size } = window.map;
    const k = 256 * 2 ** camera.zoom;
    const aside = (r * k + 3) / Math.SQRT2;
    return [size.width / 2 + (x - camera.x) * k + aside, size.height / 2 + (y - camera.y) * k - aside] as [number, number];
  }, disc)]))[0]!;
  await viewer.keyboard.press("Enter");
  await expect(map(viewer)).toBeFocused();
  await expect(field(viewer)).toHaveValue("");
  await atRest(viewer);
  expect(await selection(viewer)).toEqual({ kind: "region", id: 6 });
  expect(await isInView(viewer, disc)).toBe(true);
  // It is drawn while it is selected, and not without that.
  const there = await ringOf();
  await select(viewer, null);
  await atRest(viewer);
  const gone = await ringOf();
  expect(Math.max(...there.map((part, i) => Math.abs(part - gone[i]!)))).toBeGreaterThan(60);
});

test("Shift and Enter adds the hit and leaves the field open, a click does as Enter, and Esc changes nothing", async ({ viewer, server }) => {
  await serves(server, TREE, NAMED);
  await drawn(viewer, server, "meeting", open);
  const selected = (): Promise<string[]> => viewer.evaluate(() => window.map.state.selection.map(({ value: { kind, id }, join }) => `${join} ${kind} ${id}`));
  // Enter comes before anything is read, and means what is typed.
  await field(viewer).evaluate((one: HTMLInputElement) => {
    one.focus();
    one.value = "quay";
    one.dispatchEvent(new Event("input"));
    one.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", shiftKey: true }));
  });
  await expect.poll(selected).toEqual(["or region 7"]);
  await expect(viewer.locator(".hits small")).toHaveText("selected · in Old town › The old Harbour");
  await expect(field(viewer)).toBeFocused();
  // What was typed is selected, so that the next letter begins another name.
  await viewer.keyboard.type("harbour e");
  await expect(status(viewer)).toHaveText("1 found.");
  await viewer.keyboard.press("Shift+Enter");
  await expect.poll(selected).toEqual(["or region 7", "or region 4"]);
  const before = await viewer.evaluate(() => window.map.state.goal);
  await viewer.keyboard.press("Escape");
  await expect(map(viewer)).toBeFocused();
  await expect(viewer.locator(".hits")).toBeHidden();
  expect(await selected()).toEqual(["or region 7", "or region 4"]);
  expect(await viewer.evaluate(() => window.map.state.goal)).toEqual(before);

  await field(viewer).fill("old");
  await expect(status(viewer)).toHaveText("2 found.");
  await viewer.locator(".hits").getByRole("option", { name: /^Old town/ }).click();
  await expect.poll(selected).toEqual(["or region 2"]);
  await expect(map(viewer)).toBeFocused();
  // Who leaves the field at once after Enter wants nothing of it any more.
  await field(viewer).evaluate((one: HTMLInputElement) => {
    one.value = "quay";
    one.dispatchEvent(new Event("input"));
    for (const key of ["Enter", "Escape"]) one.dispatchEvent(new KeyboardEvent("keydown", { key }));
  });
  await atRest(viewer);
  expect(await selected()).toEqual(["or region 2"]);
  // So does who types on, also when the hits were there.
  await field(viewer).fill("quay");
  await expect(status(viewer)).toHaveText("1 found.");
  await field(viewer).evaluate((one: HTMLInputElement) => {
    one.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    one.value = "quayside";
    one.dispatchEvent(new Event("input"));
  });
  await expect(status(viewer)).toHaveText(FIND.nothing("quayside", ["groups"]));
  await atRest(viewer);
  expect(await selected()).toEqual(["or region 2"]);
});

test("a new text means its first hit at once, and nothing is said of it before the names are read", async ({ viewer, server }) => {
  await serves(server, TREE, NAMED);
  await drawn(viewer, server, "meeting", open);
  /** From now on a search waits until it is let go. */
  const hold = (): Promise<void> => viewer.evaluate(() => {
    const { map } = window;
    const search = Object.getPrototypeOf(map).search as typeof map.search;
    const gate = Promise.withResolvers<void>();
    map.search = async (...asked) => {
      await gate.promise;
      return search.apply(map, asked);
    };
    Object.assign(window, { letGo: gate.resolve });
  });
  const letGo = (): Promise<void> => viewer.evaluate(() => (window as unknown as { letGo: () => void }).letGo());
  await field(viewer).fill("h");
  await expect(status(viewer)).toHaveText("4 found.");
  for (const _ of [1, 2]) await viewer.keyboard.press("ArrowDown");
  const chosen = viewer.locator(".hits").getByRole("option", { selected: true });
  await expect(chosen).toHaveText(/^harbour8/);
  await hold();
  await viewer.keyboard.type("arbour");
  await expect(chosen).toHaveText(/^Harbour30/);
  await expect(status(viewer)).toHaveText("");
  // The rows are still those of the text before, and mean nothing for this one.
  await viewer.keyboard.press("ArrowDown");
  await viewer.keyboard.press("Enter");
  await letGo();
  await expect.poll(() => selection(viewer)).toEqual({ kind: "region", id: 1 });

  await field(viewer).fill("nowhere");
  await expect(status(viewer)).toHaveText(FIND.nothing("nowhere", ["groups"]));
  await hold();
  await field(viewer).fill("harbour");
  await atRest(viewer);
  await expect(status(viewer)).toHaveText("");
  await letGo();
  await expect(status(viewer)).toHaveText("4 found.");
  // A row that one presses is what one sees, also while other names are read.
  await hold();
  await field(viewer).fill("quay");
  await viewer.locator(".hits").getByRole("option", { name: /^Harbour east/ }).click();
  await expect.poll(() => selection(viewer)).toEqual({ kind: "region", id: 4 });
});

test("no hit is a sentence that says what was searched, and a map without names of groups or nodes has no field", async ({ viewer, server }) => {
  await serves(server, TREE, NAMED);
  await drawn(viewer, server, "meeting", open);
  await field(viewer).fill("  harbor  ");
  await expect(status(viewer)).toHaveText(FIND.nothing("harbor", ["groups"]));
  await expect(viewer.locator(".hits").getByRole("option")).toHaveCount(0);
  expect(await field(viewer).getAttribute("aria-expanded")).toBe("false");
  await field(viewer).press("Enter");
  await atRest(viewer);
  expect(await selection(viewer)).toBe(null);

  await serves(server, TREE);
  await drawn(viewer, server, "meeting", open);
  await expect(field(viewer)).toHaveCount(0);
  await expect(map(viewer)).not.toHaveAttribute("aria-label", /slash/);
  // The key is then one of the page around the map.
  await map(viewer).focus();
  expect(await map(viewer).evaluate((one) => one.dispatchEvent(new KeyboardEvent("keydown", { key: "/", cancelable: true })))).toBe(true);
});

test("every number of a hit is in the file, and the total is that of all names", async ({ viewer, server }) => {
  const { arrays } = await dumpOf("full") as { arrays: Record<string, (bigint | string)[]> };
  const [bytes, offsets, nodes, parents] = ["regions.name.bytes", "regions.name.offsets", "regions.nodes", "regions.parent"].map((name) => arrays[name]!.map(Number)) as [number[], number[], number[], number[]];
  const names = nodes.map((_, id) => Buffer.from(bytes.slice(offsets[id], offsets[id + 1])).toString());
  await drawn(viewer, server, "full", open);
  let checked = 0;
  for (const text of ["région", "1", "région 1", "N 2", names.at(-1)!]) {
    const all = names.flatMap((name, id) => (id > 0 && name.toLowerCase().includes(text.toLowerCase()) ? [id] : []));
    await field(viewer).fill(text);
    await expect(status(viewer)).toHaveText(FIND.shown(Math.min(8, all.length), all.length));
    await areRead(viewer);
    for (const [name, size, where] of await hits(viewer)) {
      const id = names.indexOf(name!);
      const around: number[] = [];
      for (let up = parents[id]!; up > 0; up = parents[up]!) around.unshift(up);
      expect([size, where]).toEqual([NODES(nodes[id]!), expect.stringContaining(around.length === 0 ? "at the top" : `in ${names[around[0]!]}`)]);
      checked++;
    }
  }
  expect(checked).toBeGreaterThan(20);
});

test("a node is found by its first letters with the exact total, each with its way and its group in numbers of the file, and by the keyboard alone one goes there and has it selected", async ({ viewer, server }) => {
  const { arrays, search } = await dumpOf("grid") as unknown as { arrays: Record<string, (bigint | string)[]>; search: [name: string, node: bigint][] };
  const [first, nodes, parents, place, bits] = ["regions.first", "regions.nodes", "regions.parent", "order.inverse", "positions"].map((name) => arrays[name]!.map(Number)) as [number[], number[], number[], number[], number[]];
  await drawn(viewer, server, "grid", open);
  await map(viewer).focus();
  await viewer.keyboard.press("/");
  await viewer.keyboard.type("crossing 1");
  const begin = search.flatMap(([name, node]) => (name.startsWith("crossing 1") ? [[name, Number(node)] as const] : []));
  expect(begin).toHaveLength(55);
  await expect(status(viewer)).toHaveText(FIND.shown(8, begin.length));
  await areRead(viewer);
  expect(await hits(viewer)).toEqual(begin.slice(0, 8).map(([name, node]) => {
    // The innermost of its groups is the last that has it.
    const home = nodes.findLastIndex((count, id) => first[id]! <= place[node]! && place[node]! < first[id]! + count);
    const way = [parents[home]!, home].map((id) => `Group of ${NODES(nodes[id]!)}`);
    return [name, NODES(nodes[home]!), `node · in ${way.join(" › ")}`];
  }));

  for (const _ of [1, 2]) await viewer.keyboard.press("ArrowDown");
  await viewer.keyboard.press("Enter");
  await expect(map(viewer)).toBeFocused();
  await atRest(viewer);
  const [name, node] = begin[2]!;
  expect([name, await selection(viewer)]).toEqual(["crossing 100", { kind: "node", id: node }]);
  const [x, y] = new Float32Array(Uint32Array.from(bits.slice(2 * place[node]!)).buffer) as unknown as [number, number];
  expect(await isInView(viewer, { x, y, r: 0.008 })).toBe(true);
  await viewer.keyboard.press("/");
  await viewer.keyboard.type("crossing 1440");
  await expect(status(viewer)).toHaveText(FIND.nothing("crossing 1440", ["nodes"]));
});

test("a node that gives its group a name says so, and is found with it", async ({ viewer, server }) => {
  await drawn(viewer, server, "lone", open);
  await field(viewer).fill("r");
  await expect(status(viewer)).toHaveText("1 found.");
  await expect.poll(() => hits(viewer)).toEqual([["right", "2 nodes", "node · names its group of 2 nodes · in right"]]);
  await field(viewer).fill("left");
  await expect.poll(() => hits(viewer)).toEqual([["left", "2 nodes", "node · in right"]]);
});

test("a node is found by its identifier in the file, with its type, and one goes there", async ({ viewer, server }) => {
  await drawn(viewer, server, "typed", open);
  await expect(field(viewer)).toHaveAccessibleName("Find a group or a node");
  await field(viewer).fill("1");
  await expect(status(viewer)).toHaveText("3 found.");
  // The user 1, the film 1 and the user 10.
  await expect.poll(async () => (await hits(viewer)).map(([name, , where]) => [name, where!.split(" · ")[0]])).toEqual([["1", "user"], ["1", "film"], ["10", "user"]]);
  // No identifier here has a space.
  await field(viewer).fill(" film:1 ");
  await expect(status(viewer)).toHaveText("1 found.");
  await expect(viewer.locator(".hits b")).toHaveText(["1"]);
  await field(viewer).press("Enter");
  await atRest(viewer);
  expect(await selection(viewer)).toEqual({ kind: "node", id: 4 });
  expect(await isInView(viewer, { x: 0.6, y: 0.2, r: 0.02 }), "the fifth node of `named` in fixtures.rs").toBe(true);
  await field(viewer).fill("film:9");
  await expect(status(viewer)).toHaveText(FIND.nothing("film:9", ["nodes"]));
});

test("on a narrow map the field is a lens that opens over the bar, and names that cannot be read are said to be so", async ({ viewer, server }) => {
  await serves(server, TREE, NAMED);
  await drawn(viewer, server, "meeting", { ...open, width: 390, height: 640 });
  const box = async (one: Locator): Promise<{ x: number; y: number; width: number; height: number }> => (await one.boundingBox())!;
  expect((await box(viewer.locator(".find"))).width).toBe(32);
  await viewer.locator(".find").click();
  await expect(field(viewer)).toBeFocused();
  expect((await box(field(viewer))).width).toBeGreaterThan(300);
  // The hits are whole beside what is below them.
  await field(viewer).fill("harbour");
  await expect(status(viewer)).toHaveText("4 found.");
  const { x, width, y, height } = await box(viewer.locator(".hits"));
  expect([x >= 0, x + width <= 390, y + height <= 640]).toEqual([true, true, true]);
  await field(viewer).press("Escape");
  expect((await box(viewer.locator(".find"))).width).toBe(32);

  // The file goes away before the names were read.
  await viewer.evaluate(() => window.showing.stop());
  await serves(server, TREE, NAMED);
  await drawn(viewer, server, "meeting", open);
  const { answer } = server;
  server.answer = (_, response) => void response.writeHead(404).end();
  await field(viewer).fill("harbour");
  await expect(status(viewer)).toHaveText(FIND.unread);
  server.answer = answer;
  await field(viewer).fill("harbour e");
  await expect(status(viewer)).toHaveText("1 found.");
  // Where only some of the names could be read, their hits are there beside that.
  await viewer.evaluate(() => {
    const { map } = window;
    const search = Object.getPrototypeOf(map).search as typeof map.search;
    map.search = async (...asked) => ({ ...await search.apply(map, asked), isAll: false });
  });
  await field(viewer).fill("harbour");
  await expect(status(viewer)).toHaveText(FIND.unread);
  await expect(viewer.locator(".hits").getByRole("option")).toHaveCount(4);
});
