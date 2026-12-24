//! A Unigram tokenizer model that is small in memory.
//!
//! The one of [`tokenizers`] keeps its vocabulary three times, once as a tree of hash maps: 330 MB
//! for the 250,002 tokens of multilingual-e5-small, three times what its network takes. This one
//! keeps the tokens in one sorted block of text and finds them by halves, in about 10 MB, which a
//! phone can spare. It picks the same tokens: the best path by the sum of their scores, the first
//! one found on a tie, with neighbouring unknown characters as one unknown token.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use tokenizers::models::unigram::UnigramTrainer;
use tokenizers::{Model, Token};

/// Taken from the lowest score of the vocabulary, for a character no token has.
const UNKNOWN_PENALTY: f64 = 10.0;

/// `model` in a `tokenizer.json` whose type is `Unigram`.
#[derive(Deserialize)]
struct Published {
    unk_id: Option<u32>,
    vocab: Vec<(String, f64)>,
}

#[derive(Deserialize)]
#[serde(try_from = "Published")]
pub(crate) struct Unigram {
    /// Every token, sorted, one after another.
    text: String,
    /// Where each sorted token starts in `text`, and where the last one ends.
    starts: Vec<u32>,
    /// The id of each sorted token.
    ids: Vec<u32>,
    /// The place of each id among the sorted tokens.
    places: Vec<u32>,
    /// The score of each id.
    scores: Vec<f64>,
    unknown: u32,
    unknown_score: f64,
}

impl TryFrom<Published> for Unigram {
    type Error = String;

    fn try_from(published: Published) -> Result<Unigram, String> {
        let vocab = published.vocab;
        let unknown = published
            .unk_id
            .filter(|&id| (id as usize) < vocab.len())
            .ok_or("the vocabulary has no unknown token")?;
        let mut ids: Vec<u32> = (0..vocab.len() as u32).collect();
        ids.sort_by(|&a, &b| vocab[a as usize].0.cmp(&vocab[b as usize].0));
        if ids
            .windows(2)
            .any(|pair| vocab[pair[0] as usize].0 == vocab[pair[1] as usize].0)
        {
            return Err("a token is twice in the vocabulary".into());
        }
        let mut text = String::with_capacity(vocab.iter().map(|(token, _)| token.len()).sum());
        let mut starts = Vec::with_capacity(vocab.len() + 1);
        let mut places = vec![0; vocab.len()];
        for (place, &id) in ids.iter().enumerate() {
            starts.push(text.len() as u32);
            text.push_str(&vocab[id as usize].0);
            places[id as usize] = place as u32;
        }
        starts.push(text.len() as u32);
        let scores: Vec<f64> = vocab.iter().map(|(_, score)| *score).collect();
        let lowest = scores.iter().copied().fold(f64::INFINITY, f64::min);
        Ok(Unigram {
            text,
            starts,
            ids,
            places,
            scores,
            unknown,
            unknown_score: lowest - UNKNOWN_PENALTY,
        })
    }
}

impl Unigram {
    fn token(&self, place: usize) -> &str {
        &self.text[self.starts[place] as usize..self.starts[place + 1] as usize]
    }

    /// Calls `found` with the id and the length of every token `text` starts with, shortest first.
    fn prefixes(&self, text: &[u8], mut found: impl FnMut(u32, usize)) {
        // The sorted tokens that start with the bytes read so far.
        let (mut from, mut to) = (0, self.ids.len());
        for (depth, &byte) in text.iter().enumerate() {
            let at = |place: usize| self.token(place).as_bytes().get(depth).copied();
            let below = |from: usize, to: usize, is_below: &dyn Fn(Option<u8>) -> bool| {
                let (mut low, mut high) = (from, to);
                while low < high {
                    let middle = low + (high - low) / 2;
                    if is_below(at(middle)) {
                        low = middle + 1;
                    } else {
                        high = middle;
                    }
                }
                low
            };
            // A token that ends here has no byte, and `None` sorts before every byte, as it does.
            from = below(from, to, &|b| b < Some(byte));
            to = below(from, to, &|b| b <= Some(byte));
            if from == to {
                return;
            }
            if self.token(from).len() == depth + 1 {
                found(self.ids[from], depth + 1);
            }
        }
    }

    /// The best tokens for `text`: their ids and where each starts and ends.
    fn best(&self, text: &str) -> Vec<(u32, usize, usize)> {
        #[derive(Clone, Copy)]
        struct End {
            id: u32,
            score: f64,
            start: usize,
        }
        let mut ends: Vec<Option<End>> = vec![None; text.len() + 1];
        for (start, c) in text.char_indices() {
            // Every character is reached: the one before it is at least an unknown token.
            let so_far = ends[start].map_or(0.0, |end| end.score);
            let mut offer = |id: u32, length: usize, score: f64| {
                let end = &mut ends[start + length];
                let score = score + so_far;
                if end.is_none_or(|end| score > end.score) {
                    *end = Some(End { id, score, start });
                }
            };
            let mut has_character = false;
            self.prefixes(&text.as_bytes()[start..], |id, length| {
                offer(id, length, self.scores[id as usize]);
                has_character |= length == c.len_utf8();
            });
            if !has_character {
                offer(self.unknown, c.len_utf8(), self.unknown_score);
            }
        }
        let mut tokens: Vec<(u32, usize, usize)> = Vec::new();
        let mut at = text.len();
        while let Some(end) = ends[at].filter(|_| at > 0) {
            match tokens.last_mut() {
                Some(next) if next.0 == self.unknown && end.id == self.unknown => {
                    next.1 = end.start;
                }
                _ => tokens.push((end.id, end.start, at)),
            }
            at = end.start;
        }
        tokens.reverse();
        tokens
    }
}

impl Model for Unigram {
    type Trainer = UnigramTrainer;

    fn tokenize(&self, text: &str) -> tokenizers::Result<Vec<Token>> {
        Ok(self
            .best(text)
            .into_iter()
            .map(|(id, start, end)| Token::new(id, text[start..end].to_string(), (start, end)))
            .collect())
    }

    fn token_to_id(&self, token: &str) -> Option<u32> {
        let (mut from, mut to) = (0, self.ids.len());
        while from < to {
            let middle = from + (to - from) / 2;
            match self.token(middle).cmp(token) {
                std::cmp::Ordering::Less => from = middle + 1,
                std::cmp::Ordering::Greater => to = middle,
                std::cmp::Ordering::Equal => return Some(self.ids[middle]),
            }
        }
        None
    }

    fn id_to_token(&self, id: u32) -> Option<String> {
        let place = *self.places.get(id as usize)?;
        Some(self.token(place as usize).to_string())
    }

    fn get_vocab(&self) -> HashMap<String, u32> {
        self.ids
            .iter()
            .enumerate()
            .map(|(place, &id)| (self.token(place).to_string(), id))
            .collect()
    }

    fn get_vocab_size(&self) -> usize {
        self.ids.len()
    }

    fn save(&self, _: &Path, _: Option<&str>) -> tokenizers::Result<Vec<PathBuf>> {
        Err("this model is only read".into())
    }

    fn get_trainer(&self) -> UnigramTrainer {
        UnigramTrainer::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vocab() -> Vec<(String, f64)> {
        [
            ("<unk>", 0.0),
            ("a", -3.0),
            ("b", -3.0),
            ("c", -3.0),
            ("ab", -4.0),
            ("bc", -4.0),
            ("abc", -7.0),
            ("\u{2581}", -2.0),
            ("\u{2581}a", -3.5),
            ("ñ", -5.0),
            ("ña", -6.0),
            ("日本", -6.5),
        ]
        .map(|(token, score)| (token.to_string(), score))
        .to_vec()
    }

    #[test]
    fn picks_the_tokens_the_published_tokenizer_picks() {
        let theirs = tokenizers::models::unigram::Unigram::from(vocab(), Some(0), false).unwrap();
        let ours = Unigram::try_from(Published {
            unk_id: Some(0),
            vocab: vocab(),
        })
        .unwrap();
        let pieces = ["a", "b", "c", "\u{2581}", "ñ", "日", "本", "x", "🙂", "<"];
        let mut state = 7u64;
        for length in 0..400 {
            let text: String = (0..length % 23)
                .map(|_| {
                    state = state
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1_442_695_040_888_963_407);
                    pieces[(state >> 33) as usize % pieces.len()]
                })
                .collect();
            let ids = |tokens: Vec<Token>| -> Vec<(u32, String, (usize, usize))> {
                tokens
                    .into_iter()
                    .map(|t| (t.id, t.value, t.offsets))
                    .collect()
            };
            assert_eq!(
                ids(ours.tokenize(&text).unwrap()),
                ids(theirs.tokenize(&text).unwrap()),
                "{text}"
            );
        }
    }

    #[test]
    fn names_every_token_both_ways() {
        let model = Unigram::try_from(Published {
            unk_id: Some(0),
            vocab: vocab(),
        })
        .unwrap();
        for (id, (token, _)) in vocab().into_iter().enumerate() {
            assert_eq!(model.token_to_id(&token), Some(id as u32));
            assert_eq!(model.id_to_token(id as u32), Some(token));
        }
        assert_eq!(model.token_to_id("abcd"), None);
        assert_eq!(model.id_to_token(99), None);
        assert_eq!(model.get_vocab().len(), model.get_vocab_size());
    }

    #[test]
    fn refuses_a_vocabulary_it_cannot_read_the_same_way() {
        let twice = vec![("a".to_string(), 0.0), ("a".to_string(), -1.0)];
        assert!(
            Unigram::try_from(Published {
                unk_id: Some(0),
                vocab: twice
            })
            .is_err()
        );
        assert!(
            Unigram::try_from(Published {
                unk_id: None,
                vocab: vocab()
            })
            .is_err()
        );
    }
}
