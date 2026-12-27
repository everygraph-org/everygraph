// SPDX-License-Identifier: Apache-2.0 OR MIT
// Fails when a file of src/ imports what the table of ADR 0041 does not give its module.
//   node scripts/check_borders.ts        (in viewer/)

import { readdirSync, readFileSync } from "node:fs";
import { borderFaults } from "./faults.ts";

const files = new Map(readdirSync("src", { recursive: true, encoding: "utf8" })
  .filter((file) => file.endsWith(".ts")).map((file) => [file, readFileSync(`src/${file}`, "utf8")]));
const faults = borderFaults(files);
for (const fault of faults) console.error(`FAILED: ${fault}`);
if (faults.length > 0) process.exit(1);
console.log(`ok: the imports of ${files.size} files stay inside the borders of their modules`);
