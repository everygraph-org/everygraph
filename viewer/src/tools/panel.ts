// SPDX-License-Identifier: Apache-2.0 OR MIT
// The panel beside the map: what one looks at, in a sentence and then in numbers. With nothing
// selected that is the whole map.

import type { MapHandle, Selected, Tool } from "../core/map.ts";
import type { Entity } from "../view/view.ts";
import { columnOf, isolated, NODES, nameOf, NO_NODES, ofGroup, ofNode, ofSplit, ofWhole, PANEL, percent, titleOf, unitOf, written, writtenAmount, type Called, type MostSaid } from "../words.ts";
import { button, goTo, make, viewOf } from "./parts.ts";

/** How many rows a list has at first, how many of the largest groups, and how many more each time. */
const ROWS = { first: 10, groups: 6, more: 20 } as const;
/** After the first click of a double one, the map stays where it is until the second one. */
const DOUBLE_MS = 400;
/** In no more than this the panel lies over the map (viewer.css), and opens when it is asked for alone. */
const OVER_PX = 720;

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
  /** Its part of the longest bar. */
  readonly bar: number;
  readonly go: () => void;
}
interface Section {
  readonly title: string;
  readonly unit: string;
  readonly stats?: readonly { readonly name: string; readonly amount: string; readonly small?: string; readonly part?: number }[];
  readonly rows?: readonly Row[];
  readonly shown?: string;
  readonly more?: number;
}
interface View {
  readonly kind: string;
  readonly title: string;
  readonly said: string;
  readonly sections: readonly Section[];
}

/** What the keyboard can be brought to, and is no stop of the Tab key. */
const heading = (tag: "h2" | "p", className: string, text: string): HTMLElement => Object.assign(make(tag, className, text), { tabIndex: -1 });

const barOf = (part: number): HTMLElement => {
  const [bar, filled] = [make("span", "bar"), make("i", "")];
  filled.style.width = `${(100 * Math.min(Math.max(part, 0), 1)).toFixed(1)}%`;
  bar.append(filled);
  return bar;
};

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
  if (called === undefined || (!isWhole && of(unlisted) > of(first))) return undefined;
  return {
    called, others: ends.filter((far) => of(far) === of(first)).length - 1, column,
    part: partOf(of(first), of(total), ends.length === 1 && isWhole),
  };
}

/** What a sentence says of a group or of the whole map, and then how strong its split is; `id` is null where nothing is split. */
function withSplit(map: MapHandle, id: number | null, said: string): string {
  const split = id === null ? undefined : map.split(id);
  return [said, split === undefined ? "" : ofSplit(split, id === 0)].filter((part) => part !== "").join(" ");
}

/** A group of a map without links. */
function ofGroupAlone(map: MapHandle, entity: Entity): View | null {
  const called = map.called(entity);
  return called === undefined ? null : { kind: PANEL.kind(called), title: titleOf(called), said: withSplit(map, entity.id, ofGroup(called, map.source.about.nodes, undefined)), sections: [] };
}

function ofSelection(map: MapHandle, selected: Selected, more: number): View {
  const { entity, called, ends, total, unlisted, degree, measure } = selected;
  const scale = scaleOf(selected);
  const { nodes: all, arrays } = map.source.about;
  const amountOf = (amount: Amount): string => writtenAmount(amount, measure.scale);
  // They are in this order.
  const strongest = ends[0]?.part ?? 0;
  const listed = ends.slice(0, ROWS.first + more);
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
  const highest = Math.max(...mains.map(({ degree }) => Number(degree ?? 0)), 1);
  return {
    kind: called === undefined ? "" : PANEL.kind(called), title: called === undefined ? "…" : titleOf(called),
    said: isNode ? ofNode(home ? map.called({ kind: "region", id: home }) : null, isMain, mostOf(map, selected)) : called === undefined ? "" : withSplit(map, entity.id, ofGroup(called, all, mostOf(map, selected))),
    sections: [
      ...(mains.length === 0 ? [] : [{
        title: PANEL.main, unit: PANEL.neighbours((arrays.get("adjacency.loops")?.count ?? 0) > 0),
        rows: mains.map(({ id, name, degree, at }): Row => ({
          to: `node ${id}`, name: name === null ? rowName(map.called({ kind: "node", id })) : isolated(name), small: "", amount: degree === null ? "" : written(degree), bar: Number(degree ?? 0) / highest, go: () => goTo(map, { kind: "node", id }, at),
        })),
      }]),
      {
        // The heading says links already.
        title: isNode ? PANEL.own : PANEL.outside, unit: columnOf(measure) ?? "",
        stats: total === null ? (degree === null ? [] : [{ name: PANEL.degree, amount: written(degree) }]) : [
          { name: PANEL.all, amount: amountOf(total.amount) },
          ...(total.ways === null ? [] : [{ name: PANEL.out, amount: amountOf(total.ways[0]) }, { name: PANEL.in, amount: amountOf(total.ways[1]) }]),
        ],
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
            amount: scale.written(far), bar: part / strongest, go: () => goTo(map, name, at),
          };
        }),
        shown: shown.join(". "),
        more: Math.min(ends.length - listed.length, ROWS.more),
      }]),
    ],
  };
}

function ofAll(map: MapHandle, more: number): View | null {
  const { overview, source: { about: { nodes } } } = map;
  if (overview === undefined) return null;
  if (overview === null) return { kind: PANEL.overview, title: NODES(nodes), said: NO_NODES, sections: [] };
  const { groups, small, links } = overview;
  const all = groups.length + small;
  const listed = groups.slice(0, ROWS.groups + more);
  /** Whether a group in the list is called as its main node. */
  const isNamed = listed.some(({ name }) => {
    const called = map.called(name);
    return called?.kind === "group" && called.name !== null && !called.isGiven;
  });
  const largest: Section = {
    title: PANEL.largest, unit: PANEL.nodes,
    rows: listed.map(({ name, at, nodes }): Row => ({
      to: `region ${name.id}`, name: rowName(map.called(name)), small: "", amount: written(nodes), bar: nodes / groups[0]!.nodes, go: () => goTo(map, name, at),
    })),
    shown: `${isNamed ? `${PANEL.named} ` : ""}${PANEL.listed(listed.length, groups.length, small)}`, more: Math.min(groups.length - listed.length, ROWS.more),
  };
  const held = links && ofLinks(map, links, small > 0);
  return {
    kind: PANEL.overview, title: PANEL.groups(all),
    said: withSplit(map, all > 1 && links?.all.links !== 0n ? 0 : null, ofWhole({
      nodes, groups: all, small, isOne: groups[0]?.nodes === nodes,
      links: links && links.all.links, inside: held?.inside ?? "", column: held?.column ?? null,
    })),
    sections: [...(groups.length === 0 ? [] : [largest]), ...(held?.sections ?? [])],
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
        stats: parts.map(({ name, some }) => ({ name, amount: written(some), small: shareOf(some), part: Number(of(some)) / Number(of(all)) })),
        ...(measure.kind === "events" ? { shown: PANEL.events } : {}),
      }]),
      ...(pairs === null || strongest.length === 0 ? [] : [{
        title: PANEL.pairs(column), unit: column ?? "",
        rows: strongest.map((pair): Row => {
          const { ends: [a, b] } = pair;
          return {
            to: `${a.name.id} ${b.name.id}`, name: PANEL.both(map.called(a.name), map.called(b.name)), small: "", amount: written(pair), bar: Number(of(pair)) / most,
            go: () => map.set({ selection: a.name, goal: viewOf(map, [a.at, b.at]) }, "step"),
          };
        }),
        shown: PANEL.joined(strongest.length, pairs),
      }]),
    ],
  };
}

export const panel: Tool = (map, place) => {
  place.className = "beside";
  let [isOpen, more, last]: [boolean, number, string] = [false, 0, ""];
  /** Who closed it finds it closed until they open it again. */
  let isClosedByHand = false;
  let selected: Entity | null = null;
  let opening = 0;
  /** What the content is of. */
  let shownOf: Entity | null = null;
  const hasLinks = map.source.about.arrays.has("adjacency.targets");
  /** Ends the wait for the width that the map gets when the panel comes or goes. */
  let widened = (): void => {};

  const toggle = button("toggle", PANEL.title, () => {
    isClosedByHand = isOpen;
    open(!isOpen);
  });
  const panel = make("aside", "panel");
  panel.setAttribute("aria-label", PANEL.about);
  place.append(toggle, panel);

  /** The width that the map has beside the panel as it is now; the map itself learns it later. */
  const width = (): number => {
    const all = place.parentElement!.clientWidth;
    return isOpen && all > OVER_PX ? all - panel.offsetWidth : all;
  };
  /** What was in view, or will be at the end of a flight, stays so: a narrower map is seen from further away. */
  function open(isNow: boolean): void {
    if (isNow === isOpen) return;
    isOpen = isNow;
    show();
    widened();
    const before = map.size.width;
    if (width() === before) return;
    widened = map.on(() => {
      const [{ camera }, { home, size }] = [map.state, map];
      if (size.width === before) return;
      widened();
      // The whole map stays whole by itself.
      const isHome = camera.x === home.x && camera.y === home.y && camera.zoom === home.zoom;
      if (!isHome) map.set({ camera: { ...camera, zoom: camera.zoom + Math.log2(size.width / before) } }, "move");
    });
  }

  function show(): void {
    toggle.setAttribute("aria-expanded", String(isOpen));
    panel.hidden = !isOpen;
    if (!isOpen) return;
    const { selection } = map.state;
    const { selected: all } = map.shown;
    const view = selection === null ? ofAll(map, more) : hasLinks ? all && ofSelection(map, all, more) : ofGroupAlone(map, selection);
    // Of a selection whose links are on their way, the ones of before are not said.
    const text = JSON.stringify([selection, view]);
    if (text === last) return;
    last = text;
    const buttons = (): HTMLButtonElement[] => [...panel.querySelectorAll("button")];
    const { activeElement } = panel.getRootNode() as ShadowRoot;
    const isHeld = panel.contains(activeElement);
    const at = shownOf === selection ? buttons().indexOf(activeElement as HTMLButtonElement) : -1;
    shownOf = selection;
    panel.replaceChildren(...(view === null ? [heading("p", "wait", PANEL.loading)] : draw(view, selection !== null)));
    // The keyboard stays where it was in the list; of another thing it is at the heading, not on a button that it did not choose.
    if (isHeld) (buttons()[at] ?? panel.querySelector<HTMLElement>("h2, .wait"))!.focus({ preventScroll: true });
  }

  function draw({ kind, title, said, sections }: View, isSelection: boolean): Node[] {
    const head = make("header", "", "", make("p", "kind", kind), heading("h2", "", title), make("p", "said", said));
    if (isSelection) {
      const clear = button("clear", "", () => map.set({ selection: null }, "step"));
      clear.setAttribute("aria-label", PANEL.clear);
      head.append(clear);
    }
    return [head, ...sections.map(({ title, unit, stats = [], rows = [], shown, more: next = 0 }) => {
      const section = make("section", "", "", make("h3", "", title, make("span", "", unit)));
      for (const { name, amount, small, part } of stats) {
        const stat = make("div", "stat", "", make("span", "", name), make("span", "amount", amount));
        if (small !== undefined && part !== undefined) stat.append(barOf(part), make("small", "", small));
        section.append(stat);
      }
      if (rows.length > 0) {
        section.append(make("ol", "", "", ...rows.map(({ name, small, amount, bar, go }) => {
          const row = button("row", "", go);
          row.append(make("span", "name", name, make("small", "", small)), make("span", "amount", amount), barOf(bar));
          row.title = small === "" ? name : `${name} · ${small}`;
          return make("li", "", "", row);
        })));
      }
      if (shown !== undefined) section.append(make("p", "shown", shown));
      if (next > 0) {
        section.append(button("more", PANEL.more(next), () => {
          more += ROWS.more;
          show();
        }));
      }
      return section;
    })];
  }

  open(place.parentElement!.clientWidth > OVER_PX);
  show();
  const end = map.on(() => {
    const { selection } = map.state;
    if (selection !== selected) {
      more = 0;
      panel.scrollTop = 0;
      // What is selected is said beside the map.
      clearTimeout(opening);
      if (selection !== null && selected === null && !isClosedByHand && map.size.width > OVER_PX) opening = window.setTimeout(() => open(true), DOUBLE_MS);
      selected = selection;
    }
    show();
  });
  return () => {
    clearTimeout(opening);
    end();
  };
};
