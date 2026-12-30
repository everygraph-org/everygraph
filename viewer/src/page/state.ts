// SPDX-License-Identifier: Apache-2.0 OR MIT
// The state of a map as an address, and back: for the page and for the element.

import type { MapHandle } from "../core/map.ts";
import type { About } from "../source/source.ts";
import { viewOf, whenRead } from "../tools/parts.ts";
import { writeAddress, type Address } from "../view/address.ts";
import { clean } from "../view/selection.ts";
import { isWhole, type Camera, type ColourChoice, type ViewState } from "../view/view.ts";
import { NOTICE } from "../words.ts";

/**
 * What a link calls a map: a key of a region is a place in its tree, so it is that of another
 * group on another map. It comes from the graph and from what the tree was made with and has,
 * not from the version that wrote it or from the names, which do not move a group.
 */
export function idOf({ nodes, regions, edges, summary, maxZoom, tileCount, metadata: { source, levels } }: About): string {
  const { graph, view, hierarchy, layout, seed } = source;
  const said = JSON.stringify([graph, nodes, regions, edges, summary, maxZoom, tileCount, view, hierarchy, layout, seed, levels], (_, value: unknown) =>
    (typeof value === "bigint" ? String(value) : value));
  // FNV-1a: it tells maps apart, and keeps nobody from making two of one name.
  let hash = 0x811c9dc5;
  for (const byte of new TextEncoder().encode(said)) hash = Math.imul(hash ^ byte, 0x01000193);
  return (hash >>> 0).toString(16).padStart(8, "0");
}

export const isHome = ({ home }: MapHandle, { x, y, zoom }: Camera): boolean => x === home.x && y === home.y && zoom === home.zoom;

/** What an address calls a choice of the colour. */
function writtenColour({ source: { about: { metadata: { layers } } } }: MapHandle, colour: ColourChoice): ColourChoice {
  if (typeof colour === "number") return colour;
  const { title } = layers.get(colour)!;
  return [...layers].find(([, layer]) => layer.title === title)![0] === colour ? title : colour;
}
/** The choice that an address calls so; undefined when the map has none. */
function colourOf({ source: { about: { metadata: { layers, levels } } } }: MapHandle, colour: ColourChoice): ColourChoice | undefined {
  if (typeof colour === "number") return colour === 1 || (Number.isInteger(colour) && colour > 1 && colour <= levels.length) ? colour : undefined;
  return [...layers].find(([, { title }]) => title === colour)?.[0] ?? (layers.has(colour) ? colour : undefined);
}

/** The address of a state; undefined while the key of a thing in it is not known. */
export function addressOf(map: MapHandle, { goal, selection, links, colour }: ViewState): string | undefined {
  const clauses = selection.flatMap(({ value, join }) => {
    const key = map.thing(value)?.key;
    return key === undefined ? [] : [{ key, join }];
  });
  if (clauses.length < selection.length) return undefined;
  return writeAddress({ of: idOf(map.source.about), view: isHome(map, goal) ? null : goal, clauses, links, colour: writtenColour(map, colour) });
}

/** Takes a map to what an address says, or to the whole map with the reason why not. */
export function follow(map: MapHandle, { of, view, clauses, links, colour: asked }: Address, how: "camera" | "goal"): Promise<void> {
  const colour = colourOf(map, asked);
  // The map has no such colour, and the rest of the link holds.
  const look = { links, colour: colour ?? 1, notice: colour === undefined ? NOTICE.noColour : null };
  const whole = (notice: string | null): void =>
    map.set({ ...look, ...(notice === null ? {} : { notice }), selection: [], [how]: view !== null && notice === null ? view : map.home }, "move");
  if (of !== null && of !== idOf(map.source.about)) return Promise.resolve(whole(NOTICE.otherMap));
  if (clauses.length === 0) return Promise.resolve(whole(null));
  const reading = Promise.all(clauses.map(async ({ key, join }) => {
    const thing = await map.find(key);
    // A node alone is seen in the group around it.
    return thing && { join, thing, around: thing.isNode && clauses.length === 1 ? await map.next(thing.name, "out") : thing };
  }));
  return whenRead(map, reading, (all) => {
    const there = all.filter((one) => one !== null);
    if (there.length < all.length) return whole(NOTICE.notHere);
    const discs = there.flatMap(({ around }) => around?.at ?? []);
    const hasAll = view !== null && (clauses.length === 1 || isWhole(view, map.size, discs));
    map.set({
      ...look, selection: clean(there.map(({ join, thing }) => ({ kind: "point", value: thing.name, join }))),
      [how]: hasAll ? view : discs.length === 0 ? map.home : viewOf(map, discs),
    }, "move");
  });
}
