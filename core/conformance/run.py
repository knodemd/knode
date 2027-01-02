#!/usr/bin/env python3
"""Runs the conformance suite against an implementation of the .knode format.

    python3 conformance/run.py [--only TEXT] [--all] [--known ID] [-v] -- COMMAND [ARGUMENT ...]

COMMAND is an adapter: a small program that reads one JSON request on each line of its standard
input and answers each with one line of JSON. conformance/README.md describes it. Python 3.9 or
newer, with nothing to install.
"""

import argparse
import json
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
PEOPLE = {
    "ada": {"kind": "person", "actor": "Ada", "session": "", "source": ""},
    "claude": {
        "kind": "agent",
        "actor": "claude-code",
        "session": "session-1",
        "source": "~/Developer/garden",
    },
}


class Failed(Exception):
    pass


class Unsupported(Exception):
    pass


def filled(value, names):
    """`value` with ${names} replaced, {"repeat": ...} written out."""
    if isinstance(value, str):
        whole = re.fullmatch(r"\$\{(\w+)\}", value)
        if whole:
            return names[whole[1]]
        return re.sub(r"\$\{(\w+)\}", lambda m: str(names[m[1]]), value)
    if isinstance(value, list):
        return [filled(item, names) for item in value]
    if isinstance(value, dict):
        if set(value) == {"repeat"}:
            return "".join(text * times for text, times in value["repeat"])
        return {key: filled(item, names) for key, item in value.items()}
    return value


def difference(want, got, at="answer"):
    """Where `got` lacks what is wanted: objects may have more fields, lists may not have more
    items."""
    if isinstance(want, dict) and isinstance(got, dict):
        for key, value in want.items():
            if key not in got:
                return f"{at}.{key} is missing"
            found = difference(value, got[key], f"{at}.{key}")
            if found:
                return found
        return None
    if isinstance(want, list) and isinstance(got, list):
        if len(want) != len(got):
            return f"{at} has {len(got)} items, not {len(want)}: {json.dumps(got)[:300]}"
        for index, (a, b) in enumerate(zip(want, got)):
            found = difference(a, b, f"{at}[{index}]")
            if found:
                return found
        return None
    if isinstance(want, bool) != isinstance(got, bool) or want != got:
        return f"{at} is {json.dumps(got)[:300]}, not {json.dumps(want)[:300]}"
    return None


class Case:
    def __init__(self, case, command, folder):
        self.case = case
        self.names = {}
        self.source = None
        self.folder = folder
        self.packages = {"first": folder / "New.knode"}
        if "space" in case:
            self.source = self.fixture("first", case["space"])
        self.adapter = subprocess.Popen(
            command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8"
        )

    def fixture(self, name, space):
        """Copies a space of the suite, as the one a case calls `name`."""
        source = (HERE / "spaces" / f"{space}.knode").resolve()
        # Apart from the others: a case may open the same space twice.
        self.packages[name] = self.folder / name / source.name
        shutil.copytree(source, self.packages[name])
        return source

    def run(self):
        try:
            for number, step in enumerate(self.case["steps"], 1):
                try:
                    self.step(filled(step, self.names))
                except (Failed, sqlite3.Error, OSError, KeyError, ValueError) as error:
                    raise Failed(f"step {number}, {next(iter(step))}: {error}") from error
        finally:
            try:
                self.adapter.stdin.close()
            except OSError:
                pass  # It ended before.
            self.adapter.wait()
            self.adapter.stdout.close()

    def step(self, step):
        self.package = self.packages.setdefault(
            step.get("in", "first"), self.folder / f"{step.get('in')}.knode"
        )
        if "op" in step:
            self.operation(step)
        elif "sql" in step:
            with self.database() as db:
                rows = [list(row) for row in db.execute(step["sql"])]
            if "as" in step:
                self.names[step["as"]] = rows[0][0]
            if "rows" in step and rows != step["rows"]:
                raise Failed(f"rows are {json.dumps(rows)[:400]}, not {json.dumps(step['rows'])}")
        elif "refused" in step:
            self.refused(step["refused"])
        elif "schema" in step:
            self.schema()
        elif "manifest" in step:
            manifest = json.loads((self.package / "manifest.json").read_text(encoding="utf-8"))
            self.expect(step["manifest"], manifest, "manifest.json")
        elif "file" in step:
            if (self.package / step["file"]).exists() != step["exists"]:
                raise Failed(f"{step['file']} {'is missing' if step['exists'] else 'exists'}")
        elif "put" in step:
            file = self.package / step["put"]
            file.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(HERE / step["from"], file)
        elif "remove" in step:
            (self.package / step["remove"]).unlink()
        elif "exported" in step:
            self.exported(step)
        elif "unchanged" in step:
            for name in ("manifest.json", "knode.db"):
                if (self.package / name).read_bytes() != (self.source / name).read_bytes():
                    raise Failed(f"{name} changed")
        else:
            raise Failed(f"unknown step {step}")

    def expect(self, want, got, at="answer"):
        found = difference(want, got, at)
        if found:
            raise Failed(found)

    def operation(self, step):
        request = {k: v for k, v in step.items() if k not in ("want", "error", "as", "space")}
        if step["op"] in ("open", "create"):
            if "space" in step:
                self.fixture(step["in"], step["space"])
                self.package = self.packages[step["in"]]
            request["path"] = str(self.package)
        if step["op"] == "export":
            request["path"] = str(self.folder / "exported")
        request["by"] = request.get("by", "ada")
        for key in ("by", "created_by", "updated_by"):
            if key in request:
                request[key] = PEOPLE[request[key]]
        self.adapter.stdin.write(json.dumps(request, ensure_ascii=False) + "\n")
        self.adapter.stdin.flush()
        line = self.adapter.stdout.readline()
        if not line:
            raise Failed(f"{step['op']}: the adapter ended without an answer")
        answer = json.loads(line)
        if not isinstance(answer, dict):
            raise Failed(f"{step['op']}: the answer is not an object: {line.strip()[:300]}")
        error = answer.get("error")
        if error == "unsupported":
            raise Unsupported(step["op"])
        if error != step.get("error"):
            detail = answer.get("message", "")
            raise Failed(
                f"{step['op']} answered {error or 'without an error'} {detail}".rstrip()
                + (f", not {step['error']}" if "error" in step else "")
            )
        self.expect(step.get("want", {}), answer)
        if "as" in step:
            self.names[step["as"]] = answer["id"]

    def exported(self, step):
        """A file of the folder `export` wrote: its whole text, or what it has and has not."""
        file = self.folder / "exported" / step["exported"]
        if file.is_file() != step.get("exists", True):
            raise Failed(f"{step['exported']} {'exists' if file.is_file() else 'is missing'}")
        if not file.is_file():
            return
        text = file.read_text(encoding="utf-8")
        if "text" in step and text != step["text"]:
            raise Failed(f"{step['exported']} is {text[:400]!r}")
        for part in step.get("has", []):
            if part not in text:
                raise Failed(f"{step['exported']} lacks {part!r}: {text[:400]!r}")
        for part in step.get("lacks", []):
            if part in text:
                raise Failed(f"{step['exported']} has {part!r}: {text[:400]!r}")

    def database(self):
        """The database as another program sees it."""
        db = sqlite3.connect(self.package / "knode.db", isolation_level=None, timeout=5)
        db.execute("PRAGMA foreign_keys = ON")
        return Closing(db)

    def refused(self, statements):
        with self.database() as db:
            for sql in statements:
                db.execute("BEGIN")
                try:
                    db.execute(sql)
                except sqlite3.IntegrityError:
                    continue
                finally:
                    db.execute("ROLLBACK")
                raise Failed(f"was not refused: {sql}")

    def schema(self):
        """Everything of schema.json is there. A later schema version may have more (section 13)."""
        want = json.loads((HERE / "schema.json").read_text(encoding="utf-8"))
        with self.database() as db:
            version = db.execute("PRAGMA user_version").fetchone()[0]
            if version < want["schema"]:
                raise Failed(f"schema version {version}, not {want['schema']}")
            for table, columns in want["columns"].items():
                sql = 'SELECT name, type, "notnull", pk FROM pragma_table_info(?)'
                got = [list(row) for row in db.execute(sql, [table])]
                missing = [column for column in columns if column not in got]
                if missing:
                    raise Failed(f"{table} lacks the columns {missing}")
            names = {name for (name,) in db.execute("SELECT name FROM sqlite_schema")}
            missing = sorted(set(want["indexes"] + want["triggers"]) - names)
            if missing:
                raise Failed(f"the schema lacks {missing}")


class Closing:
    """sqlite3's own `with` ends a transaction; this one closes the connection."""

    def __init__(self, db):
        self.db = db

    def __enter__(self):
        return self.db

    def __exit__(self, *_):
        self.db.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--only", default="", help="run the cases whose id contains this text")
    parser.add_argument("--all", action="store_true", help="fail when a case is skipped")
    parser.add_argument(
        "--known", action="append", default=[], metavar="ID", help="a case known to fail, reported if it passes"
    )
    parser.add_argument("-v", "--verbose", action="store_true", help="name every case")
    parser.add_argument("command", nargs="+", help="the adapter")
    options = parser.parse_args()

    cases = [
        case
        for file in sorted((HERE / "cases").glob("*.json"))
        for case in json.loads(file.read_text(encoding="utf-8"))
    ]
    unknown = sorted(set(options.known) - {case["id"] for case in cases})
    if unknown:
        parser.error(f"--known: no case is called {', '.join(unknown)}")
    cases = [case for case in cases if options.only in case["id"]]
    if not cases:
        parser.error(f"--only: no case has {options.only!r} in its id")

    counts = {"passed": 0, "known": 0, "skipped": 0, "failed": 0}
    for case in cases:
        note = ""
        with tempfile.TemporaryDirectory() as folder:
            try:
                Case(case, options.command, Path(folder)).run()
                result = "passed"
            except Unsupported as operation:
                result, note = "skipped", f"the adapter has no {operation}"
            except Failed as error:
                result, note = "failed", str(error)
        if case["id"] in options.known:
            if result == "failed":
                result = "known"
            elif result == "passed":
                result, note = "failed", "passes now: remove it from the known ones"
        counts[result] += 1
        if result == "failed" or options.verbose:
            print(f"{result:8} {case['id']} (section {case['spec']}) {note}".rstrip())
    print(", ".join(f"{count} {result}" for result, count in counts.items()))
    sys.exit(bool(counts["failed"] or (options.all and counts["skipped"])))


if __name__ == "__main__":
    main()
