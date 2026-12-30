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

const adds = ({ join }: Clause): boolean => join === "or";

/**
 * Without the clauses that change nothing, whatever they are of. The first one starts from no node: there
 * is nothing to take away, and it adds. The same clause again does nothing unless one between the two did
 * the opposite: added, or took away.
 */
export function clean(selection: Selection): Selection {
  const kept: Clause[] = [];
  for (const clause of selection) {
    const since = kept.findLastIndex((other) => adds(other) !== adds(clause)) + 1;
    if (kept.length === 0) {
      if (clause.join !== "and not") kept.push({ ...clause, join: "or" });
    } else if (!kept.slice(since).some((other) => isSameClause(other, clause))) kept.push(clause);
  }
  return kept;
}

/** Without the clause at a place. */
export const without = (selection: Selection, at: number): Selection => clean(selection.toSpliced(at, 1));

/** Without what adds exactly this, or else with it. */
export function toggled(selection: Selection, value: Entity): Selection {
  const clause: Clause = { kind: "point", value, join: "or" };
  const rest = selection.filter((other) => !isSameClause(other, clause));
  return rest.length < selection.length ? clean(rest) : [...selection, clause];
}

/** Of some numbers, those `from` to `to`, `to` not included. */
export type Span = readonly [from: number, to: number];

/** The nodes of `now` with those of one more clause, or without. */
function joined(now: readonly Span[], join: Join, [from, to]: Span): Span[] {
  const next = join === "and" ? now.map(([a, b]): Span => [Math.max(a, from), Math.min(b, to)])
    : now.flatMap(([a, b]): Span[] => [[a, Math.min(b, from)], [Math.max(a, to), b]]);
  if (join === "or") next.push([from, to]);
  return next.filter(([a, b]) => a < b);
}

/** Which clauses change nothing of what the ones before them select: `spans` has the nodes of each. */
export function idle(joins: readonly Join[], spans: readonly Span[]): boolean[] {
  let [now, count]: [Span[], number] = [[], 0];
  return joins.map((join, i) => {
    const before = count;
    now = joined(now, join, spans[i]!);
    count = now.reduce((sum, [from, to]) => sum + to - from, 0);
    return count === before;
  });
}

/** What the clauses select, as spans that increase and do not touch. */
export function resolved(joins: readonly Join[], spans: readonly Span[]): Span[] {
  const all = joins.reduce<Span[]>((now, join, i) => joined(now, join, spans[i]!), []).sort(([a], [b]) => a - b);
  const merged: [number, number][] = [];
  for (const [a, b] of all) {
    const last = merged.at(-1);
    if (last !== undefined && last[1] === a) last[1] = b;
    else merged.push([a, b]);
  }
  return merged;
}
