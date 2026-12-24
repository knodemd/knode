# @knodemd/knode

Read and write `.knode` spaces from Node.js. A space is a folder with notes in Markdown, the links
between them, who wrote each one, every version, and a full-text search: the
[open format](https://github.com/knodemd/format) of [Knode](https://knode.md).

It is the Rust library of Knode compiled to WebAssembly, so there is nothing to compile when you
install it.

```sh
npm install @knodemd/knode
```

It is not published yet: until then, build it from the
[repository](https://github.com/knodemd/knode/tree/main/libraries) with `build.sh`.

```js
import { Space } from "@knodemd/knode";

const ada = { name: "Ada" };
const space = Space.create("Garden.knode", "Garden");
const beds = space.createNode({ title: "Beds", body: "Tomato, then basil." }, ada);
space.createNode({ title: "Plan", body: "Dig the [[Beds]] in March." }, ada);

space.search("tom"); // [{ id, title: "Beds", snippet: "**Tomato**, then basil.", ... }]
space.links(beds.id); // [{ label: "mentioned in", title: "Plan", ... }]
space.close();
```

[`index.d.ts`](index.d.ts) has every call. Run [`example.js`](example.js) with `node example.js`.

## Good to know

- **Node.js 22.13 or newer, on macOS or Linux.** It uses `node:wasi` and `node:sqlite`, and Node may
  say when it starts that they are experimental. There is no build for browsers yet.
- **One program at a time.** While a space is open here, Knode and any other program that uses SQLite
  find it locked; `close()` it soon. A space that is open in another program is refused with the code
  `busy`. To work with a space Knode is using, connect to Knode with its
  [MCP server](https://knode.md/docs).
- **Do not open `knode.db` yourself while the space is open here**, with `fs` or another SQLite
  library in the same program: when a program closes a file, the system drops all its locks on it.
- The lock needs a disk with hard links and file locks, as any local one of macOS or Linux. Where
  hard links do not exist, such as exFAT, the space is refused. Do not use it on a network disk.
- A program that ends without `close()` loses nothing it had written, and its lock goes with it.
- **Calls are synchronous**, as SQLite is.
- It sees only the folder the space is in, not the rest of the disk.
- Not here yet: attachments, search by meaning, canvases, spaces' folders and permissions. They are
  kept as they are in the spaces you write to.
- Failures are `KnodeError`, with a `code`.

## Licence

[Apache 2.0](https://github.com/knodemd/knode/blob/main/LICENSE). Knode is a trademark: see the
[brand licence](https://github.com/knodemd/knode/blob/main/BRAND-LICENSE.md).
