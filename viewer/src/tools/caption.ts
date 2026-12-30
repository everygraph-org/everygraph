// SPDX-License-Identifier: Apache-2.0 OR MIT
// The one line under the map.

import type { MapHandle, Selected, Shown, Tool } from "../core/map.ts";
import { saidOfColour } from "./key.ts";
import { calledAll } from "./parts.ts";
import { CAPTION, linkCount, LINKS, percent, severalOf, unitOf, writtenAmount } from "../words.ts";

type Amount = number | bigint;
const isOne = (amount: Amount, { kind }: { readonly kind: string }): boolean => kind !== "sum" && amount === 1n;
const withUnit = (amount: Amount, measure: Selected["measure"]): string =>
  `${writtenAmount(amount, measure.scale)} ${isOne(amount, measure) ? unitOf(measure).slice(0, -1) : unitOf(measure)}`;

/** What the lines show: how many pairs and how much of the measure, how much not, and how much is in what is closed. */
export function saidOf({ measure, isSigned, isFar, pairs, lines, dashes, drawn, leftOut, inside }: NonNullable<Shown["sums"]>): string[] {
  const written = (amount: Amount): string => withUnit(amount, measure);
  const total = Number(drawn) + Number(leftOut);
  const part = isFar ? `: ${CAPTION.far}` : isSigned ? `: ${written(drawn)}` : total > 0 ? `: ${CAPTION.share(percent(drawn, leftOut), unitOf(measure))}` : "";
  return [
    ...(pairs === 0 ? [] : [CAPTION.pairs(lines, pairs) + part]),
    ...(Number(leftOut) === 0 ? [] : [CAPTION.leftOut(written(leftOut))]),
    ...(Number(inside) === 0 ? [] : [CAPTION.inside(measure.kind === "sum" ? written(inside) : `${written(inside)} ${isOne(inside, measure) ? "is" : "are"}`)]),
    ...(dashes === 0 ? [] : [CAPTION.dashes(dashes)]),
  ];
}

/** What joins the selection to the rest, and where one reads it: by a line, at the border, or in the panel. */
export function saidOfSelected({ called, entity, isHere, total, unlisted, dashes, ends, drawn, markers, marked, rest, measure }: Selected, hasLines: boolean, isFigure = false): string[] {
  const what = CAPTION.selected(called ?? { kind: entity.kind === "node" ? "node" : "group", groups: 0 });
  if (!isHere) return [what + CAPTION.outside];
  if (total === null) return [];
  const written = (amount: Amount): string => writtenAmount(amount, measure.scale);
  const said = [what + (total.ways === null ? CAPTION.leaving(withUnit(total.amount, measure), isOne(total.amount, measure))
    : CAPTION.both(withUnit(total.ways[0], measure), withUnit(total.ways[1], measure)))];
  if (!hasLines) return said;
  const here = ends.filter(({ where }) => where === "here");
  const nodes = here.filter(({ isNode }) => isNode).length;
  if (here.length > 0) said.push(CAPTION[total.ways === null ? "here" : "hereBoth"](written(drawn), isOne(drawn, measure), here.length - nodes, nodes));
  if (dashes > 0) said.push(CAPTION.dashes(dashes));
  if (markers !== undefined && markers.length > 0) said.push(CAPTION.markers(markers.length, written(marked)));
  if (markers !== undefined && Number(rest) !== 0) said.push((isFigure ? CAPTION.notDrawn : CAPTION.listed)(written(rest)));
  // Links can come to 0 together.
  if (unlisted.links > 0n) said.push(CAPTION.unlisted(Number(unlisted.amount) === 0 ? LINKS(unlisted.links) : written(unlisted.amount)));
  return said;
}

/** What several things are, and their nodes: each once. */
function saidOfSeveral(map: MapHandle): string[] {
  const [clauses, together] = [calledAll(map), map.together];
  return clauses === undefined || together === undefined ? [] : [CAPTION.several(severalOf(clauses), together.nodes)];
}

/** How many groups on the screen have a weak split; undefined while that of one of them is not known: a part of them is no count. */
export function weakIn(map: MapHandle): number | undefined {
  const splits = map.shown.regions.map(({ id }) => map.split(id));
  return splits.includes(undefined) ? undefined : splits.filter((split) => split?.isWeak).length;
}

/** The caption by its parts, in their order; in a figure it says also what one sees by itself in the viewer. */
export function captionOf(map: MapHandle, isFigure = false): string[] {
  const { nodes, edges, summary, arrays, metadata: { undrawn_nodes } } = map.source.about;
  const isGiven = (arrays.get("regions.name.bytes")?.count ?? 0) > 0;
  const { isSettled, failure, degree, sums, selected, labels } = map.shown;
  const { links, selection, colour } = map.state;
  const weak = weakIn(map) ?? 0;
  return [
    CAPTION.first,
    // A narrow map has room for the first parts alone, and the selection is what one looks at.
    ...(selection.length > 1 ? saidOfSeveral(map) : selected === null ? [] : saidOfSelected(selected, links !== "none", isFigure)),
    ...(labels.some(({ label, says }) => label.hasName && says.length > 1) ? [CAPTION.label(isGiven)] : []),
    // A summary map has no node to draw, and says why.
    ...(summary > 0 ? [CAPTION.merged(summary)] : undrawn_nodes > 0 ? [CAPTION.tooSmall(undrawn_nodes)] : []),
    ...(weak === 0 ? [] : [CAPTION.weak(weak)]),
    ...(!arrays.has("adjacency.targets") ? [] : links === "none" ? [CAPTION.hidden] : links === "selection" && selection.length === 0 ? [CAPTION.untilSelected] : []),
    ...(colour === 1 && !isFigure ? [] : [saidOfColour(map)]),
    ...(selection.length > 0 || sums === null ? [] : saidOf(sums)),
    ...(degree === null ? [] : [CAPTION.tooMany(degree)]),
    ...(failure !== undefined ? [CAPTION.failed] : isSettled ? [] : [CAPTION.loading]),
    // The bar has these too, so they are the first that are cut.
    CAPTION.nodes(nodes), CAPTION.links(linkCount(edges)),
  ];
}
export const JOIN = " · ";

/** Less than this long the line stays as it was while something loads: else it flickers under a pointer that moves. */
const LATE_MS = 200;

export const caption: Tool = (map, place) => {
  place.className = "caption";
  let [waiting, isLate] = [0, false];
  const say = (): void => {
    const { isSettled, failure } = map.shown;
    if ((weakIn(map) !== undefined && isSettled) || failure !== undefined || place.textContent === "") {
      clearTimeout(waiting);
      [waiting, isLate] = [0, false];
    } else if (!isLate) {
      if (waiting === 0) {
        waiting = window.setTimeout(() => {
          isLate = true;
          say();
        }, LATE_MS);
      }
      return;
    }
    const text = captionOf(map).join(JOIN);
    if (place.textContent === text) return;
    // The line is cut where it does not fit.
    place.textContent = place.title = text;
  };
  say();
  const end = map.on(say);
  return () => {
    clearTimeout(waiting);
    end();
  };
};
