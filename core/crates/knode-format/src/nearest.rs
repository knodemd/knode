//! The vectors of a large space in memory, so a search by meaning takes a millisecond (#176).
//!
//! sqlite-vec reads every vector on each search: 25 ms in a space of 10,000 notes. Here each number
//! of a vector is one byte, and what the space gained since the last search is added before
//! the next. Nothing is written to the space: it is another way to read its vector table (19.5).

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params};

use crate::embeddings::EmbeddingModel;
use crate::{Result, Timestamp};

/// With fewer chunks than this, sqlite-vec is fast enough and nothing is kept in memory.
pub(crate) const WORTH_IT: usize = 4096;
/// With more new chunks than this, all are read again: one by one it takes longer.
const ONE_BY_ONE: usize = 2048;

/// The vectors of one model of a space.
#[derive(Debug)]
pub(crate) struct Nearest {
    model: (i64, Timestamp),
    dimensions: usize,
    /// The last chunk that was read. Chunk ids only grow and are never used again (19.4).
    last: i64,
    /// How many there were the last time all of them were chunks there are.
    clean: usize,
    chunks: Vec<i64>,
    /// One over the length of each vector.
    scales: Vec<f32>,
    /// `dimensions` numbers for each chunk.
    values: Vec<i8>,
}

/// A vector with a byte for each number, the largest being 127 or -127, and one over its length.
fn small(vector: impl Iterator<Item = f32> + Clone) -> (impl Iterator<Item = i8>, f32) {
    let largest = vector.clone().fold(0.0_f32, |a, x| a.max(x.abs()));
    let by = if largest > 0.0 { 127.0 / largest } else { 0.0 };
    let bytes = vector.map(move |x| (x * by).round() as i8);
    let length = bytes.clone().map(|x| f32::from(x).powi(2)).sum::<f32>();
    let scale = if length > 0.0 {
        length.sqrt().recip()
    } else {
        0.0
    };
    (bytes, scale)
}

fn floats(blob: &[u8]) -> impl Iterator<Item = f32> + Clone + '_ {
    blob.chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn dot(a: &[i8], b: &[i8]) -> i32 {
    a.iter()
        .zip(b)
        .map(|(a, b)| i32::from(i16::from(*a) * i16::from(*b)))
        .sum()
}

impl Nearest {
    /// The chunks nearest to `query`, at most `count`, with their cosine distance, nearest first.
    /// `kept` is what the search before left in memory. `None` when the space is small.
    pub(crate) fn search(
        kept: &mut Option<Nearest>,
        conn: &Connection,
        model: &EmbeddingModel,
        query: &[f32],
        count: usize,
    ) -> Result<Option<Vec<(i64, f64)>>> {
        let same = |n: &Nearest| n.model == (model.id, model.created_at);
        if !kept.as_ref().is_some_and(same) {
            *kept = None;
            let chunks: i64 = conn
                .prepare_cached(
                    "SELECT count(*) FROM
                     (SELECT 1 FROM embedding_chunks WHERE model_id = ?1 LIMIT ?2)",
                )?
                .query_row(params![model.id, WORTH_IT as i64], |row| row.get(0))?;
            if (chunks as usize) < WORTH_IT {
                return Ok(None);
            }
        }
        // Only what was read whole is kept: a failure leaves nothing half done.
        let mut vectors = match kept.take() {
            Some(vectors) => vectors,
            None => Nearest::read(conn, model)?,
        };
        vectors.catch_up(conn, model)?;
        // A note that is written again and again leaves its old chunks here.
        if vectors.chunks.len() > vectors.clean + vectors.clean / 4 {
            vectors.clean_up(conn, model)?;
        }
        if vectors.chunks.len() < WORTH_IT {
            return Ok(None);
        }
        let found = vectors.nearest(conn, model, query, count)?;
        *kept = Some(vectors);
        Ok(Some(found))
    }

    /// Reads the vectors of every chunk there is.
    fn read(conn: &Connection, model: &EmbeddingModel) -> Result<Nearest> {
        let live = live(conn, model)?;
        let dimensions = model.spec.dimensions as usize;
        let mut vectors = Nearest {
            model: (model.id, model.created_at),
            dimensions,
            last: 0,
            clean: 0,
            chunks: Vec::with_capacity(live.len()),
            scales: Vec::with_capacity(live.len()),
            values: Vec::with_capacity(live.len() * dimensions),
        };
        let table = model.vector_table();
        let mut stmt = conn.prepare(&format!("SELECT rowid, embedding FROM {table}"))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let chunk = row.get(0)?;
            if live.contains(&chunk) {
                vectors.add(
                    chunk,
                    row.get_ref(1)?.as_blob().map_err(rusqlite::Error::from)?,
                );
            }
        }
        vectors.last = live.into_iter().max().unwrap_or(0);
        vectors.clean = vectors.chunks.len();
        Ok(vectors)
    }

    fn add(&mut self, chunk: i64, blob: &[u8]) {
        if blob.len() != self.dimensions * 4 {
            return;
        }
        let (bytes, scale) = small(floats(blob));
        self.values.extend(bytes);
        self.scales.push(scale);
        self.chunks.push(chunk);
    }

    /// Adds the chunks written since the last search.
    fn catch_up(&mut self, conn: &Connection, model: &EmbeddingModel) -> Result<()> {
        let new: Vec<i64> = conn
            .prepare_cached(
                "SELECT id FROM embedding_chunks WHERE id > ?1 AND +model_id = ?2 ORDER BY id
                 LIMIT ?3",
            )?
            .query_map(params![self.last, model.id, ONE_BY_ONE as i64 + 1], |row| {
                row.get(0)
            })?
            .collect::<rusqlite::Result<_>>()?;
        if new.len() > ONE_BY_ONE {
            *self = Nearest::read(conn, model)?;
            return Ok(());
        }
        let table = model.vector_table();
        let mut stmt =
            conn.prepare_cached(&format!("SELECT embedding FROM {table} WHERE rowid = ?1"))?;
        for chunk in new {
            let blob: Option<Vec<u8>> = stmt.query_row([chunk], |row| row.get(0)).optional()?;
            if let Some(blob) = blob {
                self.add(chunk, &blob);
            }
            self.last = chunk;
        }
        Ok(())
    }

    fn nearest(
        &mut self,
        conn: &Connection,
        model: &EmbeddingModel,
        query: &[f32],
        count: usize,
    ) -> Result<Vec<(i64, f64)>> {
        let (bytes, scale) = small(query.iter().copied());
        let query: Vec<i8> = bytes.collect();
        let mut exists = conn.prepare_cached("SELECT 1 FROM embedding_chunks WHERE id = ?1")?;
        let mut again = false;
        loop {
            let mut near: Vec<(f32, usize)> = self
                .values
                .chunks_exact(self.dimensions)
                .zip(&self.scales)
                .enumerate()
                .map(|(place, (vector, of))| {
                    (
                        (1.0 - dot(vector, &query) as f32 * of * scale).max(0.0),
                        place,
                    )
                })
                .collect();
            if near.len() > count {
                near.select_nth_unstable_by(count, |a, b| a.0.total_cmp(&b.0));
                near.truncate(count);
            }
            near.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            // A chunk of a note that changed or was deleted leaves here when it is found.
            let mut gone = Vec::new();
            for (_, place) in &near {
                if !exists.exists([self.chunks[*place]])? {
                    gone.push(*place);
                }
            }
            if gone.is_empty() {
                return Ok(near
                    .into_iter()
                    .map(|(distance, place)| (self.chunks[place], f64::from(distance)))
                    .collect());
            }
            if !again {
                again = true;
                gone.sort_unstable_by(|a, b| b.cmp(a));
            } else {
                // There are many: all go at once.
                self.clean_up(conn, model)?;
                continue;
            }
            for place in gone {
                self.remove(place);
            }
        }
    }

    /// Takes out every chunk that is gone.
    fn clean_up(&mut self, conn: &Connection, model: &EmbeddingModel) -> Result<()> {
        let live = live(conn, model)?;
        for place in (0..self.chunks.len()).rev() {
            if !live.contains(&self.chunks[place]) {
                self.remove(place);
            }
        }
        self.clean = self.chunks.len();
        Ok(())
    }

    /// Takes out the chunk at `place`; the last one goes there.
    fn remove(&mut self, place: usize) {
        self.chunks.swap_remove(place);
        self.scales.swap_remove(place);
        let end = self.values.len() - self.dimensions;
        self.values.copy_within(end.., place * self.dimensions);
        self.values.truncate(end);
    }
}

fn live(conn: &Connection, model: &EmbeddingModel) -> Result<HashSet<i64>> {
    Ok(conn
        .prepare_cached("SELECT id FROM embedding_chunks WHERE model_id = ?1")?
        .query_map([model.id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
#[cfg(feature = "vector-search")]
mod tests {
    use super::live;
    use crate::{ChunkVector, EmbeddingModelSpec, NewNode, NodeId, NodeUpdate, Provenance, Space};

    const DIMENSIONS: usize = 32;

    /// Vectors in groups, as those of texts are.
    struct Random(u64);

    impl Random {
        fn number(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % 2000) as f32 / 1000.0 - 1.0
        }

        fn vector(&mut self) -> Vec<f32> {
            let mut group = Random(0x9E37 + (self.number() * 20.0).abs() as u64);
            (0..DIMENSIONS)
                .map(|_| group.number() + self.number() * 0.5)
                .collect()
        }
    }

    fn by() -> Provenance {
        Provenance::person("Ada")
    }

    fn write(space: &mut Space, random: &mut Random, model: i64, notes: usize) -> Vec<NodeId> {
        let ids: Vec<NodeId> = (0..notes)
            .map(|n| {
                let note = NewNode::note(format!("Note {n}"), "some words");
                space.create_node(note, &by()).unwrap().id
            })
            .collect();
        embed(space, random, model);
        ids
    }

    /// Gives fifty chunks to every note without any.
    fn embed(space: &mut Space, random: &mut Random, model: i64) {
        for node in space.stale_nodes(model, 1000).unwrap() {
            let chunk = node.chunks().remove(0);
            let chunks: Vec<ChunkVector> = (0..50)
                .map(|ord| ChunkVector {
                    chunk: crate::TextChunk {
                        ord,
                        ..chunk.clone()
                    },
                    vector: random.vector(),
                })
                .collect();
            assert!(space.store_chunks(model, &node, &chunks).unwrap());
        }
    }

    /// The nodes sqlite-vec finds, with every orphan gone.
    fn exact(space: &mut Space, model: i64, query: &[f32]) -> Vec<(String, f64)> {
        space.delete_orphan_vectors(model).unwrap();
        let blob: Vec<u8> = query.iter().flat_map(|x| x.to_le_bytes()).collect();
        let mut stmt = space
            .conn
            .prepare(&format!(
                "WITH hits AS MATERIALIZED (SELECT rowid, distance FROM embedding_vectors_{model}
                     WHERE embedding MATCH ?1 AND k = 100)
                 SELECT node_id, min(distance) AS d FROM hits
                 JOIN embedding_chunks c ON c.id = hits.rowid GROUP BY node_id ORDER BY d"
            ))
            .unwrap();
        stmt.query_map([blob], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    /// Both ways find the same, but for the last ones, which are as near as each other.
    fn agree(space: &mut Space, random: &mut Random, model: i64) {
        for _ in 0..10 {
            let query = random.vector();
            let found = space.vector_search(model, &query, 50).unwrap();
            let mut exact = exact(space, model, &query);
            exact.truncate(50);
            for (hit, (_, distance)) in found.iter().zip(&exact) {
                assert!((hit.distance - distance).abs() < 0.01);
            }
            let far = exact.last().unwrap().1 - 0.01;
            for (id, _) in exact.iter().filter(|(_, d)| *d < far) {
                assert!(found.iter().any(|hit| hit.node.id.to_string() == *id));
            }
        }
    }

    #[test]
    fn a_large_space_finds_the_same_from_memory_as_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Large.knode");
        let mut space = Space::create(&path, "Large").unwrap();
        let spec = EmbeddingModelSpec::new("test", DIMENSIONS as u32);
        let model = space.add_embedding_model(&spec, &by()).unwrap().id;
        let mut random = Random(7);

        // A small one keeps nothing in memory.
        let mut ids = write(&mut space, &mut random, model, 40);
        space.vector_search(model, &random.vector(), 10).unwrap();
        assert!(space.nearest.borrow().is_none());

        ids.extend(write(&mut space, &mut random, model, 60));
        agree(&mut space, &mut random, model);
        assert!(space.nearest.borrow().is_some());

        // A few new notes, written by another process.
        let mut other = Space::open(&path).unwrap();
        ids.extend(write(&mut other, &mut random, model, 5));
        agree(&mut space, &mut random, model);
        assert_eq!(
            space.nearest.borrow().as_ref().unwrap().chunks.len(),
            105 * 50
        );

        // One that changed, one that was deleted, and then most of them.
        let update = NodeUpdate {
            body: Some("other words".into()),
            ..Default::default()
        };
        other.update_node(&ids[0], update, &by()).unwrap();
        other.delete_node(&ids[1], &by()).unwrap();
        agree(&mut space, &mut random, model);
        embed(&mut other, &mut random, model);
        agree(&mut space, &mut random, model);
        for id in &ids[2..80] {
            other.delete_node(id, &by()).unwrap();
        }
        agree(&mut space, &mut random, model);
        assert!(space.nearest.borrow().is_none(), "it is small again");

        // Many new ones at once.
        write(&mut other, &mut random, model, 120);
        agree(&mut space, &mut random, model);

        // One that is written again and again does not fill the memory.
        let there_are = live(&space.conn, &space.embedding_model().unwrap().unwrap())
            .unwrap()
            .len();
        for n in 0..100 {
            let update = NodeUpdate {
                body: Some(format!("version {n}")),
                ..Default::default()
            };
            other.update_node(&ids[90], update, &by()).unwrap();
            embed(&mut other, &mut random, model);
            space.vector_search(model, &random.vector(), 1).unwrap();
        }
        let kept = space.nearest.borrow().as_ref().unwrap().chunks.len();
        assert!(kept <= there_are * 5 / 4, "{kept} of {there_are}");

        // Another model has other vectors.
        let spec = EmbeddingModelSpec::new("another", DIMENSIONS as u32);
        let another = space.add_embedding_model(&spec, &by()).unwrap().id;
        embed(&mut space, &mut random, another);
        space.use_embedding_model(another, &by()).unwrap();
        // It may be small now.
        let found = space.vector_search(another, &random.vector(), 50).unwrap();
        assert_eq!(found.len(), 50);
    }
}
