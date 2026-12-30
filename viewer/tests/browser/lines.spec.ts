// SPDX-License-Identifier: Apache-2.0 OR MIT
// The lines of a map as a reader meets them: what the caption says of them, against a recount of
// the file by a program apart.

import { expect } from "@playwright/test";
import { counted } from "../unit/expected.ts";
import { graphFile } from "../graph-file.ts";
import { answerRange } from "../server.ts";
import { LABELS, captionIs, colours, drawn, moved, strips } from "./map.ts";
import { test } from "./page.ts";

test("the caption says how much the lines show, how much they do not, and how much is in what is closed", async ({ viewer, server }) => {
  const first = `Distance is not a measurement · ${LABELS.given} · `;
  for (const [name, said] of [
    // The main measure of the first is a sum with amounts below 0, so no part of it is a share.
    ["full", "5 groups on the screen have a weak split · 14 of 16 connected pairs drawn: 46,788,071,981,706,464,933,243,385,227,157.306520422823493632 value · " +
      "587,987,074,413,580,187,656,902,900,595.109266041440567296 value left out · 6,011,606,879,705,158,310,628,658,696,595.031995677732241408 value inside closed groups · 47 nodes · 130 links"],
  ] as const) {
    await drawn(viewer, server, name, { hasOwnLines: true });
    await captionIs(viewer, first + said);
  }
});

test("a map that is too small for any line says how many pairs there are, and to come nearer", async ({ viewer, server }) => {
  // 60 regions with a ring of 4 nodes in each, and two rings through all regions.
  const map = await graphFile({
    nodes: 240, maxZoom: 4,
    regions: Array.from({ length: 60 }, (_, i) => ({ parent: 0, x: 0.05 + 0.1 * (i % 10), y: 0.05 + 0.18 * Math.floor(i / 10), r: 0.03, from: 4 * i, to: 4 * i + 4 })),
    links: Array.from({ length: 240 }, (_, i) => [[i, i % 4 === 3 ? i - 3 : i + 1], [i, (i + 4 + 4 * (i % 2)) % 240]] as const).flat(),
    place: (node) => [0.05 + 0.1 * (Math.floor(node / 4) % 10) + 0.01 * (node % 2), 0.05 + 0.18 * Math.floor(node / 40) + 0.01 * ((node >> 1) % 2)],
  });
  server.answer = (request, response) => answerRange(request, response, map);
  const first = `Distance is not a measurement · ${LABELS.main} · `;
  // As a phone on its side has it.
  await drawn(viewer, server, "meeting", { hasOwnLines: true, width: 740, height: 360 });
  expect(await viewer.evaluate(() => window.map.shown.lines.length)).toBe(0);
  await captionIs(viewer, `${first}0 of 120 connected pairs drawn: zoom in to see them · 240 links left out · 240 links are inside closed groups · 240 nodes · 480 links`);
  await drawn(viewer, server, "meeting", { hasOwnLines: true });
  expect(await viewer.evaluate(() => window.map.shown.lines.length)).toBeGreaterThan(0);
  expect(await viewer.evaluate(() => {
    const { isFar, drawn, leftOut, inside } = window.map.shown.sums!;
    return [isFar, Number(drawn) + Number(leftOut) + Number(inside)];
  })).toEqual([false, 480]);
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
        const { isFar, pairs, lines, dashes, drawn, leftOut, inside } = window.map.shown.sums!;
        return { isFar, pairs, lines, dashes, drawn: String(drawn), leftOut: String(leftOut), inside: String(inside) };
      });
      expect(sums, `${map} at ${JSON.stringify({ x, y, zoom })}`).toEqual(said);
    }
  }
});

test("a node that is linked to itself has a small ring beside it, and no other node has", async ({ viewer, server }) => {
  let seen = 0;
  for (const [name, isLooped] of [["full", true], ["grouped", true], ["uneven", false]] as const) {
    await drawn(viewer, server, name, { hasOwnLines: true });
    const { zoom, nodes, loops } = await viewer.evaluate(async () => {
      const { source, limits } = window.map;
      const count = source.about.arrays.get("adjacency.loops")?.count ?? 0;
      const [ids, places] = [await source.values("order.map", 0, source.about.nodes), await source.values("positions", 0, 2 * source.about.nodes)];
      return {
        zoom: limits.most, loops: count === 0 ? [] : Array.from(await source.values("adjacency.loops", 0, count), Number),
        nodes: Array.from<number | bigint, { id: number; x: number; y: number }>(ids as ArrayLike<number>, (id, i) => ({ id: Number(id), x: Number(places[2 * i]), y: Number(places[2 * i + 1]) })),
      };
    });
    expect(loops.length > 0).toBe(isLooped);
    for (const position of [...loops.slice(0, 3), ...nodes.keys()].slice(0, loops.length + 6)) {
      const { id, x, y } = nodes[position]!;
      await moved(viewer, { x, y, zoom });
      const [middle, r] = await viewer.evaluate((id) => {
        const { shown: { nodes }, size } = window.map;
        return [[size.width / 2, size.height / 2] as const, nodes.find((node) => node.id === id)?.r ?? 0] as const;
      }, id);
      if (r < 6) continue;
      // The points of the ring at its right and at its top.
      const [away, own] = [0.9 * r, 0.85 * r];
      const around = [0, Math.PI / 2].flatMap((t) => [-1, 0, 1].map((by): [number, number] =>
        [middle[0] + away + (own + by) * Math.cos(t), middle[1] - away - (own + by) * Math.sin(t)]));
      const [ground, ...all] = await colours(viewer, [[middle[0] + away, middle[1] - away - 1], ...around]);
      const isRing = [0, 3].every((i) => all.slice(i, i + 3).some((colour) => colour[0]! - ground![0]! > 60));
      expect(isRing, `${name}: node ${id}`).toBe(loops.includes(position));
      seen++;
    }
  }
  expect(seen).toBeGreaterThan(10);
});
