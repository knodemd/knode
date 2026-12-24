// The Rust library of Knode, compiled to WebAssembly. WASI gives it the folder a space is in, and
// nothing else of the disk.

import { existsSync, readFileSync, realpathSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { WASI } from "node:wasi";

const module = new WebAssembly.Module(readFileSync(new URL("./knode.wasm", import.meta.url)));
const decoder = new TextDecoder();
const encoder = new TextEncoder();

export class KnodeError extends Error {
  constructor(code, message) {
    super(message);
    this.name = "KnodeError";
    this.code = code;
  }
}

/** A function that calls the library, which sees `folder` as `/spaces`. */
function start(folder) {
  const wasi = new WASI({ version: "preview1", preopens: folder ? { "/spaces": folder } : {} });
  const instance = new WebAssembly.Instance(module, wasi.getImportObject());
  wasi.initialize(instance);
  const { memory, knode_alloc, knode_call, knode_free } = instance.exports;
  return (method, args) => {
    const request = encoder.encode(JSON.stringify({ method, ...args }));
    const at = knode_alloc(request.length);
    new Uint8Array(memory.buffer, at, request.length).set(request);
    const out = knode_call(at, request.length);
    const size = new DataView(memory.buffer).getUint32(out, true);
    const answer = JSON.parse(decoder.decode(new Uint8Array(memory.buffer, out + 4, size)));
    knode_free(out, size + 4);
    if (answer.error) throw new KnodeError(answer.error.code, answer.error.message);
    return answer.ok;
  };
}

let text;

export function plainText(markdown) {
  text ??= start();
  return text("plainText", { markdown });
}

export function wikiLinks(markdown) {
  text ??= start();
  return text("wikiLinks", { markdown });
}

export class Space {
  #call;
  #space;

  constructor(method, path, args) {
    const full = resolve(path);
    let folder;
    try {
      folder = realpathSync(dirname(full));
    } catch {
      throw new KnodeError("not-a-space", `the folder ${dirname(full)} does not exist`);
    }
    // The locks of WebAssembly and of other programs do not see each other. SQLite keeps this file
    // while another program has the space open.
    if (existsSync(join(full, "knode.db-shm"))) {
      throw new KnodeError("busy", `${full} is open in another program, or was not closed well`);
    }
    this.#call = start(folder);
    this.#space = this.#call(method, { path: `/spaces/${basename(full)}`, ...args });
  }

  static create(path, name) {
    return new Space("create", path, { name });
  }

  static open(path) {
    return new Space("open", path);
  }

  #ask(method, args) {
    return this.#call(method, { space: this.#space, ...args });
  }

  close() {
    this.#ask("close");
  }

  info() {
    return this.#ask("info");
  }

  node(id) {
    return this.#ask("node", { id });
  }

  recent(limit = 20) {
    return this.#ask("recent", { limit });
  }

  search(query, limit = 20) {
    return this.#ask("search", { query, limit });
  }

  links(id) {
    return this.#ask("links", { id });
  }

  history(id) {
    return this.#ask("history", { id });
  }

  createNode(node, by) {
    return this.#ask("createNode", { node, by });
  }

  updateNode(id, changes, by) {
    return this.#ask("updateNode", { id, changes, by });
  }

  setProperties(id, properties, by) {
    this.#ask("setProperties", { id, properties, by });
  }

  deleteNode(id, by) {
    this.#ask("deleteNode", { id, by });
  }

  restore(id, version, by) {
    return this.#ask("restore", { id, version, by });
  }

  link(from, kind, to, by) {
    this.#ask("link", { from, kind, to, by });
  }

  unlink(from, kind, to, by) {
    return this.#ask("unlink", { from, kind, to, by });
  }
}
