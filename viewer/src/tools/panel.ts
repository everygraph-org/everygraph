// SPDX-License-Identifier: Apache-2.0 OR MIT
// The panel beside the map: what one looks at, in a sentence and then in numbers. With nothing
// selected that is the whole map.

import type { MapHandle, Selected, Tool } from "../core/map.ts";
import type { Entity } from "../view/view.ts";
import { NODES, nameOf, ofGroup, ofNode, ofWhole, PANEL, percent, titleOf, unitOf, written, writtenAmount, type Called, type MostSaid } from "../words.ts";
import { button, goTo, make, viewOf } from "./parts.ts";

/** How many rows a list has at first, how many of the largest groups, and how many more each time. */
const ROWS = { first: 10, groups: 6, more: 20 } as const;
/** After the first click of a double one, the map stays where it is until the second one. */
const DOUBLE_MS = 400;
/** In no more than this the panel lies over the map (viewer.css), and opens when it is asked for alone. */
const OVER_PX = 720;

type Amount = number | bigint;
interface Row {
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

const barOf = (part: number): HTMLElement => {
  const [bar, filled] = [make("span", "bar"), make("i", "")];
  filled.style.width = `${(100 * Math.min(Math.max(part, 0), 1)).toFixed(1)}%`;
  bar.append(filled);
  return bar;
};

const columnOf = ({ measure: { kind, column = "" }, isSigned }: Pick<Selected, "measure" | "isSigned">): string | null => (kind === "sum" && !isSigned ? column : null);
/** What a list says in the place of a name that is not known yet. */
const rowName = (called: Called | undefined): string => (called === undefined ? "…" : nameOf(called));

/** What the selection is joined to most: null when that is nothing, and undefined while it is not known, or where what no list says could be more. */
function mostOf(map: MapHandle, selected: Selected): MostSaid | null | undefined {
  const { ends, unlisted } = selected;
  const isWhole = Number(unlisted) === 0;
  const [first] = ends;
  if (first === undefined) return isWhole && selected.degree === null ? null : undefined;
  const called = map.called(first.name);
  const missing = isWhole ? 0 : Math.max(1 - ends.reduce((sum, { part }) => sum + part, 0), 0);
  if (called === undefined || missing > first.part) return undefined;
  return {
    called, others: ends.filter(({ part }) => part === first.part).length - 1, column: columnOf(selected),
    part: percent(first.part, ends.length === 1 && isWhole ? 0 : Math.max(1 - first.part, Number.MIN_VALUE)),
  };
}

function ofSelection(map: MapHandle, selected: Selected, more: number): View {
  const { entity, called, ends, total, unlisted, degree, measure, isSigned } = selected;
  const { nodes: all, arrays } = map.source.about;
  const amountOf = (amount: Amount): string => writtenAmount(amount, measure.scale);
  const unit = unitOf(measure);
  // They are in this order.
  const strongest = ends[0]?.part ?? 0;
  const listed = ends.slice(0, ROWS.first + more);
  const part = listed.reduce((sum, end) => sum + end.part, 0);
  const isWhole = Number(unlisted) === 0;
  const shown = [
    ...(ends.length > 0
      ? [PANEL.shown(listed.length, ends.length, percent(part, listed.length === ends.length && isWhole ? 0 : Math.max(1 - part, Number.MIN_VALUE)), isSigned ? "links" : unit)]
      : []),
    ...(isWhole ? [] : [PANEL.unlisted(amountOf(unlisted))]),
  ];
  const isNode = entity.kind === "node" || called?.kind === "node";
  const home = !isNode ? 0 : entity.kind === "node" ? map.homeOf(entity.id) : 0;
  const isMain = Boolean(home) && map.called({ kind: "region", id: home! })?.kind === "group" && map.mains(home!)?.[0]?.id === entity.id;
  const mains = (isNode ? undefined : map.mains(entity.id)) ?? [];
  const highest = Math.max(...mains.map(({ degree }) => Number(degree ?? 0)), 1);
  return {
    kind: called === undefined ? "" : PANEL.kind(called), title: called === undefined ? "…" : titleOf(called),
    said: isNode ? ofNode(home ? map.called({ kind: "region", id: home }) : null, isMain, mostOf(map, selected)) : called === undefined ? "" : ofGroup(called, all, mostOf(map, selected)),
    sections: [
      ...(mains.length === 0 ? [] : [{
        title: PANEL.main, unit: PANEL.neighbours((arrays.get("adjacency.loops")?.count ?? 0) > 0),
        rows: mains.map(({ id, name, degree, at }): Row => ({
          name: name ?? rowName(map.called({ kind: "node", id })), small: "", amount: degree === null ? "" : written(degree), bar: Number(degree ?? 0) / highest, go: () => goTo(map, { kind: "node", id }, at),
        })),
      }]),
      {
        // The heading says links already.
        title: isNode ? PANEL.own : PANEL.outside, unit: measure.kind === "sum" ? unit : "",
        stats: total === null ? (degree === null ? [] : [{ name: PANEL.degree, amount: written(degree) }]) : [
          { name: PANEL.all, amount: amountOf(total.amount) },
          ...(total.ways === null ? [] : [{ name: PANEL.out, amount: amountOf(total.ways[0]) }, { name: PANEL.in, amount: amountOf(total.ways[1]) }]),
        ],
      },
      ...(shown.length === 0 ? [] : [{
        // The number is the one that the order and the bar go by.
        title: PANEL.strongest, unit: isSigned ? "links" : unit,
        rows: listed.map(({ name, at, amount, counted, part }): Row => {
          const called = map.called(name);
          // A node and the group of it have one name.
          return {
            name: rowName(called), small: called?.kind === "node" || (isNode && called?.kind === "group") ? PANEL.tag(called.kind === "node") : "",
            amount: isSigned ? writtenAmount(counted) : amountOf(amount), bar: part / strongest, go: () => goTo(map, name, at),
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
  if (overview === null) {
    return { kind: PANEL.overview, title: NODES(nodes), said: ofWhole({ nodes, groups: 0, small: 0, isOne: false, links: null, column: null }), sections: [] };
  }
  const { groups, inside, small, ungrouped, between, pairs, strongest, measure, isSigned } = overview;
  const amountOf = (amount: Amount): string => writtenAmount(amount, measure.scale);
  const parts = [
    { name: PANEL.inside(small === null), ...inside },
    ...(small === null ? [] : [{ name: PANEL.small, ...small }]), ...(ungrouped === null ? [] : [{ name: PANEL.ungrouped, ...ungrouped }]),
    { name: PANEL.between(small === null && ungrouped === null), ...between },
  ];
  const whole = parts.reduce((sum, { counted }) => sum + Number(counted), 0);
  /** What the parts beside this one have, however small it is beside it. */
  const restOf = (one: object): number => parts.reduce((sum, part) => sum + (part === one ? 0 : Number(part.counted)), 0);
  const all = groups.length + (small?.groups ?? 0);
  const listed = groups.slice(0, ROWS.groups + more);
  const most = Number(strongest[0]?.amount ?? 0);
  const isSum = measure.kind === "sum" && !isSigned;
  /** Whether a group in the list is called as its main node. */
  const isNamed = listed.some(({ name }) => {
    const called = map.called(name);
    return called?.kind === "group" && called.name !== null && !called.isGiven;
  });
  return {
    kind: PANEL.overview, title: PANEL.groups(all),
    said: ofWhole({
      nodes, groups: all, small: small?.groups ?? 0, isOne: groups[0]?.nodes === nodes, column: columnOf({ measure, isSigned }),
      links: { inside: inside.counted, rest: restOf(parts[0]!) },
    }),
    sections: [
      ...(groups.length === 0 ? [] : [{
        title: PANEL.largest, unit: PANEL.nodes,
        rows: listed.map(({ name, at, nodes }): Row => ({
          name: rowName(map.called(name)), small: "", amount: written(nodes), bar: nodes / groups[0]!.nodes, go: () => goTo(map, name, at),
        })),
        shown: `${isNamed ? `${PANEL.named} ` : ""}${PANEL.listed(listed.length, groups.length, small?.groups ?? 0)}`, more: Math.min(groups.length - listed.length, ROWS.more),
      }]),
      ...(whole === 0 ? [] : [{
        title: PANEL.holding, unit: unitOf(measure),
        stats: parts.map((part) => ({
          name: part.name, amount: amountOf(part.amount), small: percent(part.counted, restOf(part)), part: Number(part.counted) / whole,
        })),
      }]),
      ...(pairs === null || strongest.length === 0 ? [] : [{
        title: PANEL.pairs(isSum), unit: isSum ? unitOf(measure) : "",
        rows: strongest.map(({ ends: [a, b], amount }): Row => ({
          name: PANEL.both(map.called(a.name), map.called(b.name)), small: "", amount: isSum ? amountOf(amount) : writtenAmount(amount),
          bar: most > 0 ? Number(amount) / most : 0,
          go: () => map.set({ selection: a.name, goal: viewOf(map, [a.at, b.at]) }, "step"),
        })),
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
    // Of a map without links nothing is known of the one that is selected.
    const isOfAll = selection === null || map.overview === null;
    const view = isOfAll ? ofAll(map, more) : all && ofSelection(map, all, more);
    // Of a selection whose links are on their way, the ones of before are not said.
    const text = JSON.stringify([selection, view]);
    if (text === last) return;
    last = text;
    const buttons = (): HTMLButtonElement[] => [...panel.querySelectorAll("button")];
    const at = buttons().indexOf((panel.getRootNode() as ShadowRoot).activeElement as HTMLButtonElement);
    panel.replaceChildren(...(view === null ? [make("p", "wait", PANEL.loading)] : draw(view, !isOfAll)));
    // The keyboard stays where it was in the list.
    if (at >= 0) buttons()[at]?.focus({ preventScroll: true });
  }

  function draw({ kind, title, said, sections }: View, isSelection: boolean): Node[] {
    const head = make("header", "", "", make("p", "kind", kind), make("h2", "", title), make("p", "said", said));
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
