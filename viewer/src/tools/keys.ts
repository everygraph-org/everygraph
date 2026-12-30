// SPDX-License-Identifier: Apache-2.0 OR MIT
// The map by the keyboard, while it has the focus: the arrows go through its groups, whatever is
// in view, and the view follows only where one could not see where the focus is.

import type { MapHandle, Tool } from "../core/map.ts";
import { oneOf, only, toggled } from "../view/selection.ts";
import { isSameThing, isWhole, panned, scaleOf, type Entity } from "../view/view.ts";
import { focusSearch, goTo, viewOf, whenRead, zoomBy } from "./parts.ts";

type Thing = NonNullable<ReturnType<MapHandle["thing"]>>;
type Way = Parameters<MapHandle["next"]>[1];

const WHOLE: Entity = { kind: "region", id: 0 };
const WAYS: Readonly<Record<string, Way>> = {
  ArrowDown: "in", ArrowUp: "out", ArrowRight: "next", ArrowLeft: "before", Home: "first", End: "last", Escape: "out",
};
const ARROWS: Readonly<Record<string, readonly [x: number, y: number]>> = {
  ArrowDown: [0, -1], ArrowUp: [0, 1], ArrowRight: [-1, 0], ArrowLeft: [1, 0],
};
/** The part of the view that Shift and an arrow go. */
const PAN = 0.25;
/** A group is seen when its circle is so wide, in pixels, and a node when the group around it is. */
const SEEN_PX = 24;
const SEEN_AROUND_PX = 160;

/** Listens on the element that has the focus. */
export const keys: Tool = (map, place) => {
  /** What the arrows start from. */
  const from = (): Entity => {
    const { pointer, selection } = map.state;
    return (pointer?.kind === "line" ? null : pointer) ?? oneOf(selection) ?? map.way?.at(-1)?.name ?? WHOLE;
  };
  const focus = ({ name, at, isNode }: Thing, around: Thing | null): void => {
    const { goal } = map.state;
    const isWide = (r: number, least: number): boolean => 2 * r * scaleOf(goal.zoom) >= least;
    const isSeen = isWhole(goal, map.size, [at]) && (isNode ? around === null || isWide(around.at.r, SEEN_AROUND_PX) : isWide(at.r, SEEN_PX));
    const near = around === null ? map.home : viewOf(map, [around.at]);
    // In a group of a million smaller ones a small one is not seen either.
    const to = isNode || at.r * 2 * scaleOf(near.zoom) >= SEEN_PX ? near : viewOf(map, [at]);
    map.set({ pointer: name, isFocus: true, ...(isSeen ? {} : { goal: to }) }, "move");
  };
  /** A press waits for the one before it, since it starts from there. */
  let [turn, waiting] = [Promise.resolve(), 0];
  const go = (way: Way, isLeaving: boolean): void => {
    waiting++;
    turn = turn.then(() => {
      const start = from();
      const reading = map.next(start, isSameThing(start, WHOLE) && way !== "out" ? "in" : way).then(async (to) => to && ([to, await map.next(to.name, "out")] as const));
      return whenRead(map, "move", reading, (read) => {
        if (read !== null) focus(...read);
        else if (isLeaving) map.set({ pointer: null }, "move");
      });
    }).finally(() => void waiting--);
  };

  const press = (event: KeyboardEvent): void => {
    if (event.ctrlKey || event.altKey || event.metaKey) return;
    const { key, shiftKey, repeat } = event;
    const { pointer, selection, goal } = map.state;
    const pan = shiftKey ? ARROWS[key] : undefined;
    const way = WAYS[key];
    if (pan !== undefined) {
      const { width, height } = map.size;
      map.set({ goal: panned(goal, pan[0] * PAN * width, pan[1] * PAN * height) }, "move");
    } else if (key === "Escape" && (pointer === null || pointer.kind === "line")) {
      // Above the top it is a key of the page around the map.
      return;
    } else if (way !== undefined && !shiftKey) {
      // A key that is held goes as fast as the map can read, and stops when it is let go.
      if (!repeat || waiting === 0) go(way, key === "Escape");
    } else if (key === "Enter") {
      const one = pointer?.kind === "line" ? null : pointer ?? oneOf(selection);
      if (one === null) return;
      if (shiftKey) map.set({ selection: toggled(selection, one) }, "step");
      else if (!isSameThing(one, oneOf(selection))) map.set({ selection: only(one) }, "step");
      else goTo(map, one, map.disc(one) ?? { x: goal.x, y: goal.y, r: 0 });
    } else if (key === "+" || key === "=") zoomBy(map, 1);
    else if (key === "-") zoomBy(map, -1);
    else if (key === "0") map.set({ goal: map.home }, "step");
    else if (key === "/" && focusSearch(place)) { /* What is typed next goes there, and this key does not. */ }
    else return;
    event.preventDefault();
  };
  // What has the focus here has it no more.
  const left = (): void => {
    if (map.state.isFocus) map.set({ pointer: null }, "move");
  };
  place.addEventListener("keydown", press);
  place.addEventListener("blur", left);
  return () => {};
};
