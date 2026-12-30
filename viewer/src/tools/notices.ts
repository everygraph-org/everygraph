// SPDX-License-Identifier: Apache-2.0 OR MIT
// What is said over the map: that it is empty here or everywhere, how it is drawn, and what a
// link could not give.

import type { MapHandle, Tool } from "../core/map.ts";
import { NO_NODES, NOTICE, SOFTWARE } from "../words.ts";
import { button, focusMap, make, viewOf } from "./parts.ts";

/** A view that did not move for so long is at rest. */
const REST_MS = 300;

/** Whether the view has no node and no middle of a group. */
function isNothingHere({ shown: { nodes, regions, isSettled, failure }, state: { camera, goal }, size }: MapHandle): boolean {
  return camera === goal && isSettled && failure === undefined && nodes.length === 0 &&
    !regions.some(({ x, y }) => x >= 0 && y >= 0 && x <= size.width && y <= size.height);
}

export const notices: Tool = (map, place) => {
  place.className = "notices";
  if (map.source.about.nodes === 0) {
    place.append(make("p", "empty", NO_NODES));
    return () => {};
  }
  if (map.isSoftware) place.append(make("p", "software", SOFTWARE));

  /** Takes a notice away; the keyboard is not left on nothing. */
  const leave = (one: HTMLElement): void => {
    const { activeElement } = place.getRootNode() as ShadowRoot;
    const isHeld = one.contains(activeElement);
    one.remove();
    if (isHeld) focusMap(place);
  };

  const lost = make("p", "empty", NOTICE.lost);
  lost.setAttribute("role", "status");

  const said = make("p", "said");
  said.setAttribute("role", "status");
  const text = make("span", "");
  said.append(text, button("", NOTICE.dismiss, () => map.set({ notice: null }, "move")));

  const nothing = make("p", "nothing", "", make("span", "", NOTICE.nothing));
  nothing.setAttribute("role", "status");
  let out = map.home;
  const way = button("", "", () => map.set({ goal: out }, "step"));
  nothing.append(way);
  let [resting, last]: [number, unknown] = [0, null];
  const showNothing = (isNow: boolean): void => {
    const around = isNow ? map.around(0) : undefined;
    const called = around ? map.called(around.name) : null;
    if (around === undefined || called === undefined) return leave(nothing);
    out = around === null ? map.home : viewOf(map, [around.at]);
    const words = NOTICE.show(called);
    if (way.textContent !== words) way.textContent = words;
    if (!nothing.isConnected) place.append(nothing);
  };

  const show = (): void => {
    const { camera, notice } = map.state;
    if (!map.isLost) lost.remove();
    else if (!lost.isConnected) place.append(lost);
    if (notice === null) leave(said);
    else {
      if (text.textContent !== notice) text.textContent = notice;
      if (!said.isConnected) place.append(said);
    }
    const isEmpty = isNothingHere(map) && !map.isLost;
    // A hand that goes over an empty place goes on.
    if (camera !== last) {
      clearTimeout(resting);
      resting = window.setTimeout(() => {
        resting = 0;
        show();
      }, REST_MS);
      last = camera;
    }
    showNothing(isEmpty && resting === 0);
  };
  show();
  const end = map.on(show);
  return () => {
    clearTimeout(resting);
    end();
  };
};
