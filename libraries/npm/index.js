// The Rust library of Knode, compiled to WebAssembly. WASI gives it the folder a space is in, and
// nothing else of the disk.

import { randomUUID } from "node:crypto";
import { existsSync, linkSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, statSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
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

/**
 * Takes `knode.db` for this program alone, with the locks every other program that uses SQLite
 * sees, and WebAssembly does not have. Answers with the function that lets it go.
 */
function lock(space) {
  const database = join(space, "knode.db");
  // Another name for the same file has the same locks, but a write-ahead log of its own: closing
  // it can never touch the log the library is writing.
  const name = join(space, `.knode.db-${randomUUID()}`);
  let db;
  try {
    linkSync(database, name);
    db = new DatabaseSync(name);
    db.exec("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT");
    if (statSync(name).ino !== statSync(database).ino) {
      // Whoever has the space took this name for one left behind, and SQLite made an empty file.
      throw Object.assign(new Error("the space is in use"), { errcode: 5 });
    }
  } catch (error) {
    db?.close();
    // With the database there, what is missing is the name: whoever has the space removed it.
    if ((error.code === "ENOENT" || error.code === "ENOTDIR") && !existsSync(database)) {
      throw new KnodeError("not-a-space", `${space} is not a space`);
    }
    if (error.errcode === 5 || error.code === "ENOENT") {
      throw new KnodeError("busy", `${space} is open in another program, or already here`);
    }
    throw new KnodeError("storage", `cannot lock ${space}: ${error.message}`);
  } finally {
    // The lock is on the open file, not on its name.
    for (const end of ["", "-wal", "-journal"]) rmSync(name + end, { force: true });
  }
  // Names left by programs that ended while they took the lock.
  for (const left of readdirSync(space)) {
    if (left.startsWith(".knode.db-")) rmSync(join(space, left), { force: true });
  }
  return () => db.close();
}

/**
 * A function that calls the library, which sees `folder` as `/spaces`. Files called `knode.db` that
 * the library closes go to `kept`: the system forgets every lock a program has on a file when the
 * program closes it once, however many times it has it open.
 */
function start(folder, kept) {
  const wasi = new WASI({ version: "preview1", preopens: folder ? { "/spaces": folder } : {} });
  const { path_open, fd_close } = wasi.wasiImport;
  const databases = new Set();
  const imports = {
    ...wasi.wasiImport,
    path_open(at, look, path, size, ...rest) {
      const result = path_open(at, look, path, size, ...rest);
      const { buffer } = instance.exports.memory;
      if (result === 0 && decoder.decode(new Uint8Array(buffer, path, size)).endsWith("knode.db")) {
        databases.add(new DataView(buffer).getUint32(rest.at(-1), true));
      }
      return result;
    },
    fd_close(file) {
      if (!kept || !databases.delete(file)) return fd_close(file);
      kept.push(() => fd_close(file));
      return 0;
    },
  };
  const instance = new WebAssembly.Instance(module, { wasi_snapshot_preview1: imports });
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
  #release;

  constructor(method, path, args) {
    const full = resolve(path);
    let folder;
    try {
      folder = realpathSync(dirname(full));
    } catch {
      throw new KnodeError("not-a-space", `the folder ${dirname(full)} does not exist`);
    }
    const inside = { path: `/spaces/${basename(full)}` };
    if (method === "create") {
      // Made where nobody looks, so nobody opens it before it has its lock.
      const draft = `.knode-${randomUUID()}`;
      const call = start(folder);
      try {
        const path = existsSync(full) ? inside.path : `/spaces/${draft}/${basename(full)}`;
        call("close", { space: call("create", { path, ...args }) });
        renameSync(join(folder, draft, basename(full)), full);
      } finally {
        rmSync(join(folder, draft), { recursive: true, force: true });
      }
    }
    const unlock = lock(full);
    const kept = [];
    this.#release = () => {
      this.#release = () => {};
      // In this order: closing one of these files drops the lock, which by then may be another
      // thread's.
      for (const close of kept) close();
      unlock();
    };
    try {
      // Nobody else has the space, so this is from a program that ended without closing it.
      rmSync(join(full, "knode.db.lock"), { recursive: true, force: true });
      this.#call = start(folder, kept);
      this.#space = this.#call("open", inside);
    } catch (error) {
      this.#release();
      throw error;
    }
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
    this.#release();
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
