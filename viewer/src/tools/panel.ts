// SPDX-License-Identifier: Apache-2.0 OR MIT
// The panel beside the map: what one looks at. With nothing selected that is the whole map.

import type { Tool } from "../core/map.ts";
import { oneOf, only, type Selection } from "../view/selection.ts";
import type { Entity } from "../view/view.ts";
import { PANEL } from "../words.ts";
import { contentOf, MORE, type View } from "./content.ts";
import { button, make } from "./parts.ts";

/** After the first click of a double one, the map stays where it is until the second one. */
const DOUBLE_MS = 400;
/** In no more than this the panel lies over the map (viewer.css), and opens when it is asked for alone. */
const OVER_PX = 720;

/** What the keyboard can be brought to, and is no stop of the Tab key. */
const heading = (tag: "h2" | "p", className: string, text: string): HTMLElement => Object.assign(make(tag, className, text), { tabIndex: -1 });

/** A button that shows a sign alone. */
const named = (className: string, name: string, to: string, click: () => void): HTMLButtonElement => {
  const one = button(className, "", click);
  one.dataset["to"] = to;
  one.setAttribute("aria-label", name);
  one.title = name;
  return one;
};

const barOf = (part: number): HTMLElement => {
  const [bar, filled] = [make("span", "bar"), make("i", "")];
  filled.style.width = `${(100 * Math.min(Math.max(part, 0), 1)).toFixed(1)}%`;
  bar.append(filled);
  return bar;
};

export const panel: Tool = (map, place) => {
  place.className = "beside";
  let [isOpen, last]: [boolean, string] = [false, ""];
  /** How many more rows were asked for, by the title of their list. */
  const more = new Map<string, number>();
  let origin: Entity | null = null;
  /** Who closed it finds it closed until they open it again. */
  let isClosedByHand = false;
  let selected: Selection = [];
  let opening = 0;
  /** What the content is of. */
  let shownOf: Selection = [];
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
    if (origin !== null && !isAround(oneOf(selection), origin)) origin = null;
    const view = contentOf(map, {
      more: (title) => more.get(title) ?? 0, origin,
      widen(to, from) {
        origin = from;
        map.set({ selection: only(to) }, "step");
      },
    });
    // Of a selection whose links are on their way, the ones of before are not said.
    const text = JSON.stringify([selection, view]);
    if (text === last) return;
    last = text;
    const buttons = (): HTMLButtonElement[] => [...panel.querySelectorAll("button")];
    const { activeElement } = panel.getRootNode() as ShadowRoot;
    const isHeld = panel.contains(activeElement);
    const held = shownOf === selection ? activeElement as HTMLButtonElement : null;
    const [at, to] = [held === null ? -1 : buttons().indexOf(held), held?.dataset["to"]];
    shownOf = selection;
    panel.replaceChildren(...(view === null ? [heading("p", "wait", PANEL.loading)] : draw(view, selection.length > 0)));
    // The keyboard stays on its button, or after more rows on the first of them, where the button was; of another thing
    // it is at the heading, not on a button that it did not choose.
    const now = (to === undefined ? undefined : buttons().find(({ dataset }) => dataset["to"] === to)) ?? buttons()[at];
    if (isHeld) (now ?? panel.querySelector<HTMLElement>("h2, .wait"))!.focus({ preventScroll: true });
  }

  function draw({ kind, title, said, acts = [], sections }: View, isSelection: boolean): Node[] {
    const head = make("header", "", "", make("p", "kind", kind), heading("h2", "", title), make("p", "said", said));
    if (isSelection) head.append(named("clear", PANEL.clear, "clear", () => map.set({ selection: [] }, "step")));
    if (acts.length > 0) {
      head.append(make("div", "acts", "", ...acts.map(({ text, click }) => {
        const act = button("act", text, click);
        act.dataset["to"] = text;
        return act;
      })));
    }
    return [head, ...sections.map(({ title, unit, wires = [], keys = [], stats = [], rows = [], shown, more: next = 0 }) => {
      const section = make("section", "", "", make("h3", "", title, make("span", "", unit)));
      for (const { px, ink, text } of wires) {
        const wire = make("i", "");
        [wire.style.height, wire.style.opacity] = [`${px.toFixed(1)}px`, String(ink)];
        section.append(make("div", "wire", "", wire, make("span", "", text)));
      }
      if (keys.length > 0) {
        section.append(make("ul", "key", "", ...keys.map(({ token, name, amount, small }) => {
          const swatch = make("i", token === null ? "none" : "");
          if (token !== null) swatch.style.background = `var(${token})`;
          return make("li", "", "", swatch, make("span", "", name), make("span", "amount", amount), make("small", "", small));
        })));
      }
      for (const { name, amount, small, part } of stats) {
        const stat = make("div", "stat", "", make("span", "", name), make("span", "amount", amount));
        if (small !== undefined && part !== undefined) stat.append(barOf(part), make("small", "", small));
        section.append(stat);
      }
      if (rows.length > 0) {
        section.append(make("ol", "", "", ...rows.map(({ to, name, small, amount, bar, go, remove }) => {
          const row = button("row", "", go);
          row.append(make("span", "name", name, make("small", "", small)), make("span", "amount", amount), ...(bar === null ? [] : [barOf(bar)]));
          row.dataset["to"] = to;
          row.title = small === "" ? name : `${name} · ${small}`;
          return make("li", "", "", row, ...(remove === undefined ? [] : [named("remove", remove.text, `without ${to}`, remove.click)]));
        })));
      }
      if (shown !== undefined) section.append(make("p", "shown", shown));
      if (next > 0) {
        section.append(button("more", PANEL.more(next), () => {
          more.set(title, (more.get(title) ?? 0) + MORE);
          show();
        }));
      }
      return section;
    })];
  }

  /** Whether what is selected is a group around another thing. */
  function isAround(one: Entity | null, other: Entity): boolean {
    const path = map.thing(other)?.path;
    return one?.kind === "region" && !(other.kind === "region" && other.id === one.id) && (path === undefined || path.includes(one.id));
  }

  // The map measures itself after this, and nothing was in view before.
  isOpen = place.parentElement!.clientWidth > OVER_PX;
  show();
  const end = map.on(() => {
    const { selection } = map.state;
    if (selection !== selected) {
      more.clear();
      panel.scrollTop = 0;
      // What is selected is said beside the map.
      clearTimeout(opening);
      if (selection.length > 0 && selected.length === 0 && !isClosedByHand && map.size.width > OVER_PX) {
        opening = window.setTimeout(() => {
          // The second click may have come, and its picture not yet.
          if (map.state.selection.length > 0) open(true);
        }, DOUBLE_MS);
      }
      selected = selection;
    }
    show();
  });
  return () => {
    clearTimeout(opening);
    end();
  };
};
