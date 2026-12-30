// SPDX-License-Identifier: Apache-2.0 OR MIT
// A map that is drawn in the page, and what a test asks of it.

import { expect, type Page } from "@playwright/test";
import type { MapHandle } from "../../src/core/map.ts";
import type { Line, LineRule, Lit } from "../../src/links/line.ts";
import type { Showing } from "../../src/page/viewer.ts";
import { oneOf, only } from "../../src/view/selection.ts";
import type { Camera, Entity } from "../../src/view/view.ts";
import type { Server } from "../server.ts";

declare global {
  interface Window {
    showing: Showing;
    map: MapHandle;
  }
}

export interface Drawing {
  readonly width?: number;
  readonly height?: number;
  readonly theme?: "dark" | "light";
  /** In the place of its own ones. */
  readonly lines?: readonly Line[];
  readonly hasOwnLines?: boolean;
  /** What is lit with anything under the pointer. */
  readonly lit?: Lit;
  /** Flights, and labels that come and go, take their time. */
  readonly motion?: boolean;
  /** The panel stays open beside the map, as it is at the start in more than 720 px. */
  readonly hasPanel?: boolean;
}

/** Shows a map in an element of this size, with what is there of it by then. */
export async function shown(
  viewer: Page, server: Server, name: string, { width = 900, height = 700, theme = "dark", lines = [], hasOwnLines = false, lit, motion = false, hasPanel = false }: Drawing = {},
): Promise<void> {
  await viewer.setViewportSize({ width: Math.max(width, 200), height: Math.max(height, 200) });
  await viewer.emulateMedia({ reducedMotion: motion ? "no-preference" : "reduce" });
  await viewer.evaluate(async ([url, css, theme, lines, hasOwnLines, lit, hasPanel, width]) => {
    document.body.style.margin = "0";
    const place = document.createElement("div");
    place.style.cssText = css;
    document.body.replaceChildren(place);
    const given: LineRule = () => ({ of: () => ({ lines, bandsEnd: new Map(), loops: [] }), isSettled: true, isMissing: false, failure: undefined, lit: (what) => (what && lit) ?? null, painted: () => undefined, key: () => null, finders: [], sums: () => null, called: () => undefined, homeOf: () => undefined, mains: () => undefined, split: () => undefined, way: () => [], thing: () => undefined, together: () => undefined, next: async () => null, beside: async () => [], find: async () => null, overview: null, retry() {}, begin() {}, sweep: () => false, stop() {} });
    window.showing = await window.viewer.show(place, url, { theme, ...(hasOwnLines ? {} : { links: given }) });
    if (window.showing.map !== null) window.map = window.showing.map;
    const toggle = place.shadowRoot!.querySelector<HTMLElement>(".toggle[aria-expanded=true]");
    if (hasPanel || !toggle) return;
    toggle.click();
    // The map learns after a frame that it is wider.
    while (window.map.size.width !== width) await new Promise(requestAnimationFrame);
  }, [`${server.url}/maps/${name}.egmap`, `width:${width}px;height:${height}px`, theme, lines, hasOwnLines, lit, hasPanel, width] as const);
}

/** Shows a map, and waits until it is whole. */
export async function drawn(viewer: Page, server: Server, name: string, drawing: Drawing = {}): Promise<void> {
  await shown(viewer, server, name, drawing);
  await atRest(viewer);
}

/** The one thing that is selected; null for none and for several. */
export const selection = async (viewer: Page): Promise<Entity | null> => oneOf(await viewer.evaluate(() => window.map.state.selection));
/** Selects one thing or none, as a step. */
export const select = (viewer: Page, entity: Entity | null): Promise<void> =>
  viewer.evaluate((selection) => window.map.set({ selection }, "step"), entity === null ? [] : only(entity));

/** Moves the view, and waits until it is whole. */
export async function moved(viewer: Page, camera: Camera): Promise<Camera> {
  await viewer.evaluate((camera) => window.map.set({ camera }, "move"), camera);
  await atRest(viewer);
  return viewer.evaluate(() => window.map.state.camera);
}

/** Until the tiles are there and the picture, with what the tools say of it, is that of a view at rest. */
export async function atRest(viewer: Page): Promise<void> {
  await viewer.evaluate(async () => {
    if (window.showing.map === null) return;
    await document.fonts.ready;
    const { map } = window;
    // As the tools read it after a picture. What they ask for then can come at once, and the map is
    // settled before the picture that has it.
    let isDrawn = false;
    const end = map.on(() => { isDrawn = map.shown.isSettled; });
    // So the picture after the first settled one counts.
    for (let settled = 0; settled < 2;) {
      // Another pointer is another picture of the same view.
      const { pointer, isFocus } = map.state;
      map.set({ pointer: pointer === null ? { kind: "node", id: -1 } : null }, "move");
      map.set({ pointer, isFocus }, "move");
      // The map has asked for its frame before this one, so it draws first.
      await new Promise(requestAnimationFrame);
      // A map learns that a line above or below it made it smaller only after this frame.
      const { clientWidth, clientHeight } = document.querySelector("div")!.shadowRoot!.querySelector(".stage")!;
      if (map.size.width !== Math.max(clientWidth, 1) || map.size.height !== Math.max(clientHeight, 1)) continue;
      settled = isDrawn && map.shown.isSettled && JSON.stringify(map.state.camera) === JSON.stringify(map.state.goal) ? settled + 1 : 0;
    }
    end();
  });
}

/** The next picture of the map: its colours at these points, and whether it has one alone. */
const pictureOf = (
  viewer: Page, points: readonly (readonly [number, number])[], canvases = "canvas.ground",
): Promise<{ colours: number[][]; isEmpty: boolean }> =>
  viewer.evaluate(([points, canvases]) => new Promise<{ colours: number[][]; isEmpty: boolean }>((resolve) => {
    const all = [...document.querySelector("div")!.shadowRoot!.querySelectorAll<HTMLCanvasElement>(canvases)];
    const { pointer, isFocus } = window.map.state;
    window.map.set({ pointer: pointer === null ? { kind: "node", id: -1 } : null }, "move");
    window.map.set({ pointer, isFocus }, "move");
    // In the same frame, after the map: later its canvas has nothing to read.
    requestAnimationFrame(() => {
      const copy = document.createElement("canvas");
      Object.assign(copy, { width: all[0]!.width, height: all[0]!.height });
      const on = copy.getContext("2d", { willReadFrequently: true })!;
      for (const canvas of all) on.drawImage(canvas, 0, 0);
      const { data, width } = on.getImageData(0, 0, copy.width, copy.height);
      const pixels = new Uint32Array(data.buffer);
      resolve({
        colours: points.map(([x, y]) => [...data.subarray(4 * (Math.floor(y) * width + Math.floor(x))).subarray(0, 3)]),
        isEmpty: pixels.every((pixel) => pixel === pixels[0]),
      });
    });
  }), [points, canvases] as const);

/** The colours at these points, without the labels. */
export const colours = async (viewer: Page, points: readonly (readonly [number, number])[]): Promise<number[][]> =>
  (await pictureOf(viewer, points)).colours;

/** The colours at these points as they are seen, with the labels. */
export const seenColours = async (viewer: Page, points: readonly (readonly [number, number])[]): Promise<number[][]> =>
  (await pictureOf(viewer, points, "canvas")).colours;

/** The height of what stands above and below the map. */
export const strips = (viewer: Page): Promise<number> => viewer.evaluate(() => {
  const root = document.querySelector("div")!.shadowRoot!;
  return root.querySelector(".map")!.clientHeight - root.querySelector(".stage")!.clientHeight;
});

/** Whether nothing is drawn, beside the labels. */
export const isEmpty = async (viewer: Page): Promise<boolean> => (await pictureOf(viewer, [])).isEmpty;

export const text = (viewer: Page, part: string): Promise<string | null> =>
  viewer.evaluate((part) => document.querySelector("div")!.shadowRoot!.querySelector(part)?.textContent ?? null, part);

/** What the caption says of the names in view: those of the main nodes, or in the fixture `full` some that a user gave. */
export const LABELS = {
  main: "a label: the main node of the group, then how many nodes it has", given: "a label: the name of the group, or of its main node, then how many nodes it has",
} as const;
export const captionIs = async (viewer: Page, said: string): Promise<void> => expect.poll(() => text(viewer, ".caption")).toBe(said);

/** The browser takes the graphics away from the map, and gives them back when `back` is asked. */
export const lose = (viewer: Page): Promise<void> => viewer.evaluate(() => {
  const ground = document.querySelector("div")!.shadowRoot!.querySelector<HTMLCanvasElement>(".ground")!;
  const extension = ground.getContext("webgl2")!.getExtension("WEBGL_lose_context")!;
  Object.assign(window, { back: () => extension.restoreContext() });
  extension.loseContext();
});
export const back = (viewer: Page): Promise<void> => viewer.evaluate(() => (window as unknown as { back: () => void }).back());
