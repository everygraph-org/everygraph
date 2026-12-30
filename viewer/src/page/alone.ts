// SPDX-License-Identifier: Apache-2.0 OR MIT
// viewer.html: the map that its address names (`?map=`), or one that the user chooses. What one
// looks at is after the `#` (view/address.ts), and each step is an entry of the browser's history.

import { whenRead } from "../tools/parts.ts";
import { readAddress } from "../view/address.ts";
import type { ViewState } from "../view/view.ts";
import { FOLDER, NO_MAP } from "../words.ts";
import { sayInstead, show, type Showing } from "./show.ts";
import { addressOf, coloured, follow, idOf, isHome, writtenColour } from "./state.ts";

const place = document.body;
const from = new URLSearchParams(location.search).get("map");
const isFolder = location.protocol === "file:";

/** A browser refuses an address that changes with each picture of a moving view. */
const WRITE_MS = 250;

/** What an entry of the history has: all of it, while the address waits for the key of what is selected. The file can have other layers when it comes back. */
interface Entry extends Pick<ViewState, "selection" | "links" | "colour"> {
  readonly of: string;
  /** Null for the whole map, which another window has at another zoom. */
  readonly goal: ViewState["goal"] | null;
}

/** Holds the title, the address and the history to the map. */
function keep({ map }: Showing): void {
  if (map === null) return;
  const { name } = map.source.about.metadata;
  if (name !== "") document.title = name;
  const of = idOf(map.source.about);
  const entryOf = ({ selection, links, colour, goal }: ViewState): Entry => ({ of, selection, links, colour: writtenColour(map, colour), goal: isHome(map, goal) ? null : goal });
  const back = (how: "camera" | "goal"): Promise<void> => {
    const entry = history.state as Entry | null;
    if (entry?.of !== of) return follow(map, readAddress(location.hash.slice(1)), how);
    return whenRead(map, "step", Promise.resolve(entry), ({ selection, links, colour, goal }) =>
      map.set({ selection, links, ...coloured(map, colour), [how]: goal ?? map.home }, "move"));
  };
  /** Undefined is the address that is there. */
  const urlOf = (state: ViewState): string | undefined => {
    const address = addressOf(map, state);
    return address === undefined ? undefined : `${location.pathname}${location.search}${address === "" ? "" : `#${address}`}`;
  };
  let [waiting, last] = [0, ""];
  /** While the map goes where the address says, which can take a while, that stays as it is. */
  let going: Promise<void> | null = null;
  const write = (state: ViewState): void => {
    clearTimeout(waiting);
    waiting = 0;
    const [entry, url] = [entryOf(state), urlOf(state)];
    const said = JSON.stringify([entry, url]);
    if (said === last) return;
    last = said;
    history.replaceState(entry, "", url);
  };
  const writeLater = (): void => {
    if (waiting === 0 && going === null) waiting = window.setTimeout(() => write(map.state), WRITE_MS);
  };
  const go = (how: "camera" | "goal"): void => {
    clearTimeout(waiting);
    [waiting, last] = [0, ""];
    const there = going = back(how).finally(() => {
      if (going !== there) return;
      going = null;
      writeLater();
    });
  };
  go("camera");
  // Also when a person changes the address by hand.
  window.addEventListener("popstate", () => go("goal"));
  map.onStep((before) => {
    if (going === null) write(before);
    // A step takes the map elsewhere.
    going = null;
    history.pushState(entryOf(map.state), "", urlOf(map.state));
  });
  map.on(writeLater);
}

if (!from || isFolder) {
  const choose = (file: File): void => void show(place, file, { choose }).then(keep);
  sayInstead(place, isFolder ? FOLDER : NO_MAP, { choose });
} else {
  void show(place, from).then(keep);
}
