//! Measures search in a large space: how long each mode takes, and how close a search by meaning
//! is to comparing every vector exactly (#176).
//!
//! The notes are the Markdown files of a folder, such as the documentation in
//! `~/.cargo/registry/src`. The first ones (`--embed`, 1,500 by default) are embedded by the model. The
//! rest, up to `--notes` (10,000), are copies of them with every vector moved a little, so there
//! are as many different vectors without waiting for the model for hours.
//!
//! ```sh
//! cargo run -p knode-embed --release --features accelerate,metal --example search-bench -- \
//!     ~/.cargo/registry/src
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use knode_embed::{Embedder, Indexer, ModelSpec, ensure_model};
use knode_format::{ChunkVector, NewNode, NodeId, Provenance, SearchMode, Space};

const QUERIES: usize = 200;
const LIST: usize = 50;

fn arg(name: &str, or: usize) -> usize {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1)?.parse().ok())
        .unwrap_or(or)
}

fn markdown(folder: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        match path.is_dir() {
            true => markdown(&path, files),
            false if path.extension().is_some_and(|e| e == "md") => files.push(path),
            false => {}
        }
    }
}

/// A small deterministic random generator (xorshift64), so every run is the same.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// From -1 to 1.
    fn unit(&mut self) -> f32 {
        (self.next() % 20_001) as f32 / 10_000.0 - 1.0
    }
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
    dot(a, b) / (dot(a, a) * dot(b, b)).sqrt()
}

fn times(name: &str, mut ms: Vec<f64>) {
    ms.sort_by(f64::total_cmp);
    let at = |part: usize| ms[(ms.len() * part / 100).min(ms.len() - 1)];
    println!(
        "{name}: p50 {:.2} ms, p95 {:.2} ms, most {:.2} ms",
        at(50),
        at(95),
        at(100)
    );
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let folder = std::env::args().nth(1).ok_or("give a folder of Markdown")?;
    let (notes, embedded) = (arg("--notes", 10_000), arg("--embed", 1_500));
    let mut files = Vec::new();
    markdown(Path::new(&folder), &mut files);
    files.sort();
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let mut texts = Vec::new();
    while texts.len() < embedded && !files.is_empty() {
        let file = files.swap_remove(random.next() as usize % files.len());
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let text: String = text.chars().take(8_000).collect();
        let title = text.lines().find_map(|l| l.strip_prefix("# "));
        if let Some(title) = title.filter(|t| t.len() > 3 && !t.contains(['[', ']', '|'])) {
            texts.push((title.to_owned(), text));
        }
    }
    if texts.is_empty() {
        return Err("no Markdown with a title in that folder".into());
    }

    let tmp = tempfile::tempdir()?;
    let mut space = Space::create(tmp.path().join("Bench.knode"), "Bench")?;
    let by = Provenance::person("Benchmark");
    let embedder = Embedder::load(&ensure_model(&ModelSpec::default_model(), |_| {})?)?;
    let indexer = Indexer::new(&embedder);
    let model = indexer.prepare(&mut space)?;

    let mut vectors: Vec<(NodeId, Vec<f32>)> = Vec::new();
    let mut of_text = Vec::new();
    for (n, (title, text)) in texts.iter().cycle().take(notes).enumerate() {
        space.create_node(NewNode::note(title, text), &by)?;
        let node = space.stale_nodes(model.id, 1)?.remove(0);
        let chunks: Vec<ChunkVector> = match of_text.get(n % texts.len()) {
            None => {
                let mut done = indexer.embed_nodes(vec![node.clone()])?;
                let chunks = std::mem::take(&mut done[0].chunks);
                of_text.push(chunks.clone());
                chunks
            }
            Some(chunks) => {
                let mut chunks: Vec<ChunkVector> = chunks.clone();
                for x in chunks.iter_mut().flat_map(|c| &mut c.vector) {
                    *x += random.unit() * 0.015;
                }
                chunks
            }
        };
        space.store_chunks(model.id, &node, &chunks)?;
        vectors.extend(chunks.into_iter().map(|c| (node.id, c.vector)));
    }
    println!(
        "{notes} notes ({} embedded by the model), {} chunks",
        of_text.len(),
        vectors.len()
    );

    // Headings of the notes, as someone would look for them.
    let headings: Vec<&str> = texts
        .iter()
        .flat_map(|(_, text)| text.lines())
        .filter_map(|l| l.strip_prefix("## "))
        .filter(|h| h.split(' ').count() > 1)
        .collect();
    let queries: Vec<(&str, Vec<f32>)> = (0..QUERIES)
        .map(|_| {
            let query = headings[random.next() as usize % headings.len()];
            Ok((query, embedder.embed_query(query)?))
        })
        .collect::<Result<_, knode_embed::Error>>()?;

    let started = Instant::now();
    space.vector_search(model.id, &queries[0].1, LIST)?;
    println!("the first search: {:.0?}", started.elapsed());

    let mut same = 0.0;
    let mut meaning = Vec::new();
    for (_, query) in &queries {
        let started = Instant::now();
        let found = space.vector_search(model.id, query, LIST)?;
        meaning.push(started.elapsed().as_secs_f64() * 1e3);
        // The same rule on the exact distances: the nodes of the 100 nearest chunks.
        let mut near: Vec<(f32, &NodeId)> = vectors
            .iter()
            .map(|(id, vector)| (-cosine(vector, query), id))
            .collect();
        near.select_nth_unstable_by(100, |a, b| a.0.total_cmp(&b.0));
        let mut nodes: BTreeMap<&NodeId, f32> = BTreeMap::new();
        for (distance, id) in &near[..100] {
            let best = nodes.entry(id).or_insert(*distance);
            *best = best.min(*distance);
        }
        let mut nodes: Vec<_> = nodes.into_iter().collect();
        nodes.sort_by(|a, b| a.1.total_cmp(&b.1));
        nodes.truncate(LIST);
        let kept = nodes
            .iter()
            .filter(|(id, _)| found.iter().any(|hit| hit.node.id == **id));
        same += kept.count() as f64 / nodes.len() as f64;
    }
    times("meaning", meaning);
    println!(
        "found of what an exact search finds: {:.2}%",
        same / queries.len() as f64 * 100.0
    );
    for (mode, name) in [(SearchMode::Words, "words"), (SearchMode::Hybrid, "hybrid")] {
        let mut ms = Vec::new();
        for (query, vector) in &queries {
            let started = Instant::now();
            space.hybrid_search(query, Some(vector), mode, 20)?;
            ms.push(started.elapsed().as_secs_f64() * 1e3);
        }
        times(name, ms);
    }
    Ok(())
}
