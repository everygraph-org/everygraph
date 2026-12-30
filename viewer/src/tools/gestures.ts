// SPDX-License-Identifier: Apache-2.0 OR MIT
// Moves the view by a mouse, a trackpad and fingers, and says what is under the pointer. The keys
// are in keys.ts.

import type { MapHandle, Tool } from "../core/map.ts";
import { capital, MAP, said } from "../words.ts";
import { only, toggled, type Selection } from "../view/selection.ts";
import { panned, zoomed, type Camera, type Entity } from "../view/view.ts";
import { keys } from "./keys.ts";

/** Pixels of a wheel for one zoom. A pinch on a trackpad comes as small steps with `ctrlKey`. */
const WHEEL_PX = 300;
const PINCH_PX = 80;
/** A line, and a page, of a wheel that does not turn in pixels. */
const UNITS = [1, 16, 400] as const;

const nameOf = ({ kind, id }: Entity): Entity => ({ kind, id });

/** A hand that clicks moves so many pixels. */
const CLICK_PX = 4;

type Point = readonly [x: number, y: number];
const middle = (points: readonly Point[]): Point =>
  [0, 1].map((i) => points.reduce((sum, p) => sum + p[i]!, 0) / points.length) as unknown as Point;
const spread = (points: readonly Point[]): number =>
  (points.length < 2 ? 1 : Math.max(Math.hypot(points[0]![0] - points[1]![0], points[0]![1] - points[1]![1]), 1));

export const gestures: Tool = (map: MapHandle, place) => {
  place.className = "gestures";
  place.tabIndex = 0;
  // A screen reader leaves the arrows to it.
  place.setAttribute("role", "application");
  place.setAttribute("aria-label", MAP(map.named.length > 0));
  /** Where each finger, or the mouse with its button, is now. */
  const down = new Map<number, Point>();
  /** Where the button or the finger went down, until it moves away or a second one comes: then it is no click. */
  let click: Point | null = null;
  /** The selection before the first click of what may be a double one. */
  let before: Selection = [];
  let looking = 0;
  const at = ({ clientX, clientY }: MouseEvent): Point => {
    const { left, top } = place.getBoundingClientRect();
    return [clientX - left, clientY - top];
  };
  const markerAt = (x: number, y: number) => map.shown.markers.find(({ left, top, width, height }) =>
    left <= x && x <= left + width && top <= y && y <= top + height);
  /** Selects what is there; a point with nothing clears the selection, but where one adds to it. */
  const choose = (point: Point, isMore: boolean): void => {
    const found = markerAt(...point) === undefined ? map.at(...point) : undefined;
    if (found === null && !isMore) map.set({ selection: [] }, "step");
    if (!found || "ends" in found) return;
    map.set({ selection: isMore ? toggled(map.state.selection, nameOf(found)) : only(nameOf(found)) }, "step");
  };
  const go = (camera: Camera): void => map.set({ camera }, "move");
  const look = (point: Point | null): void => {
    cancelAnimationFrame(looking);
    looking = requestAnimationFrame(() => {
      const found = point && map.at(...point);
      // The marker has the short name alone.
      const marker = point && markerAt(...point);
      place.title = marker ? capital(said(marker.called)) : "";
      // What the keyboard reached stays until a button is pressed.
      if (found === undefined || map.state.isFocus) return;
      map.set({ pointer: found && ("ends" in found ? { kind: "line", ends: [nameOf(found.ends[0]), nameOf(found.ends[1])] } : nameOf(found)) }, "move");
    });
  };

  const on: { [K in keyof HTMLElementEventMap]?: (event: HTMLElementEventMap[K]) => void } = {
    wheel(event) {
      event.preventDefault();
      const by = event.deltaY * UNITS[event.deltaMode as 0 | 1 | 2] / (event.ctrlKey ? PINCH_PX : WHEEL_PX);
      const { camera } = map.state;
      go(zoomed(camera, map.size, ...at(event), camera.zoom - by, map.limits));
    },
    dblclick(event) {
      const { goal } = map.state;
      const to = zoomed(goal, map.size, ...at(event), goal.zoom + (event.shiftKey ? -1 : 1), map.limits);
      // The first click was the step: Back undoes the two together.
      map.set({ goal: to, selection: before }, "move");
    },
    click(event) {
      if (event.detail > 1) return;
      before = map.state.selection;
      if (click !== null) choose(click, event.shiftKey);
    },
    pointerdown(event) {
      if (event.button !== 0) return;
      place.setPointerCapture(event.pointerId);
      if (map.state.isFocus) map.set({ pointer: null }, "move");
      down.set(event.pointerId, at(event));
      click = down.size === 1 ? at(event) : null;
    },
    pointermove(event) {
      if (!down.has(event.pointerId)) return look(at(event));
      if (click !== null && Math.hypot(at(event)[0] - click[0], at(event)[1] - click[1]) > CLICK_PX) click = null;
      const was = [...down.values()];
      down.set(event.pointerId, at(event));
      const after = [...down.values()];
      const [from, to] = [middle(was), middle(after)];
      const { camera } = map.state;
      const moved = panned(camera, to[0] - from[0], to[1] - from[1]);
      go(zoomed(moved, map.size, ...to, camera.zoom + Math.log2(spread(after) / spread(was)), map.limits));
    },
    // The click comes after it.
    pointerup: ({ pointerId }) => void down.delete(pointerId),
    pointercancel({ pointerId }) {
      down.delete(pointerId);
      click = null;
    },
    pointerleave: () => look(null),
  };
  for (const [name, listener] of Object.entries(on)) {
    place.addEventListener(name, listener as EventListener, { passive: false });
  }
  const end = keys(map, place);
  // The element, and what listens on it, goes with the map.
  return () => {
    cancelAnimationFrame(looking);
    end();
  };
};
