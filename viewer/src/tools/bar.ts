// SPDX-License-Identifier: Apache-2.0 OR MIT
// The bar above the map: what is open, the way from the whole map to where one is, and what
// changes the picture.

import type { MapHandle, Tool } from "../core/map.ts";
import { LINK_CHOICES, type LinkChoice } from "../view/view.ts";
import { BAR, titleOf, type Called } from "../words.ts";
import { button, make, viewOf } from "./parts.ts";

interface Step {
  readonly name: string;
  readonly whole: string;
  readonly go: () => void;
}

const wholeOf = (map: MapHandle): Step => ({ name: BAR.whole, whole: BAR.whole, go: () => map.set({ goal: map.home }, "step") });

/** Undefined while a part of it is not known. */
function stepsOf(map: MapHandle): Step[] | undefined {
  const steps = [wholeOf(map)];
  const { way, overview, shown: { failure } } = map;
  if (way === undefined && overview !== null && failure === undefined) return undefined;
  let above: string | null = null;
  for (const { name, at } of way ?? []) {
    const called = map.called(name);
    // One that cannot be read is no reason to say nothing of the others.
    if (called === undefined && failure === undefined) return undefined;
    // A group and the first one inside it often have one main node: its size tells the two apart.
    const shown: Called | undefined = called?.kind === "group" && called.name === above ? { ...called, name: null } : called;
    const [short, whole] = shown === undefined ? [BAR.between, BAR.between] : [titleOf(shown, true), titleOf(shown)];
    above = called?.name ?? null;
    steps.push({ name: short, whole, go: () => map.set({ goal: viewOf(map, [at]) }, "step") });
  }
  return steps;
}

export const bar: Tool = (map, place) => {
  place.className = "top";
  const { nodes, edges, metadata: { name }, arrays } = map.source.about;
  const title = make("p", "title", "", make("strong", "", name || BAR.noName), make("span", "", BAR.counts(nodes, edges)));
  title.title = name;
  const list = make("ol", "");
  const way = make("nav", "way", "", list);
  way.setAttribute("aria-label", BAR.way);
  place.append(title, way);

  const choice = make("select", "links");
  choice.setAttribute("aria-label", BAR.links);
  choice.append(...LINK_CHOICES.map((links) => Object.assign(make("option", "", BAR.choices[links]), { value: links })));
  choice.addEventListener("change", () => map.set({ links: choice.value as LinkChoice }, "step"));
  if (edges > 0n && arrays.has("adjacency.targets")) place.append(choice);

  let [last, steps]: [string, Step[]] = ["", [wholeOf(map)]];
  /** Without the steps for which there is no room: the first and the last two are always there. */
  const draw = (isShort: boolean): void => {
    const shown = isShort ? [steps[0]!, null, ...steps.slice(-2)] : steps;
    list.replaceChildren(...shown.map((step) => {
      if (step === null) {
        const between = make("li", "between", BAR.between);
        between.title = steps.slice(1, -2).map(({ whole }) => whole).join(" › ");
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
    const now = stepsOf(map);
    if (now === undefined) return;
    const said = JSON.stringify([way.clientWidth, now]);
    steps = now;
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
  draw(false);
  show();
  return map.on(show);
};
