use serde::{Deserialize, Serialize};

/// A cockpit instrument reading from DCS-BIOS.
///
/// Wraps a value that came from a cockpit gauge, indicator light, or switch
/// position. This is distinct from engineering-truth values that come from
/// the DCS Lua export API.
///
/// Indications can be wrong: instrument malfunction, lamp test, sensor fault.
/// A gear indicator light showing "down" is the cockpit's indication, not
/// confirmation that the gear is actually down and locked.
///
/// # Design constraints
/// - No `Deref<Target=T>` -- forces explicit extraction
/// - No `From<T>` -- prevents accidental wrapping
/// - No arithmetic traits -- prevents mixing in calculations
/// - No `Default` -- forces `Option<Indicated<T>>` for "no reading" semantics
/// - `#[repr(transparent)]` -- zero-cost layout
/// - `#[serde(transparent)]` -- unchanged JSON wire format
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[repr(transparent)]
#[serde(transparent)]
pub struct Indicated<T>(T);

impl<T> Indicated<T> {
    /// Wrap a value as an indicated reading.
    #[inline]
    pub fn new(value: T) -> Self {
        Self(value)
    }

    /// Consume and return the inner value.
    #[inline]
    pub fn into_inner(self) -> T {
        self.0
    }

    /// Borrow the inner value.
    #[inline]
    pub fn as_inner(&self) -> &T {
        &self.0
    }
}

impl<T: PartialEq> PartialEq for Indicated<T> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<T: Eq> Eq for Indicated<T> {}

const _: () = assert!(std::mem::size_of::<Indicated<f32>>() == std::mem::size_of::<f32>());
const _: () = assert!(std::mem::size_of::<Indicated<bool>>() == std::mem::size_of::<bool>());
const _: () = assert!(std::mem::size_of::<Indicated<u16>>() == std::mem::size_of::<u16>());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_size_of_indicated_f32_equals_f32() {
        assert_eq!(
            std::mem::size_of::<Indicated<f32>>(),
            std::mem::size_of::<f32>()
        );
    }

    #[test]
    fn test_size_of_indicated_bool_equals_bool() {
        assert_eq!(
            std::mem::size_of::<Indicated<bool>>(),
            std::mem::size_of::<bool>()
        );
    }

    #[test]
    fn test_serde_transparent_f32() {
        let v = Some(Indicated::new(350.0f32));
        let json_indicated = serde_json::to_value(v).unwrap();
        let json_plain = serde_json::to_value(Some(350.0f32)).unwrap();
        assert_eq!(json_indicated, json_plain);
    }

    #[test]
    fn test_serde_transparent_bool() {
        let v = Some(Indicated::new(true));
        let json_indicated = serde_json::to_value(v).unwrap();
        let json_plain = serde_json::to_value(Some(true)).unwrap();
        assert_eq!(json_indicated, json_plain);
    }

    #[test]
    fn test_serde_transparent_none() {
        let v: Option<Indicated<f32>> = None;
        let json = serde_json::to_value(v).unwrap();
        assert_eq!(json, serde_json::Value::Null);
    }

    #[test]
    fn test_serde_roundtrip() {
        let original = Indicated::new(350.0f32);
        let json = serde_json::to_value(original).unwrap();
        let roundtrip: Indicated<f32> = serde_json::from_value(json).unwrap();
        assert_eq!(original, roundtrip);
    }

    #[test]
    fn test_into_inner() {
        let v = Indicated::new(42.0f32);
        assert_eq!(v.into_inner(), 42.0f32);
    }

    #[test]
    fn test_as_inner() {
        let v = Indicated::new(42.0f32);
        assert_eq!(*v.as_inner(), 42.0f32);
    }

    #[test]
    fn test_indicated_eq_indicated() {
        let a = Indicated::new(1.0f32);
        let b = Indicated::new(1.0f32);
        assert_eq!(a, b);
    }

    #[test]
    fn test_indicated_ne_indicated() {
        let a = Indicated::new(1.0f32);
        let b = Indicated::new(2.0f32);
        assert_ne!(a, b);
    }

    #[test]
    fn test_deserialize_json_number_into_option_indicated() {
        let json = serde_json::json!(350.0);
        let v: Option<Indicated<f32>> = serde_json::from_value(json).unwrap();
        assert_eq!(v, Some(Indicated::new(350.0f32)));
    }

    #[test]
    fn test_deserialize_json_null_into_option_indicated() {
        let json = serde_json::json!(null);
        let v: Option<Indicated<f32>> = serde_json::from_value(json).unwrap();
        assert_eq!(v, None);
    }

    #[test]
    fn test_deserialize_json_bool_into_option_indicated() {
        let json = serde_json::json!(true);
        let v: Option<Indicated<bool>> = serde_json::from_value(json).unwrap();
        assert_eq!(v, Some(Indicated::new(true)));
    }

    // The following should NOT compile (verified manually):
    // - Indicated<f32> + f32        (no Add impl)
    // - Indicated<f32> == f32       (no PartialEq<f32> impl)
    // - let x: f32 = *indicated;    (no Deref impl)
    // - Indicated::from(1.0f32)     (no From impl)
    // - Indicated::<f32>::default() (no Default impl)
}
