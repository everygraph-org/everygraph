// SPDX-License-Identifier: Apache-2.0 OR MIT
// What is said of the whole map, over it: that it is empty, or drawn without a graphics card.

import type { Tool } from "../core/map.ts";
import { NO_NODES, SOFTWARE } from "../words.ts";

export const notices: Tool = (map, place) => {
  place.className = "notices";
  const say = (name: string, text: string): void => {
    const line = document.createElement("p");
    line.className = name;
    line.textContent = text;
    place.append(line);
  };
  if (map.source.about.nodes === 0) say("empty", NO_NODES);
  else if (map.isSoftware) say("software", SOFTWARE);
  return () => {};
};
