// SPDX-License-Identifier: Apache-2.0 OR MIT
// A map as a person makes it and opens it: the program reads a table of a million edges, makes the
// map and serves it, and the browser goes to the address that the program prints.

import { expect, test, type Page, type Request } from "@playwright/test";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";

/** The program, which viewer/check.sh builds for the tests in Chromium. */
const PROGRAM = process.env["EVERYGRAPH_PROGRAM"];
const NODES = 200_000;
const GROUP = 500;

/** Five edges from each node: four in its group, one to a far group. */
function edges(): string[] {
  const rows = [];
  for (let node = 0; node < NODES; node++) {
    const first = node - (node % GROUP);
    for (let i = 1; i <= 4; i++) rows.push(`${node},${first + ((node % GROUP) + i * i * i) % GROUP}`);
    rows.push(`${node},${(node * 7 + GROUP * 3) % NODES}`);
  }
  return rows;
}

/** Reads the table `rows` as `name`.csv, makes its map with `options`, goes to the address that `everygraph open` prints, and looks with `see`. */
async function opened(page: Page, name: string, rows: readonly string[], options: readonly string[], see: () => Promise<void>): Promise<void> {
  const place = mkdtempSync(join(process.env["EVERYGRAPH_SCRATCH"] ?? tmpdir(), "command-"));
  const run = (...args: string[]): void => {
    execFileSync(PROGRAM!, args, { cwd: place, stdio: ["ignore", "ignore", "inherit"] });
  };
  try {
    writeFileSync(join(place, `${name}.csv`), `${["from,to", ...rows].join("\n")}\n`);
    run("ingest", `${name}.csv`, "--undirected", "--header", "yes", "--self-loops", "keep", "--memory", "2GB");
    run("map", `${name}.eg`, "--memory", "2GB", ...options);
    // With --json no browser of this computer is started, and the address is in a document.
    const open = spawn(PROGRAM!, ["open", `${name}.eg`, "--json"], { cwd: place, stdio: ["ignore", "pipe", "ignore"] });
    const ended = once(open, "exit");
    const [asked, failed]: string[][] = [[], []];
    const [asks, fails] = [(request: Request) => asked!.push(request.url()), (error: Error) => failed!.push(error.message)];
    try {
      const [line] = await once(createInterface(open.stdout), "line") as [string];
      const { serving } = JSON.parse(line) as { serving: string };
      page.on("request", asks);
      page.on("pageerror", fails);
      await page.goto(serving);
      await see();
      expect(await page.getByRole("alert").count()).toBe(0);
      expect(failed).toEqual([]);
      // Its fonts and its worker are in the page.
      expect(asked!.filter((url) => !url.startsWith(serving) && !/^(?:data|blob):/.test(url))).toEqual([]);
    } finally {
      page.off("request", asks);
      page.off("pageerror", fails);
      open.kill("SIGINT");
      expect(await ended).toEqual([0, null]);
    }
  } finally {
    rmSync(place, { recursive: true });
  }
}

test.beforeEach(() => test.skip(PROGRAM === undefined, "no program was built: viewer/check.sh"));

test("a table of a million edges is read, mapped and opened from the address that is printed", async ({ page }) => {
  const rows = edges();
  // A pair is one link, however many its edges.
  const links = new Set(rows.map((row) => String(row.split(",").sort()))).size;
  await opened(page, "edges", rows, ["--name", "A million edges"], async () => {
    const counts = `${NODES.toLocaleString("en")} nodes · ${links.toLocaleString("en")} links`;
    await expect(page.locator(".top .title")).toHaveText(`A million edges${counts}`);
    await expect(page).toHaveTitle("A million edges");
    await expect(page.locator(".panel h2")).toHaveText(/^\d+ groups$/);
  });
});

// A kept self-loop is a link, as `everygraph info` counts it.
test("a table of two nodes, of one, of nodes with no link and of none has a map that says so", async ({ page }) => {
  for (const [name, rows, counts, said] of [
    ["two", ["a,b"], "2 nodes · 1 link", "All its nodes are in one group."],
    ["one", ["a,a"], "1 node · 1 link", ""],
    ["apart", ["a,a", "b,b", "c,c"], "3 nodes · 3 links", ""],
    ["none", [], "0 nodes · 0 links", "This graph has no nodes."],
  ] as const) {
    await opened(page, name, rows, [], async () => {
      await expect(page.locator(".top .title")).toHaveText(`${name}.eg${counts}`);
      await expect(page.locator(".panel")).toContainText(said);
    });
  }
});
