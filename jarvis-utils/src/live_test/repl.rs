use crate::live_test::checks::ConnectionCheck;
use crate::live_test::results::CheckResult;
use naval_aviation_core::vaicom::client::VaicomClient;
use naval_aviation_core::vaicom::protocol::{RadioEvent, StateChunk};
use naval_aviation_core::vaicom::state::{StateBuffer, VaicomState};
use naval_aviation_core::vaicom::{VAICOM_EVENTS_PORT, VAICOM_STATE_PORT};
use std::io::{self, Write};
use std::net::UdpSocket;
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;

pub struct LiveTestRepl {
    runtime: Runtime,
    client: VaicomClient,
}

impl LiveTestRepl {
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let runtime = Runtime::new()?;
        let client = runtime.block_on(VaicomClient::new())?;
        Ok(Self { runtime, client })
    }

    pub fn run(&mut self) {
        println!("\n=== VAICOM Live Test Interactive REPL ===");
        println!("Type 'h' or 'help' for available commands.");

        loop {
            print!("\nvaicom> ");
            io::stdout().flush().unwrap();

            let mut input = String::new();
            if io::stdin().read_line(&mut input).is_err() {
                break;
            }

            let cmd = input.trim().to_lowercase();
            match cmd.as_str() {
                "1" | "conn" | "connection" => self.check_connection(),
                "2" | "state" => self.show_state(),
                "3" | "req" | "request" => self.send_request(),
                "4" | "events" => self.show_events(),
                "h" | "help" => self.show_help(),
                "q" | "quit" | "exit" => {
                    println!("Exiting REPL...");
                    break;
                }
                "" => continue,
                _ => println!("Unknown command: '{}'. Type 'help' for options.", cmd),
            }
        }
    }

    fn show_help(&self) {
        println!("\nAvailable commands:");
        println!("  1, connection : Run connection check (heartbeat test)");
        println!("  2, state      : Capture and show current VAICOM state (3s listen)");
        println!("  3, request    : Send 'RequestUpdate' command to VAICOM");
        println!("  4, events     : Listen for radio events (5s listen)");
        println!("  h, help       : Show this help message");
        println!("  q, quit       : Exit the REPL");
    }

    fn check_connection(&self) {
        println!("Running Connection Check...");
        let check = ConnectionCheck::default();
        let result = check.run();
        self.print_result(&result);
    }

    fn show_state(&self) {
        println!(
            "Listening for state updates on port {} (3s timeout)...",
            VAICOM_STATE_PORT
        );

        let addr = format!("127.0.0.1:{}", VAICOM_STATE_PORT);
        let socket = match UdpSocket::bind(&addr) {
            Ok(s) => s,
            Err(e) => {
                println!("Error binding to port {}: {}", VAICOM_STATE_PORT, e);
                return;
            }
        };

        if let Err(e) = socket.set_read_timeout(Some(Duration::from_millis(500))) {
            println!("Error setting timeout: {}", e);
            return;
        }

        let mut buffer = [0u8; 65535];
        let mut state_buffer = StateBuffer::new();
        let start = Instant::now();
        let timeout = Duration::from_secs(3);

        while start.elapsed() < timeout {
            match socket.recv_from(&mut buffer) {
                Ok((size, _)) => {
                    if let Ok(chunk) = serde_json::from_slice::<StateChunk>(&buffer[..size]) {
                        state_buffer.add_chunk(chunk);
                        if state_buffer.is_complete() {
                            let state = state_buffer.extract_state();
                            self.print_state(&state);
                            return;
                        }
                    }
                }
                Err(ref e)
                    if e.kind() == io::ErrorKind::WouldBlock
                        || e.kind() == io::ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(e) => {
                    println!("Error receiving data: {}", e);
                    return;
                }
            }
        }

        println!("Timed out waiting for complete state frame.");
    }

    fn print_state(&self, state: &VaicomState) {
        println!("\n--- Current VAICOM State ---");
        println!("Theatre:  {}", state.theatre().unwrap_or("Unknown"));
        println!("Callsign: {}", state.player_callsign().unwrap_or("Unknown"));
        println!("Mission:  {}", state.mission_title().unwrap_or("Unknown"));
        println!(
            "Airborne: {}",
            state
                .is_airborne()
                .map(|b| b.to_string())
                .unwrap_or("Unknown".into())
        );

        if let Some(chunk2) = &state.chunk2 {
            if let Some(radios) = &chunk2.radios {
                println!("\nRadios:");
                for radio in radios {
                    println!("  - {}: {:.3} MHz", radio.name, radio.freq);
                }
            }
        }

        if let Some(chunk4) = &state.chunk4 {
            if let Some(recipients) = &chunk4.availablerecipients {
                println!("\nRecipients (Sample):");
                let mut count = 0;
                for (cat, list) in recipients {
                    for r in list {
                        println!("  - [{}] {}", cat, r.callsign);
                        count += 1;
                        if count >= 10 {
                            break;
                        }
                    }
                    if count >= 10 {
                        break;
                    }
                }
                if count >= 10 {
                    println!("  ... and more");
                }
            }
        }
    }

    fn send_request(&self) {
        println!("Sending RequestUpdate to VAICOM...");
        match self.runtime.block_on(self.client.send_request_update()) {
            Ok(_) => println!("✓ RequestUpdate sent successfully."),
            Err(e) => println!("✗ Failed to send request: {}", e),
        }
    }

    fn show_events(&self) {
        println!(
            "Listening for radio events on port {} (5s timeout)...",
            VAICOM_EVENTS_PORT
        );

        let addr = format!("0.0.0.0:{}", VAICOM_EVENTS_PORT);
        let socket = match UdpSocket::bind(&addr) {
            Ok(s) => s,
            Err(e) => {
                println!("Error binding to port {}: {}", VAICOM_EVENTS_PORT, e);
                return;
            }
        };

        if let Err(e) = socket.set_read_timeout(Some(Duration::from_millis(500))) {
            println!("Error setting timeout: {}", e);
            return;
        }

        let mut buffer = [0u8; 65535];
        let start = Instant::now();
        let timeout = Duration::from_secs(5);
        let mut count = 0;

        while start.elapsed() < timeout {
            match socket.recv_from(&mut buffer) {
                Ok((size, _)) => {
                    if let Ok(event) = serde_json::from_slice::<RadioEvent>(&buffer[..size]) {
                        if event.domsg {
                            println!(
                                "[EVENT] From: {} To: {} Text: {}",
                                event.sender.id, event.receiver.id, event.text
                            );
                            count += 1;
                        }
                    }
                }
                Err(ref e)
                    if e.kind() == io::ErrorKind::WouldBlock
                        || e.kind() == io::ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(e) => {
                    println!("Error receiving data: {}", e);
                    return;
                }
            }
        }

        if count == 0 {
            println!("No radio events received during the period.");
        } else {
            println!("Captured {} events.", count);
        }
    }

    fn print_result(&self, result: &CheckResult) {
        let status = if result.success {
            "✓ PASSED"
        } else {
            "✗ FAILED"
        };
        println!("{}: {}", result.name, status);
        if let Some(msg) = &result.message {
            println!("  Message: {}", msg);
        }
    }
}
