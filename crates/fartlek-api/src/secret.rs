use std::fmt;

use crate::runners::v1::Secret;

/// Every other message prints all its fields. This one is generated without that, so a
/// request that carries a secret can be logged without showing it (DMN-35).
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[secret]")
    }
}
