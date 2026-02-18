use naval_aviation_core::contracts::{
    ChecklistStatus, OverlayPayload, OverlaySeverity, OverlayStatus,
};

/// Returns deterministic mock widget fixtures for DCS-offline VR preview.
///
/// Provides exactly 3 widgets:
/// 1. Subtitle: "Marshal, Tomcat 101, inbound" with Info severity
/// 2. CommsCard: Marshal inbound request with Executed status
/// 3. Checklist: Approach Checklist with Hook DOWN as current step
pub fn mock_widgets() -> Vec<OverlayPayload> {
    vec![
        OverlayPayload::Subtitle {
            version: "1".to_string(),
            text: "Marshal, Tomcat 101, inbound".to_string(),
            severity: Some(OverlaySeverity::Info),
            trace_id: None,
        },
        OverlayPayload::CommsCard {
            version: "1".to_string(),
            recipient: "Marshal".to_string(),
            intent: "carrier.inbound".to_string(),
            status: OverlayStatus::Executed,
            corrected_line: Some("Marshal, Tomcat 101, request marshal".to_string()),
            blocked_reason: None,
            trace_id: None,
        },
        OverlayPayload::Checklist {
            version: "1".to_string(),
            title: "Approach Checklist".to_string(),
            status: ChecklistStatus::Active,
            current_step: "Hook DOWN".to_string(),
            next_step: Some("Flaps HALF".to_string()),
            trace_id: None,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mock_widgets_count() {
        let widgets = mock_widgets();
        assert_eq!(
            widgets.len(),
            3,
            "mock_widgets must return exactly 3 widgets"
        );
    }

    #[test]
    fn test_mock_widgets_variant_types() {
        let widgets = mock_widgets();
        assert!(
            matches!(widgets[0], OverlayPayload::Subtitle { .. }),
            "widgets[0] must be Subtitle"
        );
        assert!(
            matches!(widgets[1], OverlayPayload::CommsCard { .. }),
            "widgets[1] must be CommsCard"
        );
        assert!(
            matches!(widgets[2], OverlayPayload::Checklist { .. }),
            "widgets[2] must be Checklist"
        );
    }

    #[test]
    fn test_mock_widgets_determinism() {
        let widgets1 = mock_widgets();
        let widgets2 = mock_widgets();

        assert_eq!(
            widgets1.len(),
            widgets2.len(),
            "mock_widgets must return same count on repeated calls"
        );

        for (i, (w1, w2)) in widgets1.iter().zip(widgets2.iter()).enumerate() {
            match (w1, w2) {
                (OverlayPayload::Subtitle { .. }, OverlayPayload::Subtitle { .. }) => {}
                (OverlayPayload::CommsCard { .. }, OverlayPayload::CommsCard { .. }) => {}
                (OverlayPayload::Checklist { .. }, OverlayPayload::Checklist { .. }) => {}
                _ => panic!("Widget type mismatch at index {}", i),
            }
        }
    }
}
