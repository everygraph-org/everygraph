// SPDX-License-Identifier: Apache-2.0 OR MIT
// The colour of the map by the groups, by a level or by a layer of the file: the choice, the key
// with its numbers against the file, and its place in the address, the caption and the history.

import { expect, type Page } from "@playwright/test";
import type { Layer } from "../../src/format/metadata.ts";
import type { EverygraphMap } from "../../src/page/viewer.ts";
import { CAPTION, COLOUR, meanOf, NOTICE, percent, valueOf, written } from "../../src/words.ts";
import { gunzipSync, gzipSync } from "node:zlib";
import { withMetadata } from "../made.ts";
import { answerRange, mapBytes, type Server } from "../server.ts";
import { dumpOf } from "../unit/expected.ts";
import { atRest, drawn, seenColours, select, text } from "./map.ts";
import { test } from "./page.ts";

const open = { hasOwnLines: true, hasPanel: true, width: 1440, height: 900 } as const;
const choice = (page: Page) => page.getByRole("combobox", { name: COLOUR.choice });
/** The key as it is read: of each colour its name and its count, with the part that it is; and the numbers below. */
const keyOf = (page: Page) => page.evaluate(() => {
  // Found and read in one go: a section that the panel replaced in between has no colours.
  const section = document.querySelector("div")!.shadowRoot!.querySelector(".panel section:has(.key)")!;
  return {
    rows: [...section.querySelectorAll(".key li")].map((row) => [...row.querySelectorAll("span, small")].map(({ textContent }) => textContent)),
    colours: [...section.querySelectorAll<HTMLElement>(".key i")].map((one) => {
      const { backgroundColor, borderColor } = getComputedStyle(one);
      return (one.className === "none" ? borderColor : backgroundColor).match(/\d+/g)!.slice(0, 3).map(Number);
    }),
    stats: [...section.querySelectorAll(".stat")].map((row) => [...row.querySelectorAll("span")].map(({ textContent }) => textContent)),
  };
});

interface Dump { readonly arrays: Record<string, (bigint | string)[]>; readonly metadata: { readonly layers: Record<string, { readonly [name: string]: bigint | string | string[] }> } }
/** The numbers of a layer as the format writes them: the bits of a float, and hexadecimal digits of a sum of decimals. */
function amountOf(raw: bigint | string, type: string, isSum = false): number | bigint {
  if (type.startsWith("float")) {
    const bits = Buffer.alloc(8);
    if (type === "float64" || isSum) bits.writeBigUInt64LE(BigInt(raw));
    else bits.writeUInt32LE(Number(raw));
    return type === "float64" || isSum ? bits.readDoubleLE() : bits.readFloatLE();
  }
  return typeof raw === "string" && /^[0-9a-f]{64}$/.test(raw) ? BigInt.asIntN(256, BigInt(`0x${raw}`)) : BigInt(raw);
}

test("each choice colours the map, and every number of its key is in the file, for the whole map and for a group", async ({ viewer, server }) => {
  const { arrays, metadata: { layers } } = await dumpOf("full") as unknown as Dump;
  await drawn(viewer, server, "full", open);
  const depths = await viewer.evaluate(() => window.map.source.about.metadata.levels.length);
  await expect(choice(viewer).locator("option")).toHaveText([
    COLOUR.level(1), ...Array.from({ length: depths - 1 }, (_, i) => COLOUR.level(i + 2)), ...Object.keys(layers).map((name) => COLOUR.layer(String(layers[name]!["title"]))),
  ]);
  // The groups at the top are the first choice: the key says it to who scrolls down to it, and the caption needs no word.
  await expect(viewer.locator(".panel section").last()).toContainText(COLOUR.ofLevel(1));
  expect(await text(viewer, ".caption")).not.toContain("colour:");

  const nodes = arrays["regions.nodes"]!.map(Number);
  for (const [name, said] of Object.entries(layers)) {
    const legend = said["legend"] as string[] | undefined;
    const layer = { ...said, scale: said["scale"] === undefined ? undefined : Number(said["scale"]) } as unknown as Layer;
    const width = legend?.length ?? arrays[`layers.${name}.bins`]?.length ?? 0;
    await choice(viewer).selectOption({ label: COLOUR.layer(layer.title) });
    for (const id of [0, 1, 4]) {
      const what = `${name}, region ${id}`;
      await select(viewer, id === 0 ? null : { kind: "region", id });
      await expect(viewer.locator(".panel section h3").first(), "the key is the first part").toContainText(COLOUR.layer(layer.title));
      await atRest(viewer);
      const { rows, stats } = await keyOf(viewer);
      const count = Number(arrays[`layers.${name}.region.count`]![id]);
      const parts = Array.from({ length: width }, (_, i) => Number(arrays[`layers.${name}.hist`]![id * width + i]));
      const none = Number(arrays[`layers.${name}.region.count`]![0]) < nodes[0]! ? [[COLOUR.none, written(nodes[id]! - count), percent(nodes[id]! - count, count)]] : [];
      const amounts = rows.slice(0, rows.length - none.length);
      expect(rows.slice(amounts.length), what).toEqual(none);
      if (legend !== undefined) {
        expect(amounts, what).toEqual(legend.map((kind, i) => [kind === "" ? COLOUR.noName : kind, written(parts[i]!), percent(parts[i]!, nodes[id]! - parts[i]!)]));
        expect(stats, what).toEqual([]);
        continue;
      }
      const [sum, least, most] = ["sum", "min", "max"].map((which) => amountOf(arrays[`layers.${name}.region.${which}`]![id]!, layer.type, which === "sum")) as [number | bigint, number | bigint, number | bigint];
      if (width > 0) expect(amounts.reduce((sum, [, amount]) => sum + Number(amount!.replaceAll(",", "")), 0), `${what}: the steps have all that have a value`).toBe(count);
      // Without bins the file does not say how many are in each step, and then no number is there.
      else expect(amounts.map(([, amount]) => amount), what).toEqual(amounts.map(() => ""));
      expect(stats.slice(0, 3), what).toEqual([[COLOUR.mean, meanOf(layer, sum, count, true)], [COLOUR.least, valueOf(layer, least, true)], [COLOUR.largest, valueOf(layer, most, true)]]);
      if (width > 0) {
        const largest = amounts.toSorted(([, a], [, b]) => Number(b!.replaceAll(",", "")) - Number(a!.replaceAll(",", "")))[0]!;
        expect(stats[3], what).toEqual([COLOUR.most, largest[0]]);
      }
    }
    await expect.poll(() => text(viewer, ".caption"), name).toContain(CAPTION.layer(layer));
  }
});

test("a circle has the colour that the key gives to most of its nodes, and the same hollow sign says that there is no value", async ({ viewer, server }) => {
  const { arrays, metadata: { layers } } = await dumpOf("full") as unknown as Dump;
  await drawn(viewer, server, "full", open);
  for (const [name, { title, legend }] of Object.entries(layers).filter(([, { legend }]) => Array.isArray(legend) && legend.length > 0) as unknown as [string, { title: string; legend: string[] }][]) {
    await choice(viewer).selectOption({ label: COLOUR.layer(title) });
    await atRest(viewer);
    const { colours } = await keyOf(viewer);
    expect(colours.length).toBeGreaterThanOrEqual(legend.length);
    // The left end of each outline at the top: nothing lies over it.
    const tops = await viewer.evaluate(() => window.map.shown.regions.filter(({ id }) => id < 4).map(({ id, x, y, r }) => ({ id, at: [x - r, y] as [number, number] })));
    expect(tops.length).toBe(3);
    const seen = await seenColours(viewer, tops.map(({ at }) => at));
    for (const [i, { id }] of tops.entries()) {
      const parts = Array.from({ length: legend.length }, (_, kind) => Number(arrays[`layers.${name}.hist`]![id * legend.length + kind]));
      const want = parts.every((nodes) => nodes === 0) ? colours.at(-1)! : colours[parts.indexOf(Math.max(...parts))]!;
      expect(Math.max(...seen[i]!.map((part, at) => Math.abs(part - want[at]!))), `${name}, region ${id}: ${seen[i]} for ${want}`).toBeLessThan(12);
    }
  }
});

test("a map without a layer offers the groups and the levels alone", async ({ viewer, server }) => {
  await drawn(viewer, server, "placed", open);
  const levels = await viewer.evaluate(() => window.map.source.about.metadata.levels.length);
  expect(levels).toBeGreaterThan(1);
  await expect(choice(viewer).locator("option")).toHaveText(Array.from({ length: levels }, (_, i) => COLOUR.level(i + 1)));
  await choice(viewer).selectOption({ label: COLOUR.level(2) });
  await atRest(viewer);
  await expect(viewer.locator(".panel section").last()).toContainText(COLOUR.ofLevel(2));
  expect(await text(viewer, ".caption")).toContain(CAPTION.level(2));
});

const hashOf = (page: Page): string => new URL(page.url()).hash;
async function visited(page: Page, server: Server, map: string, hash = ""): Promise<void> {
  await page.goto("about:blank");
  await page.goto(`${server.url}/viewer.html?map=maps/${map}.egmap${hash}`);
  await expect(page.locator(".panel h2")).toBeVisible();
}

test("the colour is in the address and comes back from it, Back and Forward go through it, and a taste is in neither", async ({ page, server }) => {
  await page.emulateMedia({ reducedMotion: "reduce", colorScheme: "dark" });
  await visited(page, server, "full");
  const label = COLOUR.layer("layer l11");
  await choice(page).selectOption({ label });
  await expect(page).toHaveURL(/#(.*&)?layer=layer%20l11(&|$)/);
  await choice(page).selectOption({ label: COLOUR.level(2) });
  await expect(page).toHaveURL(/#(.*&)?level=2(&|$)/);
  await page.goBack();
  await expect(choice(page).locator("option:checked")).toHaveText(label);
  await expect(page.locator(".caption")).toContainText(CAPTION.layer({ title: "layer l11", legend: [] }));
  await page.goBack();
  await expect(choice(page).locator("option:checked")).toHaveText(COLOUR.level(1));
  await page.goForward();
  await expect(choice(page).locator("option:checked")).toHaveText(label);
  await expect(page).toHaveURL(/layer=layer%20l11/);

  // On a machine with another taste the link has the same colour, and no word of the taste.
  const link = hashOf(page);
  expect(link).not.toMatch(/dark|light|theme/);
  await page.emulateMedia({ reducedMotion: "reduce", colorScheme: "light" });
  await visited(page, server, "full", link);
  await expect(choice(page).locator("option:checked")).toHaveText(label);
  await expect(page.locator(".panel .key li").first()).toContainText("bank");
  expect(hashOf(page)).toBe(link);

  // What this map does not have is said, and nothing else of the link is lost.
  await visited(page, server, "placed", "#layer=layer%20l11");
  await expect(page.locator(".notices .said")).toHaveText(NOTICE.noColour + NOTICE.dismiss);
  await expect(choice(page).locator("option:checked")).toHaveText(COLOUR.level(1));
});

test("a page that is loaded again after the map lost its layer has the colour of the groups, and says why", async ({ page, server }) => {
  await visited(page, server, "full");
  await choice(page).selectOption({ label: COLOUR.layer("layer l11") });
  await expect(page).toHaveURL(/layer=layer%20l11/);
  const map = mapBytes("full.egmap");
  const [from, length] = [24, 32].map((at) => Number(map.readBigUInt64LE(at))) as [number, number];
  const { layers: _, ...others } = JSON.parse(gunzipSync(map.subarray(from, from + length)).toString()) as Record<string, unknown>;
  const without = withMetadata(map, gzipSync(JSON.stringify(others)));
  server.answer = (request, response) => answerRange(request, response, without);
  const isOfGroups = async (state: object): Promise<void> => {
    // In one task, for the page writes its state a moment after it changes; and in a later one, for this call has its answer first.
    const reload = page.evaluate((state) => void setTimeout(() => {
      history.replaceState({ ...history.state as object, ...state }, "");
      location.reload();
    }), state);
    await Promise.all([page.waitForEvent("load"), reload]);
    await expect(page.locator(".notices .said")).toHaveText(NOTICE.noColour + NOTICE.dismiss);
    await expect(choice(page).locator("option:checked")).toHaveText(COLOUR.level(1));
    await expect(page.locator(".panel h2")).toHaveText("3 groups");
    // A moment after it is at rest the page writes its own entry, over any that is written before.
    await expect.poll(() => page.evaluate(() => (history.state as { colour: unknown }).colour)).toBe(1);
  };
  await isOfGroups({});
  // A level that the map does not have, too.
  await isOfGroups({ colour: 9 });
});

test("an element has its colour from its attributes", async ({ page, server }) => {
  await page.route("**/article.html", (route) => route.fulfill({
    contentType: "text/html", body: '<!doctype html><title>An article</title><everygraph-map src="maps/full.egmap" layer="l12"></everygraph-map><script type="module" src="viewer.js"></script>',
  }));
  await page.goto(`${server.url}/article.html`);
  const colour = () => page.locator("everygraph-map").evaluate((one) => (one as EverygraphMap).map?.state.colour ?? null);
  await expect.poll(colour).toBe("l12");
  await page.locator("everygraph-map").evaluate((one) => {
    one.removeAttribute("layer");
    one.setAttribute("level", "2");
  });
  await expect.poll(colour).toBe(2);
});

test("a value is said in the tag of a thing, and one node has it as its own and not as a mean", async ({ viewer, server }) => {
  const { arrays } = await dumpOf("full") as unknown as Dump;
  await drawn(viewer, server, "full", open);
  await choice(viewer).selectOption({ label: COLOUR.layer("layer l1") });
  const layer = { title: "layer l1", unit: "EUR" };
  await select(viewer, { kind: "region", id: 1 });
  await atRest(viewer);
  await expect(viewer.locator(".tag")).toContainText(COLOUR.ofCircle(meanOf(layer, BigInt(arrays["layers.l1.region.sum"]![1]!), Number(arrays["layers.l1.region.count"]![1]), true)));
  const node = await viewer.evaluate(() => window.map.shown.nodes[0]!.id);
  await select(viewer, { kind: "node", id: node });
  await atRest(viewer);
  const value = valueOf(layer, BigInt(arrays["layers.l1.node"]![arrays["order.map"]!.map(Number).indexOf(node)]!), true);
  await expect(viewer.locator(".tag")).toContainText(value);
  expect((await keyOf(viewer)).stats).toEqual([[COLOUR.value, value]]);
});
