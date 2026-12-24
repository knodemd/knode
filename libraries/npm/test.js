import assert from "node:assert/strict";
import { cpSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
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

test("refuses a space in use, in this program and in another", () => {
  const path = join(folder, "Busy.knode");
  const space = Space.create(path, "Busy");
  assert.throws(() => Space.open(path), { code: "storage" });
  space.close();
  const db = new DatabaseSync(join(path, "knode.db"));
  db.prepare("SELECT count(*) FROM nodes").get();
  assert.throws(() => Space.open(path), { code: "busy" });
  db.close();
  Space.open(path).close();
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
