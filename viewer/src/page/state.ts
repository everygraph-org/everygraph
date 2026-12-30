// SPDX-License-Identifier: Apache-2.0 OR MIT
// The state of a map as an address, and back: for the page and for the element.

import type { MapHandle } from "../core/map.ts";
import type { About } from "../source/source.ts";
import { viewOf, whenRead } from "../tools/parts.ts";
import { MOST_CLAUSES, writeAddress, type Address } from "../view/address.ts";
import { clean } from "../view/selection.ts";
import { isWhole, type Camera, type ColourChoice, type ViewState } from "../view/view.ts";
import { NOTICE } from "../words.ts";

/**
 * What a link calls a map: a key of a region is a place in its tree, so it is that of another
 * group on another map. It comes from the graph and from what the tree was made with and has,
 * not from the version that wrote it or from the names, which do not move a group.
 */
export function idOf({ nodes, regions, edges, summary, maxZoom, tileCount, metadata: { source, levels } }: About): string {
  const { graph, view, hierarchy, weight, layout, seed } = source;
  const said = JSON.stringify([graph, nodes, regions, edges, summary, maxZoom, tileCount, view, hierarchy, weight, layout, seed, levels], (_, value: unknown) =>
    (typeof value === "bigint" ? String(value) : value));
  // FNV-1a: it tells maps apart, and keeps nobody from making two of one name.
  let hash = 0x811c9dc5;
  for (const byte of new TextEncoder().encode(said)) hash = Math.imul(hash ^ byte, 0x01000193);
  return (hash >>> 0).toString(16).padStart(8, "0");
}

export const isHome = ({ home }: MapHandle, { x, y, zoom }: Camera): boolean => x === home.x && y === home.y && zoom === home.zoom;

/** What an address and an entry of the history call a choice of the colour: of a layer the title, or its name where that could mean another one. */
export function writtenColour({ source: { about: { metadata: { layers } } } }: MapHandle, colour: ColourChoice): ColourChoice {
  if (typeof colour === "number") return colour;
  const { title } = layers.get(colour)!;
  return [...layers].find(([, layer]) => layer.title === title)![0] === colour && !layers.has(title) ? title : colour;
}
/** The choice that is called so; undefined when the map has none. */
function colourOf({ source: { about: { metadata: { layers, levels } } } }: MapHandle, colour: ColourChoice): ColourChoice | undefined {
  if (typeof colour === "number") return colour === 1 || (Number.isInteger(colour) && colour > 1 && colour <= levels.length) ? colour : undefined;
  return layers.has(colour) ? colour : [...layers].find(([, { title }]) => title === colour)?.[0];
}
/** The colour that is called so, or that of the groups with a word on it: without its colour the rest of a link holds. */
export function coloured(map: MapHandle, written: ColourChoice, notice: string | null = null): Pick<ViewState, "colour" | "notice"> {
  const colour = colourOf(map, written);
  return { colour: colour ?? 1, notice: notice ?? (colour === undefined ? NOTICE.noColour : null) };
}

/** The address of a state, without a selection that no address holds; undefined while the key of a thing in it is not known. */
export function addressOf(map: MapHandle, { goal, selection, links, colour }: ViewState): string | undefined {
  const said = selection.length > MOST_CLAUSES ? [] : selection;
  const clauses = said.flatMap(({ value, join }) => {
    const key = map.thing(value)?.key;
    return key === undefined ? [] : [{ key, join }];
  });
  if (clauses.length < said.length) return undefined;
  return writeAddress({ of: idOf(map.source.about), view: isHome(map, goal) ? null : goal, clauses, links, colour: writtenColour(map, colour) });
}

/** Takes a map to what an address says, or to the whole map with the reason why not. */
export function follow(map: MapHandle, { of, view, clauses, links, colour }: Address, how: "camera" | "goal"): Promise<void> {
  const refusal = of !== null && of !== idOf(map.source.about) ? NOTICE.otherMap : clauses.length > MOST_CLAUSES ? NOTICE.tooMany(MOST_CLAUSES) : null;
  const reading = Promise.all((refusal === null ? clauses : []).map(async ({ key, join }) => {
    const thing = await map.find(key);
    // A node alone is seen in the group around it.
    return thing && { join, thing, around: thing.isNode && clauses.length === 1 ? await map.next(thing.name, "out") : thing };
  }));
  return whenRead(map, "step", reading, (all) => {
    const notice = refusal ?? (all.includes(null) ? NOTICE.notHere : null);
    const there = notice === null ? all.filter((one) => one !== null) : [];
    const discs = there.flatMap(({ around }) => around?.at ?? []);
    const hasAll = view !== null && notice === null && (there.length < 2 || isWhole(view, map.size, discs));
    map.set({
      links, ...coloured(map, colour, notice),
      selection: clean(there.map(({ join, thing }) => ({ kind: "point", value: thing.name, join }))),
      [how]: hasAll ? view : discs.length === 0 ? map.home : viewOf(map, discs),
    }, "move");
  });
}
