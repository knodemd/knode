//! How long a search takes in a large space (#48, #176). Only in a release build:
//! `cargo test --release -p knode-format --test speed -- --ignored --nocapture`.
#![cfg(feature = "vector-search")]

use std::time::Instant;

use knode_format::{ChunkVector, EmbeddingModelSpec, NewNode, Provenance, SearchMode, Space};

const NOTES: usize = 10_000;
const CHUNKS: u32 = 4;
const DIMENSIONS: usize = 384;
const WORDS: [&str; 12] = [
    "harvest", "budget", "release", "garden", "meeting", "invoice", "travel", "recipe", "backup",
    "design", "contract", "library",
];

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn vector(&mut self) -> Vec<f32> {
        (0..DIMENSIONS)
            .map(|_| self.below(2001) as f32 / 1000.0 - 1.0)
            .collect()
    }
}

#[test]
#[ignore = "takes a while, and only a release build says something"]
fn ten_thousand_notes_are_searched_in_ten_milliseconds() {
    let dir = tempfile::tempdir().unwrap();
    let mut space = Space::create(dir.path().join("Large.knode"), "Large").unwrap();
    let by = Provenance::person("Ada");
    let spec = EmbeddingModelSpec::new("test", DIMENSIONS as u32);
    let model = space.add_embedding_model(&spec, &by).unwrap().id;
    let mut random = Random(11);
    for n in 0..NOTES {
        let body: Vec<&str> = (0..150).map(|_| WORDS[random.below(WORDS.len())]).collect();
        let title = format!("{} {n}", WORDS[random.below(WORDS.len())]);
        let note = NewNode::note(title, format!("{} number{n}", body.join(" ")));
        space.create_node(note, &by).unwrap();
        let node = space.stale_nodes(model, 1).unwrap().remove(0);
        let chunk = node.chunks().remove(0);
        let chunks: Vec<ChunkVector> = (0..CHUNKS)
            .map(|ord| ChunkVector {
                chunk: knode_format::TextChunk {
                    ord,
                    ..chunk.clone()
                },
                vector: random.vector(),
            })
            .collect();
        space.store_chunks(model, &node, &chunks).unwrap();
    }
    drop(space);
    let space = Space::open(dir.path().join("Large.knode")).unwrap();

    let first = Instant::now();
    space.vector_search(model, &random.vector(), 50).unwrap();
    println!("the first search: {:.0?}", first.elapsed());
    for mode in [SearchMode::Words, SearchMode::Meaning, SearchMode::Hybrid] {
        let mut ms: Vec<f64> = (0..200)
            .map(|_| {
                let query = format!("number{}", random.below(NOTES));
                let vector = random.vector();
                let start = Instant::now();
                let found = space.hybrid_search(&query, Some(&vector), mode, 20);
                assert!(!found.unwrap().hits.is_empty());
                start.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        println!("{mode:?}: p50 {:.2} ms, p95 {:.2} ms", ms[100], ms[190]);
        assert!(ms[100] < 10.0, "{mode:?} takes {:.2} ms", ms[100]);
    }
}
