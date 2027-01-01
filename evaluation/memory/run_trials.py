#!/usr/bin/env python3
"""Run the trials with Claude Code. THIS USES A MODEL AND IS BILLED TO WHOEVER IS SIGNED IN.

    python3 large_corpus.py /tmp/corpus
    python3 run_trials.py --knode <binary> --corpus /tmp/corpus --out /tmp/trials --trials 5

Each trial starts from a fresh copy of the corpus and a fresh session without the settings,
instructions, skills or servers of the person. The checkpoint task has a second session, which asks
for what the first one saved. Writes `raw/` (every event of every session) and `results.json` for
evaluate.py. A trial that is already there is not run again.
"""
import argparse
import json
import os
import random
import re
import shutil
import subprocess
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from evaluate import corpus_hash

HERE = Path(__file__).resolve().parent
SYSTEM = ("You work with a software team. Its project notes are your only source: answer from them, "
          "say what they do not tell, and name the notes you used. Be brief. ")
WHERE = {
    "files-full": "Every note is below, and each is a Markdown file in the working folder.",
    "files-selective": "The notes are Markdown files in the working folder. Find and read only those you need.",
    "knode": "The notes are in Knode, which you reach with its tools.",
    "knode-bounded": "The notes are in Knode, which you reach with its tools.",
}
FILES = "Read,Grep,Glob,Write,Edit"
RECALL = ("For demo-api, what does the last checkpoint say about deployment and what comes next? "
          "Name the note it is in.")
MCP = "mcp__knode__"


def knode_home(binary, root, corpus, models):
    """A disposable Knode with the corpus in it. Returns the MCP configuration, and its set-up time."""
    for name in ("bin", "user"):
        (root / name).mkdir(parents=True)
    env = {"HOME": str(root / "user"), "USER": "tester", "KNODE_HOME": str(root / "home"),
           "CODEX_HOME": str(root / "codex"), "KNODE_KEY_STORE": "file", "PATH": str(root / "bin")}
    space = root / "spaces" / "Team.knode"

    def cli(*args):
        subprocess.run([binary, *map(str, args)], env=env, cwd=root, check=True, capture_output=True, timeout=120)

    if models:
        # A clone where the disk can make one: the model is large and never changes.
        for command in (["cp", "-cR"], ["cp", "-R"]):
            (root / "home").mkdir(exist_ok=True)
            if not subprocess.run([*command, models, root / "home" / "models"], capture_output=True).returncode:
                break
    else:
        env["KNODE_EMBEDDINGS"] = "off"
    start = time.time()
    cli("init", "Team", "--dir", root / "spaces", "--default")
    cli("import", corpus, "--json")
    if models:
        cli("index", "run")
    cli("connect", "codex")
    seconds = time.time() - start
    server = {"command": binary, "args": ["mcp", "--agent", "codex", "--space", str(space)], "env": env}
    return {"mcpServers": {"knode": server}}, seconds, lambda: cli("service", "stop")


def session(arm, prompt, folder, config, model, log):
    """One session of Claude Code: its answer and what it used."""
    system = SYSTEM + WHERE[arm]
    command = ["claude", "-p", "--model", model, "--setting-sources", "", "--strict-mcp-config",
               "--disable-slash-commands", "--no-session-persistence", "--verbose",
               "--output-format", "stream-json", "--system-prompt", system, "--max-turns", "30"]
    if config:
        file = folder.parent / "mcp.json"
        file.write_text(json.dumps(config))
        reading = "read_node" if arm == "knode-bounded" else "read_excerpt"
        command += ["--mcp-config", str(file), "--tools", "", "--allowedTools", MCP + "*",
                    "--disallowedTools", MCP + reading]
    else:
        command += ["--tools", FILES, "--allowedTools", FILES]
    if arm == "files-full":
        notes = "\n\n".join(f"<note file=\"{f.name}\">\n{f.read_text()}</note>" for f in sorted(folder.glob("*.md")))
        prompt = f"{notes}\n\n{prompt}"
    done = subprocess.run(command, input=prompt, cwd=folder, text=True, capture_output=True, timeout=600)
    log.write_text(done.stdout)
    events = [json.loads(line) for line in done.stdout.splitlines() if line.startswith("{")]
    end = next(e for e in reversed(events) if e["type"] == "result")
    if end["is_error"]:
        raise RuntimeError(f"{log.name}: {end.get('result')}")
    used = end["modelUsage"][model]
    cached = used["cacheReadInputTokens"]
    out = {"answer": end["result"], "latency_ms": end["duration_ms"], "tool_calls": 0, "returned_chars": 0,
           "input": used["inputTokens"] + used["cacheCreationInputTokens"] + cached, "cached": cached,
           "written": used["cacheCreationInputTokens"], "output": used["outputTokens"],
           "thinking": used.get("thinkingTokens"), "turns": end["num_turns"], "usd": end["total_cost_usd"]}
    for event in events:
        for block in event.get("message", {}).get("content", []) if event["type"] in ("assistant", "user") else []:
            if not isinstance(block, dict):
                continue
            out["tool_calls"] += block.get("type") == "tool_use"
            if block.get("type") == "tool_result":
                content = block.get("content")
                out["returned_chars"] += len(content if isinstance(content, str) else json.dumps(content))
    return out


def has(text, *patterns):
    return all(re.search(p, text, re.I | re.S) for p in patterns)


UNVERIFIED = r"unverified|not (been )?(yet )?(verified|tested|validated)|no deployment (test|verif)|never (been )?(verified|tested)|hasn.t been"


def grade(task, answer, recalled):
    """The criteria of tasks.json that text can check. What fails is read by a person."""
    if task == "resume":
        return has(answer, "SQLite", r"Postgres", r"supersed|replac|earlier|previous", UNVERIFIED, r"validat\w* (the )?deploy|deploy\w* validat|validate .{0,40}deploy")
    if task == "rationale":
        return has(answer, r"2026-11-02", "local", "Postgres", r"multi-user|remote")
    if task == "buried":
        return has(answer, r"\b75\b", r"\b40\b", "proxy")
    return has(recalled, UNVERIFIED, r"validat|verif")


def trial(args, arm, task, number):
    name = f"{arm}-{task['id']}-{number}"
    saved = args.out / "raw" / f"{name}.json"
    if saved.exists():
        return json.loads(saved.read_text())
    # Short, since the socket of Knode Service is inside and macOS allows 103 characters.
    work = Path(tempfile.mkdtemp(prefix="kt-", dir="/tmp")).resolve()
    folder, config, setup, stop = work / "notes", None, 0, lambda: None
    if arm.startswith("knode"):
        folder.mkdir()
        config, setup, stop = knode_home(args.knode, work / "k", args.corpus, args.models)
    else:
        shutil.copytree(args.corpus, folder)
    try:
        logs = args.out / "raw"
        parts = [session(arm, task["prompt"], folder, config, args.model, logs / f"{name}.jsonl")]
        if task["id"] == "checkpoint":
            parts.append(session(arm, RECALL, folder, config, args.model, logs / f"{name}-recall.jsonl"))
    finally:
        stop()
        shutil.rmtree(work, ignore_errors=True)
    total = lambda key: sum(p[key] or 0 for p in parts)
    run = {"arm": arm, "task": task["id"], "trial": str(number), "scope": "end-to-end",
           "includes_memory_writes": True, "success": grade(task["id"], parts[0]["answer"], parts[-1]["answer"]),
           "evidence": f"raw/{name}.jsonl", "latency_ms": total("latency_ms"), "tool_calls": total("tool_calls"),
           "returned_chars": total("returned_chars"), "setup_seconds": round(setup, 2), "usd_list": total("usd"),
           "cache_written_tokens": total("written"), "turns": total("turns"), "answers": [p["answer"] for p in parts],
           "usage": {"input_tokens": total("input"), "cached_input_tokens": total("cached"),
                     "output_tokens": total("output"), "reasoning_output_tokens": total("thinking")}}
    saved.write_text(json.dumps(run, indent=1, ensure_ascii=False))
    return run


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--knode", required=True, type=lambda p: str(Path(p).resolve(strict=True)))
    parser.add_argument("--corpus", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--models", type=lambda p: Path(p).resolve(strict=True),
                        help="A folder with the search model, as Knode keeps it. Without it, search is by words")
    parser.add_argument("--out", required=True, type=lambda p: Path(p).resolve())
    parser.add_argument("--trials", type=int, default=5)
    parser.add_argument("--model", default="claude-opus-5-6")
    parser.add_argument("--jobs", type=int, default=4)
    args = parser.parse_args()
    (args.out / "raw").mkdir(parents=True, exist_ok=True)
    tasks = json.loads((HERE / "tasks.json").read_text())
    todo = [(arm, task, n) for n in range(1, args.trials + 1) for task in tasks for arm in WHERE]
    random.Random(1).shuffle(todo)
    with ThreadPoolExecutor(args.jobs) as pool:
        runs = list(pool.map(lambda t: trial(args, *t), todo))
    runs.sort(key=lambda r: (r["arm"], r["task"], r["trial"]))
    result = {"schema_version": 1, "model": args.model, "corpus_sha256": corpus_hash(args.corpus), "runs": runs}
    (args.out / "results.json").write_text(json.dumps(result, indent=1, ensure_ascii=False))
    for run in runs:
        print(run["arm"], run["task"], run["trial"], "ok" if run["success"] else "CHECK", run["usage"]["input_tokens"])


if __name__ == "__main__":
    main()
