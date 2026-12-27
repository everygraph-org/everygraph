// SPDX-License-Identifier: Apache-2.0 OR MIT
// Builds what the viewer is, checks it and prints its size:
// - dist/viewer.js, one ES module, with the two fonts and their licences in dist/fonts/;
// - dist/viewer.html, one page that holds everything.
//   node scripts/build.ts        (in viewer/)

import { cp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { gzipSync } from "node:zlib";
import { build, type BuildResult } from "esbuild";
import { builtFaults, packageFaults } from "./faults.ts";

const SYSTEM = "../design/system";
const FONTS = [
  { family: "Inter", weight: "100 900", file: "InterVariable.woff2" },
  { family: "JetBrains Mono", weight: "400", file: "JetBrainsMono-Regular.woff2" },
];
const LICENCES = ["Inter-LICENSE.txt", "JetBrainsMono-OFL.txt"];
const BANNER = "// SPDX-License-Identifier: Apache-2.0 OR MIT";
const text = (path: string): Promise<string> => readFile(path, "utf8");

await rm("dist", { recursive: true, force: true });
await mkdir("dist/fonts", { recursive: true });
for (const file of [...FONTS.map(({ file }) => file), ...LICENCES]) await cp(`${SYSTEM}/fonts/${file}`, `dist/fonts/${file}`);

const options = { bundle: true, minify: true, target: "es2024", metafile: true, write: false } as const;
const worker = await build({ ...options, entryPoints: ["src/load/worker.ts"], format: "iife" });
// The variables of the page belong here to the element that has the map.
const css = (await text(`${SYSTEM}/tokens.css`)).replaceAll(":root", ":host") + (await text("src/viewer.css"));
const style = await build({ ...options, stdin: { contents: css, loader: "css" } });

type Built = BuildResult<{ metafile: true; write: false }>;
const code = (entry: string, fonts: readonly string[]): Promise<Built> => build({
  ...options,
  entryPoints: [entry],
  format: "esm",
  define: {
    WORKER_SCRIPT: JSON.stringify(worker.outputFiles[0]!.text),
    STYLE: JSON.stringify(style.outputFiles[0]!.text),
    FONTS: JSON.stringify(FONTS.map(({ family, weight }, i) => ({ family, weight, from: fonts[i] }))),
  },
  banner: { js: BANNER },
});

const faults = packageFaults(JSON.parse(await text("package.json")) as object);
/** The code of a built file, checked; the fonts are no code, and are put in later. */
async function checked(file: string, entry: string, fonts: readonly string[]): Promise<string> {
  const { metafile, outputFiles } = await code(entry, fonts);
  const { imports } = Object.values(metafile.outputs)[0]!;
  const inputs = [...Object.keys(metafile.inputs), ...Object.keys(worker.metafile.inputs)];
  const built = outputFiles[0]!.text;
  faults.push(...builtFaults(file, built, imports.map(({ path }) => path), inputs));
  console.log(`size: the code of ${file} ${built.length} bytes, ${gzipSync(built).length} with gzip`);
  return built;
}

const module = await checked("dist/viewer.js", "src/page/viewer.ts", FONTS.map(({ file }) => `fonts/${file}`));
await writeFile("dist/viewer.js", module);

const fonts = await Promise.all(FONTS.map(({ file }) => readFile(`${SYSTEM}/fonts/${file}`)));
console.log(`size: the fonts ${fonts.reduce((sum, { length }) => sum + length, 0)} bytes`);
const alone = await checked("dist/viewer.html", "src/page/alone.ts", FONTS.map((_, i) => `FONT_${i}`));
const licences = await Promise.all(LICENCES.map((file) => text(`${SYSTEM}/fonts/${file}`)));
let page = await text("src/page/viewer.html");
for (const [mark, part] of [
  // What ends the element inside a string would end it here.
  ["/* CODE */", alone.replaceAll("</script", "<\\/script")], ["/* LICENCES */", licences.join("\n")],
  ...fonts.map((font, i) => [`FONT_${i}`, `data:font/woff2;base64,${font.toString("base64")}`]),
] as [string, string][]) page = page.replace(mark, () => part);
await writeFile("dist/viewer.html", page);

for (const fault of faults) console.error(`FAILED: ${fault}`);
if (faults.length > 0) process.exit(1);
