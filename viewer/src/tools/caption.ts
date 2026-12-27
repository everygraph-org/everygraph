// SPDX-License-Identifier: Apache-2.0 OR MIT
// The one line under the map.

import type { Tool } from "../core/map.ts";
import { CAPTION } from "../words.ts";

export const caption: Tool = (map, place) => {
  place.className = "caption";
  const { nodes, edges, summary, metadata: { undrawn_nodes } } = map.source.about;
  const say = (): void => {
    const { isSettled, failure, degree } = map.shown;
    const parts = [
      CAPTION.first, CAPTION.nodes(nodes), CAPTION.edges(edges),
      // A summary map has no node to draw, and says why.
      ...(summary > 0 ? [CAPTION.merged(summary)] : undrawn_nodes > 0 ? [CAPTION.tooSmall(undrawn_nodes)] : []),
      ...(degree === null ? [] : [CAPTION.tooMany(degree)]),
      ...(failure !== undefined ? [CAPTION.failed] : isSettled ? [] : [CAPTION.loading]),
    ];
    const text = parts.join(" · ");
    if (place.textContent !== text) place.textContent = text;
  };
  say();
  return map.on(say);
};
