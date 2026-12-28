// SPDX-License-Identifier: Apache-2.0 OR MIT
// The one line under the map.

import type { Selected, Shown, Tool } from "../core/map.ts";
import { CAPTION, percent, unitOf, writtenAmount } from "../words.ts";

type Amount = number | bigint;
const isOne = (amount: Amount, { kind }: { readonly kind: string }): boolean => kind !== "sum" && amount === 1n;
const withUnit = (amount: Amount, measure: Selected["measure"]): string =>
  `${writtenAmount(amount, measure.scale)} ${isOne(amount, measure) ? "edge" : unitOf(measure)}`;

/** What the lines show: how many pairs and how much of the measure, how much not, and how much is in what is closed. */
export function saidOf({ measure, isSigned, pairs, lines, dashes, drawn, leftOut, inside }: NonNullable<Shown["sums"]>): string[] {
  const written = (amount: Amount): string => withUnit(amount, measure);
  const total = Number(drawn) + Number(leftOut);
  const part = isSigned ? `: ${written(drawn)}` : total > 0 ? `: ${CAPTION.share(percent(drawn, leftOut), unitOf(measure))}` : "";
  return [
    ...(pairs === 0 ? [] : [CAPTION.pairs(lines, pairs) + part]),
    ...(Number(leftOut) === 0 ? [] : [CAPTION.leftOut(written(leftOut))]),
    ...(Number(inside) === 0 ? [] : [CAPTION.inside(measure.kind === "sum" ? written(inside) : `${written(inside)} ${isOne(inside, measure) ? "is" : "are"}`)]),
    ...(dashes === 0 ? [] : [CAPTION.dashes(dashes)]),
  ];
}

const add = (a: Amount, b: Amount): Amount => (typeof a === "bigint" ? a + (b as bigint) : a + (b as number));
const less = (a: Amount, b: Amount): Amount => (typeof a === "bigint" ? a - (b as bigint) : a - (b as number));

/** What joins the selection to the rest, and where one reads it: by a line, at the border, or in the panel. */
export function saidOfSelected({ entity: { kind }, isHere, total, unlisted, dashes, ends, markers, measure }: Selected, hasLines: boolean): string[] {
  if (!isHere) return [CAPTION.outside(kind)];
  if (total === null) return [];
  const nothing = typeof total.amount === "bigint" ? 0n : 0;
  const written = (amount: Amount): string => writtenAmount(amount, measure.scale);
  const said = [total.ways === null ? CAPTION.leaving(kind, withUnit(total.amount, measure), isOne(total.amount, measure))
    : CAPTION.both(kind, withUnit(total.ways[0], measure), withUnit(total.ways[1], measure))];
  if (!hasLines) return said;
  const here = ends.filter(({ where }) => where === "here");
  const [drawn, marked] = [here, (markers ?? []).flatMap(({ end }) => end ?? [])].map((all) => all.reduce((sum, { amount }) => add(sum, amount), nothing)) as [Amount, Amount];
  const rest = less(less(less(total.amount, drawn), marked), unlisted);
  if (here.length > 0) said.push(CAPTION[total.ways === null ? "here" : "hereBoth"](written(drawn), isOne(drawn, measure), here.length));
  if (dashes > 0) said.push(CAPTION.dashes(dashes));
  // Of a sum that is rounded, what is left may be the rounding.
  if (markers !== undefined && markers.length > 0) said.push(CAPTION.markers(markers.length, written(marked)));
  if (markers !== undefined && (typeof rest === "bigint" ? rest !== 0n : Math.abs(rest) > 1e-9 * Math.abs(Number(total.amount)))) said.push(CAPTION.listed(written(rest)));
  if (Number(unlisted) !== 0) said.push(CAPTION.unlisted(written(unlisted)));
  return said;
}

/** Less than this long the line stays as it was while something loads: else it flickers under a pointer that moves. */
const LATE_MS = 200;

export const caption: Tool = (map, place) => {
  place.className = "caption";
  const hasLinks = map.source.about.arrays.has("adjacency.targets");
  const { nodes, edges, summary, metadata: { undrawn_nodes } } = map.source.about;
  let [waiting, isLate] = [0, false];
  const say = (): void => {
    const { isSettled, failure, degree, sums, selected } = map.shown;
    if (isSettled || failure !== undefined || place.textContent === "") {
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
    const { links, selection } = map.state;
    const parts = [
      CAPTION.first,
      // A narrow map has room for the first parts alone, and the selection is what one looks at.
      ...(selection === null || selected === null ? [] : saidOfSelected(selected, links !== "none")),
      CAPTION.nodes(nodes), CAPTION.edges(edges),
      // A summary map has no node to draw, and says why.
      ...(summary > 0 ? [CAPTION.merged(summary)] : undrawn_nodes > 0 ? [CAPTION.tooSmall(undrawn_nodes)] : []),
      ...(!hasLinks ? [] : links === "none" ? [CAPTION.hidden] : links === "selection" && selection === null ? [CAPTION.untilSelected] : []),
      ...(selection !== null || sums === null ? [] : saidOf(sums)),
      ...(degree === null ? [] : [CAPTION.tooMany(degree)]),
      ...(failure !== undefined ? [CAPTION.failed] : isSettled ? [] : [CAPTION.loading]),
    ];
    const text = parts.join(" · ");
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
