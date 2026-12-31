// SPDX-License-Identifier: Apache-2.0 OR MIT
// The state of a map outside the page: in its address, in the history of the browser, and in the
// attributes of the element.

import { expect, type Page } from "@playwright/test";
import type { Selection } from "../../src/view/selection.ts";
import { MOST_CLAUSES } from "../../src/view/address.ts";
import type { Camera } from "../../src/view/view.ts";
import { BAR, NOTICE, PANEL } from "../../src/words.ts";
import type { EverygraphMap } from "../../src/page/viewer.ts";
import { answerRange, mapBytes, rangeOf, type Server } from "../server.ts";
import { test } from "./page.ts";
import type { Graph } from "../unit/graph.ts";
import { serves, TREE } from "./tree.ts";

const heading = (page: Page) => page.locator(".panel h2");
const row = (page: Page, title: string, name: string) =>
  page.locator(".panel section", { has: page.locator("h3", { hasText: title }) }).getByTitle(name, { exact: true });
/** The page of a map, without the time of its flights. */
async function opened(page: Page, server: Server, hash = ""): Promise<void> {
  await page.emulateMedia({ reducedMotion: "reduce" });
  // The same address with another hash loads nothing.
  await page.goto("about:blank");
  await writtenBy(page, () => page.goto(`${server.url}/viewer.html?map=maps/meeting.egmap${hash}`));
  await expect(heading(page)).toBeVisible();
}
const hashOf = (page: Page): string => new URL(page.url()).hash.slice(1);
/** The address after a change, when the page has written what it shows then: it does that a while later. */
async function writtenBy(page: Page, change: () => Promise<unknown>): Promise<string> {
  await page.evaluate(() => { delete document.documentElement.dataset["written"]; });
  await change();
  await expect.poll(() => page.evaluate(() => document.documentElement.dataset["written"])).toBe("yes");
  return hashOf(page);
}
const zoomOf = (hash: string): number => Number(/view=[^&]*,([\d.]+)/.exec(hash)![1]);
/** The last part of the address: which map it is of, and before it the view. */
const FIGURES = "view=[\\d.,-]+&of=[0-9a-f]{8}";

test.beforeEach(({ page }) => page.addInitScript(() => {
  const write = history.replaceState.bind(history);
  history.replaceState = (...given) => {
    write(...given);
    document.documentElement.dataset["written"] = "yes";
  };
}));

test("Back and Forward bring back the selection and the view, a step at a time; a pan is no step", async ({ page, server }) => {
  await serves(server, TREE);
  await opened(page, server);
  const before = await page.evaluate(() => history.length);
  await expect(heading(page)).toHaveText("2 groups");
  await row(page, PANEL.largest, "0").click();
  await expect(heading(page)).toHaveText("Group of 0");
  await expect(page).toHaveURL(new RegExp(`#select=1&${FIGURES}$`));
  const first = hashOf(page);
  // Three of these are one place in the end; a slow page writes the place of two of them before it.
  await page.getByRole("button", { name: "Zoom in" }).click({ clickCount: 3 });
  await expect.poll(() => zoomOf(hashOf(page))).toBeCloseTo(zoomOf(first) + 3);
  const nearer = hashOf(page);
  await row(page, PANEL.groupsInside, "20").click();
  await expect(heading(page)).toHaveText("Group of 20");
  await expect(page).toHaveURL(new RegExp(`#select=1\\.2&${FIGURES}$`));
  const last = hashOf(page);
  await page.locator(".panel .clear").click();
  await expect(heading(page)).toHaveText("2 groups");
  expect(await page.evaluate(() => history.length)).toBe(before + 3);

  for (const [go, title, hash] of [
    [() => page.goBack(), "Group of 20", last], [() => page.goBack(), "Group of 0", nearer], [() => page.goBack(), "2 groups", ""],
    [() => page.goForward(), "Group of 0", nearer], [() => page.goForward(), "Group of 20", last],
  ] as const) {
    expect(await writtenBy(page, go)).toBe(hash);
    await expect(heading(page)).toHaveText(title);
  }
  // A page that is loaded again is where it was.
  expect(await writtenBy(page, () => page.reload())).toBe(last);
  await expect(heading(page)).toHaveText("Group of 20");
});

test("a link opens on what it says, with each thing once; one with several has them all in view", async ({ page, server }) => {
  await serves(server, TREE);
  await opened(page, server, "#select=1.2&also=2,1.2,n50&not=2.1");
  await expect(heading(page)).toHaveText("A part of 2 groups and 1 node");
  await expect(page.locator(".panel .said")).toHaveText("The group of 20, the group of 30 and node 50; without the group of 30.");
  await expect(page).toHaveURL(new RegExp(`#select=1\\.2&also=2,n50&not=2\\.1&${FIGURES}$`));
  // The view is so wide that every one of them is in it, also when the link says another one.
  const wide = hashOf(page);
  await opened(page, server, `#${wide.replace(/view=[^&]*/, "view=0.42,0.5,6")}`);
  expect(hashOf(page)).toBe(wide);
  // One that has them is kept.
  const kept = wide.replace(/view=[^&]*/, "view=0.5,0.62,1.7");
  await opened(page, server, `#${kept}`);
  await expect(heading(page)).toHaveText("A part of 2 groups and 1 node");
  expect(hashOf(page)).toBe(kept);
  // And one thing is where the link has it, whatever is in view.
  const { of } = Object.fromEntries(new URLSearchParams(kept)) as { of: string };
  await opened(page, server, `#select=n3&view=0.8,0.5,2&of=${of}`);
  await expect(heading(page)).toHaveText("3");
  expect(hashOf(page)).toBe(`select=n3&view=0.8,0.5,2&of=${of}`);
  await expect(page.locator(".notices .said")).toHaveCount(0);
});

/** The server keeps back what is not in its log, until the function that this gives is called. */
function holds(server: Server): () => void {
  const known = new Set(server.asked.map(({ from }) => from));
  const { promise: free, resolve } = Promise.withResolvers<void>();
  const { answer } = server;
  server.answer = (request, response, map) => void (known.has(rangeOf(request)[0]) ? Promise.resolve() : free).then(() => answer(request, response, map));
  return resolve;
}
/** Makes a change that has to read something, and comes back when that is asked for. */
async function asks(server: Server, change: () => Promise<unknown>): Promise<void> {
  const before = server.asked.length;
  await change();
  await expect.poll(() => server.asked.length).toBeGreaterThan(before);
}

test("a link stays in the address while the map does not know yet where it leads", async ({ page, server }) => {
  await serves(server, TREE);
  await opened(page, server);
  const link = "select=n31&view=0.72,0.5,4";
  // What the map without a selection does not ask for comes later.
  const go = holds(server);
  await page.goto("about:blank");
  await page.clock.install();
  await page.goto(`${server.url}/viewer.html?map=maps/meeting.egmap#${link}`);
  await expect(heading(page)).toHaveText("2 groups");
  // A change of the view, after which the page would write what it shows.
  await page.getByRole("button", { name: "Zoom in" }).click();
  await page.clock.runFor(1000);
  expect(hashOf(page)).toBe(link);
  go();
  await page.clock.resume();
  await expect(heading(page)).toHaveText("31");
  await expect(page).toHaveURL(new RegExp(`#${link}&of=`));
});

/** Two groups with so many nodes that what the file has of the last one is read for that one alone. */
const LONG: Graph = {
  nodes: 800, maxZoom: 6, links: [[0, 1], [500, 501], [0, 500], [500, 799]],
  regions: [{ parent: 0, x: 0.3, y: 0.5, r: 0.25, from: 0, to: 500 }, { parent: 0, x: 0.8, y: 0.5, r: 0.15, from: 500, to: 800 }],
  place: (node) => (node < 500 ? [0.1 + 0.0008 * node, 0.5] : [0.7 + 0.0006 * (node - 500), 0.5]),
};

test("what is read for a link, a step or an attribute changes nothing after the next one of these", async ({ page, server }) => {
  await serves(server, LONG);
  // A click before the link is read.
  await opened(page, server);
  let go = holds(server);
  await page.goto("about:blank");
  await asks(server, () => page.goto(`${server.url}/viewer.html?map=maps/meeting.egmap#select=n799`));
  await expect(heading(page)).toHaveText("2 groups");
  await row(page, PANEL.largest, "0").click();
  go();
  await expect(heading(page)).toHaveText("Group of 0");
  expect(await writtenBy(page, () => page.getByRole("button", { name: "Zoom in" }).click())).toMatch(/^select=1&/);
  await expect(heading(page)).toHaveText("Group of 0");
  // The link is the entry before it, and by now all that it needs is there.
  await page.goBack();
  await expect(heading(page)).toHaveText("799");

  // Back before a changed address is read.
  server.asked.length = 0;
  await opened(page, server, "#select=2");
  await expect(heading(page)).toHaveText("Group of 500");
  await expect(page).toHaveURL(new RegExp(`#select=2&${FIGURES}$`));
  const there = hashOf(page);
  go = holds(server);
  await asks(server, () => page.evaluate(() => { location.hash = "select=n799"; }));
  await page.goBack();
  await expect(page).toHaveURL(new RegExp(`#${there}$`));
  go();
  expect(await writtenBy(page, () => page.getByRole("button", { name: "Zoom in" }).click())).toMatch(/^select=2&/);
  await expect(heading(page)).toHaveText("Group of 500");
  await page.goForward();
  await expect(heading(page)).toHaveText("799");
  await page.goBack();
  await expect(heading(page)).toHaveText("Group of 500");

  // One attribute after another.
  server.asked.length = 0;
  await page.goto(`${server.url}/`);
  await page.evaluate(async () => {
    await import("/viewer.js" as string);
    document.body.innerHTML = `<everygraph-map src="maps/meeting.egmap" style="width: 1200px"></everygraph-map>`;
  });
  await expect(heading(page)).toHaveText("2 groups");
  go = holds(server);
  await asks(server, () => element(page).evaluate((one) => one.setAttribute("select", "n799")));
  await element(page).evaluate((one) => one.setAttribute("select", "1"));
  await expect.poll(() => stateOf(page)).toMatchObject({ selection: [{ value: { kind: "region", id: 1 } }] });
  const { goal } = (await stateOf(page))!;
  go();
  await element(page).evaluate(async (one) => {
    const { map } = one as EverygraphMap;
    // The same as the first answer, asked for after it.
    await map!.next((await map!.find("n799"))!.name, "out");
    await new Promise(requestAnimationFrame);
  });
  expect(await stateOf(page)).toMatchObject({ selection: [{ value: { kind: "region", id: 1 } }], goal });
});

test("a click on an empty place, the button and the key for the whole map leave a link that is still read, where they change nothing", async ({ page, server }) => {
  await serves(server, LONG);
  const map = page.getByRole("application");
  const acts = {
    "a click on an empty place": () => map.click({ position: { x: 20, y: 20 } }),
    "the button": () => page.getByRole("button", { name: BAR.all }).click(),
    "the key": () => map.press("0"),
  };
  for (const [what, act] of Object.entries(acts)) {
    server.asked.length = 0;
    await opened(page, server);
    const go = holds(server);
    await page.goto("about:blank");
    await asks(server, () => page.goto(`${server.url}/viewer.html?map=maps/meeting.egmap#select=n799`));
    await expect(heading(page)).toHaveText("2 groups");
    await act();
    go();
    await expect(heading(page), what).toHaveText("799");
    await expect(page, what).toHaveURL(new RegExp(`#select=n799&${FIGURES}$`));
  }
  for (const [what, act] of Object.entries(acts)) {
    server.asked.length = 0;
    await page.goto(`${server.url}/`);
    await page.evaluate(async () => {
      await import("/viewer.js" as string);
      document.body.innerHTML = `<everygraph-map src="maps/meeting.egmap" style="width: 1200px"></everygraph-map>`;
    });
    await expect(heading(page)).toHaveText("2 groups");
    const go = holds(server);
    await asks(server, () => element(page).evaluate((one) => one.setAttribute("select", "n799")));
    await act();
    go();
    await expect(heading(page), `${what}, in an element`).toHaveText("799");
  }
});

test("a link has as many things as one can wait for, and it is said when there are more", async ({ page, server }) => {
  const nodes = 300;
  await serves(server, {
    nodes, maxZoom: 4, regions: [{ parent: 0, x: 0.5, y: 0.5, r: 0.45, from: 0, to: nodes }], links: [[0, 1]],
    place: (node) => [0.2 + 0.03 * (node % 20), 0.2 + 0.04 * Math.floor(node / 20)],
  });
  const linkOf = (count: number): string => `#select=n0&also=${Array.from({ length: count - 1 }, (_, i) => `n${i + 1}`).join()}`;
  await opened(page, server, linkOf(MOST_CLAUSES + 1));
  await expect(page.locator(".notices .said")).toHaveText(NOTICE.tooMany(MOST_CLAUSES) + NOTICE.dismiss);
  await expect(heading(page)).toHaveText("1 group");
  await opened(page, server, linkOf(MOST_CLAUSES));
  await expect(heading(page)).toHaveText(`${MOST_CLAUSES} nodes`);
  await expect(page).toHaveURL(/#select=n0&also=n1,.*,n255&view=/);
  const said = page.locator(".panel .shown", { hasText: PANEL.tooMany(MOST_CLAUSES) });
  await expect(said).toHaveCount(0);
  // One more: the page keeps it, and its address does not have what no page would open.
  await page.getByRole("application").focus();
  await page.keyboard.press("ArrowDown");
  await expect(page.locator(".tag")).toContainText("1 of 1");
  await page.keyboard.press("Shift+Enter");
  await expect(heading(page)).toHaveText(`1 group and ${MOST_CLAUSES} nodes`);
  await expect(said).toHaveCount(1);
  await expect.poll(() => hashOf(page)).toBe("");
  await writtenBy(page, () => page.reload());
  await expect(heading(page)).toHaveText(`1 group and ${MOST_CLAUSES} nodes`);
});

test("a link of another map, or to what this one does not have, shows the whole map and says why until one takes that away", async ({ page, server }) => {
  await serves(server, TREE);
  const notice = page.locator(".notices .said");
  for (const [hash, says] of [["#select=1&of=00000000", NOTICE.otherMap], ["#view=0.3,0.3,4&of=00000000", NOTICE.otherMap], ["#select=1.9", NOTICE.notHere], ["#select=1&also=n60", NOTICE.notHere], ["#select=<b>x", NOTICE.notHere]] as const) {
    await opened(page, server, hash);
    await expect(notice).toHaveText(says + NOTICE.dismiss);
    await expect(heading(page)).toHaveText("2 groups");
    expect(hashOf(page)).toBe("");
    await notice.getByRole("button").press("Enter");
    await expect(notice).toHaveCount(0);
    // The keyboard is not left on nothing.
    await expect(page.getByRole("application")).toBeFocused();
  }
  // The map that the link is of, with another name and written by another version, is the same one; one of another graph is not.
  await opened(page, server, "#select=1");
  await expect(page).toHaveURL(new RegExp(FIGURES));
  const link = `#${hashOf(page)}`;
  await serves(server, TREE, { map: "Another name" });
  await opened(page, server, link);
  await expect(heading(page)).toHaveText("Group of 0");
  await expect(notice).toHaveCount(0);
  await serves(server, { ...TREE, links: TREE.links.slice(1) });
  await opened(page, server, link);
  await expect(notice).toHaveText(NOTICE.otherMap + NOTICE.dismiss);
});

const element = (page: Page) => page.locator("everygraph-map");
const stateOf = (page: Page): Promise<{ selection: Selection; goal: Camera; home: Camera; links: string } | null> => element(page).evaluate((one) => {
  const { map } = one as EverygraphMap;
  return map && { selection: map.state.selection, goal: map.state.goal, home: map.home, links: map.state.links };
});

test("<everygraph-map> is a map in a page with no build step, shows what its attributes say, and goes with the element", async ({ page, server, browserName }) => {
  await serves(server, TREE);
  const ofTree = server.answer;
  server.answer = (request, ...rest) => (request.url!.endsWith("/meeting.egmap") ? ofTree : answerRange)(request, ...rest);
  // A page of somebody else: text, and one script that the element comes from.
  await page.route("**/article.html", (route) => route.fulfill({
    contentType: "text/html",
    body: `<!doctype html><title>An article</title><style>p { color: red; } everygraph-map { width: 700px; }</style><p>Before</p>
      <everygraph-map src="maps/meeting.egmap" select="1.2" also="2" links="selection" theme="light"></everygraph-map>
      <p>After</p><script type="module" src="viewer.js"></script>`,
  }));
  await page.goto(`${server.url}/article.html`);
  await expect.poll(async () => (await stateOf(page))?.selection.map(({ value: { id } }) => id)).toEqual([5, 2]);
  expect((await stateOf(page))!.links).toBe("selection");
  const box = (await element(page).boundingBox())!;
  expect([box.width, box.height], "it has a height that nobody gave it").toEqual([700, 480]);
  await expect(element(page).locator(".map")).toHaveAttribute("data-theme", "light");
  // The styles of the page and of the map do not meet, and the address of the page is its own.
  await page.locator(".toggle").click();
  await expect(page.locator(".panel .said")).toHaveText("The group of 20 and the group of 30.");
  await expect(page.locator(".panel .said")).not.toHaveCSS("color", "rgb(255, 0, 0)");
  expect(new URL(page.url()).hash).toBe("");
  // Several that change together are one change.
  await element(page).evaluate((one) => {
    one.removeAttribute("also");
    one.setAttribute("select", "n3");
    one.setAttribute("view", "0.3,0.5,3");
  });
  await expect.poll(() => stateOf(page)).toMatchObject({ selection: [{ value: { kind: "node", id: 3 } }], goal: { x: 0.3, y: 0.5, zoom: 3 } });
  // Another map in its place, asked for twice before the first is there, and then none.
  const workers = (): number => page.workers().length;
  await element(page).evaluate(async (one) => {
    for (const name of ["select", "view", "links"]) one.removeAttribute(name);
    one.setAttribute("src", "maps/full.egmap");
    await Promise.resolve();
    one.setAttribute("src", "maps/folded.egmap");
  });
  await expect(page.locator(".top .title")).toBeVisible();
  await expect.poll(() => element(page).evaluate((one) => (one as EverygraphMap).map?.source.about.nodes)).toBe(Number(mapBytes("folded.egmap").readBigUInt64LE(127 + Number(mapBytes("folded.egmap").readBigUInt64LE(16)) + 16)));
  // Firefox says nothing of the workers that ended.
  if (browserName === "chromium") await expect.poll(workers).toBe(1);
  await element(page).evaluate((one) => one.remove());
  if (browserName === "chromium") await expect.poll(workers).toBe(0);
});

test("the module by itself draws a map where a page wants it, beside the element", async ({ page, server }) => {
  await page.route("**/module.html", (route) => route.fulfill({
    contentType: "text/html",
    body: `<!doctype html><title>A page</title><div id="here" style="height: 300px"></div><script type="module">
      import { show } from "./viewer.js";
      const { map } = await show(document.querySelector("#here"), "maps/meeting.egmap");
      document.title = map.source.about.nodes + " nodes, " + (customElements.get("everygraph-map") !== undefined);</script>`,
  }));
  await page.goto(`${server.url}/module.html`);
  await expect(page).toHaveTitle(/^\d+ nodes, true$/);
});
