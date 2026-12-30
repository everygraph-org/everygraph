// SPDX-License-Identifier: Apache-2.0 OR MIT
// What the panel says: of the whole map, of one group or node, and of several, in a sentence and
// then in numbers. The panel makes the elements of it.

import type { MapHandle, Selected } from "../core/map.ts";
import { MOST_CLAUSES } from "../view/address.ts";
import { idle, oneOf, only, without } from "../view/selection.ts";
import type { Entity } from "../view/view.ts";
import {
  capital, columnOf, isolated, JOINED, NODES, nameOf, NO_NODES, ofGroup, ofNode, ofSplit, ofWhole, PANEL, percent, sentenceOf, severalOf, titleOf, unitOf,
  written, writtenAmount, type Called, type MostSaid,
} from "../words.ts";
import { keySection } from "./key.ts";
import { calledAll, goTo, placeOf, viewOf, whenRead } from "./parts.ts";

/** How many rows a list has at first, and how many of the largest groups. */
const ROWS = { first: 10, groups: 6 } as const;
/** How many more a list has each time. */
export const MORE = 20;

type Amount = number | bigint;
type Held = NonNullable<NonNullable<MapHandle["overview"]>["links"]>;
/** How many links, and what they come to. */
type Both = Held["all"];
interface Row {
  /** Where it goes: two of one name can say the same. */
  readonly to: string;
  readonly name: string;
  readonly small: string;
  readonly amount: string;
  /** Its part of the longest bar; null for none. */
  readonly bar: number | null;
  readonly go: () => void;
  readonly remove?: { readonly text: string; readonly click: () => void };
}
export interface Section {
  readonly title: string;
  /** A line as it is drawn, so wide and with so much ink, and what it says. */
  readonly wires?: readonly { readonly px: number; readonly ink: number; readonly text: string }[];
  readonly unit: string;
  readonly stats?: readonly { readonly name: string; readonly amount: string; readonly small?: string; readonly part?: number }[];
  /** What a colour stands for: its hue, a token of the design, or null for what is hollow. */
  readonly keys?: readonly { readonly hue: string | null; readonly name: string; readonly amount: string; readonly small: string }[];
  readonly rows?: readonly Row[];
  readonly shown?: string;
  /** How many rows a click adds. */
  readonly more?: number;
}
export interface View {
  readonly kind: string;
  readonly title: string;
  readonly said: string;
  readonly acts?: readonly { readonly text: string; readonly click: () => void }[];
  readonly sections: readonly Section[];
}

/** What a part of some links is said by, and a list of them ordered by: the main measure, or how many they are. */
interface Scale {
  readonly of: (some: Both) => Amount;
  readonly written: (some: Both) => string;
  readonly unit: string;
  readonly column: string | null;
  /** Whether these are one link or one event, and not an amount of 1. */
  readonly isOne: (some: Both) => boolean;
}
function scaleOf({ measure, isShared }: Pick<Selected, "measure" | "isShared">): Scale {
  const column = isShared ? columnOf(measure) : null;
  return column === null
    ? { of: ({ links }) => links, written: ({ links }) => written(links), unit: PANEL.links, column, isOne: ({ links }) => links === 1n }
    : {
      of: ({ amount }) => amount, written: ({ amount }) => writtenAmount(amount, measure.scale), unit: unitOf(measure), column,
      isOne: ({ amount }) => measure.kind !== "sum" && amount === 1n,
    };
}
/** What the panel holds beside the state of the map. */
export interface Asked {
  /** How many rows beyond the first ones, of the list with this title. */
  readonly more: (title: string) => number;
  /** What was selected when the reader began to select the groups around it, one after the other. */
  readonly origin: Entity | null;
  readonly widen: (to: Entity, from: Entity) => void;
}
/** The part of a bar that an amount fills beside the longest one. */
const barOf = (amount: number, longest: number): number => (longest > 0 ? amount / longest : 0);
/** The part that some of all have; of a sum that is rounded nothing may be left where something is. */
const partOf = (some: Amount, all: Amount, isAll: boolean): string =>
  percent(some, isAll ? 0 : Math.max(Number(all) - Number(some), Number.MIN_VALUE));
/** What a list says in the place of a name that is not known yet. */
const rowName = (called: Called | undefined): string => (called === undefined ? "…" : nameOf(called));

/** What the selection is joined to most: null when that is nothing, and undefined while it is not known, or where what no list says could be more. */
function mostOf(map: MapHandle, selected: Selected): MostSaid | null | undefined {
  const { ends, unlisted, total, degree } = selected;
  const { of, column } = scaleOf(selected);
  const isWhole = unlisted.links === 0n;
  const [first] = ends;
  if (first === undefined || total === null) return isWhole && degree === null ? null : undefined;
  const called = map.called(first.name);
  // One link that is not listed leads to one node; several may be of one node, or of many.
  const isTie = unlisted.links === 1n && of(unlisted) === of(first);
  if (called === undefined || (!isWhole && !isTie && of(unlisted) >= of(first))) return undefined;
  return {
    called, others: ends.filter((far) => of(far) === of(first)).length - (isTie ? 0 : 1), column,
    part: partOf(of(first), of(total), ends.length === 1 && isWhole),
  };
}

/** What a sentence says of a group or of the whole map, and then how strong its split is; `id` is null where nothing is split. */
function withSplit(map: MapHandle, id: number | null, said: string): string {
  const split = id === null ? undefined : map.split(id);
  return [said, split === undefined ? "" : ofSplit(split, id === 0)].filter((part) => part !== "").join(" ");
}

type Thing = NonNullable<ReturnType<MapHandle["thing"]>>;

/** The nearest group around a thing that has more nodes: of a chain of groups of one size only the last one is another choice. */
function widerThan(map: MapHandle, { name, from, to, path }: Thing): Entity | undefined {
  for (const id of path.toReversed()) {
    if (id === name.id && name.kind === "region") continue;
    const around = map.thing({ kind: "region", id });
    // While one is not known, the next one may not be the nearest.
    if (around === undefined || around.to - around.from > to - from) return around?.name;
  }
  return undefined;
}

/** What one can do with a thing, by its place among the groups. */
function actsOf(map: MapHandle, thing: Thing, { origin, widen }: Asked): NonNullable<View["acts"]> {
  const { name, of } = thing;
  const wider = widerThan(map, thing);
  return [
    ...(wider === undefined ? [] : [{ text: PANEL.widen, click: () => widen(wider, origin ?? name) }]),
    { text: PANEL.around, click: () => void whenRead(map, "step", map.next(name, "out"), (around) => map.set({ goal: around === null ? map.home : viewOf(map, [around.at]) }, "step")) },
    ...(of === 1 ? [] : [{ text: PANEL.beside, click: () => void whenRead(map, "step", map.beside(name), (discs) => map.set({ goal: discs.length === 0 ? map.home : viewOf(map, discs) }, "step")) }]),
  ];
}

/** Where a wider choice began: without words it is read as the first one. */
function widenedFrom(map: MapHandle, { path }: Thing, called: Called, origin: Entity | null): string {
  if (origin === null) return "";
  const [began, from] = [map.thing(origin), map.called(origin)];
  if (began === undefined || from === undefined) return "";
  return PANEL.widened(called, began.path.length - path.length + (origin.kind === "node" ? 1 : 0), from);
}

/** The groups in a group, also those that the map does not draw. */
function insideOf(map: MapHandle, { inside: { first, count } }: Thing, { more }: Asked): Section[] {
  if (count === 0) return [];
  const names = Array.from({ length: Math.min(count, ROWS.groups + more(PANEL.groupsInside)) }, (_, i): Entity => ({ kind: "region", id: first + i }));
  const things = names.map((name) => ({ name, called: map.called(name), thing: map.thing(name) }));
  const largest = things[0]?.called?.nodes ?? 0;
  return [{
    title: PANEL.groupsInside, unit: PANEL.nodes,
    rows: things.map(({ name, called, thing }): Row => ({
      to: `region ${name.id}`, name: rowName(called), small: thing?.isDrawn === false ? PANEL.hidden : "", amount: called === undefined ? "" : written(called.nodes),
      bar: barOf(called?.nodes ?? 0, largest), go: () => {
        const at = map.disc(name);
        if (at !== undefined) goTo(map, name, at);
      },
    })),
    shown: PANEL.insideShown(names.length, count, things.some(({ thing }) => thing?.isDrawn === false)), more: Math.min(count - names.length, MORE),
  }];
}

/** Of a group what stays inside it, beside what leaves it. */
function crossingOf({ inside, total, measure }: Selected): NonNullable<Section["stats"]> {
  if (total === null) return [];
  const amountOf = (amount: Amount): string => writtenAmount(amount, measure.scale);
  const ways = total.ways === null ? [] : [{ name: PANEL.out, amount: amountOf(total.ways[0]) }, { name: PANEL.in, amount: amountOf(total.ways[1]) }];
  if (inside === null) return [{ name: PANEL.all, amount: amountOf(total.amount) }, ...ways];
  const { of } = scaleOf({ measure, isShared: inside.isShared });
  // A part of a sum with amounts below 0 says nothing, nor one of the links beside a sum.
  const hasShare = (inside.isShared || columnOf(measure) === null) && Number(of(inside)) + Number(of(total)) > 0;
  const stat = (name: string, one: Both, other: Both) =>
    ({ name, amount: amountOf(one.amount), ...(hasShare ? { small: percent(of(one), of(other)), part: barOf(Number(of(one)), Number(of(one)) + Number(of(other))) } : {}) });
  return [stat(PANEL.within, inside, total), stat(PANEL.toOutside, total, inside), ...ways];
}

/** A group of a map without links. */
function ofGroupAlone(map: MapHandle, entity: Entity, asked: Asked): View | null {
  const [called, thing] = [map.called(entity), map.thing(entity)];
  if (called === undefined || thing === undefined) return null;
  return {
    kind: PANEL.kind(called), title: titleOf(called),
    said: withSplit(map, entity.id, widenedFrom(map, thing, called, asked.origin) + ofGroup(called, map.source.about.nodes, undefined)),
    acts: actsOf(map, thing, asked), sections: insideOf(map, thing, asked),
  };
}

function ofSelection(map: MapHandle, selected: Selected, asked: Asked): View {
  const { entity, called, ends, unlisted, degree, measure } = selected;
  const scale = scaleOf(selected);
  const { nodes: all, arrays } = map.source.about;
  const thing = map.thing(entity);
  // They are in this order.
  const strongest = ends[0]?.part ?? 0;
  const listed = ends.slice(0, ROWS.first + asked.more(PANEL.strongest));
  const part = listed.reduce((sum, end) => sum + end.part, 0);
  const isWhole = unlisted.links === 0n;
  const shown = [
    ...(ends.length > 0
      ? [PANEL.shown(listed.length, ends.length, partOf(part, 1, listed.length === ends.length && isWhole), scale.unit)]
      : []),
    ...(isWhole ? [] : [PANEL.unlisted(scale.written(unlisted), scale.isOne(unlisted))]),
  ];
  const isNode = entity.kind === "node" || called?.kind === "node";
  const home = !isNode ? 0 : entity.kind === "node" ? map.homeOf(entity.id) : 0;
  const isMain = Boolean(home) && map.called({ kind: "region", id: home! })?.kind === "group" && map.mains(home!)?.[0]?.id === entity.id;
  const mains = (isNode ? undefined : map.mains(entity.id)) ?? [];
  const highest = Math.max(...mains.map(({ degree }) => Number(degree ?? 0)));
  return {
    kind: called === undefined ? "" : PANEL.kind(called), title: called === undefined ? "…" : titleOf(called),
    said: isNode ? ofNode(home ? map.called({ kind: "region", id: home }) : null, isMain, mostOf(map, selected)) : called === undefined ? "" : withSplit(map, entity.id, (thing === undefined ? "" : widenedFrom(map, thing, called, asked.origin)) + ofGroup(called, all, mostOf(map, selected))),
    acts: thing === undefined ? [] : actsOf(map, thing, asked),
    sections: [
      ...(mains.length === 0 ? [] : [{
        title: PANEL.main, unit: PANEL.neighbours((arrays.get("adjacency.loops")?.count ?? 0) > 0),
        rows: mains.map(({ id, name, degree, at }): Row => ({
          to: `node ${id}`, name: name === null ? rowName(map.called({ kind: "node", id })) : isolated(name), small: "", amount: degree === null ? "" : written(degree), bar: barOf(Number(degree ?? 0), highest), go: () => goTo(map, { kind: "node", id }, at),
        })),
      }]),
      {
        // The heading says links already.
        title: PANEL.own, unit: columnOf(measure) ?? "",
        stats: degree === null ? crossingOf(selected) : [{ name: PANEL.degree, amount: written(degree) }],
      },
      ...(shown.length === 0 ? [] : [{
        // The number is the one that the order and the bar go by.
        title: PANEL.strongest, unit: scale.unit,
        rows: listed.map((far): Row => {
          const { name, at, part } = far;
          const called = map.called(name);
          // A node and the group of it have one name.
          return {
            to: `${name.kind} ${name.id}`, name: rowName(called), small: called?.kind === "node" || (isNode && called?.kind === "group") ? PANEL.tag(called.kind === "node") : "",
            amount: scale.written(far), bar: barOf(part, strongest), go: () => goTo(map, name, at),
          };
        }),
        shown: shown.join(". "),
        more: Math.min(ends.length - listed.length, MORE),
      }]),
      ...(thing === undefined ? [] : insideOf(map, thing, asked)),
    ],
  };
}

/** Several, as one set of nodes. */
function ofSeveral(map: MapHandle): View | null {
  const { state: { selection }, together } = map;
  const clauses = calledAll(map);
  if (clauses === undefined) return null;
  const stats = together === undefined ? [] : [
    { name: capital(PANEL.nodes), amount: written(together.nodes) },
    ...together.measures.flatMap(({ measure, inside, outside }) => {
      const [unit, written] = [unitOf(measure), (amount: Amount | null): string => (amount === null ? PANEL.unknown : writtenAmount(amount, measure.scale))];
      const ways = outside === null || outside.length === 1 ? [PANEL.outsideUnit] : [PANEL.outUnit, PANEL.inUnit];
      return [{ name: PANEL.insideUnit(unit), amount: written(inside) }, ...ways.map((name, way) => ({ name: name(unit), amount: written(outside && outside[way]!) }))];
    }),
  ];
  const isKnown = together?.measures.every(({ inside, outside }) => inside !== null && outside !== null) ?? true;
  const things = selection.flatMap(({ value }) => map.thing(value) ?? []);
  const isIdle = things.length < selection.length ? [] : idle(selection.map(({ join }) => join), things.map(({ from, to }) => [from, to]));
  const notes = [...(together?.nodes === 0 ? [PANEL.noMatch] : []), ...(isKnown ? [] : [PANEL.whyUnknown]), ...(selection.length > MOST_CLAUSES ? [PANEL.tooMany(MOST_CLAUSES)] : []), PANEL.oneAlone];
  return {
    kind: PANEL.severalKind, title: capital(severalOf(clauses)), said: sentenceOf(clauses),
    sections: [
      {
        title: PANEL.clauses, unit: PANEL.nodes,
        rows: clauses.map(({ called, join }, i): Row => {
          const clause = selection[i]!;
          return {
            to: `${join} ${clause.value.kind} ${clause.value.id}`, name: titleOf(called), small: [JOINED[join], isIdle[i] ? PANEL.idle(join) : ""].filter((part) => part !== "").join(" · "), amount: written(called.nodes), bar: null,
            // It goes there and leaves the selection as it is.
            go: () => {
              const at = map.disc(clause.value);
              if (at !== undefined) map.set({ goal: placeOf(map, clause.value, at) }, "step");
            },
            remove: { text: PANEL.remove(called), click: () => map.set({ selection: without(selection, i) }, "step") },
          };
        }),
      },
      { title: PANEL.together, unit: "", stats, shown: notes.join(" ") },
    ],
  };
}

/** How wide a line is, and with how much ink, beside what it stands for. */
function ofWires({ widths: { ends: [thin, wide], measure } }: Held): Section[] {
  if (Number(wide.amount) === 0) return [];
  const amountOf = (amount: Amount): string => writtenAmount(amount, measure.scale);
  const middle = (thin.px + wide.px) / 2;
  return [{
    title: PANEL.read, unit: unitOf(measure),
    wires: [
      ...(thin.px === wide.px ? [] : [{ ...thin, ink: 1, text: PANEL.thin(amountOf(thin.amount)) }]), { ...wide, ink: 1, text: PANEL.wide(amountOf(wide.amount)) },
      { px: middle, ink: 0.25, text: PANEL.pale }, { px: middle, ink: 0.9, text: PANEL.strong },
    ].map(({ px, ink, text }) => ({ px, ink, text })),
  }];
}

function ofAll(map: MapHandle, { more }: Asked): View | null {
  const { overview, source: { about: { nodes } } } = map;
  if (overview === undefined) return null;
  if (overview === null) return { kind: PANEL.overview, title: NODES(nodes), said: NO_NODES, sections: [] };
  const { groups, small, links } = overview;
  const all = groups.length + small;
  const listed = groups.slice(0, ROWS.groups + more(PANEL.largest));
  /** Whether a group in the list is called as its main node. */
  const isNamed = listed.some(({ name }) => {
    const called = map.called(name);
    return called?.kind === "group" && called.name !== null && !called.isGiven;
  });
  const largest: Section = {
    title: PANEL.largest, unit: PANEL.nodes,
    rows: listed.map(({ name, at, nodes }): Row => ({
      to: `region ${name.id}`, name: rowName(map.called(name)), small: "", amount: written(nodes), bar: barOf(nodes, groups[0]!.nodes), go: () => goTo(map, name, at),
    })),
    shown: `${isNamed ? `${PANEL.named} ` : ""}${PANEL.listed(listed.length, groups.length, small)}`, more: Math.min(groups.length - listed.length, MORE),
  };
  const held = links && ofLinks(map, links, small > 0);
  return {
    kind: PANEL.overview, title: PANEL.groups(all),
    said: withSplit(map, all > 1 && links?.all.links !== 0n ? 0 : null, ofWhole({
      nodes, groups: all, small, isOne: groups[0]?.nodes === nodes,
      links: links && links.all.links, inside: held?.inside ?? "", column: held?.column ?? null,
    })),
    sections: [...(groups.length === 0 ? [] : [largest]), ...(held?.sections ?? []), ...(links === null ? [] : ofWires(links))],
  };
}

/** Where the links of the map are, and the part of them that is inside the groups. */
function ofLinks(map: MapHandle, held: Held, hasSmall: boolean): { inside: string; column: string | null; sections: Section[] } {
  const { all, inside, small, ungrouped, between, pairs, strongest, measure } = held;
  const { of, written, unit, column } = scaleOf(held);
  const isAll = !hasSmall && ungrouped === null;
  const parts = [
    { name: PANEL.inside(!hasSmall), some: inside }, ...(small === null ? [] : [{ name: PANEL.small, some: small }]),
    ...(ungrouped === null ? [] : [{ name: PANEL.ungrouped, some: ungrouped }]), { name: PANEL.between(isAll), some: between },
  ];
  /** The part of all that one has, by what the others have: however small that is, it is there. */
  const shareOf = (one: Both): string => percent(of(one), parts.reduce((sum, { some }) => sum + (some === one ? 0 : Number(of(some))), 0));
  const most = Number(strongest[0] === undefined ? 0 : of(strongest[0]));
  return {
    inside: shareOf(inside), column,
    sections: [
      ...(all.links === 0n ? [] : [{
        title: PANEL.holding, unit,
        stats: parts.map(({ name, some }) => ({ name, amount: written(some), small: shareOf(some), part: barOf(Number(of(some)), Number(of(all))) })),
        ...(measure.kind === "events" ? { shown: PANEL.events } : {}),
      }]),
      ...(pairs === null || strongest.length === 0 ? [] : [{
        title: PANEL.pairs(column), unit: column ?? "",
        rows: strongest.map((pair): Row => {
          const { ends: [a, b] } = pair;
          return {
            to: `${a.name.id} ${b.name.id}`, name: PANEL.both(map.called(a.name), map.called(b.name)), small: "", amount: written(pair), bar: barOf(Number(of(pair)), most),
            go: () => map.set({ selection: only(a.name), goal: viewOf(map, [a.at, b.at]) }, "step"),
          };
        }),
        shown: PANEL.joined(strongest.length, pairs),
      }]),
    ],
  };
}

/** What the panel says now; null while it is not known. */
export function contentOf(map: MapHandle, asked: Asked): View | null {
  const [view, key] = [viewOfState(map, asked), keySection(map)];
  const { colour, selection } = map.state;
  // The counts of a layer are what one asked for, and what the groups have is said to who looks for it.
  if (view === null || (colour === 1 && selection.length > 0)) return view;
  return { ...view, sections: typeof colour === "string" ? [key, ...view.sections] : [...view.sections, key] };
}

function viewOfState(map: MapHandle, asked: Asked): View | null {
  const { state: { selection }, shown: { selected }, source: { about: { arrays } } } = map;
  if (selection.length > 1) return ofSeveral(map);
  const one = oneOf(selection);
  if (one === null) return ofAll(map, asked);
  return arrays.has("adjacency.targets") ? selected && ofSelection(map, selected, asked) : ofGroupAlone(map, one, asked);
}
