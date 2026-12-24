//! The tokenizer of a model: the published one, or the same with a smaller vocabulary in memory.

use std::path::Path;

use serde::Deserialize;
use serde::de::IgnoredAny;
use tokenizers::{
    DecoderWrapper, Encoding, NormalizerWrapper, PostProcessorWrapper, PreTokenizerWrapper,
    Tokenizer, TokenizerImpl, TruncationParams,
};

use crate::unigram::Unigram;

type Small = TokenizerImpl<
    Unigram,
    NormalizerWrapper,
    PreTokenizerWrapper,
    PostProcessorWrapper,
    DecoderWrapper,
>;

pub(crate) enum Words {
    Small(Box<Small>),
    Published(Box<Tokenizer>),
}

/// What tells whether [`Unigram`] reads the model of a `tokenizer.json` as it was meant.
#[derive(Deserialize)]
struct Head {
    model: HeadModel,
}

#[derive(Deserialize)]
struct HeadModel {
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    byte_fallback: bool,
    alpha: Option<IgnoredAny>,
    nbest_size: Option<IgnoredAny>,
}

impl Words {
    /// Reads a `tokenizer.json`; texts longer than `max_tokens` are cut.
    pub(crate) fn load(path: &Path, max_tokens: usize) -> tokenizers::Result<Words> {
        let json = std::fs::read(path)?;
        let truncation = TruncationParams {
            max_length: max_tokens,
            ..Default::default()
        };
        let is_small = serde_json::from_slice::<Head>(&json).is_ok_and(|head| {
            head.model.kind.as_deref() == Some("Unigram")
                && !head.model.byte_fallback
                && head.model.alpha.is_none()
                && head.model.nbest_size.is_none()
        });
        if is_small && let Ok(mut small) = serde_json::from_slice::<Small>(&json) {
            small.with_truncation(Some(truncation))?;
            small.with_padding(None);
            return Ok(Words::Small(Box::new(small)));
        }
        let mut published: Tokenizer = serde_json::from_slice(&json)?;
        published.with_truncation(Some(truncation))?;
        published.with_padding(None);
        Ok(Words::Published(Box::new(published)))
    }

    pub(crate) fn encode(&self, text: &str) -> tokenizers::Result<Encoding> {
        match self {
            Words::Small(words) => words.encode_fast(text, false),
            Words::Published(words) => words.encode_fast(text, false),
        }
    }

    pub(crate) fn encode_batch(&self, texts: Vec<String>) -> tokenizers::Result<Vec<Encoding>> {
        match self {
            Words::Small(words) => words.encode_batch_fast(texts, true),
            Words::Published(words) => words.encode_batch_fast(texts, true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `KNODE_TEST_MODEL=<model folder> KNODE_TEST_TEXTS=<file of any text> cargo test -p
    /// knode-embed --lib -- --ignored same_tokens`
    #[test]
    #[ignore = "needs a published model and a file with a lot of text"]
    fn same_tokens_as_the_published_tokenizer() {
        let path = std::env::var("KNODE_TEST_MODEL").unwrap() + "/tokenizer.json";
        let texts = std::fs::read_to_string(std::env::var("KNODE_TEST_TEXTS").unwrap()).unwrap();
        let Words::Small(small) = Words::load(Path::new(&path), 512).unwrap() else {
            panic!("not read by the small model");
        };
        let mut published = Tokenizer::from_file(&path).unwrap();
        published
            .with_truncation(Some(TruncationParams::default()))
            .unwrap();
        let mut tokens = 0;
        for text in texts.split("\n\n") {
            let ours = small.encode_fast(text, true).unwrap();
            let theirs = published.encode_fast(text, true).unwrap();
            assert_eq!(ours.get_ids(), theirs.get_ids(), "{text}");
            tokens += ours.len();
        }
        println!("{tokens} tokens, the same");
    }
}
