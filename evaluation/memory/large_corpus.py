#!/usr/bin/env python3
"""Make the larger corpus: the small one among 24 other projects, with a few long session logs.

Everything is invented and made from a fixed seed, so the corpus and its hash never change.
"""
import argparse
import random
import shutil
from pathlib import Path

NAMES = ("atlas beacon cedar delta ember fjord garnet harbor indigo juniper kestrel lumen maple "
         "nimbus orchid pepper quartz raven saffron tundra umber violet willow zephyr").split()
KINDS = ["billing service", "mobile app", "search index", "reporting tool", "chat bot",
         "warehouse sync", "photo archive", "booking site"]
STORES = ["Postgres", "SQLite", "Redis", "DynamoDB", "flat files", "MySQL"]
WHY = ["the team already runs it", "backups are simple", "the data fits on one machine",
       "two regions write at once", "queries are mostly by key", "the licence allows it",
       "reports need joins", "the previous one lost writes under load"]
WORK = ["reviewed the error budget", "renamed the staging buckets", "paired on the import job",
        "wrote the rollback steps", "measured cold starts", "cleaned up feature flags",
        "moved secrets to the vault", "split the nightly job in two", "updated the on-call guide",
        "removed an unused endpoint", "checked the access logs", "drafted the migration notes"]
NEXT = ["load test the import", "ask for a security review", "write the public changelog",
        "rotate the signing key", "validate the restore", "remove the old queue"]
# What the `buried` task asks for. It is said once, inside a long log.
BURIED = ("Kestrel's export job timed out because the proxy closes idle connections after 75 seconds. "
          "We set the keep-alive to 40 seconds, and it has to stay under the proxy's limit.")


def sentence(rng, name):
    return f"{rng.choice(['We', 'The team', 'Two of us'])} {rng.choice(WORK)} for {name}, since {rng.choice(WHY)}."


def write(folder, title, *lines):
    (folder / f"{title}.md").write_text("\n".join([f"# {title}", *lines]) + "\n", encoding="utf-8")


def make(target, small):
    shutil.copytree(small, target)
    rng = random.Random(192)
    for number, name in enumerate(NAMES):
        key = f"Project key: {name}"
        now, before = rng.sample(STORES, 2)
        day = f"2026-{rng.randint(6, 10):02}-{rng.randint(1, 28):02}"
        sessions = [f"Session {name} {day}", f"Session {name} 2026-11-{number + 3:02}"]
        write(target, f"Project-{name}", key, f"Goal: a {rng.choice(KINDS)}.",
              f"Current decision: [[Storage-{name}]]", f"Latest source: [[{sessions[1]}]]",
              f"Deployment was {rng.choice(['verified on staging', 'verified in production', 'not tried yet'])}.",
              f"Next action: {rng.choice(NEXT)}.", *[sentence(rng, name) for _ in range(6)])
        write(target, f"Storage-{name}", key, "Status: Current", f"Use {now}: {rng.choice(WHY)}.",
              f"It replaces [[Storage-{name}-earlier]].", *[sentence(rng, name) for _ in range(8)])
        write(target, f"Storage-{name}-earlier", key, f"Status: Superseded by [[Storage-{name}]]",
              f"The first plan was {before}, because {rng.choice(WHY)}.",
              *[sentence(rng, name) for _ in range(6)])
        for index, title in enumerate(sessions):
            long = index == 1 and number % 6 == 4
            body = [sentence(rng, name) for _ in range(220 if long else 12)]
            if long and name == "kestrel":
                body.insert(150, BURIED)
            write(target, title, key, *body, f"The next task is to {rng.choice(NEXT)}.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", type=Path, help="A folder that does not exist yet")
    make(parser.parse_args().target, Path(__file__).resolve().parent / "corpus")
