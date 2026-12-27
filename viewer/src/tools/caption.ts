// SPDX-License-Identifier: Apache-2.0 OR MIT
// The one line under the map.

import type { Shown, Tool } from "../core/map.ts";
import { CAPTION, percent, short, writtenAmount } from "../words.ts";

/** What the lines show: how many pairs and how much of the measure, how much not, and how much is in what is closed. */
export function saidOf({ measure: { kind, column, scale }, isSigned, pairs, lines, dashes, drawn, leftOut, inside }: NonNullable<Shown["sums"]>): string[] {
  const isOne = (amount: typeof drawn): boolean => kind !== "sum" && amount === 1n;
  const unit = kind === "sum" ? short(column ?? "") : "edges";
  const written = (amount: typeof drawn): string => `${writtenAmount(amount, scale)} ${isOne(amount) ? "edge" : unit}`;
  const total = Number(drawn) + Number(leftOut);
  const part = isSigned ? `: ${written(drawn)}` : total > 0 ? `: ${CAPTION.share(percent(drawn, leftOut), unit)}` : "";
  return [
    ...(pairs === 0 ? [] : [CAPTION.pairs(lines, pairs) + part]),
    ...(Number(leftOut) === 0 ? [] : [CAPTION.leftOut(written(leftOut))]),
    ...(Number(inside) === 0 ? [] : [CAPTION.inside(kind === "sum" ? written(inside) : `${written(inside)} ${isOne(inside) ? "is" : "are"}`)]),
    ...(dashes === 0 ? [] : [CAPTION.dashes(dashes)]),
  ];
}

export const caption: Tool = (map, place) => {
  place.className = "caption";
  const { nodes, edges, summary, metadata: { undrawn_nodes } } = map.source.about;
  const say = (): void => {
    const { isSettled, failure, degree, sums } = map.shown;
    const parts = [
      CAPTION.first, CAPTION.nodes(nodes), CAPTION.edges(edges),
      // A summary map has no node to draw, and says why.
      ...(summary > 0 ? [CAPTION.merged(summary)] : undrawn_nodes > 0 ? [CAPTION.tooSmall(undrawn_nodes)] : []),
      ...(sums === null ? [] : saidOf(sums)),
      ...(degree === null ? [] : [CAPTION.tooMany(degree)]),
      ...(failure !== undefined ? [CAPTION.failed] : isSettled ? [] : [CAPTION.loading]),
    ];
    const text = parts.join(" · ");
    if (place.textContent === text) return;
    // The line is cut where it does not fit.
    place.textContent = place.title = text;
  };
  say();
  return map.on(say);
};
