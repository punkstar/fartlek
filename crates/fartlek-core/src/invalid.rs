/// A request's field that cannot be used, and why (DMN-31). Whoever finds one changes nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invalid {
    /// The field's name in the API.
    pub field: &'static str,
    /// Completes "because …".
    pub why: String,
    /// A whole sentence that says what would do.
    pub next: String,
}
