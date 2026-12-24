# knode-sync

Edits the notes of a [`.knode`](https://github.com/knodemd/format) space together: when a person and
an agent change the same note at once, their edits are merged with [Loro](https://loro.dev) instead
of one replacing the other, and each keeps its author.

```rust
use knode_format::{NewNode, Provenance, Space};
use knode_sync::{BodyEdit, Docs};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (ada, bot) = (Provenance::person("Ada"), Provenance::agent("bot"));
    let mut space = Space::create("Garden.knode", "Garden")?;
    let node = space.create_node(NewNode::note("Beds", "Tomato."), &ada)?;

    let mut docs = Docs::new();
    let seen = docs.open_doc(&mut space, &node.id)?.version;
    docs.apply_local_edit(&mut space, &node.id, BodyEdit::insert(7, " Basil."), &ada)?;
    let edit = BodyEdit::insert(0, "Spring: ").based_on(seen);
    let written = docs.apply_local_edit(&mut space, &node.id, edit, &bot)?;
    assert_eq!(written.node.body, "Spring: Tomato. Basil.");
    Ok(())
}
```

It also keeps a space the same on several devices and between people: `Engine` sends what changed,
encrypted and signed, through a shared folder or a server that cannot read it. How that works, byte by
byte, is in [sync-0.md](https://github.com/knodemd/format/blob/main/spec/sync-0.md) of the format.
Everything else about a space is in
[knode-format](https://crates.io/crates/knode-format).

Licence: Apache 2.0.
