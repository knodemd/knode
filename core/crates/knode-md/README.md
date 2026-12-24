# knode-md

Reads the Markdown of [`.knode`](https://github.com/knodemd/format) notes: CommonMark with tables,
strikethrough, task lists, footnotes and `[[links]]`.

```rust
let out = knode_md::extract("# Plan\n\nShip **v0.1**, see [[Roadmap|the roadmap]].");
assert_eq!(out.plain, "Plan\nShip v0.1, see the roadmap.");
assert_eq!(out.links[0].target, "Roadmap");
```

It gives the plain text to search, the links a note has, and rewrites links when a note is renamed.
To read and write whole spaces, use [knode-format](https://crates.io/crates/knode-format), which
does all of that for you.

Licence: Apache 2.0.
