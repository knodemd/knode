# Stress tests

Knode must be fast in a large space and never lose a write it said it made (#48). These are the
tests of both, how to repeat them and what they gave.

## No write is lost

[`tests/stress.rs`](../core/crates/knode-cli/tests/stress.rs) of `knode-cli` runs the real `knode`
program. Every write carries a word of its own. A write counts as made only when the program that
asked for it got an answer, and each one is looked for afterwards.

**Everybody writes at once**, in one space, for 20 seconds or as long as asked:

- four agents, each a `knode mcp` process, that write notes, add to the same three notes, attach
  files and link;
- two connections to Knode Service like the app's, that write notes and type in those same three;
- `knode import`, a new process for each note;
- two programs that open the space without the service, as `knode` does when it cannot run.

The agents and the app here only add to a note. Writing over a whole note from several programs at
once is tested in [`many_writers.rs`](../core/crates/knode-format/tests/many_writers.rs).

For the first quarter nobody kills Knode Service, and every write must succeed. After that it is
killed with `kill -9` about once a second, and the agents at times with a write on its way. The
programs without the service are killed all along.

**A disk that fails**: writes until they are refused, with a limit on the size of files that cuts
a write halfway, and on a small disk that is really full. **A read-only space** refuses writes and
takes them again once it can be written.

After each one everything is killed and the space is opened again. It checks that:

- SQLite's integrity check, the foreign keys and the full-text index are right;
- every write that was answered is there: text in its note, files with their content, links;
- no write is there twice, answered or not;
- one in twenty is found by search, and the space takes new writes.

```sh
cd core
# About a minute, as CI does on every change to the core.
cargo test -p knode-cli --test stress -- --ignored --nocapture --test-threads 1
# As long as wanted.
KNODE_STRESS_SECONDS=1800 cargo test -p knode-cli --test stress -- --ignored --nocapture \
    --test-threads 1 everybody
```

The full disk needs a small one, given in `KNODE_STRESS_SMALL_DISK`; without it that test says that
it did nothing. On macOS:

```sh
hdiutil create -size 24m -fs APFS -volname Small small.dmg
hdiutil attach -nobrowse -mountpoint "$PWD/small" small.dmg
KNODE_STRESS_SMALL_DISK="$PWD/small" cargo test -p knode-cli --test stress -- --ignored \
    --nocapture full
hdiutil detach small
```

On Linux: `sudo mount -t tmpfs -o size=24m,mode=777 tmpfs /mnt/small`.

### Results

Measured on 24 December 2026 on an Apple M5 (10 cores, 32 GB, macOS 27.0) in use by other builds,
with a debug build:

| Test | Time | Writes answered | Killed | Lost or made twice |
|---|---|---|---|---|
| Everybody at once, long | 20 min | 170,056, in 90,434 notes | service 929 times, agents 685, programs without the service 1,334 | **0** |
| Everybody at once, short | 20 s | 2,009 | service 19 times, programs without the service 28 | **0** |
| Files that cannot grow | 10 s | 290 before the first of 20 refused in a row | service once | **0** |
| Full disk (24 MB, APFS) | 5 s | 209 before the first of 20 refused in a row | service once | **0** |
| Read-only space | 1 s | 1, then 1 refused | service once | **0** |

In the long run 6,378 more writes had no answer, because the service or the agent was killed first.
An agent is told so, and to check before it tries again.

### What they found

Both fixed, with a test of their own in
[`tests/many_writers.rs`](../core/crates/knode-format/tests/many_writers.rs) of `knode-format`:

- **"database is locked"** for a write made while another program wrote. Transactions read before
  they wrote, and SQLite refuses those at once instead of waiting. Nothing was lost, since the
  write failed with an error.
- **"table folders already exists"** when several programs opened a space of an older version at
  once: each brought it up to date.

### What they do not show

- **A power cut.** `kill -9` stops a program, not the computer. With the setting Knode uses
  (`synchronous = NORMAL` with a write-ahead log), SQLite keeps the database whole after a power
  cut, but the last writes before it may be lost.
- **Sync between devices**, which has tests of its own.
- **Search by meaning**: the model is off here.
- Writers that never pause. SQLite does not queue those that wait for their turn, so a program that
  writes without a break makes the others slow, and one that waits for 5 seconds fails.

## Ten thousand notes in under 10 ms

[`tests/speed.rs`](../core/crates/knode-format/tests/speed.rs) of `knode-format` searches a space of
10,000 notes and 40,000 chunks with made-up vectors, 200 times in each way. CI fails when half of
the searches take 10 ms or more, three times in a row: a busy machine is slow for a while, and a slow
search always is. Hybrid search in a thousand notes has 20 ms there, because the machines of CI are
up to four times slower than the one below.

```sh
cd core
cargo test --release -p knode-format --test speed -- --ignored --nocapture
```

Measured on 24 December 2026 on an Apple M5 (10 cores, 32 GB, macOS 27.0) in use by other builds:

| Search | p50 | p95 |
|---|---|---|
| By words, found in one note | 0.05 ms | 0.27 ms |
| By words, found in a thousand notes | 1.6 ms | 6.5 ms |
| By meaning | 1.3 ms | 2.5 ms |
| Hybrid, words in one note | 1.3 ms | 4.7 ms |
| Hybrid, words in a thousand notes | 4.1 ms | 17 ms |
| By words, found in every note | 21 ms | 66 ms |

The last row is the most work a search by words can be: two words that every note has a dozen times,
so all the notes are ranked. It has no limit in CI. Embedding the query comes before a search by
meaning and is not in the table: see [Search evaluation](search-evaluation.md#ten-thousand-notes),
which has the measurements with real text.
