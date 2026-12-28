// SPDX-License-Identifier: Apache-2.0 OR MIT
// The labels between the whole zooms, and how one goes while another comes.

import { expect } from "@playwright/test";
import { readFileSync } from "node:fs";
import { scaleOf, toScreen } from "../../src/view/view.ts";
import { OUT } from "../unit/expected.ts";
import { drawn, moved } from "./map.ts";
import { test } from "./page.ts";
import { said, saysOf, type Disc, type Node, type Region } from "./said.ts";

for (const name of ["full", "directed-pairs", "grid", "folded", "grouped", "beside"]) {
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
        if (a.kind === "node") expect(a.says.length).toBe(1);
        else expect(saysOf(all[0]!.text, (disc as Region).nodes), `${at}: region ${a.id}`).toContainEqual(a.says);
        const tall = 14 * a.says.length;
        expect(a.top, `${at}: ${a.kind} ${a.id}`)
          .toBeCloseTo(a.kind === "node" ? (last < (disc as Node).below ? cy - 7 : cy + Math.min(r, 14)) : labelTop <= last ? cy - r + 6 : cy - tall / 2, 2);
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
        ...[...map.regions.values()].filter((region) => region.labelEnd > last && region.lines.length > 0 && region.lines[0]!.on <= last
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
    for (const [width, height] of [[320, 320], [260, 300], [200, 240]] as const) {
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
    lines.length > 0 && lines[0]!.on < labelTop && labelTop > 8 && labelTop < labelEnd)!;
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

/** What the label of an entity takes at a quarter, in pixels from the centre of its disc. */
type Room = [quarter: number, kind: string, id: number, room: [left: number, top: number, right: number, bottom: number]];
const ROOMS = JSON.parse(readFileSync(new URL("maps/places.json", OUT), "utf8")) as { [map: string]: Room[] };

for (const [name, rows] of Object.entries(ROOMS)) {
  test(`${name}: at each quarter nothing is drawn of a label outside the room that the file has for it`, async ({ viewer, server }) => {
    const map = await said(name);
    // What is small on the map is seen from far away in a small element alone.
    await drawn(viewer, server, name, name === "middle" ? { width: 200, height: 240 } : {});
    const { size, home } = await viewer.evaluate(() => ({ size: window.map.size, home: window.map.home }));
    const seen = { box: 0, below: 0, region: 0 };
    for (let q = Math.max(Math.ceil(4 * home.zoom), 0); q <= Math.max(...rows.map(([q]) => q)); q++) {
      const here = rows.filter(([at]) => at === q);
      // A view on an entity whose label is on, another one at each quarter.
      const [, kind, id] = here[q % here.length]!;
      const { x, y } = (kind === "node" ? map.nodes : map.regions).get(id)!;
      await moved(viewer, { x, y, zoom: q / 4 });
      // The file has the room of what a label says last; for more than that the viewer finds the room itself.
      await viewer.evaluate(() => {
        for (const { label: { forms } } of window.map.shown.labels) (forms as unknown[]).splice(0, forms.length - 1);
      });
      const camera = await moved(viewer, { x, y, zoom: q / 4 + 1e-9 });
      expect(await viewer.evaluate(() => window.map.shown.labels.every(({ label: { forms } }) => forms.length === 1)), `quarter ${q}`).toBe(true);
      const labels = await viewer.evaluate(() => window.map.shown.labels.map(({ label, isOnBox, left, top, width, height }) =>
        ({ kind: label.kind, id: label.id, isOnBox, place: [left - 2, top - 2, left + width + 2, top + height + 2] as const })));
      expect(labels.length, `quarter ${q}`).toBeGreaterThan(0);
      const rooms = labels.map(({ kind, id, isOnBox, place }) => {
        const row = here.find(([, what, one]) => what === kind && one === id);
        // The rows are those of the tiles of this zoom; a region may be here from one above them.
        if (row === undefined) {
          expect(kind, `${id} at quarter ${q}`).toBe("region");
          return place;
        }
        const [, , , [left, top, right, bottom]] = row;
        const disc = (kind === "node" ? map.nodes : map.regions).get(id)!;
        const [cx, cy] = toScreen(camera, size, disc.x, disc.y);
        const where = kind === "region" ? "region" : isOnBox ? "box" : "below";
        seen[where]++;
        // The last pixel on each side is free, for it and for the label beside it. Of a name below its
        // node the row has the height of the line alone, without the 2 px around it.
        const down = where === "below" ? 2 : -1;
        return [cx + left + 1, cy + top - down, cx + right - 1, cy + bottom + down] as const;
      });
      const left = await viewer.evaluate((rooms) => {
        const canvas = document.querySelector("div")!.shadowRoot!.querySelector<HTMLCanvasElement>("canvas.labels")!;
        const copy = Object.assign(document.createElement("canvas"), { width: canvas.width, height: canvas.height });
        const on = copy.getContext("2d")!;
        on.drawImage(canvas, 0, 0);
        const inked = (): number => on.getImageData(0, 0, copy.width, copy.height).data.filter((v, i) => i % 4 === 3 && v > 0).length;
        const all = inked();
        for (const [left, top, right, bottom] of rooms) {
          const [x, y] = [Math.floor(left), Math.floor(top)];
          on.clearRect(x, y, Math.ceil(right) - x, Math.ceil(bottom) - y);
        }
        return all === 0 ? NaN : inked();
      }, rooms);
      expect(left, `quarter ${q}: pixels outside`).toBe(0);
    }
    for (const where of { beside: ["below"], full: ["region", "below"], meeting: ["below"], middle: ["box", "below"] }[name]!) {
      expect(seen[where as keyof typeof seen], where).toBeGreaterThan(0);
    }
  });
}
