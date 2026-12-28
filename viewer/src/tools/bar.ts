// SPDX-License-Identifier: Apache-2.0 OR MIT
// The bar above the map: what is open, the way from the whole map to where one is, and what
// changes the picture.

import type { MapHandle, Tool } from "../core/map.ts";
import { LINK_CHOICES, type LinkChoice } from "../view/view.ts";
import { BAR, isolated, linkCount, titleOf, type Called } from "../words.ts";
import { button, make, viewOf } from "./parts.ts";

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

export const bar: Tool = (map, place) => {
  place.className = "top";
  const { nodes, edges, metadata: { name }, arrays } = map.source.about;
  const title = make("p", "title", "", make("strong", "", isolated(name) || BAR.noName), make("span", "", BAR.counts(nodes, linkCount(edges))));
  title.title = isolated(name);
  const list = make("ol", "");
  const way = make("nav", "way", "", list);
  way.setAttribute("aria-label", BAR.way);
  place.append(title, way);

  const choice = make("select", "links");
  choice.setAttribute("aria-label", BAR.links);
  choice.append(...LINK_CHOICES.map((links) => Object.assign(make("option", "", BAR.choices[links]), { value: links })));
  choice.addEventListener("change", () => map.set({ links: choice.value as LinkChoice }, "step"));
  if (edges > 0n && arrays.has("adjacency.targets")) place.append(choice);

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
  return map.on(show);
};
