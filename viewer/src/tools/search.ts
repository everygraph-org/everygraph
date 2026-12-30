// SPDX-License-Identifier: Apache-2.0 OR MIT
// The field that finds a group or a node by its name: a part of the bar, on a narrow map a lens
// that opens over it. The keyboard goes from the map to it by "/", and back with what it found.

import type { MapHandle } from "../core/map.ts";
import type { Entity } from "../view/view.ts";
import { FIND, isolated, NODES, type NamedBy } from "../words.ts";
import { focusMap, goTo, make, titlesOf, whenKnown, whenRead } from "./parts.ts";

type Hits = Awaited<ReturnType<MapHandle["search"]>>;
type Hit = Hits["hits"][number];

const ROWS = 8;

/** The groups that have their name from a node, the largest one alone: undefined while that is not known, and null for none. */
function namedBy(map: MapHandle, node: number, path: readonly number[]): NamedBy | null | undefined {
  for (const id of path) {
    const [called, mains] = [map.called({ kind: "region", id }), map.mains(id)];
    if (called === undefined || mains === undefined) return undefined;
    if (called.kind === "group" && !called.isGiven && mains[0]?.id === node) return { nodes: called.nodes };
  }
  return null;
}

/** What a row says beside the name: where it is and how large the group is that it opens. */
export function rowOf(map: MapHandle, { name, type }: Pick<Hit, "name" | "type">): { readonly where: string; readonly size: string } {
  const thing = map.thing(name);
  if (thing === undefined) return { where: "…", size: "" };
  const isNode = name.kind === "node";
  const around = isNode ? thing.path : thing.path.slice(0, -1);
  const size = isNode ? map.called({ kind: "region", id: around.at(-1) ?? 0 })?.nodes : thing.to - thing.from;
  const isSelected = map.state.selection.some(({ value }) => value.kind === name.kind && value.id === name.id);
  return {
    where: FIND.where({
      type: isNode ? type ?? FIND.node : null, names: isNode ? namedBy(map, name.id, thing.path) ?? null : null,
      around: titlesOf(map, around), isDrawn: thing.isDrawn, isSelected,
    }),
    size: size === undefined ? "…" : NODES(size),
  };
}

/** The field, or null for a map in which nothing has a name to find; `end` stops it. */
export function searchField(map: MapHandle): { readonly field: HTMLElement; readonly end: () => void } | null {
  if (map.named.length === 0) return null;
  const input = Object.assign(make("input", ""), { type: "search", autocomplete: "off", spellcheck: false, placeholder: FIND.field(map.named), title: `${FIND.field(map.named)} (/)` });
  const list = make("ul", "");
  const said = make("p", "");
  said.setAttribute("role", "status");
  const hits = make("div", "hits", "", list, said);
  for (const [name, value] of Object.entries({
    role: "combobox", "aria-label": FIND.field(map.named), "aria-autocomplete": "list", "aria-controls": "hits", "aria-expanded": "false", "aria-keyshortcuts": "/",
  })) input.setAttribute(name, value);
  list.id = "hits";
  list.setAttribute("role", "listbox");
  list.setAttribute("aria-label", FIND.hits);
  hits.hidden = true;
  const lens = make("span", "lens");
  lens.innerHTML = '<svg viewBox="0 0 16 16" aria-hidden="true"><circle cx="7" cy="7" r="4.5"/><path d="M10.5 10.5L14 14"/></svg>';
  const field = make("div", "find", "", input, lens, make("kbd", "", "/"), hits);
  field.setAttribute("role", "search");

  /** What was found for the text that is in the field, or while one looks for that, for the one before it; null for none. */
  let found: Hits | null = null;
  let [isLooking, isUnread] = [false, false];
  let [active, last] = [0, ""];
  let looking = new AbortController();
  /** The hits of the last text, or null when another one came. */
  let turn: Promise<Hits | null> = Promise.resolve(null);

  const show = (): void => {
    const isOpen = input.value.trim() !== "" && field.contains((field.getRootNode() as ShadowRoot).activeElement);
    hits.hidden = !isOpen;
    input.setAttribute("aria-expanded", String(isOpen && (found?.hits.length ?? 0) > 0));
    if (!isOpen || found === null) {
      input.removeAttribute("aria-activedescendant");
      return;
    }
    const rows = found.hits.map((hit) => ({ hit, ...rowOf(map, hit) }));
    const text = JSON.stringify([active, rows, found.total, input.value, isLooking]);
    if (text === last) return;
    last = text;
    list.replaceChildren(...rows.map(({ hit: { text, part: [from, to] }, where, size }, i) => {
      const name = make("bdi", "", text.slice(0, from), make("b", "", text.slice(from, to)), document.createTextNode(text.slice(to)));
      const row = make("li", "", "", make("span", "name", "", name), make("span", "amount", size), make("small", "", where));
      Object.assign(row, { id: `hit${i}`, title: `${isolated(text)} · ${where}` });
      row.setAttribute("role", "option");
      row.setAttribute("aria-selected", String(i === active));
      return row;
    }));
    // A list of nothing is none for a screen reader.
    list.hidden = rows.length === 0;
    // Of the text before nothing is said.
    said.textContent = isLooking ? "" : isUnread ? FIND.unread : rows.length === 0 ? FIND.nothing(input.value.trim(), map.named) : FIND.shown(rows.length, found.total);
    if (rows.length === 0) input.removeAttribute("aria-activedescendant");
    else input.setAttribute("aria-activedescendant", `hit${active}`);
    // Not `scrollIntoView`, which moves the page around the map too.
    const row = list.children[active] as HTMLElement | undefined;
    if (row !== undefined) hits.scrollTop = Math.min(Math.max(hits.scrollTop, row.offsetTop + row.offsetHeight - hits.clientHeight), row.offsetTop);
  };

  const look = (): void => {
    looking.abort();
    looking = new AbortController();
    const [{ signal }, text] = [looking, input.value.trim()];
    if (text === "") {
      [found, isLooking, last, said.textContent] = [null, false, "", ""];
      turn = Promise.resolve(null);
      list.replaceChildren();
      return show();
    }
    // The first hit of a new text is chosen before it is there.
    [active, isLooking] = [0, true];
    const have = (all: Hits, isFailed: boolean): Hits | null => {
      if (signal.aborted) return null;
      [found, isLooking, isUnread, last] = [all, false, isFailed, ""];
      show();
      return all;
    };
    // The caption does not say that it failed: nothing else asks for these names.
    turn = map.search(text, ROWS, signal).then((all) => have(all, false), () => have({ hits: [], total: 0 }, true));
    show();
  };

  const leave = (): void => {
    input.value = "";
    look();
    focusMap(field);
  };
  /** Selects a hit and goes there, or adds it to what is selected. */
  const choose = (hit: Promise<Hit | undefined>, isMore: boolean): Promise<void> => {
    const text = input.value;
    const reading = hit.then(async (hit) => {
      const name: Entity | undefined = hit?.name;
      return name === undefined ? null : { name, place: await whenKnown(map, () => map.disc(name)) };
    });
    return whenRead(map, "step", reading, (to) => {
      if (to === null || input.value !== text) return;
      if (isMore) {
        map.set({ selection: [...map.state.selection, { kind: "point", value: to.name, join: "or" }] }, "step");
        input.select();
      } else {
        leave();
        goTo(map, to.name, to.place);
      }
    });
  };

  input.addEventListener("input", look);
  input.addEventListener("focus", show);
  input.addEventListener("blur", show);
  input.addEventListener("keydown", (event) => {
    const { key, shiftKey, isComposing } = event;
    // A key that ends a letter of an input method is no order.
    if (isComposing) return;
    const count = isLooking ? 0 : found?.hits.length ?? 0;
    if (key === "Escape") leave();
    // Who types faster than the file is read means the hits of what they typed.
    else if (key === "Enter") void choose(turn.then((all) => all?.hits[active]), shiftKey);
    else if ((key === "ArrowDown" || key === "ArrowUp") && count > 0) {
      active = (active + (key === "ArrowDown" ? 1 : count - 1)) % count;
      show();
    } else return;
    event.preventDefault();
  });
  // The field keeps the keyboard.
  hits.addEventListener("pointerdown", (event) => event.preventDefault());
  list.addEventListener("click", (event) => {
    const row = (event.target as Element).closest("li");
    if (row !== null) void choose(Promise.resolve(found?.hits[[...list.children].indexOf(row)]), event.shiftKey);
  });
  const end = map.on(show);
  return {
    field,
    end() {
      looking.abort();
      end();
    },
  };
}
