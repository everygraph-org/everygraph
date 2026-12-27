// SPDX-License-Identifier: Apache-2.0 OR MIT
// Moves the view by a mouse, a trackpad and fingers, and says what is under the pointer.

import type { MapHandle, Tool } from "../core/map.ts";
import { panned, zoomed, type Camera, type Entity } from "../view/view.ts";

/** Pixels of a wheel for one zoom. A pinch on a trackpad comes as small steps with `ctrlKey`. */
const WHEEL_PX = 300;
const PINCH_PX = 80;
/** A line, and a page, of a wheel that does not turn in pixels. */
const UNITS = [1, 16, 400] as const;

const nameOf = ({ kind, id }: Entity): Entity => ({ kind, id });

type Point = readonly [x: number, y: number];
const middle = (points: readonly Point[]): Point =>
  [0, 1].map((i) => points.reduce((sum, p) => sum + p[i]!, 0) / points.length) as unknown as Point;
const spread = (points: readonly Point[]): number =>
  (points.length < 2 ? 1 : Math.max(Math.hypot(points[0]![0] - points[1]![0], points[0]![1] - points[1]![1]), 1));

export const gestures: Tool = (map: MapHandle, place) => {
  place.className = "gestures";
  /** Where each finger, or the mouse with its button, is now. */
  const down = new Map<number, Point>();
  let looking = 0;
  const at = ({ clientX, clientY }: MouseEvent): Point => {
    const { left, top } = place.getBoundingClientRect();
    return [clientX - left, clientY - top];
  };
  const go = (camera: Camera): void => map.set({ camera }, "move");
  const look = (point: Point | null): void => {
    cancelAnimationFrame(looking);
    looking = requestAnimationFrame(() => {
      const found = point && map.at(...point);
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
      map.set({ goal: zoomed(goal, map.size, ...at(event), goal.zoom + (event.shiftKey ? -1 : 1), map.limits) }, "step");
    },
    pointerdown(event) {
      if (event.button !== 0) return;
      place.setPointerCapture(event.pointerId);
      down.set(event.pointerId, at(event));
    },
    pointermove(event) {
      if (!down.has(event.pointerId)) return look(at(event));
      const before = [...down.values()];
      down.set(event.pointerId, at(event));
      const after = [...down.values()];
      const [from, to] = [middle(before), middle(after)];
      const { camera } = map.state;
      const moved = panned(camera, to[0] - from[0], to[1] - from[1]);
      go(zoomed(moved, map.size, ...to, camera.zoom + Math.log2(spread(after) / spread(before)), map.limits));
    },
    pointerup: ({ pointerId }) => void down.delete(pointerId),
    pointercancel: ({ pointerId }) => void down.delete(pointerId),
    pointerleave: () => look(null),
  };
  for (const [name, listener] of Object.entries(on)) {
    place.addEventListener(name, listener as EventListener, { passive: false });
  }
  // The element, and what listens on it, goes with the map.
  return () => cancelAnimationFrame(looking);
};
