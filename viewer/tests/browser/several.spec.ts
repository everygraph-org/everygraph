// SPDX-License-Identifier: Apache-2.0 OR MIT
// What is selected: several things, the group around one, what the map does not draw, and each
// number against the file.

import { expect, type Page } from "@playwright/test";
import { JOINED, PANEL, percent, written, writtenAmount } from "../../src/words.ts";
import type { Entity } from "../../src/view/view.ts";
import { dumpOf } from "../unit/expected.ts";
import { atRest, drawn, moved, select, selection } from "./map.ts";
import { test } from "./page.ts";
import { pointOf, serves, TREE } from "./tree.ts";

const open = { hasOwnLines: true, hasPanel: true, width: 1440, height: 900 } as const;
const section = (viewer: Page, title: string) => viewer.locator(".panel section", { has: viewer.locator("h3", { hasText: title }) });
const act = (viewer: Page, name: string) => viewer.locator(".panel .acts").getByRole("button", { name, exact: true });
const ids = (viewer: Page): Promise<string[]> => viewer.evaluate(() => window.map.state.selection.map(({ value: { kind, id } }) => `${kind} ${id}`));
const goal = (viewer: Page) => viewer.evaluate(() => window.map.state.goal);
/** Whether these discs are whole in the view and it is as near as they let it be. */
async function isFitted(viewer: Page, discs: readonly { readonly x: number; readonly y: number; readonly r: number }[], what = ""): Promise<void> {
  const [{ x, y, zoom }, { width, height }] = await viewer.evaluate(() => [window.map.state.goal, window.map.size] as const);
  const k = 256 * 2 ** zoom;
  const [left, right, top, bottom] = [(x - Math.min(...discs.map((d) => d.x - d.r))) * k, (Math.max(...discs.map((d) => d.x + d.r)) - x) * k, (y - Math.min(...discs.map((d) => d.y - d.r))) * k, (Math.max(...discs.map((d) => d.y + d.r)) - y) * k] as const;
  expect(Math.min(width / 2 - left, width / 2 - right, height / 2 - top, height / 2 - bottom), what).toBeCloseTo(48, 1);
}

test("Shift and a click, or Shift and Enter, adds a thing and takes it away, and each has a row to go there and a button to remove it", async ({ viewer, server }) => {
  await serves(server, TREE);
  await drawn(viewer, server, "meeting", open);
  const click = async (x: number, y: number): Promise<void> => {
    await viewer.mouse.click(...await pointOf(viewer, x, y));
    await atRest(viewer);
  };
  // On the second group, in the first one beside its groups, and on nothing.
  await click(0.8, 0.6);
  await viewer.keyboard.down("Shift");
  await click(0.3, 0.66);
  expect(await ids(viewer)).toEqual(["region 2", "region 1"]);
  await click(0.55, 0.3);
  expect(await ids(viewer), "beside everything Shift changes nothing").toEqual(["region 2", "region 1"]);
  await click(0.8, 0.6);
  expect(await ids(viewer)).toEqual(["region 1"]);
  await viewer.keyboard.up("Shift");
  await click(0.55, 0.3);
  expect(await ids(viewer)).toEqual([]);

  // The same with the keyboard alone, to the end.
  const press = async (...keys: readonly string[]): Promise<void> => {
    for (const key of keys) {
      const before = await viewer.evaluate(() => JSON.stringify(window.map.state.pointer));
      await viewer.keyboard.press(key);
      if (key.startsWith("Arrow")) await expect.poll(() => viewer.evaluate(() => JSON.stringify(window.map.state.pointer)), key).not.toBe(before);
    }
    await atRest(viewer);
  };
  await viewer.getByRole("application").focus();
  await press("ArrowDown", "Enter", "ArrowRight", "Shift+Enter", "ArrowRight", "ArrowDown", "Shift+Enter");
  expect(await ids(viewer)).toEqual(["region 1", "region 2", "node 50"]);
  await expect(viewer.locator(".panel h2")).toHaveText("2 groups and 1 node");
  await expect(viewer.locator(".panel .said")).toHaveText("The group of 0, the group of 30 and node 50.");
  await expect(viewer.locator(".caption")).toContainText("2 groups and 1 node selected: 51 nodes");
  const rows = section(viewer, PANEL.clauses).locator("li");
  await expect(rows).toHaveCount(3);
  const there = await goal(viewer);
  await rows.nth(1).locator(".row").press("Enter");
  await atRest(viewer);
  await isFitted(viewer, [TREE.regions[1]!]);
  expect(await goal(viewer)).not.toEqual(there);
  expect(await ids(viewer), "to go to one changes nothing").toHaveLength(3);
  const remove = rows.nth(1).getByRole("button", { name: PANEL.remove({ kind: "group", id: 2, name: "30", isGiven: false, groups: 0, nodes: 20 }) });
  const box = (await remove.boundingBox())!;
  expect([box.width >= 24, box.height >= 24]).toEqual([true, true]);
  // The Tab key goes from the row to its button.
  await rows.nth(1).locator(".row").focus();
  await viewer.keyboard.press("Tab");
  await expect(remove).toBeFocused();
  await viewer.keyboard.press("Enter");
  await expect.poll(() => ids(viewer)).toEqual(["region 1", "node 50"]);
  await expect(viewer.locator(".panel h2")).toBeFocused();
  // What is in another one already adds nothing, and its row says so.
  await moved(viewer, await viewer.evaluate(() => window.map.home));
  await click(0.3, 0.66);
  await viewer.keyboard.down("Shift");
  await viewer.mouse.click(...await pointOf(viewer, ...TREE.place!(29) as [number, number]));
  await viewer.keyboard.up("Shift");
  await atRest(viewer);
  expect(await ids(viewer)).toEqual(["region 1", "node 29"]);
  await expect(rows.locator(".name small")).toHaveText(["", PANEL.idle("or")]);
  await expect(section(viewer, PANEL.together).locator(".stat").first()).toHaveText("Nodes30");
  // What is outside the view has a marker.
  await viewer.evaluate(() => window.map.set({ selection: [["region", 1], ["node", 50]].map(([kind, id]) => ({ kind: "point", value: { kind, id } as Entity, join: "or" })) }, "step"));
  await moved(viewer, { x: 0.3, y: 0.5, zoom: 3 });
  expect(await viewer.evaluate(() => window.map.shown.markers.map(({ entity: { kind, id } }) => `${kind} ${id}`))).toEqual(["node 50"]);
});

test("what several things have is counted once, from the links themselves, and what the file does not say is said to be missing", async ({ viewer, server }) => {
  await serves(server, TREE);
  await drawn(viewer, server, "meeting", open);
  const picked = [{ kind: "region", id: 4 }, { kind: "region", id: 2 }, { kind: "node", id: 3 }] as const;
  // Node 3 is in region 4.
  const nodes = new Set([...Array(20).keys(), ...Array.from({ length: 20 }, (_, i) => 30 + i)]);
  const ends = TREE.links.map(([a, b]) => Number(nodes.has(a)) + Number(nodes.has(b)));
  await viewer.evaluate((picked) => window.map.set({ selection: picked.map((value) => ({ kind: "point", value, join: "or" })) }, "step"), picked);
  await atRest(viewer);
  const stats = section(viewer, PANEL.together).locator(".stat");
  await expect(stats).toHaveText([`Nodes${nodes.size}`, `links inside${ends.filter((n) => n === 2).length}`, `links to the outside${ends.filter((n) => n === 1).length}`]);
  await expect(section(viewer, PANEL.together).locator(".shown")).toHaveText(PANEL.oneAlone);
  // The words of the two other joins, and a selection of which no node is left.
  await viewer.evaluate(() => {
    const of = (id: number, join: "or" | "and" | "and not") => ({ kind: "point", value: { kind: "region", id }, join }) as const;
    window.map.set({ selection: [of(1, "or"), of(2, "and"), of(4, "and not")] }, "step");
  });
  await atRest(viewer);
  await expect(section(viewer, PANEL.clauses).locator(".name small")).toHaveText(["", JOINED.and, `${JOINED["and not"]} · ${PANEL.idle("and not")}`]);
  await expect(viewer.locator(".panel .said")).toHaveText("The group of 0; of these, only those in the group of 30; without the group of 0.");
  await expect(stats.first()).toHaveText("Nodes0");
  await expect(section(viewer, PANEL.together).locator(".shown")).toContainText(PANEL.noMatch);
  // A part of a group: no array has the links of it.
  await viewer.evaluate(() => {
    const of = (id: number, join: "or" | "and not") => ({ kind: "point", value: { kind: "region", id }, join }) as const;
    window.map.set({ selection: [of(1, "or"), of(4, "and not")] }, "step");
  });
  await atRest(viewer);
  await expect(stats).toHaveText(["Nodes10", `links inside${PANEL.unknown}`, `links to the outside${PANEL.unknown}`]);
  await expect(section(viewer, PANEL.together).locator(".shown")).toContainText(PANEL.whyUnknown);
});

test("each step takes the next larger group up to the top, says where it began, and moves nothing", async ({ viewer, server }) => {
  await serves(server, TREE);
  await drawn(viewer, server, "meeting", open);
  await select(viewer, { kind: "node", id: 31 });
  await atRest(viewer);
  const [said, widen] = [viewer.locator(".panel .said"), act(viewer, PANEL.widen)];
  const there = await goal(viewer);
  // Each has more nodes than the one before: 1, 10, 19 and 20.
  for (const [id, levels, nodes] of [[7, "1 level", 10], [6, "2 levels", 19], [2, "3 levels", 20]] as const) {
    await widen.press("Enter");
    await atRest(viewer);
    expect(await selection(viewer)).toEqual({ kind: "region", id });
    await expect(said).toContainText(`The group of 30, ${levels} above node 31: ${nodes} nodes, ${percent(nodes, 60 - nodes)} of the graph.`);
    expect(await goal(viewer)).toEqual(there);
  }
  await expect(widen).toHaveCount(0);
  // Back to one of these it is said still, and what is not one of them is a new beginning.
  await select(viewer, { kind: "region", id: 7 });
  await expect(said).toContainText("1 level above node 31");
  await select(viewer, null);
  await atRest(viewer);
  await select(viewer, { kind: "region", id: 7 });
  await atRest(viewer);
  await widen.click();
  await expect(said).toContainText("The group of 30, 1 level above the group of 30: 19 nodes");
  await select(viewer, { kind: "region", id: 2 });
  await select(viewer, { kind: "region", id: 1 });
  await expect(said).not.toContainText("above");
});

test("the ways to what is around a thing and to what is beside it show that, from the panel and from the bar", async ({ viewer, server }) => {
  await serves(server, TREE);
  await drawn(viewer, server, "meeting", open);
  const [first, , , inner, small, , deep] = TREE.regions;
  const points = (from: number, to: number) => Array.from({ length: to - from }, (_, i) => {
    const [x, y] = TREE.place!(from + i);
    return { x, y, r: 0 };
  });
  for (const [entity, around, beside] of [
    [{ kind: "region", id: 5 }, first!, [inner!, small!, ...points(28, 30)]], [{ kind: "region", id: 7 }, TREE.regions[5]!, [deep!, ...points(40, 49)]],
    [{ kind: "node", id: 29 }, first!, [inner!, small!, ...points(28, 30)]], [{ kind: "region", id: 1 }, null, null],
  ] as const) {
    await select(viewer, entity);
    await atRest(viewer);
    for (const isByKey of [false, true]) {
      for (const [name, discs] of [[PANEL.around, around === null ? null : [around]], [PANEL.beside, beside]] as const) {
        await moved(viewer, { x: 0.9, y: 0.1, zoom: 4 });
        const before = await goal(viewer);
        if (isByKey) await act(viewer, name).press("Enter");
        else await act(viewer, name).click();
        await expect.poll(() => goal(viewer)).not.toEqual(before);
        if (discs === null) expect(await goal(viewer)).toEqual(await viewer.evaluate(() => window.map.home));
        else await isFitted(viewer, discs, `${entity.kind} ${entity.id}, ${name}`);
        expect(await selection(viewer)).toEqual(entity);
      }
    }
  }
  // The same from the way, whose steps are the groups around the view.
  await moved(viewer, { x: small!.x, y: small!.y, zoom: 5 });
  const steps = viewer.locator(".top .way li button");
  await expect(steps).toHaveText(["Whole map", "Group of 0", "Group of 20"]);
  await steps.nth(1).click();
  await atRest(viewer);
  await isFitted(viewer, [first!]);
});

test("a group that the map does not draw is in the list of the one around it, and to select it draws it and puts it in the way", async ({ viewer, server }) => {
  await serves(server, TREE);
  await drawn(viewer, server, "meeting", open);
  const hidden = { kind: "region", id: 6 } as const;
  expect(await viewer.evaluate(() => window.map.shown.regions.map(({ id }) => id)), "it is not drawn").not.toContain(hidden.id);
  // The first group has two that are drawn, beside it: nothing is said of them.
  await select(viewer, { kind: "region", id: 1 });
  await atRest(viewer);
  const inside = section(viewer, PANEL.groupsInside);
  await expect(inside.locator(".row")).toHaveText(["020", "208"]);
  await expect(inside.locator(".shown")).toHaveText("Showing 2 of 2.");
  await select(viewer, { kind: "region", id: 2 });
  await atRest(viewer);
  await expect(inside.locator(".row")).toHaveText([`30${PANEL.hidden}19`]);
  await expect(inside.locator(".shown")).toContainText(PANEL.insideShown(1, 1, true));
  const steps = viewer.locator(".top .way li button");
  const { x, y, r } = TREE.regions[5]!;
  /** Whether there is a ring on the screen at this many pixels outside its circle. */
  const ringAt = (away: number) => viewer.evaluate(([x, y, r, away]) => new Promise<number>((resolve) => {
    const { state: { camera, pointer }, size } = window.map;
    const k = 256 * 2 ** camera.zoom;
    window.map.set({ pointer: pointer === null ? { kind: "node", id: -1 } : null }, "move");
    window.map.set({ pointer }, "move");
    requestAnimationFrame(() => {
      const ground = document.querySelector("div")!.shadowRoot!.querySelector<HTMLCanvasElement>(".ground")!;
      const copy = document.createElement("canvas").getContext("2d")!;
      copy.drawImage(ground, -Math.round(size.width / 2 + (x + r * Math.cos(2.5) - camera.x) * k + away * Math.cos(2.5)), -Math.round(size.height / 2 + (y + r * Math.sin(2.5) - camera.y) * k + away * Math.sin(2.5)));
      resolve(copy.getImageData(0, 0, 1, 1).data.slice(0, 3).reduce((sum, value) => sum + value, 0));
    });
  }), [x, y, r, away] as const);
  await moved(viewer, { x, y, zoom: 2.5 });
  const without = await ringAt(3);
  await expect(steps).toHaveText(["Whole map", "Group of 30"]);
  await inside.locator(".row").click();
  await atRest(viewer);
  expect(await selection(viewer)).toEqual(hidden);
  await isFitted(viewer, [{ x, y, r }]);
  await expect(viewer.locator(".panel .said")).toContainText("19 nodes, 32 % of the graph.");
  // Of groups with one name the bar says the size of the inner ones; the last one is only around the view.
  await expect(steps).toHaveText(["Whole map", "Group of 30", "Group of 19 nodes", "Group of 10 nodes"]);
  await moved(viewer, { x, y, zoom: 2.5 });
  expect(await ringAt(3)).toBeGreaterThan(without + 150);
  // It is in the way while something in it is selected, and with nothing selected no longer.
  await select(viewer, { kind: "node", id: 45 });
  await atRest(viewer);
  await expect(steps).toHaveText(["Whole map", "Group of 30", "Group of 19 nodes"]);
  await steps.nth(2).click();
  await atRest(viewer);
  await isFitted(viewer, [{ x, y, r }]);
  await select(viewer, null);
  await atRest(viewer);
  await expect(steps).toHaveText(["Whole map", "Group of 30", "Group of 10 nodes"]);

  // Beside one that is drawn.
  const filled = { x: 0.385, y: 0.5, r: 0.274 };
  await serves(server, {
    nodes: 28, maxZoom: 6, links: [[0, 1], [0, 20], [20, 21], [0, 24]],
    regions: [
      { parent: 0, x: 0.4, y: 0.5, r: 0.3, from: 0, to: 24 }, { parent: 0, x: 0.85, y: 0.5, r: 0.1, from: 24, to: 28 },
      { parent: 1, ...filled, from: 0, to: 20 }, { parent: 1, x: 0.68, y: 0.5, r: 0.015, from: 20, to: 24 },
    ],
    place: (node) => (node < 20 ? [0.2 + 0.02 * node, 0.5] : node < 24 ? [0.675 + 0.003 * (node - 20), 0.5] : [0.8 + 0.03 * (node - 24), 0.5]),
  });
  await drawn(viewer, server, "meeting", open);
  await select(viewer, { kind: "region", id: 1 });
  await atRest(viewer);
  await expect(inside.locator(".row")).toHaveText([`0${PANEL.hidden}20`, "204"]);
  expect(await viewer.evaluate(() => window.map.shown.regions.map(({ id }) => id))).toEqual([1, 2, 4]);
  await inside.locator(".row").first().click();
  await atRest(viewer);
  expect(await selection(viewer)).toEqual({ kind: "region", id: 3 });
  await isFitted(viewer, [filled]);
  await expect(steps).toHaveText(["Whole map", "Group of 0", "Group of 20 nodes"]);
});

/** The arrays of a map, as tools/egmap.py reads them, and what the test counts from them. */
class Recount {
  readonly #arrays: Record<string, readonly bigint[]>;
  /** The ends of the names of the arrays of a list: one for each way, or one alone. */
  readonly #ways: readonly string[];

  constructor(arrays: Record<string, readonly (bigint | string)[]>, isDirected: boolean) {
    // An integer of 256 bits is there as 64 digits in hexadecimal, and one of 128 as decimal text.
    this.#arrays = Object.fromEntries(Object.entries(arrays).map(([name, values]) =>
      [name, values.map((value) => (typeof value === "string" && value.length === 64 ? BigInt.asIntN(256, BigInt(`0x${value}`)) : BigInt(value)))]));
    this.#ways = isDirected ? [".out", ".in"] : [""];
  }

  of(array: string): readonly bigint[] {
    return this.#arrays[array] ?? [];
  }

  /** What an entry of a list comes to in a measure, each way: the list of the links has no amounts of `pairs`. */
  waysAt({ name, kind }: Measured, list: "matrix" | "outer" | "links", i: number): bigint[] {
    if (list !== "links" || kind !== "pairs") return this.#ways.map((way) => this.of(`measures.${name}.${list}${way}`)[i]!);
    const way = this.of("adjacency.dir")[i];
    return way === undefined ? [1n] : [way & 1n, way >> 1n];
  }

  /** The rows of a list that starts where `offsets` says, by their places. */
  rows(offsets: string, at: number): number[] {
    const [from, to] = [Number(this.of(offsets)[at]), Number(this.of(offsets)[at + 1])];
    return Array.from({ length: to - from }, (_, i) => from + i);
  }

  /** The map positions of the nodes of a region. */
  nodesOf(id: number): readonly [from: number, to: number] {
    const from = Number(this.of("regions.first")[id]);
    return [from, from + Number(this.of("regions.nodes")[id])];
  }

  /** What joins a region to each of the others that a list of the file has it with, and to each node beside it. */
  joinedTo(measure: Measured, id: number): Map<string, bigint> {
    const parents = this.of("regions.parent");
    const parent = Number(parents[id]);
    const children = [...parents.keys()].filter((child) => child > 0 && Number(parents[child]) === parent);
    const joined = new Map<string, bigint>();
    for (const at of this.rows("matrix.offsets", parent)) {
      const pair = Number(this.of("matrix.pairs")[at]);
      const ends = [Math.floor(pair / 65_536), pair % 65_536].map((rank) => children[rank - 1]);
      if (ends.includes(id)) joined.set(`region ${ends[0] === id ? ends[1] : ends[0]}`, sum(this.waysAt(measure, "matrix", at)));
    }
    for (const at of this.rows("outer.offsets", id)) joined.set(`region ${this.of("outer.regions")[at]}`, sum(this.waysAt(measure, "outer", at)));
    const [[start, end], [first, last]] = [this.nodesOf(id), this.nodesOf(parent)];
    // Those of the children come before the others.
    for (let node = Math.max(first, ...children.map((child) => this.nodesOf(child)[1])); node < last; node++) {
      const links = this.rows("adjacency.offsets", node).filter((at) => start <= this.of("adjacency.targets")[at]! && this.of("adjacency.targets")[at]! < end);
      if (links.length > 0) joined.set(`node ${this.of("order.map")[node]}`, sum(links.flatMap((at) => this.waysAt(measure, "links", at))));
    }
    return joined;
  }
}
interface Measured { readonly name: string; readonly kind: string; readonly column?: string; readonly scale?: bigint }
const sum = (amounts: readonly bigint[]): bigint => amounts.reduce((sum, amount) => sum + amount, 0n);

/** With what each has besides: nodes with a loop, and a measure that is a sum. */
for (const [name, others] of [["folded", []], ["grouped", ["loops"]], ["directed-pairs", ["loops"]], ["full", ["loops", "sums"]], ["directed", ["loops", "sums"]]] as const) {
  test(`${name}: every number of the panel and of the caption is in the file, or is the sum of two that are`, async ({ viewer, server }) => {
    const seen = { regions: 0, nodes: 0, rows: 0, sums: 0, loops: 0 };
    await drawn(viewer, server, name, open);
    const { info, arrays, metadata } = (await dumpOf(name)) as unknown as {
      info: { nodes: bigint; edges: bigint }; arrays: Record<string, (bigint | string)[]>; metadata: { measures: Measured[]; source: { directed: boolean } };
    };
    const { measures, source: { directed } } = metadata;
    const [main, links] = [measures[0]!, measures.find(({ kind }) => kind === "pairs")!];
    const file = new Recount(arrays, directed);
    const said = (amount: bigint, { scale } = main): string => writtenAmount(amount, Number(scale ?? 0n));
    const caption = viewer.locator(".caption");
    const own = section(viewer, PANEL.own);
    /** What is joined to it the most, in the unit of the list. */
    const strongest = async (what: string): Promise<{ to: string; amount: string }[]> => {
      const rows = await section(viewer, PANEL.strongest).locator(".row").evaluateAll((all) =>
        all.map((row) => ({ to: (row as HTMLElement).dataset["to"]!, amount: row.querySelector(".amount")!.textContent! })));
      expect(rows.length, what).toBeLessThanOrEqual(10);
      seen.rows += rows.length;
      return rows;
    };
    const parents = file.of("regions.parent");
    const several = [...parents.keys()].filter((id) => id > 0 && file.of("regions.nodes")[id] !== 1n);
    // At most ten of each map, from every level: the ids go by it.
    const step = Math.ceil(several.length / 10);
    for (const id of several.filter((_, i) => i % step === 0)) {
      const what = `${name}, region ${id}`;
      await select(viewer, { kind: "region", id });
      await atRest(viewer);
      const amount = (array: string): bigint => file.of(`measures.${main.name}.${array}`)[id]!;
      const ways = directed ? [amount("out"), amount("in")] : [];
      const [inside, outside] = [amount("internal"), directed ? sum(ways) : amount("external")];
      await expect(own.locator(".stat .amount"), what).toHaveText([inside, outside, ...ways].map((amount) => said(amount)));
      // Of a sum that may be below 0 there is no part.
      const all = inside + outside;
      const isSum = main.kind === "sum";
      if (all > 0n) await expect(own.locator(".stat small"), what).toHaveText(isSum ? [] : [percent(inside, outside), percent(outside, inside)]);
      const children = parents.flatMap((parent, child) => (child > 0 && Number(parent) === id ? [child] : []));
      await expect(section(viewer, PANEL.groupsInside).locator(".row .amount"), what).toHaveText(children.slice(0, 6).map((child) => written(file.of("regions.nodes")[child]!)));
      await expect(caption, what).toContainText(`${said(directed ? ways[0]! : outside)} `);
      await expect(caption).toContainText(`${written(info.nodes)} nodes`);
      // The order goes by the number that the rows say.
      const joined = file.joinedTo(isSum ? links : main, id);
      const rows = await strongest(what);
      expect(rows.map(({ to, amount }) => [to, amount]), what).toEqual(rows.map(({ to }) => [to, said(joined.get(to) ?? -1n, isSum ? links : main)]));
      expect(rows.map(({ amount }) => amount), what).toEqual([...joined.values()].sort((a, b) => Number(b - a)).slice(0, 10).map((amount) => said(amount, isSum ? links : main)));
      // Its main nodes, each with its degree, to which a loop adds two.
      const loops = file.of("adjacency.loops").map(Number);
      const mains = section(viewer, PANEL.main).locator(".row");
      for (const row of await mains.all()) {
        const node = Number((await row.getAttribute("data-to"))!.split(" ")[1]);
        const at = Number(file.of("order.inverse")[node]);
        if (loops.includes(at)) seen.loops++;
        await expect(row.locator(".amount"), `${what}, node ${node}`).toHaveText(written(file.rows("adjacency.offsets", at).length + 2 * Number(loops.includes(at))));
      }
      seen.regions++;
      if (isSum) seen.sums++;
    }
    for (let node = 0; node < Number(info.nodes); node += Math.ceil(Number(info.nodes) / 4)) {
      const what = `${name}, node ${node}`;
      await select(viewer, { kind: "node", id: node });
      await atRest(viewer);
      const entries = file.rows("adjacency.offsets", Number(file.of("order.inverse")[node]));
      const ofLinks = entries.map((at) => file.waysAt(main, "links", at));
      const ways = directed ? [0, 1].map((way) => sum(ofLinks.map((one) => one[way]!))) : [];
      await expect(own.locator(".stat .amount"), what).toHaveText([sum(ofLinks.flat()), ...ways].map((amount) => said(amount)));
      // Which groups they lead to depends on the view; each link is in one of them.
      const rows = await strongest(what);
      if (rows.length < 10) expect(sum(rows.map(({ amount }) => BigInt(amount.replaceAll(",", "")))), what).toBe(sum(entries.flatMap((at) => file.waysAt(main.kind === "sum" ? links : main, "links", at))));
      seen.nodes++;
    }
    await select(viewer, null);
    await atRest(viewer);
    // The ends of the one scale of the width: links, where the main measure may be below 0.
    const { widths, by } = await viewer.evaluate(() => {
      const { ends, measure } = window.map.overview!.links!.widths;
      return { widths: ends.map(({ amount, px }) => [String(amount), px] as const), by: measure.name };
    });
    expect(by, name).toBe(main.kind === "sum" ? links.name : main.name);
    const counted = measures.find(({ name }) => name === by)!;
    const amounts = ([["matrix", "matrix.pairs"], ["outer", "outer.regions"], ["links", "adjacency.targets"]] as const)
      .flatMap(([list, values]) => [...file.of(values).keys()].map((at) => sum(file.waysAt(counted, list, at))));
    const [least, most] = [amounts.reduce((a, b) => (a < b ? a : b)), amounts.reduce((a, b) => (a > b ? a : b))];
    expect([widths[0]![0], widths[1]![0]], name).toEqual([String(least), String(most)]);
    const read = section(viewer, PANEL.read);
    await expect(read).toContainText(PANEL.wide(written(most)));
    if (least < most) await expect(read).toContainText(PANEL.thin(written(least)));
    expect(widths[0]![1]).toBeLessThanOrEqual(widths[1]![1]);
    expect(Math.min(seen.regions / 6, seen.nodes / 4, seen.rows / 18), JSON.stringify(seen)).toBeGreaterThanOrEqual(1);
    expect((["loops", "sums"] as const).filter((other) => seen[other] > 0)).toEqual(others);
  });
}
