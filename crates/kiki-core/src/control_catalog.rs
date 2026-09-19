//! Domain boundary for reading named control values from a memory snapshot.

/// A catalog that recognizes control identifiers and can read their current values.
pub trait ControlCatalog: Send + Sync {
    /// Returns whether the catalog recognizes `id`, including input-only controls.
    fn contains(&self, id: &str) -> bool;

    /// Reads the current value for `id` from `memory`, if the control has one.
    fn read_value(&self, id: &str, memory: &[u8]) -> Option<ControlValue>;
}

/// Primitive control values supported by subscription deltas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlValue {
    Bool(bool),
    Integer(u16),
    String(String),
}
