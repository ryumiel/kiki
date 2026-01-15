pub struct Overlay;

#[derive(Clone)]
pub struct OverlayCard {
    pub title: String,
    pub status: CardStatus,
}

#[derive(Clone)]
pub enum CardStatus {
    Executed,
    Blocked(String),
}

impl Overlay {
    pub fn new() -> Self {
        Self
    }

    pub fn render_card(&self, _card: OverlayCard) {}
}

impl OverlayCard {
    pub fn status(title: &str, status: CardStatus) -> Self {
        Self {
            title: title.to_string(),
            status,
        }
    }
}
