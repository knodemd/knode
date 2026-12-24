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

- **Node.js 22 or newer.** It uses `node:wasi`, which Node marks as experimental and says so when it
  starts. There is no build for browsers yet.
- **One program at a time, and you take care of it.** Do not open here a space that Knode or another
  program is using, nor open it there until you `close()` it here: WebAssembly has no file locks that
  they see, and two programs writing at once can damage the space. A space that is in use is refused
  with the code `busy` when it is opened here, but nothing stops Knode from opening it later. To work
  with a space Knode is using, connect to Knode with its [MCP server](https://knode.md/docs).
- A program that ends without `close()` leaves a folder `knode.db.lock` in the space. Remove it when
  no program uses the space.
- **Calls are synchronous**, as SQLite is.
- It sees only the folder the space is in, not the rest of the disk.
- Not here yet: attachments, search by meaning, canvases, spaces' folders and permissions. They are
  kept as they are in the spaces you write to.
- Failures are `KnodeError`, with a `code`.

## Licence

[Apache 2.0](https://github.com/knodemd/knode/blob/main/LICENSE). Knode is a trademark: see the
[brand licence](https://github.com/knodemd/knode/blob/main/BRAND-LICENSE.md).
