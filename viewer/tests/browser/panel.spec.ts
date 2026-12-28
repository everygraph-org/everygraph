// SPDX-License-Identifier: Apache-2.0 OR MIT
// The bar and the panel: what they say of a map before any click, of a group and of a node, and
// where each of their buttons goes.

import axe from "axe-core";
import { expect, type Locator, type Page } from "@playwright/test";
import type { Camera, Entity } from "../../src/view/view.ts";
import { BAR, PANEL, percent, written } from "../../src/words.ts";
import { graphFile } from "../graph-file.ts";
import { answerRange, type Server } from "../server.ts";
import { counted, dumpOf } from "../unit/expected.ts";
import type { Graph } from "../unit/graph.ts";
import { atRest, drawn, moved } from "./map.ts";
import { test } from "./page.ts";

const serves = async (server: Server, graph: Graph): Promise<void> => {
  const map = await graphFile(graph);
  server.answer = (request, response) => answerRange(request, response, map);
};
const open = { hasOwnLines: true, hasPanel: true, width: 1440, height: 900 } as const;
const camera = (viewer: Page): Promise<Camera> => viewer.evaluate(() => window.map.state.camera);
const selection = (viewer: Page): Promise<Entity | null> => viewer.evaluate(() => window.map.state.selection);
const select = async (viewer: Page, selection: Entity | null): Promise<void> => {
  await viewer.evaluate((selection) => window.map.set({ selection }, "step"), selection);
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
  await expect(viewer.locator(".panel .said")).toHaveText("53 % of the links stay inside the groups that are drawn one by one.");
  server.answer = answerRange;
  await drawn(viewer, server, "meeting", open);
  expect(await parts()).toEqual([["Inside the groups", 13], ["Between them", 1]]);
});

test("each row of the first view goes to its group or its two groups, and each list says how much of it is there", async ({ viewer, server }) => {
  await serves(server, TOWN);
  await drawn(viewer, server, "meeting", open);
  const [groups, pairs] = [section(viewer, PANEL.largest), section(viewer, PANEL.pairs(false))];
  await expect(groups.locator(".shown")).toContainText("Showing 6 of 12, and 5 small ones");
  await expect(pairs.locator(".shown")).toContainText("Showing 10 of 13 joined pairs.");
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
  for (const [i, { ends: [a, b] }] of overview.strongest.entries()) {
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

for (const width of [1440, 720, 390]) {
  test(`${width} px: the bar says what is open and where one is, and each step goes there by pointer and by key, whatever is selected`, async ({ viewer, server }) => {
    await serves(server, NEST);
    await drawn(viewer, server, "meeting", { ...open, width });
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
    const isShort = width === 390;
    const shown = isShort || width === 720 ? [all[0]!, BAR.between, ...all.slice(-2)] : all;
    await expect(steps).toHaveText(shown);
    if (shown.length < all.length) await expect(steps.nth(1)).toHaveAttribute("title", all.slice(1, -2).join(" › "));
    // Nothing of the bar is outside it, and it moves no map.
    const box = (await bar.boundingBox())!;
    for (const part of await bar.locator("button, select, .title").all()) {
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
    await viewer.keyboard.press("Tab");
    await expect(bar.getByLabel(BAR.links)).toBeFocused();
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
  await select(viewer, null);
  await expect(panel.locator(".kind")).toHaveText(PANEL.overview);
});

const part = (most: number, all: number): string => percent(most, all - most);
test("the sentences are right for a graph with directions, without them, with a signed measure, without links, with one group and with none", async ({ viewer, server }) => {
  const maps = await counted();
  const whole = viewer.locator(".panel .said");
  // The main measure of `full` and `directed` is a sum with amounts below 0, of which a part says nothing: that is of the links.
  for (const name of ["directed-pairs", "grouped", "meeting", "full", "directed"]) {
    const { held: [inside, all], groups, strongest } = maps.get(`${name}.egmap`)!.overview;
    await drawn(viewer, server, name, open);
    await expect(whole, name).toHaveText(`${part(inside, all)} of the links stay inside a group.`);
    const nodes = await viewer.evaluate(() => window.map.source.about.nodes);
    for (const [i, [group, size]] of groups.entries()) {
      await select(viewer, { kind: "region", id: Number(group.split(" ")[1]) });
      const [most, out, ends] = strongest[i]!;
      const said = await whole.innerText();
      expect(said, `${name}: ${group}`).toMatch(/^[\d,]+ nodes, \d+ % of the graph\. Most joined to the group .+: .+ of its links to the outside( each)?\.$/);
      expect(said).toContain(`${size} nodes, ${part(size, nodes)} of the graph`);
      expect(said, `${name}: ${group}`).toContain(`: ${part(most, out)} of its links to the outside${ends > 1 ? " each" : ""}.`);
    }
  }
  for (const [name, title, said] of [
    ["no-edge", "1 group", "All its nodes are in one group. It has no links."], ["one-node", "1 group", "All its nodes are in one group. It has no links."],
    ["two-nodes", "1 group", "All its nodes are in one group."], ["empty", "0 nodes", "This graph has no nodes."],
    ["summary", "47 nodes", "A summary: it has the groups, and no single node or link."],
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
        // Nor does it know the colour of a canvas, on which the words of an empty map lie.
        found: [...violations, ...incomplete.filter(({ id, nodes }) => id !== "heading-order" && nodes.some(({ html }) => !html.includes('class="empty"')))].map(({ id, nodes }) => `${id}: ${nodes.map(({ html, any }) => `${html.slice(0, 120)} ${any.map(({ message }) => message).join()}`).join(" | ")}`),
      };
    });
    expect(found, what).toEqual([]);
    expect(passes, what).toBeGreaterThan(5);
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
