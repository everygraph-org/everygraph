// SPDX-License-Identifier: Apache-2.0 OR MIT
// A small map with all that the tree of a map can have, and how a test finds a thing of it on the
// screen.

import type { Page } from "@playwright/test";
import { graphFile, type Names } from "../graph-file.ts";
import { answerRange, type Server } from "../server.ts";
import type { Graph } from "../unit/graph.ts";

/**
 * Two groups, and a circle of ten nodes in none. The first group has two groups and two nodes of its
 * own; the second one has a group that fills it, which is never drawn, and in that one another.
 */
export const TREE: Graph = {
  nodes: 60, maxZoom: 6,
  regions: [
    { parent: 0, x: 0.3, y: 0.5, r: 0.2, from: 0, to: 30 }, { parent: 0, x: 0.75, y: 0.5, r: 0.15, from: 30, to: 50 },
    { parent: 0, x: 0.19, y: 0.89, r: 0.1, from: 50, to: 60, kind: 7, mains: [] },
    { parent: 1, x: 0.22, y: 0.5, r: 0.1, from: 0, to: 20 }, { parent: 1, x: 0.42, y: 0.5, r: 0.06, from: 20, to: 28 },
    { parent: 2, x: 0.75, y: 0.5, r: 0.145, from: 30, to: 49 }, { parent: 6, x: 0.72, y: 0.5, r: 0.07, from: 30, to: 40 },
  ],
  links: [
    ...Array.from({ length: 19 }, (_, i) => [0, i + 1] as const), [20, 21], [22, 23], [0, 20], [1, 21], [30, 31], [31, 41], [0, 30], [2, 32], [50, 51],
  ],
  place(node) {
    if (node >= 50) return [0.1 + 0.02 * (node - 50), 0.89];
    if (node === 28 || node === 29) return [0.36 + 0.02 * (node - 28), 0.62];
    if (node === 49) return [0.75, 0.6499];
    if (node >= 40) return [0.84, 0.43 + 0.015 * (node - 40)];
    const [x, r] = node < 20 ? [0.22, 0.06] : node < 28 ? [0.42, 0.035] : [0.72, 0.045];
    return [x + r * Math.cos(node), 0.5 + r * Math.sin(node)];
  },
};

/** The groups of it with names of a user. The sixth one is never drawn, and in two names one is a part of the other. */
export const NAMED: Names = { groups: { 1: "Harbour", 2: "Old town", 4: "Harbour east", 5: "harbour", 6: "The old Harbour", 7: "Quay" } };

export async function serves(server: Server, graph: Graph, names?: Names): Promise<void> {
  const map = await graphFile(graph, undefined, names);
  server.answer = (request, response) => answerRange(request, response, map);
}

/** Where a place of the map is on the page. */
export const pointOf = (viewer: Page, x: number, y: number): Promise<[number, number]> => viewer.evaluate(([x, y]) => {
  const { state: { camera }, size } = window.map;
  const { left, top } = document.querySelector("div")!.shadowRoot!.querySelector(".stage")!.getBoundingClientRect();
  const k = 256 * 2 ** camera.zoom;
  return [left + size.width / 2 + (x - camera.x) * k, top + size.height / 2 + (y - camera.y) * k];
}, [x, y] as const);
