// SPDX-License-Identifier: Apache-2.0 OR MIT
// The selection: a list of clauses, as docs/api-sketch.md § 3.8 has it. Python and the address
// of a view have the same model.

import { isSameThing, type Entity } from "./view.ts";

export type Join = "or" | "and" | "and not";

/** One thing that was chosen, and how it joins the clauses before it. */
export interface Clause {
  readonly kind: "point";
  readonly value: Entity;
  readonly join: Join;
}
/** They resolve in their order; without one nothing is selected. */
export type Selection = readonly Clause[];

export const only = (value: Entity): Selection => [{ kind: "point", value, join: "or" }];

/** The one thing that is selected; null for none and for several. */
export const oneOf = (selection: Selection): Entity | null => (selection.length === 1 ? selection[0]!.value : null);

const isSameClause = (a: Clause, b: Clause): boolean => a.join === b.join && isSameThing(a.value, b.value);

export const isSameSelection = (a: Selection, b: Selection): boolean =>
  a.length === b.length && a.every((clause, i) => isSameClause(clause, b[i]!));

/** Each clause once. The first has none before it, so it adds. */
export const clean = (selection: Selection): Selection =>
  selection.map((clause, i): Clause => (i === 0 ? { ...clause, join: "or" } : clause))
    .filter((clause, i, all) => all.findIndex((other) => isSameClause(other, clause)) === i);

export const without = (selection: Selection, clause: Clause): Selection => clean(selection.filter((other) => !isSameClause(other, clause)));

/** Without the clause that adds exactly this, or else with it. */
export function toggled(selection: Selection, value: Entity): Selection {
  const clause: Clause = { kind: "point", value, join: "or" };
  return selection.some((other) => isSameClause(other, clause)) ? without(selection, clause) : [...selection, clause];
}

/** Of some numbers, those `from` to `to`, `to` not included. */
export type Span = readonly [from: number, to: number];

/** What the clauses select, as spans that increase and do not touch: `spans` has that of each clause. */
export function resolved(joins: readonly Join[], spans: readonly Span[]): Span[] {
  let now: Span[] = [];
  for (const [i, [from, to]] of spans.entries()) {
    if (joins[i] === "and") now = now.map(([a, b]): Span => [Math.max(a, from), Math.min(b, to)]);
    else {
      now = now.flatMap(([a, b]): Span[] => [[a, Math.min(b, from)], [Math.max(a, to), b]]);
      if (joins[i] === "or") now.push([from, to]);
    }
    now = now.filter(([a, b]) => a < b).sort(([a], [b]) => a - b);
  }
  const joined: [number, number][] = [];
  for (const [a, b] of now) {
    const last = joined.at(-1);
    if (last !== undefined && last[1] === a) last[1] = b;
    else joined.push([a, b]);
  }
  return joined;
}
