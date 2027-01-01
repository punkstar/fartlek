use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use fartlek_core::operation::Subject;

/// Who is changing what. Whoever wants to change a thing takes a claim on it first and holds
/// it until the change is over, so only one at a time does (DMN-41). That goes for
/// operations and for whatever else changes things by itself, such as reconciling (RUN-45).
#[derive(Clone, Default)]
pub struct Claims(Arc<Mutex<HashMap<Subject, Option<u64>>>>);

/// The right to change one thing. Dropping it gives it up.
pub struct Claim {
    claims: Claims,
    subject: Subject,
}

/// Something else is changing the thing: the operation with this number, or, without one,
/// the daemon's own upkeep.
#[derive(Debug, PartialEq, Eq)]
pub struct Taken(pub Option<u64>);

impl Claims {
    /// Never waits. `operation` is the number of the operation that takes it, if one does.
    pub fn take(&self, subject: &Subject, operation: Option<u64>) -> Result<Claim, Taken> {
        let mut held = self.held();
        if let Some(holder) = held.get(subject) {
            return Err(Taken(*holder));
        }
        held.insert(subject.clone(), operation);
        Ok(Claim {
            claims: self.clone(),
            subject: subject.clone(),
        })
    }

    /// Says who is changing a thing, if somebody is. It may be over by the time this returns.
    pub fn check_free(&self, subject: &Subject) -> Result<(), Taken> {
        let holder = self.held().get(subject).copied();
        holder.map_or(Ok(()), |holder| Err(Taken(holder)))
    }

    pub fn is_free(&self, subject: &Subject) -> bool {
        self.check_free(subject).is_ok()
    }

    fn held(&self) -> MutexGuard<'_, HashMap<Subject, Option<u64>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.claims.held().remove(&self.subject);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fartlek_core::operation::SubjectKind;

    #[test]
    fn dmn_41_a_thing_has_one_holder_at_a_time() {
        let claims = Claims::default();
        let subject = |name: &str| Subject {
            kind: SubjectKind::Pretend,
            name: name.to_owned(),
        };
        let a = claims.take(&subject("a"), Some(7)).unwrap();
        let upkeep = claims.take(&subject("b"), None).unwrap();
        let taken = |name| claims.take(&subject(name), Some(8)).err();
        assert_eq!(taken("a"), Some(Taken(Some(7))));
        assert_eq!(claims.check_free(&subject("a")), Err(Taken(Some(7))));
        assert_eq!(taken("b"), Some(Taken(None)));

        drop((a, upkeep));
        assert_eq!(claims.check_free(&subject("a")), Ok(()));
        assert_eq!(taken("a"), None);
        assert_eq!(taken("b"), None);
    }
}
