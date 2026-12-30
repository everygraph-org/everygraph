// SPDX-License-Identifier: Apache-2.0 OR MIT
// What the tools share: their elements, and the ways to go to a thing.

import type { MapHandle } from "../core/map.ts";
import { only } from "../view/selection.ts";
import { fit, type Camera, type Disc, type Entity } from "../view/view.ts";
import { NOTICE, titleOf, type ClauseSaid } from "../words.ts";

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

/** The view of a region, or a node in the middle of the view. */
export function placeOf(map: MapHandle, { kind }: Entity, at: Disc): Camera {
  const { goal } = map.state;
  const near = at.r === 0 ? goal.zoom : Math.max(goal.zoom, Math.log2(NODE_PX / at.r / 256));
  return kind === "region" && at.r > 0 ? viewOf(map, [at]) : { x: at.x, y: at.y, zoom: near };
}

/** Selects a region or a node, and flies there. */
export const goTo = (map: MapHandle, entity: Entity, at: Disc): void =>
  map.set({ selection: only(entity), goal: placeOf(map, entity, at) }, "step");

/** What each clause of the selection is called; undefined while one is not known. */
export function calledAll(map: MapHandle): ClauseSaid[] | undefined {
  const { selection } = map.state;
  const all = selection.flatMap(({ value, join }) => {
    const called = map.called(value);
    return called === undefined ? [] : [{ called, join }];
  });
  return all.length < selection.length ? undefined : all;
}

/** Goes nearer to the middle of the view, or further from it. */
export function zoomBy(map: MapHandle, by: number): void {
  const { goal } = map.state;
  map.set({ goal: { ...goal, zoom: goal.zoom + by } }, "move");
}

/** Goes on with what a reader asked for when it is read, or says that it was not; of what comes too late nothing is done or said. */
export async function whenRead<T>(map: MapHandle, how: "step" | "move", reading: Promise<T>, then: (read: T) => void): Promise<void> {
  const isWanted = map.begin(how);
  let read: T;
  try {
    read = await reading;
  } catch (e) {
    // The map was stopped.
    if (isWanted() && !(e instanceof DOMException && e.name === "AbortError")) map.set({ notice: NOTICE.unread }, "move");
    return;
  }
  if (isWanted()) then(read);
}

/** What is asked for, once it is known; refused when it will not come, or with the error of who asks. */
export function whenKnown<T>(map: MapHandle, ask: () => T | undefined): Promise<T> {
  return new Promise((resolve, reject) => {
    let end = (): void => {};
    const look = (): void => {
      let value: T | undefined;
      try {
        value = ask();
      } catch (e) {
        // Not to the map, which calls this for each picture.
        end();
        return reject(e);
      }
      const { failure, isSettled, isDrawn } = map.shown;
      if (value === undefined && (failure === undefined || !isSettled || !isDrawn)) return;
      end();
      if (value === undefined) reject(failure);
      else resolve(value);
    };
    end = map.on(look);
    look();
  });
}

/** Where a thing is: the short names of the regions around it, from the outermost in. */
export const titlesOf = (map: MapHandle, path: readonly number[]): string[] =>
  path.map((id) => map.called({ kind: "region", id })).map((called) => (called === undefined ? "…" : titleOf(called, true)));

/** The keyboard goes to the field that finds by a name, if the map has one. */
export const focusSearch = (from: HTMLElement): boolean => {
  const field = (from.getRootNode() as ShadowRoot).querySelector<HTMLElement>(".find input");
  field?.focus();
  return field !== null;
};

/** The keyboard goes back to the map, from a button that goes away under it. */
export const focusMap = (from: HTMLElement): void =>
  (from.getRootNode() as ShadowRoot).querySelector<HTMLElement>(".gestures")?.focus({ preventScroll: true });
