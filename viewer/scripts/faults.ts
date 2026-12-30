// SPDX-License-Identifier: Apache-2.0 OR MIT
// The rules of ADR 0041 on the package, on what it builds and on the borders of its modules.
// Each function lists what breaks them.

/** What each directory of src/ may import; words.ts, the sentences, may be imported by all. */
const MAY_IMPORT: Readonly<Record<string, readonly string[]>> = {
  format: [],
  source: ["format"],
  view: [],
  load: ["format", "source", "view"],
  links: ["format", "source"],
  scene: ["format", "view", "links"],
  draw: ["scene", "view"],
  core: ["format", "source", "view", "load", "links", "scene", "draw"],
  tools: ["core", "view", "source"],
  page: ["format", "source", "view", "load", "links", "core", "tools"],
};

/** An import of a value or a type, one that is exported again, and a dynamic one. */
const IMPORT = /(?:^(?:import|export)\b(?:[^;"'`]*\bfrom)?|\bimport\()\s*["']([^"']+)["']/gm;

/** `files` gives the text of each source file by its path from src/. */
export function borderFaults(files: ReadonlyMap<string, string>): string[] {
  const faults: string[] = [];
  for (const [file, text] of files) {
    const module = file.split("/")[0]!;
    const allowed = MAY_IMPORT[module];
    if (allowed === undefined) {
      if (file !== "words.ts") faults.push(`${file}: no module ${module} in the table of ADR 0041`);
      continue;
    }
    for (const [, path] of text.matchAll(IMPORT)) {
      const to = new URL(path!, `src:///${file}`).pathname.slice(1);
      const target = to.split("/")[0]!;
      if (!path!.startsWith(".") || !files.has(to)) faults.push(`${file} imports ${path}, which is no file of src/`);
      else if (to !== "words.ts" && target !== module && !allowed.includes(target)) {
        faults.push(`${file} imports ${path}: ${module} may import ${allowed.join(", ") || "no other module"}`);
      }
    }
  }
  return faults;
}

export function packageFaults(manifest: object): string[] {
  return ["dependencies", "peerDependencies", "optionalDependencies", "bundledDependencies"]
    .filter((key) => key in manifest).map((key) => `package.json has ${key}: the viewer has no runtime dependency`);
}

/** Words of one field of use: the map is of any graph, so the viewer has none of them. */
const FIELD_WORDS =
  /\b(?:account|address|bank|blockchain|citation|coin|gene|patient|payment|protein|token|transaction|transfer|wallet)(?:e?s)?\b/gi;
/** What makes a page load something: an address with a scheme or a host, in a string. The one of SVG is a name, which every such file has. */
const LOADED = /["'`(](?!http:\/\/www\.w3\.org\/2000\/svg["'`])(?:https?:|wss?:)?\/\/[^"'`)\s]+/g;

/** `imports` are those that stay in a built file, `inputs` the files that it was made of. */
export function builtFaults(
  file: string, text: string, imports: readonly string[], inputs: readonly string[],
): string[] {
  return [
    ...imports.map((path) => `${file} imports ${path}`),
    ...inputs.filter((path) => path.includes("node_modules")).map((path) => `${file} holds code of ${path}`),
    ...(text.match(LOADED) ?? []).map((address) => `${file} has the address ${address.slice(1)}`),
    ...(text.match(FIELD_WORDS) ?? []).map((word) => `${file} has "${word}", a word of one field`),
  ];
}
