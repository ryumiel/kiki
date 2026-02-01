use super::commands::JesterCommand;
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct JesterState {
    pub last_command: Option<JesterCommand>,
    pub last_command_time: Option<Instant>,
    pub menu_open: bool,
}

impl JesterState {
    pub fn new() -> Self {
        Self {
            last_command: None,
            last_command_time: None,
            menu_open: false,
        }
    }

    pub fn record_command(&mut self, command: JesterCommand) {
        self.last_command = Some(command);
        self.last_command_time = Some(Instant::now());
    }

    pub fn reset(&mut self) {
        self.last_command = None;
        self.last_command_time = None;
        self.menu_open = false;
    }
}

impl Default for JesterState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_state() {
        let state = JesterState::default();
        assert!(state.last_command.is_none());
        assert!(state.last_command_time.is_none());
        assert!(!state.menu_open);
    }

    #[test]
    fn test_record_command() {
        let mut state = JesterState::new();
        state.record_command(JesterCommand::RadarTws);

        assert_eq!(state.last_command, Some(JesterCommand::RadarTws));
        assert!(state.last_command_time.is_some());
    }

    #[test]
    fn test_reset() {
        let mut state = JesterState::new();
        state.record_command(JesterCommand::RadarRws);
        state.menu_open = true;

        state.reset();

        assert!(state.last_command.is_none());
        assert!(state.last_command_time.is_none());
        assert!(!state.menu_open);
    }
}
