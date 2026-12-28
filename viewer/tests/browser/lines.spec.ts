// SPDX-License-Identifier: Apache-2.0 OR MIT
// The lines of a map as a reader meets them: what the caption says of them, against a recount of
// the file by a program apart.

import { expect } from "@playwright/test";
import { counted } from "../unit/expected.ts";
import { captionIs, drawn, moved, strips } from "./map.ts";
import { test } from "./page.ts";

test("the caption says how much the lines show, how much they do not, and how much is in what is closed", async ({ viewer, server }) => {
  const first = "Distance is not a measurement · ";
  for (const [name, said] of [
    // The main measure of the first is a sum with amounts below 0, so no part of it is a share.
    ["full", "47 nodes · 130 edges · 14 of 16 connected pairs drawn: 46,788,071,981,706,464,933,243,385,227,157.306520422823493632 value · " +
      "587,987,074,413,580,187,656,902,900,595.109266041440567296 value left out · 6,011,606,879,705,158,310,628,658,696,595.031995677732241408 value inside closed regions"],
  ] as const) {
    await drawn(viewer, server, name, { hasOwnLines: true });
    await captionIs(viewer, first + said);
  }
});

test("the three amounts of a view are those of a recount of the file", async ({ viewer, server }) => {
  const maps = await counted();
  for (const name of ["full", "directed-pairs", "grouped", "lone"]) {
    await drawn(viewer, server, name, { hasOwnLines: true });
    const views = maps.get(`${name}.egmap`)!.views.filter(({ view }) => view.width === 900).slice(0, 12);
    // The map itself is as large as the view that was counted.
    await drawn(viewer, server, name, { hasOwnLines: true, height: 700 + await strips(viewer) });
    for (const { view: { x, y, zoom, width, height }, map, marks: _, things: __, ...said } of views) {
      const { size, limits, home } = await viewer.evaluate(() => ({ size: window.map.size, limits: window.map.limits, home: window.map.home }));
      expect(size).toEqual({ width, height });
      if (zoom < limits.least || zoom > limits.most) continue;
      await moved(viewer, home);
      await moved(viewer, { x, y, zoom });
      const sums = await viewer.evaluate(() => {
        const { pairs, lines, dashes, drawn, leftOut, inside } = window.map.shown.sums!;
        return { pairs, lines, dashes, drawn: String(drawn), leftOut: String(leftOut), inside: String(inside) };
      });
      expect(sums, `${map} at ${JSON.stringify({ x, y, zoom })}`).toEqual(said);
    }
  }
});
