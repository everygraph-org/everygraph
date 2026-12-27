// SPDX-License-Identifier: Apache-2.0 OR MIT
// Shows a map in an element: opens it, draws it, or says in its place why there is none.

import { showMap, type MapHandle } from "../core/map.ts";
import { EgmapError, VersionError } from "../format/bytes.ts";
import { openMap, type OpenMap } from "../load/open.ts";
import type { LineRule } from "../links/line.ts";
import { SourceError } from "../source/bytes.ts";
import { caption } from "../tools/caption.ts";
import { gestures } from "../tools/gestures.ts";
import { notices } from "../tools/notices.ts";
import * as words from "../words.ts";

/** The tokens of design/system/ and viewer.css, which scripts/build.ts puts here. */
declare const STYLE: string;
/** The fonts: each family, and where the file is from this module, or the file itself. */
declare const FONTS: readonly { readonly family: string; readonly weight: string; readonly from: string }[];

export interface ShowOptions {
  readonly theme?: "dark" | "light";
  /** Which lines are drawn; none without it. */
  readonly links?: LineRule;
}

export interface Showing {
  /** Null when there is no map to draw. */
  readonly map: MapHandle | null;
  stop(): void;
}

/** One 64th of the memory that the browser says, or of 4 GB where it says none. */
const cacheBytes = (): number => ((navigator as { deviceMemory?: number }).deviceMemory ?? 4) * 2 ** 30 / 64;

let fonts: Promise<unknown> | undefined;
/** The fonts are the document's: a shadow root cannot have its own. */
const loadFonts = (): Promise<unknown> => fonts ??= Promise.allSettled(FONTS.map(({ family, weight, from }) => {
  const font = new FontFace(family, `url("${new URL(from, import.meta.url).href}") format("woff2")`, { weight });
  document.fonts.add(font);
  return font.load();
}));

/** The element inside, in the theme, with nothing in it. */
function inside(place: HTMLElement, theme: string): HTMLElement {
  const root = place.shadowRoot ?? place.attachShadow({ mode: "open" });
  const style = document.createElement("style");
  style.textContent = STYLE;
  const map = document.createElement("div");
  map.className = "map";
  map.dataset["theme"] = theme;
  root.replaceChildren(style, map);
  return map;
}

/** A sentence in the place of the map, with a button when a file can be chosen. */
export function sayInstead(
  place: HTMLElement, { title, text }: words.Notice, { theme = "dark", choose }: ShowOptions & { choose?: (file: File) => void } = {},
): void {
  const state = document.createElement("div");
  state.className = "state";
  state.setAttribute("role", "alert");
  for (const [name, said] of [["title", title], ["text", text]] as const) {
    if (said === "") continue;
    const line = document.createElement("p");
    line.className = name;
    line.textContent = said;
    state.append(line);
  }
  if (choose !== undefined) {
    const input = Object.assign(document.createElement("input"), { type: "file", accept: ".egmap", hidden: true });
    input.addEventListener("change", () => input.files?.[0] && choose(input.files[0]));
    const button = Object.assign(document.createElement("button"), { type: "button", textContent: words.CHOOSE });
    button.addEventListener("click", () => input.click());
    state.append(button, input);
  }
  inside(place, theme).replaceChildren(state);
  void loadFonts();
}

/** What is said of an error, or null for one that has no words: a fault of the viewer. */
function noticeOf(e: unknown, name: string): words.Notice | null {
  if (e instanceof VersionError) return words.OTHER_FORMAT(e.found);
  if (e instanceof EgmapError) return words.NOT_WHOLE(name);
  if (e instanceof SourceError) return e.fault === "no-ranges" ? words.NO_RANGES : words.UNREACHABLE(e.message);
  return null;
}

/** Shows the map at a URL, or from a file of the user, in an element that has a size. */
export async function show(place: HTMLElement, from: string | File, options: ShowOptions = {}): Promise<Showing> {
  const { theme = "dark", links = () => [] } = options;
  const none: Showing = { map: null, stop: () => place.shadowRoot?.replaceChildren() };
  const name = typeof from === "string" ? new URL(from, document.baseURI).pathname.split("/").at(-1)! : from.name;
  const bytes = cacheBytes();
  let source: OpenMap | undefined;
  try {
    // The source has three quarters of it, and the tiles that stand in for others the rest.
    source = await openMap(from, bytes * 0.75);
    const root = inside(place, theme);
    void loadFonts();
    const drawn = await showMap(root, source, { links, keepBytes: bytes * 0.25, tools: [gestures, notices, caption] });
    if (drawn === null) {
      source.close();
      sayInstead(place, { title: "", text: words.NO_WEBGL }, options);
      return none;
    }
    const { map, stop } = drawn;
    return {
      map,
      stop() {
        stop();
        source!.close();
        none.stop();
      },
    };
  } catch (e) {
    source?.close();
    const notice = noticeOf(e, name);
    if (notice === null) throw e;
    // The sentence is for a person, and what broke which rule for who looks further.
    console.error(e);
    sayInstead(place, notice, options);
    return none;
  }
}
