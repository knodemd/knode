# knode-format

Reads and writes `.knode` spaces: notes in Markdown, the links between them, who wrote each one,
every version, and a search by words or by meaning, in one local folder with SQLite. It is the
reference implementation of the [open .knode format](https://github.com/knodemd/format) and what
[Knode](https://knode.md) is made with.

```rust
use knode_format::{NewNode, Provenance, Space};

fn main() -> knode_format::Result<()> {
    let ada = Provenance::person("Ada");
    let mut space = Space::create("Garden.knode", "Garden")?;
    let beds = space.create_node(NewNode::note("Beds", "Tomato, then basil."), &ada)?;
    space.create_node(NewNode::note("Plan", "Dig the [[Beds]] in March."), &ada)?;

    assert_eq!(space.search("tom", 10)?[0].node.id, beds.id);
    assert_eq!(space.backlinks(&beds.id)?[0].from_title, "Plan");
    Ok(())
}
```

`cargo run --example notes` is a small program that does more of it.

- **One writer at a time.** A `Space` is one SQLite connection. If Knode has the space open, write
  through its [MCP server](https://knode.md/docs) instead.
- **`vector-search`** (on by default) compiles [sqlite-vec](https://github.com/asg017/sqlite-vec) in,
  to store vectors and search by meaning. The library makes no vectors: you bring the model. Without
  it, spaces still open and search by words.
- **The format is a draft** (version 0) until Knode's public beta. Spaces of earlier versions are
  brought up to date when they are opened.
- To let several people edit one note at once, see
  [knode-sync](https://crates.io/crates/knode-sync).

Licence: Apache 2.0.
