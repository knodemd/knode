// node example.js [path of a new space]

import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Space } from "./index.js";

const path = process.argv[2] ?? join(mkdtempSync(join(tmpdir(), "knode-")), "Garden.knode");
const ada = { name: "Ada" };

const space = Space.create(path, "Garden");
const beds = space.createNode({ title: "Beds", body: "Tomato, then basil.", tags: ["garden"] }, ada);
space.createNode({ title: "Plan", body: "Dig the [[Beds]] in March." }, ada);

for (const hit of space.search("tom")) console.log(`${hit.title}: ${hit.snippet}`);
for (const link of space.links(beds.id)) console.log(`Beds is ${link.label} ${link.title}`);
space.close();
console.log(path);
