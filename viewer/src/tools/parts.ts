// SPDX-License-Identifier: Apache-2.0 OR MIT
// What the tools beside the map share: their elements, and the ways to go to a thing.

import type { MapHandle } from "../core/map.ts";
import { fit, type Camera, type Disc, type Entity } from "../view/view.ts";

export function make<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text = "", ...inside: Node[]): HTMLElementTagNameMap[K] {
  const element = document.createElement(tag);
  element.className = className;
  element.append(text, ...inside);
  return element;
}
export function button(className: string, text: string, click: () => void): HTMLButtonElement {
  const element = make("button", className, text);
  element.type = "button";
  element.addEventListener("click", click);
  return element;
}

/** Pixels around what one flies to. */
const MARGIN = 48;
/** A node that one flies to has at least this radius, where the map knows how large it is. */
const NODE_PX = 7;

/** The view that has these discs whole. */
export const viewOf = ({ size }: MapHandle, discs: readonly Disc[]): Camera =>
  fit(discs, size, Math.min(MARGIN, size.width / 8, size.height / 8));

/** Selects a region or a node, and flies there. */
export function goTo(map: MapHandle, entity: Entity, at: Disc): void {
  const { goal } = map.state;
  const near = at.r === 0 ? goal.zoom : Math.max(goal.zoom, Math.log2(NODE_PX / at.r / 256));
  map.set({ selection: entity, goal: entity.kind === "region" && at.r > 0 ? viewOf(map, [at]) : { x: at.x, y: at.y, zoom: near } }, "step");
}
