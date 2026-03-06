pub fn normalize_freq_to_mhz(freq_raw: f64) -> f64 {
    if freq_raw > 100_000.0 {
        freq_raw / 1_000_000.0
    } else {
        freq_raw
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_freq_to_mhz;

    #[test]
    fn normalizes_hz_to_mhz() {
        assert_eq!(normalize_freq_to_mhz(242_000_000.0), 242.0);
    }

    #[test]
    fn keeps_mhz_values_unchanged() {
        assert_eq!(normalize_freq_to_mhz(251.0), 251.0);
    }
}
