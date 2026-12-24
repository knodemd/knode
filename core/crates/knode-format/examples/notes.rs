//! Opens a space, or makes one, writes two linked notes and finds them again.
//!
//! ```sh
//! cargo run -p knode-format --example notes -- path/to/Garden.knode
//! ```

use std::path::PathBuf;

use knode_format::{NewNode, NodeUpdate, Provenance, Space, link_kinds};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path: PathBuf = std::env::args()
        .nth(1)
        .ok_or("usage: notes <path/to/Garden.knode>")?
        .into();
    let mut space = if path.exists() {
        Space::open(&path)?
    } else {
        Space::create(&path, "Garden")?
    };
    let ada = Provenance::person("Ada");
    let bot = Provenance::agent("my-bot").with_session("session-1");

    let garden = space.create_node(NewNode::note("Garden", "").with_kind("project"), &ada)?;
    let beds = NewNode::note("Beds", "Tomato, then basil.").with_tags(["spring"]);
    let beds = space.create_node(beds, &ada)?;
    space.link(&beds.id, &garden.id, link_kinds::PART_OF, &ada)?;
    let plan = space.create_node(NewNode::note("Plan", "Dig the [[Beds]] in March."), &bot)?;

    // The link in the plan follows the new title.
    let title = NodeUpdate {
        title: Some("Raised beds".into()),
        ..Default::default()
    };
    space.update_node(&beds.id, title, &bot)?;
    println!("{}", space.get_node(&plan.id)?.unwrap_or(plan).body);

    for hit in space.search("tom", 10)? {
        println!("found {}: {}", hit.node.title, hit.snippet);
    }
    for link in space.node_links(&beds.id)? {
        println!("{} {}", link.label, link.title);
    }
    for version in space.history(&beds.id)? {
        println!(
            "{:?} by {}: {}",
            version.op, version.changed_by.actor, version.title
        );
    }
    Ok(())
}
