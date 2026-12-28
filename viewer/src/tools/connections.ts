// SPDX-License-Identifier: Apache-2.0 OR MIT
// The panel beside the map: which links are drawn, what the selection is joined to, and with
// nothing selected how the regions hold together.

import type { MapHandle, Selected, Tool } from "../core/map.ts";
import { fit, LINK_CHOICES, type Disc, type Entity } from "../view/view.ts";
import { nameless, PANEL, percent, unitOf, written, writtenAmount } from "../words.ts";

/** How many rows a list has at first, and how many more each time. */
const ROWS = { first: 10, more: 20 } as const;
/** After the first click of a double one, the map stays where it is until the second one. */
const DOUBLE_MS = 400;
/** In no more than this the panel lies over the map (viewer.css), and opens when it is asked for alone. */
const OVER_PX = 720;
/** Pixels around a region that one flies to. */
const MARGIN = 48;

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
  readonly path: string;
  readonly sections: readonly Section[];
}

function make<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text = "", ...inside: Node[]): HTMLElementTagNameMap[K] {
  const element = document.createElement(tag);
  element.className = className;
  element.append(text, ...inside);
  return element;
}
function button(className: string, text: string, click: () => void): HTMLButtonElement {
  const element = make("button", className, text);
  element.type = "button";
  element.addEventListener("click", click);
  return element;
}

const barOf = (part: number): HTMLElement => {
  const [bar, filled] = [make("span", "bar"), make("i", "")];
  filled.style.width = `${(100 * Math.min(Math.max(part, 0), 1)).toFixed(1)}%`;
  bar.append(filled);
  return bar;
};

/** Selects a region or a node, and flies there. */
function goTo(map: MapHandle, entity: Entity, at: Disc): void {
  const { goal } = map.state;
  const near = fit([at], map.size, Math.min(MARGIN, map.size.width / 8, map.size.height / 8));
  map.set({ selection: entity, goal: entity.kind === "region" && at.r > 0 ? near : { ...goal, x: at.x, y: at.y } }, "step");
}

const nameOf = (map: MapHandle, entity: Entity): string => {
  const is = map.called(entity);
  return is === undefined ? "…" : is.name ?? (is.key || nameless(entity));
};

function ofSelection(map: MapHandle, { entity, called, ends, total, unlisted, degree, measure, isSigned }: Selected, most: number): View {
  const amountOf = (amount: Amount): string => writtenAmount(amount, measure.scale);
  const unit = unitOf(measure);
  // They are in this order.
  const strongest = ends[0]?.part ?? 0;
  const listed = ends.slice(0, most);
  const part = listed.reduce((sum, end) => sum + end.part, 0);
  const isWhole = Number(unlisted) === 0;
  const shown = [
    ...(ends.length > 0
      ? [PANEL.shown(listed.length, ends.length, percent(part, listed.length === ends.length && isWhole ? 0 : Math.max(1 - part, Number.MIN_VALUE)), isSigned ? "links" : unit)]
      : isWhole ? [PANEL.nothing] : []),
    ...(isWhole ? [] : [PANEL.unlisted(amountOf(unlisted))]),
  ];
  const isNode = entity.kind === "node" || called?.nodes === 1;
  return {
    kind: isNode ? PANEL.node : PANEL.region(called?.nodes), title: nameOf(map, entity), path: called?.path ?? "",
    sections: [
      {
        title: PANEL.outside, unit,
        stats: total === null ? (degree === null ? [] : [{ name: PANEL.degree, amount: written(degree) }]) : [
          { name: PANEL.all, amount: amountOf(total.amount) },
          ...(total.ways === null ? [] : [{ name: PANEL.out, amount: amountOf(total.ways[0]) }, { name: PANEL.in, amount: amountOf(total.ways[1]) }]),
        ],
      },
      ...(degree !== null ? [] : [{
        title: PANEL.strongest, unit,
        rows: listed.map(({ name, at, amount, part }) => ({
          name: nameOf(map, name), small: map.called(name)?.path ?? "", amount: amountOf(amount), bar: part / strongest, go: () => goTo(map, name, at),
        })),
        shown: shown.join(". "),
        more: Math.min(ends.length - listed.length, ROWS.more),
      }]),
    ],
  };
}

function ofAll(map: MapHandle): View | null {
  const { overview } = map;
  if (overview === undefined) return null;
  const { regions, nodes, pairs, inside, between, coupled, measure, isSigned } = overview;
  const amountOf = (amount: Amount): string => writtenAmount(amount, measure.scale);
  const partOf = (amount: Amount, rest: Amount): { small: string; part: number } | object => {
    const whole = Number(amount) + Number(rest);
    return isSigned || whole === 0 ? {} : { small: percent(amount, rest), part: Number(amount) / whole };
  };
  const strongest = Math.max(...coupled.map(({ amount }) => Number(amount)), 0);
  return {
    kind: PANEL.overview, title: PANEL.top(regions, nodes), path: map.source.about.metadata.name,
    sections: [
      {
        title: regions > 0 ? PANEL.holding : PANEL.linked, unit: unitOf(measure),
        stats: [
          ...(regions > 0 ? [{ name: PANEL.inside, amount: amountOf(inside), ...partOf(inside, between) }] : []),
          { name: PANEL.between, amount: amountOf(between), ...partOf(between, inside) },
        ],
      },
      ...(pairs === null || coupled.length === 0 ? [] : [{
        title: PANEL.coupled, unit: unitOf(measure),
        rows: coupled.map(({ ends: [a, b], amount, times }): Row => ({
          name: PANEL.both(nameOf(map, a), nameOf(map, b)), small: PANEL.expected(times), amount: amountOf(amount), bar: strongest > 0 ? Number(amount) / strongest : 0,
          go: () => map.set({ selection: a }, "step"),
        })),
        shown: PANEL.ranked(coupled.length, pairs),
      }]),
    ],
  };
}

export const connections: Tool = (map, place) => {
  place.className = "connections";
  // A map without links has nothing to say here.
  if (!map.source.about.arrays.has("adjacency.targets")) return () => {};
  let [isOpen, most, last]: [boolean, number, string] = [false, ROWS.first, ""];
  let selected: Entity | null = null;
  let opening = 0;
  /** Ends the wait for the width that the map gets when the panel comes or goes. */
  let widened = (): void => {};

  const toggle = button("toggle", PANEL.title, () => open(!isOpen));
  const panel = make("aside", "panel");
  panel.setAttribute("aria-label", PANEL.title);
  const choices = make("fieldset", "choices", "", make("legend", "", PANEL.choice), ...LINK_CHOICES.map((choice) => {
    const input = make("input", "");
    Object.assign(input, { type: "radio", name: "links", value: choice });
    input.addEventListener("change", () => map.set({ links: choice }, "step"));
    return make("label", "", "", input, make("span", "", PANEL.choices[choice]));
  }));
  const said = make("div", "said");
  panel.append(choices, said);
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
    for (const input of choices.querySelectorAll("input")) input.checked = input.value === map.state.links;
    const { selection } = map.state;
    const { selected: all } = map.shown;
    const view = selection === null ? ofAll(map) : all && ofSelection(map, all, most);
    // Of a selection whose links are on their way, the ones of before are not said.
    const text = JSON.stringify([selection, view]);
    if (text === last) return;
    last = text;
    const held = said.contains(document.activeElement) ? null : (panel.getRootNode() as ShadowRoot).activeElement;
    const at = held === null ? -1 : [...said.querySelectorAll("button")].indexOf(held as HTMLButtonElement);
    said.replaceChildren(...(view === null ? [make("p", "wait", PANEL.loading)] : draw(view, selection !== null)));
    // The keyboard stays where it was in the list.
    if (at >= 0) said.querySelectorAll("button")[at]?.focus({ preventScroll: true });
  }

  function draw({ kind, title, path, sections }: View, isSelection: boolean): Node[] {
    const head = make("header", "", "", make("p", "kind", kind), make("h2", "", title), make("p", "path", path));
    if (isSelection) {
      const clear = button("clear", "×", () => map.set({ selection: null }, "step"));
      clear.setAttribute("aria-label", PANEL.clear);
      head.append(clear);
    }
    return [head, ...sections.map(({ title, unit, stats = [], rows = [], shown, more = 0 }) => {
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
      if (more > 0) {
        section.append(button("more", PANEL.more(more), () => {
          most += ROWS.more;
          show();
        }));
      }
      return section;
    })];
  }

  show();
  const end = map.on(() => {
    const { selection } = map.state;
    if (selection !== selected) {
      most = ROWS.first;
      // What is selected is said beside the map.
      clearTimeout(opening);
      if (selection !== null && selected === null && map.size.width > OVER_PX) opening = window.setTimeout(() => open(true), DOUBLE_MS);
      selected = selection;
    }
    show();
  });
  return () => {
    clearTimeout(opening);
    end();
  };
};
