// SPDX-License-Identifier: Apache-2.0 OR MIT
// The labels between the whole zooms, and how one goes while another comes.

import { expect } from "@playwright/test";
import { readFileSync } from "node:fs";
import { scaleOf, toScreen } from "../../src/view/view.ts";
import { drawn, moved } from "./map.ts";
import { test } from "./page.ts";
import { said, type Disc, type Node, type Region } from "./said.ts";

for (const name of ["full", "directed-pairs", "grid", "folded", "grouped"]) {
  test(`${name}: at rest a label is there or it is not, once, in its place, and on no other`, async ({ viewer, server }) => {
    const map = await said(name);
    await drawn(viewer, server, name);
    const { size, home } = await viewer.evaluate(() => ({ size: window.map.size, home: window.map.home }));
    const { x, y } = [...map.nodes.values()][0]!;
    let compared = 0;
    // Each quarter up to the closest view, one between two, and the zooms at which a reader stops.
    const zooms = Array.from({ length: 8 * (Math.max(...map.zooms) + 4) }, (_, i) => i / 8 + 0.02);
    for (const zoom of [home.zoom, 1.8, 2.3, 2.6, ...zooms].filter((zoom) => zoom >= home.zoom)) {
      const camera = await moved(viewer, zoom === home.zoom ? home : { x, y, zoom });
      const labels = await viewer.evaluate(() => window.map.shown.labels.map(({ label: { kind, id }, ...place }) => ({ kind, id, ...place })));
      const at = `zoom ${zoom}`;
      expect(labels.filter(({ part }) => part !== 1), at).toEqual([]);
      expect(new Set(labels.map(({ kind, id }) => `${kind} ${id}`)).size, at).toBe(labels.length);
      const last = Math.floor(4 * Math.max(zoom, 0));
      for (const [i, a] of labels.entries()) {
        for (const b of labels.slice(0, i)) {
          const [across, down] = [Math.min(a.left + a.width, b.left + b.width) - Math.max(a.left, b.left),
            Math.min(a.top + a.height, b.top + b.height) - Math.max(a.top, b.top)];
          expect(Math.min(across, down), `${at}: ${a.kind} ${a.id} and ${b.kind} ${b.id}`).toBeLessThanOrEqual(0.5);
        }
        const disc = a.kind === "node" ? map.nodes.get(a.id)! : map.regions.get(a.id)!;
        const [cx, cy] = toScreen(camera, size, disc.x, disc.y);
        const r = disc.r * scaleOf(camera.zoom);
        const { lines: all, labelTop } = disc as Region;
        const lines = a.kind === "node" ? 1 : all.filter(({ on }) => on <= last).length;
        expect(a.lines, `${at}: ${a.kind} ${a.id}`).toBe(lines);
        const tall = 14 * (a.kind === "node" ? 1 : lines + 1);
        expect(a.top, `${at}: ${a.kind} ${a.id}`)
          .toBeCloseTo(a.kind === "node" ? ((disc as Node).isOnBox ? cy - 7 : cy + Math.min(r, 14)) : labelTop <= last ? cy - r + 6 : cy - tall / 2, 2);
        expect(a.left + a.width / 2).toBeCloseTo(cx, 2);
        compared++;
      }
      // One whose middle is in the view, away from its edge, has its label there or has none now.
      const isIn = (disc: Disc): boolean => {
        const [px, py] = toScreen(camera, size, disc.x, disc.y);
        return px > 0 && py > 0 && px < size.width && py < size.height - 14;
      };
      const want = [
        ...[...map.nodes.values()].filter((node) => node.on <= last && isIn(node)).map(({ id }) => `node ${id}`),
        ...[...map.regions.values()].filter((region) => region.labelEnd > last && region.lines.some(({ on }) => on <= last)
          && region.labelTop > last && isIn(region)).map(({ id }) => `region ${id}`),
      ];
      const got = new Set(labels.map(({ kind, id }) => `${kind} ${id}`));
      expect(want.filter((label) => !got.has(label)), at).toEqual([]);
      for (const { kind, id } of labels) if (kind === "region") expect(map.regions.get(id)!.labelEnd, `${at}: region ${id}`).toBeGreaterThan(last);
    }
    expect(compared).toBeGreaterThan(20);
  });
}

for (const name of ["full", "folded", "grouped"]) {
  test(`${name}: in a small element, which has the whole map before zoom 0, no label lies on another`, async ({ viewer, server }) => {
    for (const [width, height] of [[320, 240], [260, 220], [200, 160]] as const) {
      await drawn(viewer, server, name, { width, height });
      const { zoom, labels } = await viewer.evaluate(() => ({ zoom: window.map.home.zoom, labels: window.map.shown.labels }));
      if (width < 300) expect(zoom).toBeLessThan(0);
      expect(labels.length).toBeGreaterThan(0);
      for (const [i, a] of labels.entries()) {
        for (const b of labels.slice(0, i)) {
          const [across, down] = [Math.min(a.left + a.width, b.left + b.width) - Math.max(a.left, b.left),
            Math.min(a.top + a.height, b.top + b.height) - Math.max(a.top, b.top)];
          expect(Math.min(across, down), `${width}: ${a.label.kind} ${a.label.id} and ${b.label.kind} ${b.label.id}`).toBeLessThanOrEqual(0.5);
        }
      }
      // The first in the order of the writer has its label: the largest region of the least depth.
      expect(labels[0]!.label.id).toBe(1);
    }
  });
}

test("a name that moves goes in one place while it comes in the other, and nothing else is drawn again", async ({ viewer, server }) => {
  const map = await said("directed-pairs");
  const region = [...map.regions.values()].find(({ lines, labelTop, labelEnd }) =>
    lines.length > 0 && lines[0]!.on < labelTop && lines.every(({ on }) => on !== labelTop) && labelTop > 8 && labelTop < labelEnd)!;
  await viewer.clock.install();
  await viewer.evaluate(() => {
    const pictures: number[] = [];
    const { viewport } = WebGL2RenderingContext.prototype;
    WebGL2RenderingContext.prototype.viewport = function (...size) {
      pictures.push(size[2]);
      viewport.apply(this, size);
    };
    Object.assign(window, { pictures });
  });
  await drawn(viewer, server, "directed-pairs", { motion: true });
  await moved(viewer, { x: region.x, y: region.y, zoom: region.labelTop / 4 - 0.01 });
  await viewer.clock.runFor(1000);
  await viewer.clock.pauseAt(Date.now() + 60_000);
  const parts = (): Promise<number[]> => viewer.evaluate((of) =>
    window.map.shown.labels.filter(({ label: { kind, id } }) => kind === "region" && id === of).map(({ part }) => part), region.id);
  expect(await parts()).toEqual([1]);
  await viewer.evaluate(({ x, y, labelTop }) => window.map.set({ camera: { x, y, zoom: labelTop / 4 } }, "move"), region);
  await viewer.clock.runFor(100);
  const [one, two] = await parts();
  expect(one! + two!).toBeCloseTo(1, 5);
  expect(Math.min(one!, two!)).toBeGreaterThan(0);
  // The picture of the moving view and the one at rest, and none for the labels.
  await viewer.clock.runFor(1000);
  expect(await parts()).toEqual([1]);
  const drawnTimes = await viewer.evaluate(() => (window as unknown as { pictures: number[] }).pictures.splice(0).length);
  await viewer.evaluate(({ x, y, labelTop }) => window.map.set({ camera: { x, y, zoom: labelTop / 4 - 0.01 } }, "move"), region);
  await viewer.clock.runFor(1000);
  expect(await viewer.evaluate(() => (window as unknown as { pictures: number[] }).pictures.length)).toBe(4);
  expect(drawnTimes).toBeGreaterThan(0);
});

test("a label is no wider than the writer of the map counted, and has figures in their own font", async ({ viewer, server }) => {
  // The table by which the writer gave each label its room (docs/spec/egmap.md § 3.4).
  const table = readFileSync(new URL("../../../crates/everygraph-map/src/builder/text/table.rs", import.meta.url), "utf8");
  const inter = new Map<string, number>();
  for (const [, first, list] of table.matchAll(/\(0x([0-9A-F]+), &\[([^\]]*)\]\)/g)) {
    for (const [i, width] of list!.match(/\d+/g)!.entries()) inter.set(String.fromCodePoint(parseInt(first!, 16) + i), Number(width));
  }
  const kinds = new Set<string>();
  for (const [name, zoom] of [["lone", 1], ["lone", 4], ["grouped", 2], ["grouped", 5], ["grid", 2]] as const) {
    const { x, y } = [...(await said(name)).nodes.values()][0]!;
    await drawn(viewer, server, name);
    await moved(viewer, { x, y, zoom });
    const labels = await viewer.evaluate(() => window.map.shown.labels.map(({ label, lines, width }) =>
      ({ kind: label.kind, width, texts: [...label.lines.slice(0, lines).map(({ text }) => text), ...(label.count === null ? [] : [label.count])] })));
    for (const { kind, width, texts } of labels) {
      const isFigure = (text: string): boolean => /\d/.test(text) && !text.includes(" ");
      const wide = Math.max(...texts.map((text) => (isFigure(text) ? 600 * text.length : [...text].reduce((sum, c) => sum + inter.get(c)!, 0)) * 12 / 1000));
      const isName = texts.some((text) => !isFigure(text));
      expect(width, texts.join()).toBeLessThan(wide + 0.1);
      if (!isName) expect(width, texts.join()).toBeCloseTo(wide, 1);
      kinds.add(`${kind} ${isName}`);
    }
  }
  expect([...kinds].sort()).toEqual(["node false", "node true", "region false", "region true"]);
});
