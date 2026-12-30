// SPDX-License-Identifier: Apache-2.0 OR MIT
// Shows a map in an element: opens it, draws it, or says in its place why there is none.

import { showMap, type MapHandle } from "../core/map.ts";
import { EgmapError, VersionError } from "../format/bytes.ts";
import { openMap, type OpenMap } from "../load/open.ts";
import { everyLine } from "../links/layer.ts";
import type { LineRule } from "../links/line.ts";
import { SourceError } from "../source/bytes.ts";
import { barWith } from "../tools/bar.ts";
import { caption } from "../tools/caption.ts";
import { gestures } from "../tools/gestures.ts";
import { notices } from "../tools/notices.ts";
import { panel } from "../tools/panel.ts";
import { tag } from "../tools/tag.ts";
import * as words from "../words.ts";

/** The tokens of design/system/ and viewer.css, which scripts/build.ts puts here. */
declare const STYLE: string;
/** The fonts: each family, and where the file is from this module, or the file itself. */
declare const FONTS: readonly { readonly family: string; readonly weight: string; readonly from: string }[];

export interface ShowOptions {
  readonly theme?: "dark" | "light";
  /** Which lines are drawn; without it, those of every open region. */
  readonly links?: LineRule;
  /** Ends the loading, and `show` fails with its reason. A map that is there is ended by `stop`. */
  readonly signal?: AbortSignal;
  /** Under a sentence about the file, a button gives another one to this. */
  readonly choose?: (file: File) => void;
}

export interface Showing {
  /** Null when there is no map to draw. */
  readonly map: MapHandle | null;
  stop(): void;
}

/** A server that has not sent the first view by then is taken as silent. */
const OPEN_MS = 30_000;

/** One 64th of the memory that the browser says, or of 4 GB where it says none. */
const cacheBytes = (): number => ((navigator as { deviceMemory?: number }).deviceMemory ?? 4) * 2 ** 30 / 64;

let fonts: Promise<unknown> | undefined;
/** The fonts are the document's: a shadow root cannot have its own. */
const loadFonts = (): Promise<unknown> => fonts ??= Promise.allSettled(FONTS.map(({ family, weight, from }) => {
  const font = new FontFace(family, `url("${new URL(from, import.meta.url).href}") format("woff2")`, { weight });
  document.fonts.add(font);
  return font.load();
}));

let written: Promise<string> | undefined;
/** The fonts as rules with the files in them: a picture that is made of an SVG can load nothing. What failed is read again by the next one. */
const faces = (): Promise<string> => written ??= Promise.all(FONTS.map(async ({ family, weight, from }) => {
  const response = await fetch(new URL(from, import.meta.url));
  if (!response.ok) throw new Error(`the font ${family}: status ${response.status}`);
  const file = await response.blob();
  const reader = new FileReader();
  const read = new Promise((resolve, reject) => {
    reader.addEventListener("load", resolve);
    reader.addEventListener("error", reject);
  });
  reader.readAsDataURL(file);
  await read;
  return `@font-face{font-family:"${family}";font-weight:${weight};src:url(${String(reader.result)}) format("woff2")}`;
})).then((all) => all.join(""), (e: unknown) => {
  written = undefined;
  throw e;
});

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

/** A sentence in the place of the map, with a button when a file can be chosen. Gives the element inside. */
function say(
  place: HTMLElement, role: "alert" | "status", { title, text }: words.Notice, { theme = "dark", choose }: ShowOptions,
): HTMLElement {
  const state = document.createElement("div");
  state.className = "state";
  state.setAttribute("role", role);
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
  const map = inside(place, theme);
  map.append(state);
  void loadFonts();
  return map;
}

/** Why there is no map, in its place. */
export const sayInstead = (place: HTMLElement, notice: words.Notice, options: ShowOptions = {}): void =>
  void say(place, "alert", notice, options);

/** What is said of an error in opening the file `name`. */
function noticeOf(e: unknown, name: string): words.Notice {
  if (e instanceof VersionError) return words.OTHER_FORMAT(e.found);
  if (e instanceof EgmapError) {
    return e.wrong === "no-map" ? words.NOT_A_MAP(name) : e.wrong === "cut" ? words.CUT_SHORT(name) : words.DAMAGED(name, e.message);
  }
  if (e instanceof SourceError) return e.fault === "no-ranges" ? words.NO_RANGES : words.UNREACHABLE(e.message);
  if (e instanceof DOMException && e.name === "TimeoutError") return words.SILENT(OPEN_MS / 1000);
  return words.FAILED(e instanceof Error ? e.message : String(e));
}

/** Shows the map at a URL, or from a file of the user, in an element that has a size. */
export async function show(place: HTMLElement, from: string | File, options: ShowOptions = {}): Promise<Showing> {
  const { theme = "dark", links = everyLine, signal } = options;
  const none: Showing = { map: null, stop: () => place.shadowRoot?.replaceChildren() };
  if (typeof from === "string" && !URL.canParse(from, document.baseURI)) {
    sayInstead(place, words.NO_LINK(from), options);
    return none;
  }
  const name = typeof from === "string" ? new URL(from, document.baseURI).pathname.split("/").at(-1)! : from.name;
  const bytes = cacheBytes();
  const late = new AbortController();
  const limit = setTimeout(() => late.abort(new DOMException("the server is silent", "TimeoutError")), OPEN_MS);
  const until = AbortSignal.any([late.signal, ...(signal === undefined ? [] : [signal])]);
  let source: OpenMap | undefined;
  let root: HTMLElement | undefined;
  /** Not what somebody else shows there by now. */
  const clear = (): void => {
    if (root?.parentNode) none.stop();
  };
  try {
    root = say(place, "status", words.OPENING, { theme });
    // The source has three quarters of it, and the tiles that stand in for others the rest.
    source = await openMap(from, bytes * 0.75, until);
    const drawn = await showMap(root, source, {
      links, keepBytes: bytes * 0.25, tools: [barWith(faces), gestures, tag, notices, caption, panel], signal: until,
    });
    if (drawn === null) {
      source.close();
      sayInstead(place, { title: "", text: words.NO_WEBGL }, { theme });
      return none;
    }
    const { map, stop } = drawn;
    return {
      map,
      stop() {
        stop();
        source!.close();
        clear();
      },
    };
  } catch (e) {
    source?.close();
    if (signal?.aborted) {
      clear();
      throw e;
    }
    // The sentence is for a person, and the rest for who looks further.
    console.error(e);
    sayInstead(place, noticeOf(e, name), options);
    return none;
  } finally {
    clearTimeout(limit);
  }
}
