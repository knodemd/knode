//! Ada and an agent edit the same note at once, and both edits stay.
//!
//! ```sh
//! cargo run -p knode-sync --example together -- path/to/New.knode
//! ```

use knode_format::{NewNode, Provenance, Space};
use knode_sync::{BodyEdit, Docs};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("usage: together <path/to/New.knode>")?;
    let (ada, bot) = (Provenance::person("Ada"), Provenance::agent("bot"));
    let mut space = Space::create(path, "Garden")?;
    let node = space.create_node(NewNode::note("Beds", "Tomato."), &ada)?;

    let mut docs = Docs::new();
    let seen = docs.open_doc(&mut space, &node.id)?.version;
    docs.apply_local_edit(&mut space, &node.id, BodyEdit::insert(7, " Basil."), &ada)?;
    // The agent has not seen what Ada just wrote.
    let edit = BodyEdit::insert(0, "Spring: ").based_on(seen);
    let written = docs.apply_local_edit(&mut space, &node.id, edit, &bot)?;
    assert_eq!(written.node.body, "Spring: Tomato. Basil.");
    println!("{}", written.node.body);
    Ok(())
}
