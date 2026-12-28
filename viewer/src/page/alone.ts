// SPDX-License-Identifier: Apache-2.0 OR MIT
// viewer.html: the map that its address names (`?map=`), or one that the user chooses. What the
// picture means beside the map is after the `#`: `links=selection` or `links=none`.

import { LINK_CHOICES } from "../view/view.ts";
import { FOLDER, NO_MAP } from "../words.ts";
import { sayInstead, show, type Showing } from "./show.ts";

const place = document.body;
const from = new URLSearchParams(location.search).get("map");
const isFolder = location.protocol === "file:";

/** Holds the address and the map to each other. */
function keep({ map }: Showing): void {
  if (map === null) return;
  const read = (): void => {
    const said = new URLSearchParams(location.hash.slice(1)).get("links");
    map.set({ links: LINK_CHOICES.find((choice) => choice === said) ?? "automatic" }, "move");
  };
  read();
  window.addEventListener("hashchange", read);
  map.on(() => {
    const all = new URLSearchParams(location.hash.slice(1));
    const { links } = map.state;
    if ((all.get("links") ?? "automatic") === links) return;
    if (links === "automatic") all.delete("links");
    else all.set("links", links);
    history.replaceState(null, "", `${location.pathname}${location.search}${all.size > 0 ? `#${all}` : ""}`);
  });
}

if (!from || isFolder) {
  const choose = (file: File): void => void show(place, file, { choose }).then(keep);
  sayInstead(place, isFolder ? FOLDER : NO_MAP, { choose });
} else {
  void show(place, from).then(keep);
}
