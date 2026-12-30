// SPDX-License-Identifier: Apache-2.0 OR MIT
// The state of a map as an address, and back: for the page and for the element.

import type { MapHandle } from "../core/map.ts";
import type { About } from "../source/source.ts";
import { viewOf, whenRead } from "../tools/parts.ts";
import { MOST_CLAUSES, writeAddress, type Address } from "../view/address.ts";
import { clean } from "../view/selection.ts";
import { isWhole, type Camera, type ViewState } from "../view/view.ts";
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

/** The address of a state, without a selection that no address holds; undefined while the key of a thing in it is not known. */
export function addressOf(map: MapHandle, { goal, selection, links }: ViewState): string | undefined {
  const said = selection.length > MOST_CLAUSES ? [] : selection;
  const clauses = said.flatMap(({ value, join }) => {
    const key = map.thing(value)?.key;
    return key === undefined ? [] : [{ key, join }];
  });
  if (clauses.length < said.length) return undefined;
  return writeAddress({ of: idOf(map.source.about), view: isHome(map, goal) ? null : goal, clauses, links });
}

/** Takes a map to what an address says, or to the whole map with the reason why not. */
export function follow(map: MapHandle, { of, view, clauses, links }: Address, how: "camera" | "goal"): Promise<void> {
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
      links, notice, selection: clean(there.map(({ join, thing }) => ({ kind: "point", value: thing.name, join }))),
      [how]: hasAll ? view : discs.length === 0 ? map.home : viewOf(map, discs),
    }, "move");
  });
}
