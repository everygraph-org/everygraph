// SPDX-License-Identifier: Apache-2.0 OR MIT
// The name beside what is under the pointer, has the focus or is selected, where the map does not
// draw it. It is text of the page, so it grows with the zoom of the browser and is never cut.

import type { MapHandle, Tool } from "../core/map.ts";
import { oneOf } from "../view/selection.ts";
import { isSameThing, NODE_PX, scaleOf, toScreen, type Entity, type Size } from "../view/view.ts";
import { nameOf, tagOf } from "../words.ts";
import { layerOf, valueSaid } from "./key.ts";

/** From the edge of a thing to its tag: the rings of what is selected are between them. */
const AWAY_PX = 12;
const MARGIN_PX = 4;

/** Whether the map, or the bar, says the whole name already. */
function isSaid(map: MapHandle, entity: Entity): boolean {
  const called = map.called(entity);
  const label = map.shown.labels.find(({ label }) => isSameThing(label, entity));
  if (label !== undefined) return called?.name == null || label.says.includes(nameOf(called));
  return Boolean(map.way?.some(({ name }) => isSameThing(name, entity)));
}

/** Where a box beside a disc is, whole in the view: never on the ring of the disc, or else in the middle of what is seen of it. */
export function besideOf([x, y]: readonly [number, number], r: number, wide: number, tall: number, { width, height }: Size): [left: number, top: number] {
  const inside = (at: number, size: number, all: number): number => Math.max(Math.min(at - size / 2, all - size - MARGIN_PX), MARGIN_PX);
  const [left, top] = [inside(x, wide, width), inside(y, tall, height)];
  const away = r + AWAY_PX;
  if (y + away >= 0 && y + away + tall + MARGIN_PX <= height) return [left, y + away];
  if (y - away - tall >= MARGIN_PX && y - away <= height) return [left, y - away - tall];
  if (x + away >= 0 && x + away + wide + MARGIN_PX <= width) return [x + away, top];
  if (x - away - wide >= MARGIN_PX && x - away <= width) return [x - away - wide, top];
  return [left, top];
}

export const tag: Tool = (map, place) => {
  place.className = "over";
  const tag = document.createElement("p");
  tag.className = "tag";
  const show = (): void => {
    const { pointer, isFocus, selection, camera } = map.state;
    const what = pointer?.kind === "line" ? null : pointer ?? oneOf(selection);
    const [called, at] = what === null ? [] : [map.called(what), map.disc(what)];
    if (what === null || called === undefined || at === undefined || (!isFocus && layerOf(map) === null && isSaid(map, what))) return tag.remove();
    const among = isFocus ? map.thing(what) : null;
    if (among === undefined) return tag.remove();
    const { size } = map;
    const [x, y] = toScreen(camera, size, at.x, at.y);
    const r = Math.min(at.r * scaleOf(camera.zoom), called.kind === "node" ? NODE_PX : Infinity);
    // A marker says what is selected and lies outside the view.
    if (x + r < 0 || y + r < 0 || x - r > size.width || y - r > size.height) return tag.remove();
    const text = tagOf(called, among, valueSaid(map, what));
    if (tag.textContent !== text) tag.textContent = text;
    if (!tag.isConnected) place.append(tag);
    const [left, top] = besideOf([x, y], r, tag.offsetWidth, tag.offsetHeight, size);
    tag.style.transform = `translate(${left.toFixed(1)}px, ${top.toFixed(1)}px)`;
  };
  show();
  return map.on(show);
};
