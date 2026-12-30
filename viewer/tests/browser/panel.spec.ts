// SPDX-License-Identifier: Apache-2.0 OR MIT
// The bar and the panel: what they say of a map before any click, of a group and of a node, and
// where each of their buttons goes.

import axe from "axe-core";
import { expect, type Locator, type Page } from "@playwright/test";
import type { Clause } from "../../src/view/selection.ts";
import type { Camera, Entity } from "../../src/view/view.ts";
import { BAR, COLOUR, FIND, NOTICE, ofSplit, PANEL, percent, written } from "../../src/words.ts";
import { answerRange, type Server } from "../server.ts";
import { counted, dumpOf } from "../unit/expected.ts";
import type { Graph } from "../unit/graph.ts";
import { atRest, drawn, lose, moved, select as chosen, selection } from "./map.ts";
import { test } from "./page.ts";
import { serves, TREE } from "./tree.ts";

/** What is said of the splits of a map without their strength, and of one of `full`, whose fixture has these numbers. */
const NOT_COMPUTED = " The strength of the groups and of their splits was not computed.";
const splitOfFull = (id: number): string => ` ${ofSplit({ isWeak: id % 2 === 1, bits: [1000.5 + id, 1200.25 - id] }, id === 0)}`;
const open = { hasOwnLines: true, hasPanel: true, width: 1440, height: 900 } as const;
const camera = (viewer: Page): Promise<Camera> => viewer.evaluate(() => window.map.state.camera);
const select = async (viewer: Page, selection: Entity | null): Promise<void> => {
  await chosen(viewer, selection);
  await atRest(viewer);
};
const section = (viewer: Page, title: string): Locator => viewer.locator(".panel section", { has: viewer.locator("h3", { hasText: title }) });
/** Whether these discs are whole in the view, and one of them fills a good part of it or both do. */
async function isFitted(viewer: Page, discs: readonly { readonly x: number; readonly y: number; readonly r: number }[]): Promise<void> {
  const [{ x, y, zoom }, { width, height }] = await viewer.evaluate(() => [window.map.state.camera, window.map.size] as const);
  const k = 256 * 2 ** zoom;
  const box = [
    Math.min(...discs.map((d) => d.x - d.r)), Math.min(...discs.map((d) => d.y - d.r)),
    Math.max(...discs.map((d) => d.x + d.r)), Math.max(...discs.map((d) => d.y + d.r)),
  ] as [number, number, number, number];
  const edges = [(box[0] - x) * k + width / 2, (box[1] - y) * k + height / 2, width / 2 - (box[2] - x) * k, height / 2 - (box[3] - y) * k];
  expect(Math.min(...edges)).toBeGreaterThan(-1);
  expect(Math.max((box[2] - box[0]) * k / width, (box[3] - box[1]) * k / height)).toBeGreaterThan(0.5);
}

/** Twelve groups in a ring, joined to the next ones, and a circle that stands for five small groups. */
const RING = 12;
const TOWN: Graph = {
  nodes: 4 * RING + 10, maxZoom: 6,
  regions: [
    ...Array.from({ length: RING }, (_, i) => ({
      parent: 0, x: 0.5 + 0.35 * Math.cos(2 * Math.PI * i / RING), y: 0.5 + 0.35 * Math.sin(2 * Math.PI * i / RING), r: 0.05, from: 4 * i, to: 4 * i + 4,
    })),
    { parent: 0, x: 0.5, y: 0.5, r: 0.1, from: 4 * RING, to: 4 * RING + 10, kind: 2, merged: 5 },
    ...Array.from({ length: 5 }, (_, i) => ({ parent: RING + 1, x: 0.42 + 0.04 * i, y: 0.5, r: 0.015, from: 4 * RING + 2 * i, to: 4 * RING + 2 * i + 2 })),
  ],
  links: [
    ...Array.from({ length: RING }, (_, i) => [[4 * i, 4 * i + 1], [4 * i, 4 * i + 2], [4 * i, 4 * i + 3]] as const).flat(),
    ...Array.from({ length: RING }, (_, i) => Array.from({ length: 1 + (i % 3) }, (_, n) => [4 * i + n, 4 * ((i + 1) % RING)] as const)).flat(),
    // In the circle: one in each small group, and two between two of them.
    ...Array.from({ length: 5 }, (_, i) => [48 + 2 * i, 49 + 2 * i] as const), [48, 50], [50, 52], [0, 48],
  ],
  place(node) {
    const { x, y } = TOWN.regions[node < 4 * RING ? Math.floor(node / 4) : RING + 1 + Math.floor((node - 4 * RING) / 2)]!;
    return [x + 0.008 * Math.cos(node), y + 0.008 * Math.sin(node)];
  },
};

test("before any click the panel says how many groups there are, those in the circle of the small ones too, and lists none that is not one", async ({ viewer, server }) => {
  let small = 0;
  for (const name of ["folded", "meeting", "grouped", "directed-pairs", "grid"]) {
    await drawn(viewer, server, name, open);
    // The file beside the page: of each circle at the top its kind, and how many it stands for.
    const { arrays } = (await dumpOf(name)) as unknown as { arrays: { [name: string]: bigint[] } };
    const all = arrays["regions.parent"]!.flatMap((parent, id) => (id > 0 && parent === 0n ? [id] : []));
    const groups = all.filter((id) => arrays["regions.kind"]![id] !== 2n);
    const merged = all.reduce((sum, id) => sum + Number(arrays["regions.merged"]![id]), 0);
    small += merged;
    await expect(viewer.locator(".panel h2"), name).toHaveText(`${groups.length + merged} groups`);
    const list = section(viewer, PANEL.largest);
    const sizes = groups.map((id) => Number(arrays["regions.nodes"]![id])).sort((a, b) => b - a);
    await expect(list.locator(".amount"), name).toHaveText(sizes.slice(0, 6).map(written));
    await expect(list.locator(".shown")).toHaveText(
      `${name === "grid" ? "" : `${PANEL.named} `}Showing ${Math.min(groups.length, 6)} of ${groups.length}${merged === 0 ? "" : `, and ${merged} small ones drawn together`}. Click one to go there.`);
  }
  expect(small).toBeGreaterThan(1);
});

test("what is inside the groups, in the circle of the small ones and between adds up to all links, and without a circle there are two amounts", async ({ viewer, server }) => {
  const parts = async (): Promise<[string, number][]> =>
    (await section(viewer, PANEL.holding).locator(".stat").all()).reduce<Promise<[string, number][]>>(async (all, stat) =>
      [...await all, [await stat.locator("span").first().innerText(), Number((await stat.locator(".amount").innerText()).replaceAll(",", ""))]], Promise.resolve([]));
  await serves(server, TOWN);
  await drawn(viewer, server, "meeting", open);
  // The two links between two small groups are in the circle, and in no group.
  expect(await parts()).toEqual([["Inside the groups drawn one by one", 3 * RING], ["In the circle of small groups", 7], ["Between what is drawn", 25]]);
  expect(TOWN.links.length).toBe(3 * RING + 7 + 25);
  await expect(viewer.locator(".panel .said")).toHaveText(`53 % of the links stay inside the groups that are drawn one by one.${NOT_COMPUTED}`);
  server.answer = answerRange;
  await drawn(viewer, server, "meeting", open);
  expect(await parts()).toEqual([["Inside the groups", 13], ["Between them", 1]]);
});

test("each row of the first view goes to its group or its two groups, and each list says how much of it is there", async ({ viewer, server }) => {
  await serves(server, TOWN);
  await drawn(viewer, server, "meeting", open);
  const [groups, pairs] = [section(viewer, PANEL.largest), section(viewer, PANEL.pairs(null))];
  await expect(groups.locator(".shown")).toContainText("Showing 6 of 12, and 5 small ones");
  await expect(pairs.locator(".shown")).toContainText("Showing 10 of 12 joined pairs.");
  const overview = await viewer.evaluate(() => window.map.overview!);
  for (const [i, { name, at }] of overview.groups.slice(0, 6).entries()) {
    await groups.locator(".row").nth(i).click();
    await atRest(viewer);
    expect(await selection(viewer)).toEqual(name);
    await isFitted(viewer, [at]);
    await viewer.locator(".panel .clear").click();
    await atRest(viewer);
  }
  // The number and the bar are those of the order.
  const amounts = (await pairs.locator(".amount").allInnerTexts()).map(Number);
  expect(amounts).toEqual(amounts.toSorted((a, b) => b - a));
  const bars = await pairs.locator(".bar i").evaluateAll((all) => all.map((bar) => parseFloat((bar as HTMLElement).style.width)));
  for (const [i, bar] of bars.entries()) expect(bar).toBeCloseTo(100 * amounts[i]! / amounts[0]!, 0);
  for (const [i, { ends: [a, b] }] of overview.links!.strongest.entries()) {
    await pairs.locator(".row").nth(i).click();
    await atRest(viewer);
    expect(await selection(viewer)).toEqual(a.name);
    await isFitted(viewer, [a.at, b.at]);
    await select(viewer, null);
  }
  await groups.locator(".more").click();
  await expect(groups.locator(".row")).toHaveCount(12);
});

/** Groups inside each other, all with one first node, so that each below the first has only its size as a name. */
const DEEP = 6;
const NEST: Graph = {
  nodes: 60, maxZoom: 8,
  // By their level: the second one is beside the first, and each after it is in the one before.
  regions: Array.from({ length: DEEP + 1 }, (_, i) => (i === 1 ? { parent: 0, x: 0.88, y: 0.5, r: 0.1, from: 50, to: 60 }
    : { parent: i === 2 ? 1 : i, x: 0.4, y: 0.5, r: 0.35 * 0.42 ** Math.max(i - 1, 0), from: 0, to: 50 - 5 * Math.max(i - 1, 0) })),
  links: [[0, 1], [0, 50], [50, 51]], place: (node) => (node < 50 ? [0.4 + 0.004 * Math.cos(node), 0.5 + 0.004 * Math.sin(node)] : [0.88, 0.45 + 0.01 * (node - 50)]),
};

for (const width of [1700, 1440, 720, 390]) {
  test(`${width} px: the bar says what is open and where one is, and each step goes there by pointer and by key, whatever is selected`, async ({ viewer, server }) => {
    await serves(server, NEST);
    // Where one is depends on the shape of the view, so the widest is higher too.
    await drawn(viewer, server, "meeting", { ...open, width, height: width === 1700 ? 1060 : 900 });
    const [bar, steps] = [viewer.locator(".top"), viewer.locator(".top .way li")];
    await expect(bar.locator(".title span")).toHaveText("60 nodes · 3 links");
    await expect(bar.locator(".title strong")).toHaveText(await viewer.evaluate(() => window.map.source.about.metadata.name) || BAR.noName);
    await expect(bar.getByLabel(BAR.links)).toBeVisible();
    await expect(steps).toHaveText([BAR.whole]);
    const chosen = { kind: "region", id: 2 } as const;
    await select(viewer, chosen);
    // A panel over the map has no part in this.
    if (width <= 720 && await viewer.locator(".panel").isVisible()) await viewer.locator(".toggle").click();

    const all = [BAR.whole, "Group of 0", ...Array.from({ length: DEEP - 1 }, (_, i) => `Group of ${45 - 5 * i} nodes`)];
    const deep = async (): Promise<void> => void await moved(viewer, { x: 0.4, y: 0.5, zoom: 7.5 });
    await deep();
    const shown = width < 1700 ? [all[0]!, BAR.between, ...all.slice(-2)] : all;
    await expect(steps).toHaveText(shown);
    if (shown.length < all.length) await expect(steps.nth(1)).toHaveAttribute("title", all.slice(1, -2).join(" › "));
    // Nothing of the bar is outside it, and it moves no map.
    const box = (await bar.boundingBox())!;
    // The menu of the figure opens under the bar.
    for (const part of await bar.locator(":is(button, input, select, summary, .title):not(.save > div *)").all()) {
      const { x, y, width, height } = (await part.boundingBox())!;
      expect(x >= box.x && y >= box.y && x + width <= box.x + box.width && y + height <= box.y + box.height, await part.innerText()).toBe(true);
    }
    for (const [i, name] of shown.entries()) {
      if (name === BAR.between) continue;
      for (const isByKey of [false, true]) {
        await deep();
        const step = steps.nth(i).locator("button");
        if (isByKey) {
          // From the control before it, as with the key that goes on.
          await step.focus();
          await viewer.keyboard.press("Enter");
        } else await step.click();
        await atRest(viewer);
        const at = all.indexOf(name);
        if (at === 0) expect(await camera(viewer)).toEqual(await viewer.evaluate(() => window.map.home));
        else await isFitted(viewer, [NEST.regions[at === 1 ? 0 : at]!]);
        // The way ends where one is now.
        await expect(viewer.locator(".top [aria-current]")).toHaveText(name);
        expect(await selection(viewer)).toEqual(chosen);
      }
    }
    // Each step is one of those that the Tab key goes to.
    await deep();
    await steps.first().locator("button").focus();
    for (const name of shown.filter((name) => name !== BAR.between).slice(1)) {
      await viewer.keyboard.press("Tab");
      expect(await viewer.evaluate(() => (document.querySelector("div")!.shadowRoot!.activeElement as HTMLElement).innerText)).toBe(name);
    }
    for (const name of [BAR.nearer, BAR.further, BAR.all, COLOUR.choice, BAR.links]) {
      await viewer.keyboard.press("Tab");
      await expect(bar.getByLabel(name, { exact: true })).toBeFocused();
    }
  });
}

test("the panel is open at the start where it is beside the map, and who closes it finds it closed until they open it", async ({ viewer, server }) => {
  await serves(server, TOWN);
  const [panel, toggle] = [viewer.locator(".panel"), viewer.locator(".toggle")];
  for (const [width, isOpen] of [[1440, true], [721, true], [720, false], [390, false]] as const) {
    await drawn(viewer, server, "meeting", { ...open, width });
    await expect(panel, `${width} px`).toBeVisible({ visible: isOpen });
    await expect(toggle).toHaveAttribute("aria-expanded", String(isOpen));
  }
  await viewer.clock.install();
  await drawn(viewer, server, "meeting", open);
  await toggle.click();
  await expect(panel).toBeHidden();
  for (const id of [1, 2]) {
    await select(viewer, { kind: "region", id });
    await viewer.clock.runFor(2000);
    await expect(panel, "closed by hand").toBeHidden();
    await select(viewer, null);
  }
  await toggle.click();
  await expect(panel).toBeVisible();
  await select(viewer, { kind: "region", id: 1 });
  await expect(panel.locator("h2")).toHaveText("Group of 0");
  // One that nobody closed opens for what is selected, 0.4 s later, if that is selected still.
  for (const isLeft of [true, false]) {
    await drawn(viewer, server, "meeting", { ...open, width: 720 });
    await viewer.evaluate(() => { document.querySelector("div")!.style.width = "1440px"; });
    await atRest(viewer);
    await viewer.clock.pauseAt(await viewer.evaluate(() => Date.now() + 1000));
    // The time counts from the picture that has it, and what is done before the next picture has none.
    await viewer.evaluate((isLeft) => {
      const end = window.map.on(() => {
        end();
        setTimeout(() => {
          document.body.dataset["early"] = String(!document.querySelector("div")!.shadowRoot!.querySelector<HTMLElement>(".panel")!.hidden);
          if (isLeft) window.map.set({ selection: [] }, "step");
        }, 390);
      });
    }, isLeft);
    await chosen(viewer, { kind: "region", id: 1 });
    await viewer.clock.runFor(1000);
    await expect(viewer.locator("body")).toHaveAttribute("data-early", "false");
    await expect(panel, isLeft ? "nothing is selected" : "a group is").toBeVisible({ visible: !isLeft });
    await viewer.clock.resume();
  }
  await toggle.click();
  await toggle.click();
  await select(viewer, null);
  await expect(panel.locator(".kind")).toHaveText(PANEL.overview);
});

const part = (most: number, all: number): string => percent(most, all - most);
test("the sentences are right for a graph with directions, without them, with a signed measure, without links, with one group and with none", async ({ viewer, server }) => {
  const maps = await counted();
  const whole = viewer.locator(".panel .said");
  // The main measure of `full` and `directed` is a sum with amounts below 0, of which a part says nothing: that is of the links.
  for (const name of ["directed-pairs", "grouped", "meeting", "full", "directed"]) {
    // Many links of `grouped` are in the data several times.
    const by = name === "grouped" ? ", by events" : "";
    const { held: [inside, all], groups, strongest } = maps.get(`${name}.egmap`)!.overview;
    await drawn(viewer, server, name, open);
    await expect(whole, name).toHaveText(`${part(inside, all)} of the links stay inside a group${by}.${name === "full" ? splitOfFull(0) : NOT_COMPUTED}`);
    const nodes = await viewer.evaluate(() => window.map.source.about.nodes);
    for (const [i, [group, size]] of groups.entries()) {
      const id = Number(group.split(" ")[1]);
      await select(viewer, { kind: "region", id });
      const [most, out, ends] = strongest[i]!;
      const said = await whole.innerText();
      // Each group of the first level of `full` is split.
      expect(/ Its split .*/.exec(said)?.[0], `${name}: ${group}`).toBe(name === "full" ? splitOfFull(id) : undefined);
      expect(said.replace(/ Its split .*/, ""), `${name}: ${group}`).toMatch(/^[\d,]+ nodes, \d+ % of the graph\. Most joined to the group .+: .+ of its links to the outside( each)?(, by events)?\.$/);
      expect(said).toContain(`${size} nodes, ${part(size, nodes)} of the graph`);
      expect(said, `${name}: ${group}`).toContain(`: ${part(most, out)} of its links to the outside${ends > 1 ? " each" : ""}${by}.`);
    }
  }
  for (const [name, title, said] of [
    ["no-edge", "1 group", "All its nodes are in one group. It has no links."], ["one-node", "1 group", "All its nodes are in one group. It has no links."],
    ["two-nodes", "1 group", "All its nodes are in one group."], ["empty", "0 nodes", "This graph has no nodes."],
    ["summary", "3 groups", `A summary: it has the groups, and no single node or link.${splitOfFull(0)}`],
  ] as const) {
    await drawn(viewer, server, name, open);
    await expect(viewer.locator(".panel h2"), name).toHaveText(title);
    await expect(whole, name).toHaveText(said);
  }
  // With none: a grouping gave no group to its nodes.
  await serves(server, { nodes: 3, maxZoom: 2, regions: [{ parent: 0, x: 0.5, y: 0.5, r: 0.45, from: 0, to: 3, kind: 7 }], links: [[0, 1]], place: (node) => [0.2 + 0.3 * node, 0.5] });
  await drawn(viewer, server, "meeting", open);
  await expect(viewer.locator(".panel h2")).toHaveText("No groups");
  await expect(whole).toHaveText("This graph has nodes, and none of them is in a group.");
  await select(viewer, { kind: "node", id: 0 });
  await expect(whole).toHaveText("In no group. Most joined to 1: 100 % of its links.");
  await select(viewer, { kind: "node", id: 2 });
  await expect(whole).toHaveText("In no group. No other node is joined to it.");
  await serves(server, TOWN);
  await drawn(viewer, server, "meeting", open);
  await select(viewer, { kind: "node", id: 4 });
  // It has 3 links in its group, one from the group before it and two to the next one.
  await expect(whole).toHaveText(/^The main node of its group, which has 4 nodes\. Most joined to /);
  await select(viewer, { kind: "node", id: 51 });
  await expect(whole).toHaveText("In one of 5 small groups. Most joined to 50: 100 % of its links.");
});

/** Groups in a row, of so many nodes each, with no main node: each is called by its size alone. */
const row = (sizes: readonly number[], links: Graph["links"], more: Partial<Graph> = {}): Graph => {
  const from = (i: number): number => sizes.slice(0, i).reduce((sum, n) => sum + n, 0);
  const at = (i: number): number => (i + 0.5) / sizes.length;
  const r = Math.min(0.45 / sizes.length, 0.3);
  return {
    nodes: from(sizes.length), maxZoom: 6, links,
    regions: sizes.map((n, i) => ({ parent: 0, x: at(i), y: 0.5, r, from: from(i), to: from(i) + n, mains: [] })),
    place(node) {
      const i = sizes.findIndex((n, i) => node < from(i) + n);
      return [at(i) + 0.5 * r * Math.cos(node), 0.5 + 0.5 * r * Math.sin(node)];
    },
    ...more,
  };
};
const saidIn = (viewer: Page): Locator => viewer.locator(".panel .said");
/** The numbers of a section, each with its name and its part. */
const statsIn = async (viewer: Page, title: string): Promise<string[]> =>
  (await section(viewer, title).locator(".stat").all()).reduce<Promise<string[]>>(async (all, stat) =>
    [...await all, (await stat.locator("> :not(.bar)").allInnerTexts()).join(" | ")], Promise.resolve([]));

test("a step and a row go to the group that they are of, also after another one of the same name", async ({ viewer, server }) => {
  const graph = row([5, 5, 5, 5], [[0, 5], [5, 10], [10, 15]]);
  await serves(server, graph);
  await drawn(viewer, server, "meeting", open);
  const steps = viewer.locator(".top .way li");
  for (const i of [0, 1, 2]) {
    await section(viewer, PANEL.largest).locator(".row").nth(i).click();
    await atRest(viewer);
    await expect(steps).toHaveText([BAR.whole, "Group of 5 nodes"]);
    await steps.nth(1).locator("button").click();
    await atRest(viewer);
    await isFitted(viewer, [graph.regions[i]!]);
    await viewer.locator(".panel .clear").click();
    await atRest(viewer);
  }
});

test("a row goes to the group that it stands for now, also where only that has changed", async ({ viewer, server }) => {
  await serves(server, NEST);
  await drawn(viewer, server, "meeting", open);
  await select(viewer, { kind: "node", id: 55 });
  await select(viewer, { kind: "node", id: 50 });
  const list = section(viewer, PANEL.strongest);
  const ends = (): Promise<Entity[]> => viewer.evaluate(() => window.map.shown.selected!.ends.map(({ name }) => name));
  // From near, the group that node 0 is in is open, and the one in it has the same main node. Both names are at hand, so no row says between the two that its name is on its way.
  await viewer.evaluate((count) => {
    const ask = (): void => { for (let id = 1; id <= count; id++) window.map.called({ kind: "region", id }); };
    window.map.on(ask);
    ask();
  }, NEST.regions.length);
  await atRest(viewer);
  const [before, saidBefore] = [await ends(), await list.locator(".row").allInnerTexts()];
  await moved(viewer, { x: 0.5, y: 0.5, zoom: 3 });
  const now = await ends();
  expect(now).not.toEqual(before);
  expect(await list.locator(".row").allInnerTexts()).toEqual(saidBefore);
  await list.locator(".row").nth(now.findIndex(({ kind }) => kind === "region")).click();
  expect(await selection(viewer)).toEqual(now.find(({ kind }) => kind === "region"));
});

test("links that come to 0 together are links, listed or not, and what no list has may be the most", async ({ viewer, server }) => {
  // The innermost of three groups: what joins it to a node of the outermost one no list has.
  const graph = (links: Graph["links"], more: Partial<Graph> = {}): Graph => ({
    nodes: 8, maxZoom: 6, hasAmounts: true, links, place: (node) => [node < 6 ? 0.3 + 0.05 * node : 0.27 + 0.1 * node - 0.06 * (node - 6), 0.5],
    regions: [{ parent: 0, x: 0.45, y: 0.5, r: 0.3, from: 0, to: 6 }, { parent: 0, x: 0.9, y: 0.5, r: 0.09, from: 6, to: 8 }, { parent: 1, x: 0.38, y: 0.5, r: 0.12, from: 0, to: 4 }, { parent: 3, x: 0.325, y: 0.5, r: 0.04, from: 0, to: 2 }],
    ...more,
  });
  const shown = section(viewer, PANEL.strongest).locator(".shown");
  const look = async (links: Graph["links"], more?: Partial<Graph>): Promise<void> => {
    await serves(server, graph(links, more));
    await drawn(viewer, server, "meeting", open);
    await select(viewer, { kind: "region", id: 4 });
  };
  await look([[0, 1, 1], [0, 4, 3.5], [1, 5, -3.5]]);
  await expect(saidIn(viewer)).toHaveText("2 nodes, 25 % of the graph.");
  await expect(shown).toHaveText("2 more are not listed: they lead to single nodes, or are too many to read here");
  await expect(viewer.locator(".caption")).toContainText("2 links not listed");
  await look([[0, 1, 1], [0, 4, 3.5], [1, 5, -3.5], [0, 2, 1]]);
  await expect(saidIn(viewer)).toHaveText("2 nodes, 25 % of the graph.");
  await expect(shown).toHaveText(/^Showing 1 of 1 · 33 % of the links\. 2 more are not listed/);
  // The same without an amount below 0: more is not listed than joins it to node 2.
  await look([[0, 1, 1], [0, 4, 3.5], [0, 2, 1]]);
  await expect(saidIn(viewer)).toHaveText("2 nodes, 25 % of the graph.");
  await look([[0, 1, 1], [0, 4, 1], [0, 2, 3]]);
  await expect(saidIn(viewer)).toHaveText("2 nodes, 25 % of the graph. Most joined to 2: 75 % of its links to the outside, by value.");
  // One link is one.
  await look([[0, 1], [0, 4], [0, 2]], { hasAmounts: false });
  await expect(shown).toHaveText("Showing 1 of 1 · 50 % of the links. 1 more is not listed: it leads to a single node");
  // One that is not listed and as much is of one other thing, and is said.
  await look([[0, 1, 1], [0, 4, 1], [0, 2, 1]]);
  await expect(saidIn(viewer)).toHaveText("2 nodes, 25 % of the graph. Most joined to 2 and, as much, to 1 other: 50 % of its links to the outside each, by value.");
  // Two amounts that a binary64 does not tell apart are two.
  await look([[0, 2, 2n ** 60n], [0, 3, 2n ** 60n + 1n]]);
  await expect(saidIn(viewer)).toHaveText("2 nodes, 25 % of the graph. Most joined to 3: 50 % of its links to the outside, by value.");
});

test("a sum of 0 is no graph without links, and no share is made of what may be below 0", async ({ viewer, server }) => {
  const parts = (): Promise<string[]> => statsIn(viewer, PANEL.holding);
  const none = [[0, 1, 0n], [2, 3, 0n], [1, 2, 0n], [0, 3, 0n]] as const;
  await serves(server, row([2, 2], none, { hasAmounts: true }));
  await drawn(viewer, server, "meeting", open);
  await expect(viewer.locator(".top .title span")).toHaveText("4 nodes · 4 links");
  await expect(saidIn(viewer)).toHaveText(`50 % of the links stay inside a group.${NOT_COMPUTED}`);
  expect(await parts()).toEqual(["Inside the groups | 2 | 50 %", "Between them | 2 | 50 %"]);
  await select(viewer, { kind: "node", id: 0 });
  await expect(saidIn(viewer)).toHaveText(/Most joined to .+: 50 % of its links/);
  // A largest amount of 0 has an empty bar, as each amount beside it.
  await serves(server, row([2, 2, 2], [[0, 1, 5], [2, 3, 1], [1, 2, 0], [3, 4, 0]], { hasAmounts: true }));
  await drawn(viewer, server, "meeting", open);
  const pairs = section(viewer, PANEL.pairs("value")).locator(".row");
  await expect(pairs.locator(".amount")).toHaveText(["≈ 0", "≈ 0"]);
  expect(await pairs.locator(".bar i").evaluateAll((all) => all.map((bar) => (bar as HTMLElement).style.width))).toEqual(["0%", "0%"]);
  await serves(server, row([4], none, { hasAmounts: true }));
  await drawn(viewer, server, "meeting", open);
  await expect(saidIn(viewer)).toHaveText("All its nodes are in one group.");
  // A loop, of which no extent of the file says that it is below 0: with the second one no part is below 0 itself.
  for (const loop of [-20, -3]) {
    await serves(server, row([2, 2, 1], [[0, 1, 5.5], [2, 3, 2], [1, 2, 1], [3, 4, 1], [0, 0, loop]], { hasAmounts: true }));
    await drawn(viewer, server, "meeting", open);
    await expect(saidIn(viewer), `${loop}`).toHaveText(`60 % of the links stay inside a group.${NOT_COMPUTED}`);
    expect(await parts(), `${loop}`).toEqual(["Inside the groups | 3 | 60 %", "Between them | 2 | 40 %"]);
  }
});

test("a share stands beside the amount that it is of, and the links are those of the bar", async ({ viewer, server }) => {
  const maps = await counted();
  for (const name of ["full", "directed", "directed-pairs", "grouped", "folded"]) {
    const { links, inside, between } = maps.get(`${name}.egmap`)!.overview;
    await drawn(viewer, server, name, open);
    const holding = section(viewer, PANEL.holding);
    // Of `grouped` the main measure counts how often each link is in the data: that has a word of its own.
    const isOfEvents = name === "grouped";
    await expect(holding.locator("h3 span"), name).toHaveText(isOfEvents ? "events" : "links");
    await expect(holding.locator(".shown"), name).toHaveCount(isOfEvents ? 1 : 0);
    const stats = (await statsIn(viewer, PANEL.holding)).map((stat) => stat.split(" | "));
    const amounts = stats.map(([, amount]) => Number(amount!.replaceAll(",", "")));
    const all = amounts.reduce((sum, n) => sum + n);
    for (const [i, [, , share]] of stats.entries()) expect(share, name).toBe(part(amounts[i]!, all));
    if (isOfEvents) expect([amounts[0], amounts.at(-1)]).toEqual([Number(inside), Number(between)]);
    else expect(amounts, name).toEqual(links.filter((n, i) => i === 0 || i === 3 || n > 0));
    await expect(viewer.locator(".top .title span"), name).toContainText(` ${written(await viewer.evaluate(() => window.map.source.about.edges))} links`);
    if (isOfEvents) await expect(viewer.locator(".caption")).toContainText(/ events are inside closed groups · .* · 261 links$/);
  }
});

test("the amounts of a column have its name and its decimals, and the nodes in no group have a part of their own", async ({ viewer, server }) => {
  const links = [[0, 1, 1250n], [2, 3, 250n], [1, 2, 500n], [4, 5, 500n]] as const;
  const graph = row([2, 2, 2], links, { hasAmounts: true, scale: 2 });
  await serves(server, graph);
  await drawn(viewer, server, "meeting", open);
  await expect(saidIn(viewer)).toHaveText(`80 % of the links stay inside a group, by value.${NOT_COMPUTED}`);
  const pairs = section(viewer, PANEL.pairs("value"));
  await expect(pairs.locator(".amount")).toHaveText(["5.00"]);
  await expect(pairs.locator("h3 span")).toHaveText("value");
  await serves(server, { ...graph, regions: graph.regions.map((region, i) => (i === 2 ? { ...region, kind: 7 } : region)) });
  await drawn(viewer, server, "meeting", open);
  await expect(saidIn(viewer)).toHaveText(`60 % of the links stay inside a group, by value.${NOT_COMPUTED}`);
  expect(await statsIn(viewer, PANEL.holding)).toEqual(["Inside the groups | 15.00 | 60 %", "Among the nodes in no group | 5.00 | 20 %", "Between what is drawn | 5.00 | 20 %"]);
});

test("the main node of a group is its first one, a node in a group of one is in its own, and each way has its name", async ({ viewer, server }) => {
  await serves(server, { ...row([4, 1], [[1, 0], [1, 2], [1, 4], [3, 1]], { isDirected: true }), regions: row([4, 1], []).regions.map((region, i) => ({ ...region, mains: i === 0 ? [1, 2, 3] : [4] })) });
  await drawn(viewer, server, "meeting", open);
  for (const [id, said] of [[1, /^The main node of its group, which has 4 nodes\./], [2, /^In the group of 1\./], [3, /^In the group of 1\./], [4, /^In a group of its own\. Most joined to/]] as const) {
    await select(viewer, { kind: "node", id });
    await expect(saidIn(viewer), `node ${id}`).toHaveText(said);
  }
  await select(viewer, { kind: "node", id: 1 });
  expect(await statsIn(viewer, PANEL.own)).toEqual(["All together | 4", "Out | 3", "In | 1"]);
  server.answer = answerRange;
  for (const [name, id] of [["lone", 2], ["touching", 3]] as const) {
    await drawn(viewer, server, name, open);
    await select(viewer, { kind: "node", id });
    await expect(saidIn(viewer), name).toHaveText(/^In a group of its own\. /);
  }
});

test("a summary says how many groups there are and where one is, and what one of them is", async ({ viewer, server }) => {
  const { arrays } = (await dumpOf("summary")) as unknown as { arrays: { [name: string]: bigint[] } };
  await drawn(viewer, server, "summary", open);
  const overview = await viewer.evaluate(() => window.map.overview!);
  expect(overview.links).toBeNull();
  // It is a summary of `full`.
  expect(overview.groups.map(({ nodes }) => nodes)).toEqual((await counted()).get("full.egmap")!.overview.groups.map(([, nodes]) => nodes));
  await expect(viewer.locator(".panel h2")).toHaveText(`${overview.groups.length + overview.small} groups`);
  for (const { name: { id }, nodes } of overview.groups) expect(BigInt(nodes)).toBe(arrays["regions.nodes"]![id]);
  const largest = section(viewer, PANEL.largest);
  await expect(largest.locator(".row")).toHaveCount(overview.groups.length);
  const name = await largest.locator(".name").first().innerText();
  await largest.locator(".row").first().click();
  await atRest(viewer);
  await expect(viewer.locator(".top [aria-current]")).toHaveText(name);
  await expect(viewer.locator(".panel h2")).toHaveText(name);
  await expect(saidIn(viewer)).toHaveText(new RegExp(`^${overview.groups[0]!.nodes} nodes, \\d+ % of the graph\\.${splitOfFull(overview.groups[0]!.name.id)}$`));
  await viewer.locator(".panel .clear").click();
  await expect(viewer.locator(".panel .kind")).toHaveText(PANEL.overview);
});

test("a name of the file, whichever way it is read, leaves the numbers beside it as they are", async ({ viewer, server }) => {
  /** Whether each character of a text is to the right of the one before it, in the picture. */
  const isInOrder = (part: string, text: string): Promise<boolean> => viewer.evaluate(([part, text]) => {
    const one = document.querySelector("div")!.shadowRoot!.querySelector(part)!;
    const all = document.createTreeWalker(one, NodeFilter.SHOW_TEXT);
    while (all.nextNode()) {
      const node = all.currentNode as Text;
      const from = node.data.indexOf(text);
      if (from < 0) continue;
      const lefts = Array.from(text, (_, i) => {
        const range = document.createRange();
        range.setStart(node, from + i);
        range.setEnd(node, from + i + 1);
        // Also where the line goes on below.
        const { left, top } = range.getBoundingClientRect();
        return 1e5 * Math.round(top) + left;
      });
      return lefts.every((left, i) => i === 0 || left > lefts[i - 1]!);
    }
    throw new Error(`no ${text} in ${one.textContent}`);
  }, [part, text] as const);
  for (const name of ["\u202eturned", "a\u2069\u202eb", "שלום 12", "سلام"]) {
    await serves(server, row([3, 3], [[0, 1], [0, 3], [3, 4]], { regions: row([3, 3], []).regions.map((region, i) => ({ ...region, mains: [3 * i] })) }), { map: name, node: (id) => `${name}${id}` });
    await drawn(viewer, server, "meeting", open);
    expect(await isInOrder(".top .title span", "6 nodes · 3 links"), name).toBe(true);
    await select(viewer, { kind: "node", id: 4 });
    expect(await isInOrder(".panel .said", "100 % of its links"), name).toBe(true);
    for (const text of await viewer.locator(".beside [title], .top [title]").evaluateAll((all) => all.map((one) => (one as HTMLElement).title))) {
      expect(text.replace(/\u2068[^\u2068\u2069]*\u2069/g, ""), name).not.toMatch(/[\u202e\u0590-\u08ff]/);
    }
  }
});

test("the way has no step of the view before while the names of this one are on their way, and is that of the goal in a flight", async ({ viewer, server }) => {
  await serves(server, NEST);
  await drawn(viewer, server, "meeting", { ...open, width: 720 });
  const steps = viewer.locator(".top .way li");
  await moved(viewer, { x: 0.4, y: 0.5, zoom: 1.5 });
  await expect(steps).toHaveText([BAR.whole, "Group of 0"]);
  // A slow machine: no name comes.
  await viewer.evaluate(() => Object.defineProperty(window.map, "called", { value: () => undefined, configurable: true }));
  await moved(viewer, { x: 0.88, y: 0.5, zoom: 2.7 });
  await expect(steps).toHaveText([BAR.whole, BAR.between]);
  await steps.nth(1).locator("button").click();
  await atRest(viewer);
  await isFitted(viewer, [NEST.regions[1]!]);
  await viewer.evaluate(() => { delete (window.map as { called?: unknown }).called; });
  await atRest(viewer);
  await expect(steps).toHaveText([BAR.whole, "Group of 50"]);
  // Nor is it known which groups are around.
  await viewer.evaluate(() => Object.defineProperty(window.map, "way", { value: undefined, configurable: true }));
  await atRest(viewer);
  await expect(steps).toHaveText([BAR.whole, BAR.between]);
  await expect(steps.locator("button")).toHaveCount(1);
  // What the tools asked for in a picture is a part of what that waits for.
  await viewer.evaluate(() => { delete (window.map as { way?: unknown }).way; });
  await atRest(viewer);
  const isSettled = await viewer.evaluate(async () => {
    // Later than the map waits between two questions, so that only a tool asks for something.
    await new Promise((done) => setTimeout(done, 200));
    let [before, asked]: [boolean, unknown] = [false, null];
    const end = window.map.on(() => {
      before = window.map.shown.isSettled;
      asked = window.map.called({ kind: "node", id: 37 });
    });
    const { camera } = window.map.state;
    window.map.set({ camera: { ...camera, zoom: camera.zoom + 1e-9 } }, "move");
    await new Promise(requestAnimationFrame);
    const after = window.map.shown.isSettled;
    end();
    return [before, asked === undefined, after];
  });
  expect(isSettled).toEqual([true, true, false]);

  await viewer.clock.install();
  await drawn(viewer, server, "meeting", { ...open, width: 720, motion: true });
  await moved(viewer, { x: 0.4, y: 0.5, zoom: 2 });
  await viewer.clock.pauseAt(await viewer.evaluate(() => Date.now() + 1000));
  await viewer.evaluate(() => window.map.set({ goal: { x: 0.88, y: 0.5, zoom: 2.7 } }, "step"));
  await viewer.clock.runFor(100);
  // A picture for what comes, and the flight hardly goes on.
  await expect.poll(async () => {
    await viewer.clock.runFor(16);
    return steps.allInnerTexts();
  }).toEqual([BAR.whole, "Group of 50"]);
  expect(await viewer.evaluate(() => window.map.state.camera.x)).toBeLessThan(0.88);
});

test("the panel keeps what it says while more comes, also with the pointer on the map between two pictures", async ({ viewer, server }) => {
  await serves(server, NEST);
  await drawn(viewer, server, "meeting", open);
  await select(viewer, { kind: "region", id: 1 });
  const said = await viewer.locator(".panel").innerText();
  expect(said).toContain(PANEL.main);
  const next = await viewer.evaluate(async () => {
    const { requestAnimationFrame: real } = window;
    const held: FrameRequestCallback[] = [];
    window.requestAnimationFrame = (paint) => held.push(paint);
    // Two names come before the next picture, and after each the pointer asks what is under it.
    for (const id of [37, 38]) {
      while (window.map.called({ kind: "node", id }) === undefined) await new Promise((done) => setTimeout(done, 5));
      window.map.at(300, 300);
    }
    window.requestAnimationFrame = real;
    for (const paint of held) paint(performance.now());
    return [held.length > 0, (document.querySelector("div")!.shadowRoot!.querySelector(".panel") as HTMLElement).innerText];
  });
  expect(next).toEqual([true, said]);
});

test("a group is on the way from 0.4 of the shorter side of the view on", async ({ viewer, server }) => {
  await serves(server, NEST);
  await drawn(viewer, server, "meeting", open);
  const height = await viewer.evaluate(() => window.map.size.height);
  const { x, y, r } = NEST.regions[1]!;
  for (const [part, isOn] of [[0.41, true], [0.39, false]] as const) {
    await moved(viewer, { x, y, zoom: Math.log2(part * height / (2 * r) / 256) });
    await expect(viewer.locator(".top .way li"), `${part}`).toHaveCount(isOn ? 2 : 1);
  }
});

test("the keyboard stays in the panel, at the heading of what it brought there", async ({ viewer, server }) => {
  await serves(server, TOWN);
  const focused = (): Promise<string> => viewer.evaluate(() => document.querySelector("div")!.shadowRoot!.activeElement?.tagName ?? "none");
  for (const width of [1440, 720, 390]) {
    await drawn(viewer, server, "meeting", { ...open, width });
    if (width <= 720) await viewer.locator(".toggle").click();
    await atRest(viewer);
    await section(viewer, PANEL.largest).locator(".row").first().focus();
    await viewer.keyboard.press("Enter");
    await atRest(viewer);
    await expect(viewer.locator(".panel h2"), `${width} px`).toBeFocused();
    const chosen = await selection(viewer);
    expect(chosen).not.toBeNull();
    // A second one does nothing, and the next stop is the first button of the panel.
    await viewer.keyboard.press("Enter");
    expect(await selection(viewer)).toEqual(chosen);
    await viewer.keyboard.press("Tab");
    await expect(viewer.locator(".panel .clear")).toBeFocused();
    await viewer.keyboard.press("Enter");
    await atRest(viewer);
    expect(await selection(viewer)).toBeNull();
    expect(await focused()).toBe("H2");
    await viewer.keyboard.press("Enter");
    expect(await selection(viewer)).toBeNull();
  }
});

test("while the panel is closed nothing is read for it", async ({ viewer, server }) => {
  await serves(server, TOWN);
  // Every tool asks the map: how often one asked for what is at its top.
  await drawn(viewer, server, "meeting", { ...open, width: 720 });
  await viewer.evaluate(() => {
    const [own, asked] = [Object.getOwnPropertyDescriptor(Object.getPrototypeOf(window.map), "overview")!, { count: 0 }];
    Object.assign(window, { asked });
    Object.defineProperty(window.map, "overview", { get() { asked.count++; return own.get!.call(this) as unknown; } });
  });
  const asked = (): Promise<number> => viewer.evaluate(() => (window as unknown as { asked: { count: number } }).asked.count);
  await moved(viewer, { x: 0.5, y: 0.5, zoom: 2 });
  expect(await asked()).toBe(0);
  await viewer.locator(".toggle").click();
  expect(await asked()).toBeGreaterThan(0);
});

test("the list of the pairs has no circle of small groups, which is not one group", async ({ viewer, server }) => {
  for (const name of ["folded", null]) {
    if (name === null) await serves(server, TOWN);
    await drawn(viewer, server, name ?? "meeting", open);
    const strongest = await viewer.evaluate(() => window.map.overview!.links!.strongest.length);
    const pairs = section(viewer, PANEL.pairs(null));
    if (strongest > 0) await expect(pairs.locator(".row")).toHaveCount(strongest);
    for (const said of await viewer.locator(".panel .row .name").allInnerTexts()) expect(said).not.toContain("small group");
    server.answer = answerRange;
  }
});

/** What a map shows beside its canvases, and what it says to who does not see it. */
const allSaid = (viewer: Page): Promise<string[]> => viewer.evaluate(() => {
  const root = document.querySelector("div")!.shadowRoot!;
  return [
    ...[...root.querySelectorAll<HTMLElement>(".map *")].flatMap((one) =>
      [...[...one.childNodes].filter(({ nodeType }) => nodeType === 3).map(({ textContent }) => textContent!), one.title, one.getAttribute("aria-label") ?? ""]),
    ...window.map.shown.labels.flatMap(({ says }) => says), ...window.map.shown.plates.map(({ text }) => text),
  ].filter((text) => text !== "");
});
const contents = async function* (viewer: Page, server: Server): AsyncGenerator<string> {
  for (const [name, entities] of [
    ["folded", [{ kind: "region", id: 1 }, { kind: "region", id: 2 }, { kind: "node", id: 0 }]], ["grid", [{ kind: "region", id: 1 }, { kind: "node", id: 0 }]],
    ["directed-pairs", [{ kind: "region", id: 1 }]], ["full", [{ kind: "region", id: 1 }]], ["empty", []], ["summary", []],
  ] as const) {
    await drawn(viewer, server, name, open);
    for (const entity of [null, ...entities]) {
      await select(viewer, entity);
      yield `${name}, ${entity === null ? "all" : `${entity.kind} ${entity.id}`}`;
    }
  }
  // The colour by a level, by a layer of numbers and by one of kinds, with its key; the search with hits and without one; the choices of a figure.
  await drawn(viewer, server, "full", open);
  const colour = viewer.getByRole("combobox", { name: COLOUR.choice });
  for (const said of [COLOUR.level(2), COLOUR.layer("layer l1"), COLOUR.layer("layer l11")]) {
    await colour.selectOption({ label: said });
    for (const entity of [null, { kind: "region", id: 1 }] as const) {
      await select(viewer, entity);
      yield `${said}, ${entity === null ? "all" : "a group"}`;
    }
  }
  const field = viewer.getByRole("combobox", { name: /^Find/ });
  for (const [text, says] of [["1", /^Showing 8 of/], ["nobody", FIND.nothing("nobody", ["groups"])]] as const) {
    await field.fill(text);
    await expect(viewer.locator(".hits [role=status]")).toHaveText(says);
    await atRest(viewer);
    yield `the search of ${text}`;
  }
  await viewer.locator(".save summary").click();
  yield "the choices of a figure";
  // Several things, a notice, a view with nothing in it, the focus, and a map that the browser took the graphics from.
  // A name can be one long word.
  await serves(server, TREE, { node: (id) => `0x${String(id).padStart(64, "4a")}` });
  await drawn(viewer, server, "meeting", open);
  await viewer.evaluate(() => window.map.set({
    notice: "", selection: [["region", 4, "or"], ["region", 6, "or"], ["region", 7, "and not"]].map(([kind, id, join]) => ({ kind: "point", value: { kind, id }, join }) as Clause),
  }, "step"));
  for (const notice of [NOTICE.otherMap, NOTICE.notHere, NOTICE.tooMany(256), NOTICE.unread, NOTICE.noColour, NOTICE.noFigure]) {
    await viewer.evaluate((notice) => window.map.set({ notice }, "move"), notice);
    await atRest(viewer);
    yield `several, ${notice}`;
  }
  await select(viewer, { kind: "region", id: 2 });
  await moved(viewer, { x: 0.8, y: 0.4, zoom: 7 });
  await expect(viewer.locator(".nothing")).toBeVisible();
  yield "nothing here";
  await viewer.getByRole("application").focus();
  await viewer.keyboard.press("ArrowDown");
  await expect(viewer.locator(".tag")).toContainText("1 of 2");
  yield "the focus";
  await lose(viewer);
  await expect(viewer.locator(".notices .empty")).toHaveText(NOTICE.lost);
  yield "no graphics";
  server.answer = answerRange;
};

test("no text beside the map or on it has a word of the format, a key of a path or a multiple of chance", async ({ viewer, server }) => {
  let seen = 0;
  for await (const what of contents(viewer, server)) {
    const said = await allSaid(viewer);
    // The names of the fixture `full` are those that a user gave.
    expect(said.filter((text) => /region|\bedges?\b|aggregate|communit|^[#+]\d|\/#|× ?expected/i.test(text)), what).toEqual([]);
    seen += said.length;
  }
  expect(seen).toBeGreaterThan(200);
});

test("axe-core finds nothing on the bar and on each content of the panel, dark and light, wide and narrow", async ({ viewer, server }) => {
  await viewer.addScriptTag({ content: axe.source });
  let checked = 0;
  const check = async (what: string): Promise<void> => {
    const { found, passes } = await viewer.evaluate(async () => {
      const { axe: own } = window as unknown as { axe: typeof axe };
      const { violations, incomplete, passes } = await own.run(document, {
        // These are of the page around the viewer, which has nothing here.
        rules: Object.fromEntries(["region", "landmark-one-main", "page-has-heading-one", "document-title", "html-has-lang"].map((id) => [id, { enabled: false }])),
      });
      // What it could not decide is a finding too, but for the map itself, where one thing lies over another.
      return {
        passes: passes.length,
        // The order of the headings is checked below: it does not find the one before in a shadow root.
        // Nor does it know the colour of a canvas, on which the words of an empty map lie, or what lies under the panel.
        // Two lines of one text, the sentence of no hit, have different things under their box: that of a hit is decided, in the same colours.
        found: [...violations, ...incomplete.filter(({ id, nodes }) => id !== "heading-order" && nodes.some(({ html }) => !/class="(empty|tag)"|<p class="" role="status"/.test(html)))].map(({ id, nodes }) => `${id}: ${nodes.map(({ html, any }) => `${html.slice(0, 120)} ${any.map(({ message }) => message).join()}`).join(" | ")}`),
      };
    });
    expect(found, what).toEqual([]);
    expect(passes, what).toBeGreaterThan(5);
    expect(await viewer.locator(".panel").evaluate((one) => one.scrollWidth <= one.clientWidth), `${what}: the panel is as wide as what it says`).toBe(true);
    const levels = await viewer.locator(".panel :is(h1, h2, h3, h4)").evaluateAll((all) => all.map(({ tagName }) => tagName));
    expect(levels.join(), what).toMatch(/^H2(,H3)*$/);
    checked++;
  };
  for await (const what of contents(viewer, server)) await check(what);
  for (const theme of ["dark", "light"] as const) {
    for (const width of [1440, 390]) {
      await serves(server, NEST);
      await drawn(viewer, server, "meeting", { ...open, width, theme });
      if (width === 390) await viewer.locator(".toggle").click();
      for (const entity of [null, { kind: "region", id: 1 }, { kind: "node", id: 0 }] as const) {
        await select(viewer, entity);
        await moved(viewer, { x: 0.4, y: 0.5, zoom: 7.5 });
        await check(`${theme}, ${width} px, ${entity?.kind ?? "all"}`);
      }
    }
  }
  expect(checked).toBeGreaterThan(20);
});
