// SPDX-License-Identifier: Apache-2.0 OR MIT
// The bar above the map: what is open, the way from the whole map to where one is, the ways nearer
// and further, and what changes the picture.

import type { MapHandle, Tool } from "../core/map.ts";
import { LINK_CHOICES, type ColourChoice, type LinkChoice } from "../view/view.ts";
import { BAR, COLOUR, isolated, linkCount, titleOf, type Called } from "../words.ts";
import { saveMenu, type Faces } from "./figure.ts";
import { button, make, viewOf, zoomBy } from "./parts.ts";
import { searchField } from "./search.ts";

interface Step {
  /** Where it goes: two groups can have one name. */
  readonly id: number;
  readonly name: string;
  readonly whole: string;
  readonly go: () => void;
}

const wholeOf = (map: MapHandle): Step => ({ id: 0, name: BAR.whole, whole: BAR.whole, go: () => map.set({ goal: map.home }, "step") });

/** The steps to where one is now, never those of another view: null stands for what is not known yet, and a name for itself. */
function stepsOf(map: MapHandle): (Step | null)[] {
  const { way } = map;
  let above: string | null = null;
  return [wholeOf(map), ...(way?.map(({ name, at }): Step => {
    const called = map.called(name);
    // A group and the first one inside it often have one main node: its size tells the two apart.
    const shown: Called | undefined = called?.kind === "group" && called.name === above ? { ...called, name: null } : called;
    const [short, whole] = shown === undefined ? [BAR.between, BAR.between] : [titleOf(shown, true), titleOf(shown)];
    above = called?.name ?? null;
    return { id: name.id, name: short, whole, go: () => map.set({ goal: viewOf(map, [at]) }, "step") };
  }) ?? [null])];
}

/** The strokes of an icon in a square of 16. */
const ICONS = { nearer: "M8 3v10M3 8h10", further: "M3 8h10", all: "M3 6V3h3M10 3h3v3M13 10v3h-3M6 13H3v-3" } as const;
const KEYS = { nearer: "+", further: "-", all: "0" } as const;

function iconButton(name: keyof typeof ICONS, click: () => void): HTMLButtonElement {
  const one = button("", "", click);
  one.innerHTML = `<svg viewBox="0 0 16 16" aria-hidden="true"><path d="${ICONS[name]}"/></svg>`;
  one.title = `${BAR[name]} (${KEYS[name]})`;
  one.setAttribute("aria-label", BAR[name]);
  return one;
}

/** The bar, with the fonts for the figures that it saves. */
export const barWith = (faces: Faces): Tool => (map, place) => {
  place.className = "top";
  const { nodes, edges, metadata: { name, levels, layers }, arrays } = map.source.about;
  const title = make("p", "title", "", make("strong", "", isolated(name) || BAR.noName), make("span", "", BAR.counts(nodes, linkCount(edges))));
  title.title = isolated(name);
  const list = make("ol", "");
  const way = make("nav", "way", "", list);
  way.setAttribute("aria-label", BAR.way);
  const nearer = iconButton("nearer", () => zoomBy(map, 1));
  const further = iconButton("further", () => zoomBy(map, -1));
  const zoom = make("div", "zoom", "", nearer, further, iconButton("all", () => map.set({ goal: map.home }, "step")));
  zoom.setAttribute("role", "group");
  zoom.setAttribute("aria-label", BAR.zoom);
  const search = searchField(map);
  place.append(title, way, ...(search === null ? [] : [search.field]), zoom);

  const choice = make("select", "links");
  choice.setAttribute("aria-label", BAR.links);
  choice.append(...LINK_CHOICES.map((links) => Object.assign(make("option", "", BAR.choices[links]), { value: links })));
  choice.addEventListener("change", () => map.set({ links: choice.value as LinkChoice }, "step"));
  // Of one colour there is no choice.
  const colours: ColourChoice[] = [1, ...levels.slice(1).map((_, i) => i + 2), ...layers.keys()];
  const colour = make("select", "colour");
  colour.setAttribute("aria-label", COLOUR.choice);
  colour.append(...colours.map((one, i) => Object.assign(make("option", "", typeof one === "number" ? COLOUR.level(one) : COLOUR.layer(layers.get(one)!.title)), { value: String(i) })));
  colour.addEventListener("change", () => map.set({ colour: colours[Number(colour.value)]! }, "step"));
  if (nodes > 0 && colours.length > 1) place.append(colour);
  if (edges > 0n && arrays.has("adjacency.targets")) place.append(choice);
  const save = saveMenu(map, faces);
  if (nodes > 0) place.append(save.menu);

  let [last, steps]: [string, (Step | null)[]] = ["", []];
  /** Without the steps for which there is no room: the first and the last two are always there. */
  const draw = (isShort: boolean): void => {
    const shown = isShort ? [steps[0]!, null, ...steps.slice(-2)] : steps;
    const hidden = isShort ? steps.slice(1, -2) : [];
    list.replaceChildren(...shown.map((step) => {
      if (step === null) {
        const between = make("li", "between", BAR.between);
        between.title = hidden.map((one) => one?.whole ?? BAR.between).join(" › ");
        return between;
      }
      const one = button("step", step.name, step.go);
      one.title = step.whole;
      if (step === steps.at(-1)) one.setAttribute("aria-current", "location");
      return make("li", "", "", one);
    }));
  };
  const show = (): void => {
    choice.value = map.state.links;
    colour.value = String(colours.indexOf(map.state.colour));
    const [{ goal: { zoom } }, { least, most }] = [map.state, map.limits];
    // Not `disabled`, which takes the keyboard from the button.
    nearer.setAttribute("aria-disabled", String(zoom >= most));
    further.setAttribute("aria-disabled", String(zoom <= least));
    steps = stepsOf(map);
    const said = JSON.stringify([way.clientWidth, steps]);
    if (said === last) return;
    last = said;
    const all = (): HTMLButtonElement[] => [...list.querySelectorAll("button")];
    const held = all().indexOf((place.getRootNode() as ShadowRoot).activeElement as HTMLButtonElement);
    draw(false);
    // Each step as wide as its name: does the way have room for all?
    list.classList.add("wide");
    const isWide = list.scrollWidth > way.clientWidth;
    list.classList.remove("wide");
    if (steps.length > 3 && isWide) draw(true);
    // The keyboard stays in the way, at the step that it was on or the last one.
    if (held >= 0) all()[Math.min(held, all().length - 1)]!.focus({ preventScroll: true });
  };
  show();
  const end = map.on(show);
  return () => {
    search?.end();
    save.end();
    end();
  };
};
