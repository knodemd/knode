import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { cpSync, linkSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { Worker } from "node:worker_threads";
import { KnodeError, plainText, Space, wikiLinks } from "./index.js";

const folder = mkdtempSync(join(tmpdir(), "knode-"));
after(() => rmSync(folder, { recursive: true }));
const ada = { name: "Ada" };
const suite = fileURLToPath(new URL("../../core/conformance/spaces/", import.meta.url));

test("writes a space that another program reads", () => {
  const path = join(folder, "Garden.knode");
  let space = Space.create(path, "Garden");
  const beds = space.createNode({ title: "Beds", body: "Tomato 🍅", properties: { mood: "good" } }, ada);
  const plan = space.createNode({ title: "Plan", body: "See [[Beds]]." }, { name: "bot", agent: true });
  assert.equal(space.node(beds.id).properties.mood, "good");
  assert.deepEqual(
    space.links(beds.id).map(({ label, id }) => [label, id]),
    [["mentioned in", plan.id]],
  );
  space.updateNode(beds.id, { title: "Raised beds" }, ada);
  assert.equal(space.node(plan.id).body, "See [[Raised beds]].");
  assert.equal(space.search("tom")[0].id, beds.id);
  space.deleteNode(beds.id, ada);
  assert.equal(space.node(beds.id), null);
  const [deleted] = space.history(beds.id);
  assert.equal(deleted.operation, "delete");
  assert.equal(space.restore(beds.id, deleted.number, ada).body, "Tomato 🍅");
  space.close();

  const db = new DatabaseSync(join(path, "knode.db"));
  assert.equal(db.prepare("PRAGMA integrity_check").get().integrity_check, "ok");
  assert.equal(db.prepare("PRAGMA journal_mode").get().journal_mode, "wal");
  assert.equal(db.prepare("SELECT count(*) AS n FROM nodes").get().n, 2);
  db.close();

  space = Space.open(path);
  assert.equal(space.info().count, 2);
  space.close();
});

test("brings an earlier space up to date, and refuses a newer one", () => {
  for (const name of ["schema-1", "invalid-format-1", "invalid-schema-newer"]) {
    cpSync(join(suite, `${name}.knode`), join(folder, `${name}.knode`), { recursive: true });
  }
  const space = Space.open(join(folder, "schema-1.knode"));
  assert.equal(space.info().name, "Garden");
  assert.equal(space.search("cafe")[0].title, "Plan");
  space.close();
  for (const name of ["invalid-format-1", "invalid-schema-newer"]) {
    assert.throws(
      () => Space.open(join(folder, `${name}.knode`)),
      (error) => error instanceof KnodeError && error.code === "unsupported",
    );
  }
});

/** Another program with a space open: it runs `code` with `db`, says so and waits to be killed. */
async function program(path, code) {
  const child = spawn(
    process.execPath,
    [
      "--no-warnings",
      "--input-type=module",
      "-e",
      `import { DatabaseSync } from "node:sqlite";
       import { Space } from ${JSON.stringify(new URL("./index.js", import.meta.url))};
       const path = ${JSON.stringify(path)};
       const ada = { name: "Ada" };
       ${code}
       console.log("ready");
       setInterval(() => {}, 1000);`,
    ],
    { stdio: ["ignore", "pipe", "inherit"] },
  );
  const [said] = await Promise.race([once(child.stdout, "data"), once(child, "exit")]);
  assert.equal(String(said), "ready\n");
  return async () => {
    child.kill("SIGKILL");
    await once(child, "exit");
  };
}

const native = 'const db = new DatabaseSync(path + "/knode.db"); db.prepare("SELECT count(*) FROM nodes").get();';
const busy = { code: "busy" };

function check(path, nodes) {
  const db = new DatabaseSync(join(path, "knode.db"));
  assert.equal(db.prepare("PRAGMA integrity_check").get().integrity_check, "ok");
  assert.equal(db.prepare("SELECT count(*) AS n FROM nodes").get().n, nodes);
  db.close();
  assert.deepEqual(
    readdirSync(path).filter((name) => name.startsWith(".knode") || name.endsWith(".lock")),
    [],
  );
}

/** Whether a program of its own, with the locks SQLite uses everywhere, can read or write. */
function shut(path) {
  for (const sql of ["SELECT count(*) FROM nodes", "DELETE FROM nodes"]) {
    const { stderr } = spawnSync(
      process.execPath,
      [
        "--no-warnings",
        "--input-type=module",
        "-e",
        `import { DatabaseSync } from "node:sqlite";
         new DatabaseSync(${JSON.stringify(join(path, "knode.db"))}).exec(${JSON.stringify(sql)});`,
      ],
      { encoding: "utf8" },
    );
    assert.match(stderr, /database is locked/);
  }
}

test("keeps other programs out while it has a space open", () => {
  const path = join(folder, "Mine.knode");
  let space = Space.create(path, "Mine");
  shut(path);
  assert.throws(() => Space.open(path), busy);
  shut(path);
  const ids = [];
  for (let n = 0; n < 100; n++) ids.push(space.createNode({ title: `Note ${n}`, body: "x".repeat(5000) }, ada).id);
  space.search("note");
  space.updateNode(ids[0], { title: "First" }, ada);
  space.deleteNode(ids[1], ada);
  space.history(ids[1]);
  assert.throws(() => space.node("wrong"));
  shut(path);
  space.close();
  space.close();
  check(path, 99);
  space = Space.open(path);
  shut(path);
  space.recent();
  shut(path);
  space.close();
  check(path, 99);
});

test("refuses a space another program has open", async () => {
  const path = join(folder, "Theirs.knode");
  Space.create(path, "Theirs").close();
  for (const code of [native, "const space = Space.open(path);"]) {
    const kill = await program(path, code);
    assert.throws(() => Space.open(path), busy);
    await kill();
    // What it left behind does not get in the way.
    const space = Space.open(path);
    space.createNode({ title: "After" }, ada);
    space.close();
  }
  check(path, 2);
});

test("a program that is killed loses nothing it had written", async () => {
  const path = join(folder, "Killed.knode");
  const kill = await program(
    path,
    `const space = Space.create(path, "Killed");
     for (let n = 0; n < 50; n++) space.createNode({ title: "Note " + n }, ada);`,
  );
  shut(path);
  await kill();
  const db = new DatabaseSync(join(path, "knode.db"));
  assert.equal(db.prepare("SELECT count(*) AS n FROM nodes").get().n, 50);
  db.exec("UPDATE nodes SET updated_at = updated_at");
  db.close();
  const space = Space.open(path);
  assert.equal(space.info().count, 50);
  space.close();
  check(path, 50);
});

// With the real Knode: KNODE=core/target/debug/knode npm test
test("threads and another program take turns, and leave nothing behind", async () => {
  const path = join(folder, "Threads.knode");
  Space.create(path, "Threads").close();
  linkSync(join(path, "knode.db"), join(path, ".knode.db-left"));
  // Threads share the locks of their program, so closing a file in one can drop those of another.
  const until = Date.now() + 4000;
  const code = `
    const { workerData, parentPort } = require("node:worker_threads");
    import(workerData.library).then(({ Space }) => {
      let done = 0;
      while (Date.now() < workerData.until) {
        let space;
        try { space = Space.open(workerData.path); } catch (error) { if (error.code !== "busy") throw error; continue; }
        for (let i = 0; i < 5; i++, done++) space.createNode({ title: "T" + workerData.me + " " + done }, { name: "Ada" });
        space.close();
      }
      parentPort.postMessage(done);
    });`;
  const library = new URL("./index.js", import.meta.url).href;
  const threads = [1, 2, 3].map((me) => new Worker(code, { eval: true, workerData: { me, path, until, library } }));
  const other = spawn(
    process.execPath,
    [
      "--no-warnings",
      "--input-type=module",
      "-e",
      `import { DatabaseSync } from "node:sqlite";
       while (Date.now() < ${until}) {
         let db;
         try {
           db = new DatabaseSync(${JSON.stringify(join(path, "knode.db"))});
           db.exec("CREATE TABLE IF NOT EXISTS other (text); BEGIN IMMEDIATE; INSERT INTO other VALUES (hex(randomblob(2000))); COMMIT");
         } catch (error) { if (error.errcode % 256 !== 5) throw error; }
         db?.close();
       }`,
    ],
    { stdio: "inherit" },
  );
  const written = await Promise.all(threads.map(async (thread) => (await once(thread, "message"))[0]));
  if (other.exitCode === null) await once(other, "exit");
  assert.equal(other.exitCode, 0);
  assert.ok(written.every((count) => count > 0), `each thread had a turn: ${written}`);
  check(
    path,
    written.reduce((all, count) => all + count, 0),
  );
});

test("Knode and this library take turns", { skip: !process.env.KNODE && "KNODE is not set" }, async (t) => {
  const path = join(folder, "Turns.knode");
  const notes = join(folder, "notes");
  mkdirSync(notes);
  for (let n = 0; n < 120; n++) writeFileSync(join(notes, `import-${n}.md`), `# Import ${n}\n\n${"y".repeat(3000)}`);
  // Knode Service keeps open the spaces it has used.
  const env = { ...process.env, KNODE_HOME: join(folder, "home"), KNODE_EMBEDDINGS: "off" };
  const service = spawn(resolve(process.env.KNODE), ["service", "run"], { env, stdio: "ignore" });
  t.after(() => service.kill());
  const knode = (...args) =>
    spawnSync(resolve(process.env.KNODE), ["--space", path, ...args], { encoding: "utf8", env });
  let space = Space.create(path, "Turns");
  const write = (from) => {
    for (let n = from; n < from + 100; n++) space.createNode({ title: `Mine ${n}`, body: "x".repeat(3000) }, ada);
  };
  write(0);
  assert.notEqual(knode("import", notes).status, 0);
  write(100);
  space.close();
  check(path, 200);
  const done = knode("import", notes);
  assert.equal(done.status, 0, done.stderr);
  assert.throws(() => Space.open(path), busy);
  service.kill("SIGKILL");
  await once(service, "exit");
  space = Space.open(path);
  write(200);
  space.close();
  check(path, 420);
});

test("names its errors", () => {
  const code = (action) => {
    try {
      action();
    } catch (error) {
      return error.code;
    }
  };
  assert.equal(code(() => Space.open(join(folder, "Nothing.knode"))), "not-a-space");
  assert.equal(code(() => Space.open(join(folder, "no", "Nothing.knode"))), "not-a-space");
  const space = Space.create(join(folder, "Errors.knode"), "Errors");
  assert.equal(code(() => space.createNode({ title: " " }, ada)), "invalid");
  assert.equal(code(() => space.deleteNode("01M5TZQ9000000000000000001", ada)), "not-found");
  space.close();
  assert.equal(code(() => space.info()), "invalid");
});

test("reads Markdown", () => {
  assert.equal(plainText("# Plan\n\nShip **it**."), "Plan\nShip it.");
  assert.deepEqual(wikiLinks("![[Beds#North|the beds]]"), [
    { destination: "Beds#North", label: "the beds", embed: true },
  ]);
});
