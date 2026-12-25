//! The optional fields servers refused, learned from their rejections and kept per model (D69).

use std::sync::{PoisonError, RwLock};

use crate::{Effort, LeftOut};

/// The most refusals kept: a server may answer to any model name, and the names may come from the
/// caller's users. A request past it is answered all the same, its refusal found out each time.
const REFUSALS: usize = 256;

/// An optional field of a request, with what the request sets it to where that matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Optional {
    /// The effort, at this level: a model may take one and refuse another.
    Effort(Effort),
    /// Asking for token usage.
    Usage,
}

impl LeftOut {
    /// These fields, and `field` too.
    pub(super) fn with(mut self, field: Optional) -> Self {
        match field {
            Optional::Effort(_) => self.reasoning = true,
            Optional::Usage => self.usage = true,
        }

        self
    }
}

/// What each model refused, for as long as the client lives. A list, since few models refuse
/// anything.
#[derive(Debug, Default)]
pub(super) struct Refused {
    refusals: RwLock<Vec<(Box<str>, Optional)>>,
}

impl Refused {
    /// Whether `model` is known to refuse `field`.
    pub(super) fn contains(&self, model: &str, field: Optional) -> bool {
        let refusals = self.refusals.read().unwrap_or_else(PoisonError::into_inner);

        is_among(&refusals, model, field)
    }

    /// Remembers that `model` refuses `field`.
    pub(super) fn insert(&self, model: &str, field: Optional) {
        let mut refusals = self
            .refusals
            .write()
            .unwrap_or_else(PoisonError::into_inner);

        // A clone may have learned the same meanwhile.
        if refusals.len() < REFUSALS && !is_among(&refusals, model, field) {
            refusals.push((model.into(), field));
        }
    }
}

fn is_among(refusals: &[(Box<str>, Optional)], model: &str, field: Optional) -> bool {
    refusals
        .iter()
        .any(|(name, refused)| **name == *model && *refused == field)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_is_one_field_of_one_model() {
        let refused = Refused::default();
        refused.insert("a", Optional::Effort(Effort::Max));

        assert!(refused.contains("a", Optional::Effort(Effort::Max)));
        assert!(!refused.contains("a", Optional::Effort(Effort::Low)));
        assert!(!refused.contains("a", Optional::Usage));
        assert!(!refused.contains("b", Optional::Effort(Effort::Max)));
    }

    #[test]
    fn the_refusals_remembered_are_bounded() {
        let refused = Refused::default();

        // One learned twice takes one place.
        refused.insert("0", Optional::Usage);
        for model in 0..=REFUSALS {
            refused.insert(&model.to_string(), Optional::Usage);
        }

        assert!(refused.contains(&(REFUSALS - 1).to_string(), Optional::Usage));
        assert!(!refused.contains(&REFUSALS.to_string(), Optional::Usage));
    }
}
