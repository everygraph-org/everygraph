// SPDX-License-Identifier: Apache-2.0 OR MIT
// viewer.html: the map that its address names (`?map=`), or one that the user chooses.

import { FOLDER, NO_MAP } from "../words.ts";
import { sayInstead, show } from "./show.ts";

const place = document.body;
const from = new URLSearchParams(location.search).get("map");
const isFolder = location.protocol === "file:";
if (!from || isFolder) {
  const choose = (file: File): void => void show(place, file, { choose });
  sayInstead(place, isFolder ? FOLDER : NO_MAP, { choose });
} else {
  void show(place, from);
}
