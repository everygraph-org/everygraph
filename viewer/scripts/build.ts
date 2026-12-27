// SPDX-License-Identifier: Apache-2.0 OR MIT
// Builds dist/viewer.js, one ES module that needs nothing else, checks it and prints its size.
//   node scripts/build.ts        (in viewer/)

import { readFile } from "node:fs/promises";
import { gzipSync } from "node:zlib";
import { build } from "esbuild";
import { builtFaults, packageFaults } from "./faults.ts";

const { metafile } = await build({
  entryPoints: ["src/page/viewer.ts"],
  outfile: "dist/viewer.js",
  bundle: true,
  format: "esm",
  minify: true,
  target: "es2024",
  metafile: true,
  banner: { js: "// SPDX-License-Identifier: Apache-2.0 OR MIT" },
});
const faults = packageFaults(JSON.parse(await readFile("package.json", "utf8")) as object);
for (const [file, { imports, inputs }] of Object.entries(metafile.outputs)) {
  const text = await readFile(file, "utf8");
  faults.push(...builtFaults(file, text, imports.map(({ path }) => path), Object.keys(inputs)));
  console.log(`size: ${file} ${text.length} bytes, ${gzipSync(text).length} with gzip`);
}
for (const fault of faults) console.error(`FAILED: ${fault}`);
if (faults.length > 0) process.exit(1);
