//! Sentences for people that an app can say in its own language.

use serde::{Deserialize, Serialize};

/// A sentence for people: the English one, and a stable key with what fills it, so an app that
/// knows the key can say it in the person's language. One that does not shows `message`.
///
/// A key keeps its meaning and the order of its `args` between versions: a sentence that needs
/// others gets a new key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// The stable key, such as `onboarding.excluded.hidden`.
    pub key: String,
    /// What fills the sentence, in order: names, paths and numbers, never sentences.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// The sentence in English.
    pub message: String,
}

impl Notice {
    /// A notice with a key, what fills it and its English sentence.
    pub fn new(
        key: impl Into<String>,
        args: impl IntoIterator<Item = String>,
        message: impl Into<String>,
    ) -> Self {
        Notice {
            key: key.into(),
            args: args.into_iter().collect(),
            message: message.into(),
        }
    }
}
