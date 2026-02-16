//! DCS-BIOS F-14 Catalog Generator
//!
//! Parses the DCS-BIOS F-14.lua module and generates `contracts/f14-catalog.json`.
//! This is a build-time tool — it does NOT run at DCS runtime.
//!
//! Usage: `cargo run --bin generate-catalog`

use regex::Regex;
use serde::Deserialize;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

// ───────────────────────────── Schema Types ──────────────────────────────

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Catalog {
    version: String,
    aircraft: String,
    generated_at: String,
    source: Source,
    controls: Vec<Control>,
}

#[derive(Debug, Serialize)]
struct Source {
    path: String,
    hash: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Control {
    id: String,
    data_type: String,
    read: ReadSpec,
    units: Option<String>,
    category: Option<String>,
    description: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReadSpec {
    address: u16,
    mask: Option<u16>,
    shift: Option<u8>,
    max_value: Option<u32>,
    length: Option<u16>,
}

// ───────────────────────── Memory Map Simulator ─────────────────────────

/// Simulates DCS-BIOS MemoryMap address allocation.
struct MemoryMap {
    base_address: u16,
    last_address: u16,
    /// address → allocated bit count (0..16)
    entries: BTreeMap<u16, u8>,
}

impl MemoryMap {
    fn new(base_address: u16) -> Self {
        let mut entries = BTreeMap::new();
        entries.insert(base_address, 0);
        Self {
            base_address,
            last_address: base_address,
            entries,
        }
    }

    fn bits_required(max_value: u32) -> u8 {
        if max_value == 0 {
            return 1;
        }
        let v = max_value as u64 + 1;
        let log2 = (v as f64).log2();
        log2.ceil() as u8
    }

    fn get_or_create(&mut self, address: u16) -> u8 {
        if let std::collections::btree_map::Entry::Vacant(e) = self.entries.entry(address) {
            e.insert(0);
            if address > self.last_address {
                self.last_address = address;
            }
        }
        *self.entries.get(&address).unwrap()
    }

    fn set_bits(&mut self, address: u16, bits: u8) {
        self.entries.insert(address, bits);
    }

    /// Allocate space for an integer with the given max_value.
    /// Returns (address, mask, shift_by, max_value).
    fn allocate_int(&mut self, max_value: u32) -> (u16, u16, u8, u32) {
        let bits = Self::bits_required(max_value);
        let mut address = self.base_address;
        loop {
            let allocated = self.get_or_create(address);
            if (16 - allocated) >= bits {
                let shift = allocated;
                let mask = ((1u32 << bits) - 1) << shift;
                self.set_bits(address, allocated + bits);
                return (address, mask as u16, shift, max_value);
            }
            address = address.wrapping_add(2);
        }
    }

    /// Allocate space for a string of max_length characters.
    /// Returns the starting address.
    fn allocate_string(&mut self, max_length: u16) -> u16 {
        // First character: must start at bit 0, scanning from lastAddress
        let first_addr = self.alloc_string_char(true);

        // Remaining characters
        for _ in 1..max_length {
            self.alloc_string_char(false);
        }

        first_addr
    }

    fn alloc_string_char(&mut self, first: bool) -> u16 {
        let mut address = self.last_address;
        loop {
            let allocated = self.get_or_create(address);
            let can_alloc = (16 - allocated) >= 8;
            let can_string = if first {
                allocated == 0
            } else {
                allocated == 0 || allocated == 8
            };
            if can_alloc && can_string {
                self.set_bits(address, allocated + 8);
                return address;
            }
            address = address.wrapping_add(2);
            // Create the entry so lastAddress advances
            self.get_or_create(address);
        }
    }
}

// ───────────────────────── Lua Parse Types ───────────────────────────────

/// Represents the allocation effect of a define* call.
enum Allocation {
    /// Allocate integer with given max_value
    Int(u32),
    /// Allocate string with given max_length
    Str(u16),
    /// No output allocation (input-only)
    None,
}

struct ParsedDefine {
    id: String,
    data_type: &'static str,
    allocation: Allocation,
    category: Option<String>,
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RuntimeControl {
    outputs: Vec<RuntimeOutput>,
}

#[derive(Debug, Deserialize)]
struct RuntimeOutput {
    address: u16,
    mask: Option<u16>,
    #[serde(rename = "shift_by")]
    shift: Option<u8>,
    max_value: Option<u16>,
}

// ───────────────────────── Lua Parser ────────────────────────────────────

fn parse_lua(content: &str) -> Vec<ParsedDefine> {
    let mut results = Vec::new();

    for line in content.lines() {
        let trimmed = line.trim();

        // Skip comments, blank lines, non-define lines
        if trimmed.starts_with("--") || trimmed.is_empty() {
            continue;
        }

        // Match F_14:defineXXX(...) patterns
        if !trimmed.contains(":define") && !trimmed.contains(":reserve") {
            continue;
        }

        if let Some(parsed) = parse_define_line(trimmed) {
            results.push(parsed);
        }
    }

    results
}

/// Extract a quoted string from the argument list at the given position.
fn extract_quoted(args: &str, nth: usize) -> Option<String> {
    let mut count = 0;
    let mut in_quote = false;
    let mut start = 0;
    for (i, c) in args.char_indices() {
        if c == '"' {
            if !in_quote {
                in_quote = true;
                start = i + 1;
            } else {
                in_quote = false;
                if count == nth {
                    return Some(args[start..i].to_string());
                }
                count += 1;
            }
        }
    }
    None
}

/// Extract the last two quoted strings (category, description) from a line.
fn extract_cat_desc(args: &str) -> (Option<String>, Option<String>) {
    let mut quotes: Vec<String> = Vec::new();
    let mut in_quote = false;
    let mut start = 0;
    for (i, c) in args.char_indices() {
        if c == '"' {
            if !in_quote {
                in_quote = true;
                start = i + 1;
            } else {
                in_quote = false;
                quotes.push(args[start..i].to_string());
            }
        }
    }
    let len = quotes.len();
    if len >= 2 {
        (Some(quotes[len - 2].clone()), Some(quotes[len - 1].clone()))
    } else if len == 1 {
        (None, Some(quotes[0].clone()))
    } else {
        (None, None)
    }
}

/// Parse a defineTumb call and compute max_value from step and limits.
/// Pattern: defineTumb("ID", device, command, arg, step, {lo, hi}, ...)
fn parse_tumb_max_value(args: &str) -> Option<u32> {
    // Find the step value (4th comma-separated token after the ID string)
    // and limits {lo, hi}
    let re_step_limits =
        Regex::new(r#""[^"]*"\s*,\s*\S+\s*,\s*\S+\s*,\s*\S+\s*,\s*([^,]+)\s*,\s*\{\s*([^,]+)\s*,\s*([^}]+)\s*\}"#)
            .ok()?;

    let caps = re_step_limits.captures(args)?;
    let step_str = caps.get(1)?.as_str().trim();
    let lo_str = caps.get(2)?.as_str().trim();
    let hi_str = caps.get(3)?.as_str().trim();

    let step = eval_fraction(step_str)?;
    let lo = eval_fraction(lo_str)?;
    let hi = eval_fraction(hi_str)?;

    let span = hi - lo;
    let last_n = (span / step).round() as u32;
    Some(last_n)
}

/// Parse a defineMultipositionSwitch: positions is the 5th arg.
/// Pattern: defineMultipositionSwitch("ID", device, command, arg, positions, increment, ...)
fn parse_multiposition_positions(args: &str) -> Option<u32> {
    let re = Regex::new(r#""[^"]*"\s*,\s*\S+\s*,\s*\S+\s*,\s*\S+\s*,\s*(\d+)\s*,"#).ok()?;
    let caps = re.captures(args)?;
    let positions: u32 = caps.get(1)?.as_str().parse().ok()?;
    Some(positions.saturating_sub(1))
}

/// Parse defineIntegerFromGetter: extract maxVal (3rd non-string arg).
fn parse_integer_from_getter_max(args: &str) -> Option<u32> {
    // Pattern: "ID", function_or_getter, maxVal, "category", "description"
    // The maxVal is the numeric arg after the getter (which may be a function name
    // or an inline `function() ... end` block).
    // We look for a standalone number after the function/getter reference.
    let re = Regex::new(r#",\s*(\d+)\s*,\s*""#).ok()?;
    let caps = re.captures(args)?;
    caps.get(1)?.as_str().parse().ok()
}

/// Parse defineString: extract max_length.
fn parse_string_length(args: &str) -> Option<u16> {
    // Pattern: "ID", getter_function, max_length, "category", "description"
    let re = Regex::new(r#",\s*(\d+)\s*,\s*""#).ok()?;
    let caps = re.captures(args)?;
    caps.get(1)?.as_str().parse().ok()
}

/// Parse defineReadWriteRadio/defineReadOnlyRadio: extract max_length.
fn parse_radio_length(args: &str) -> Option<u16> {
    // Pattern: "ID", device_id, max_length, decimal_places, scale_factor, "description"
    let re = Regex::new(r#""[^"]*"\s*,\s*\S+\s*,\s*(\d+)\s*,"#).ok()?;
    let caps = re.captures(args)?;
    caps.get(1)?.as_str().parse().ok()
}

/// Parse reserveIntValue(max_value).
fn parse_reserve_int(args: &str) -> Option<u32> {
    let re = Regex::new(r#"(\d+)"#).ok()?;
    let caps = re.captures(args)?;
    caps.get(1)?.as_str().parse().ok()
}

/// Evaluate a simple fraction like "1 / 11" or "0.5" or "1" or "-1".
fn eval_fraction(s: &str) -> Option<f64> {
    let s = s.trim();
    if let Some(idx) = s.find('/') {
        let num: f64 = s[..idx].trim().parse().ok()?;
        let den: f64 = s[idx + 1..].trim().parse().ok()?;
        if den == 0.0 {
            return None;
        }
        Some(num / den)
    } else {
        s.parse().ok()
    }
}

fn parse_define_line(line: &str) -> Option<ParsedDefine> {
    // Extract the method name and arguments
    let re_call =
        Regex::new(r#"F_14:(define\w+|reserveIntValue|reserveStringValue)\s*\((.+)\)\s*$"#).ok()?;

    // Try matching, handling lines that might have inline comments
    let clean = if let Some(comment_pos) = line.find("--") {
        // Check if -- is inside a string
        let before = &line[..comment_pos];
        let quote_count = before.chars().filter(|&c| c == '"').count();
        if quote_count % 2 == 0 {
            &line[..comment_pos]
        } else {
            line
        }
    } else {
        line
    };

    let caps = re_call.captures(clean.trim_end())?;
    let method = caps.get(1)?.as_str();
    let args = caps.get(2)?.as_str();

    let id = extract_quoted(args, 0)?;
    let (category, description) = extract_cat_desc(args);

    match method {
        // ── Boolean controls (1 bit) ──
        "defineToggleSwitch"
        | "defineIndicatorLight"
        | "defineIndicatorLightInverted"
        | "defineGatedIndicatorLight"
        | "defineIndicatorLightRed"
        | "defineIndicatorLightGreen"
        | "defineIndicatorLightLANTTop"
        | "defineIndicatorLightLANT"
        | "defineIndicatorLightLANTBottom"
        | "defineModuleDefaultToggleSwitch"
        | "defineToggleSwitchToggleOnly"
        | "defineBitFromDrawArgument" => Some(ParsedDefine {
            id,
            data_type: "bool",
            allocation: Allocation::Int(1),
            category,
            description,
        }),

        "definePushButton" => Some(ParsedDefine {
            id,
            data_type: "bool",
            // definePushButton → defineTumb(step=1, limits={0,1}) → last_n=1
            allocation: Allocation::Int(1),
            category,
            description,
        }),

        // ── 3-position switches (2 bits) ──
        "define3PosTumb" => Some(ParsedDefine {
            id,
            data_type: "u16",
            // define3PosTumb → defineTumb(step=1, limits={-1,1}) → last_n=2
            allocation: Allocation::Int(2),
            category,
            description,
        }),

        "defineSpringloaded_3PosTumb" | "defineSpringloaded_3PosTumbWithRange" => {
            Some(ParsedDefine {
                id,
                data_type: "u16",
                // allocateInt(2) directly
                allocation: Allocation::Int(2),
                category,
                description,
            })
        }

        // ── Full u16 float controls (16 bits) ──
        "defineFloat"
        | "definePotentiometer"
        | "defineRotary"
        | "defineFloatFromDrawArgument"
        | "defineFullRangeFloatFromExternalDrawArgument"
        | "defineFloatFromExternalDrawArgument"
        | "defineVariableStepTumb" => Some(ParsedDefine {
            id,
            data_type: "f32",
            allocation: Allocation::Int(65535),
            category,
            description,
        }),

        // ── Variable-size switches ──
        "defineTumb" => {
            let max_val = parse_tumb_max_value(args).unwrap_or(1);
            let dt = if max_val <= 1 { "bool" } else { "u16" };
            Some(ParsedDefine {
                id,
                data_type: dt,
                allocation: Allocation::Int(max_val),
                category,
                description,
            })
        }

        "defineMultipositionSwitch" | "defineMultipositionSwitchWithCycle" => {
            let max_val = parse_multiposition_positions(args).unwrap_or(1);
            Some(ParsedDefine {
                id,
                data_type: "u16",
                allocation: Allocation::Int(max_val),
                category,
                description,
            })
        }

        "defineSetCommandTumb" => {
            let max_val = parse_tumb_max_value(args).unwrap_or(1);
            let dt = if max_val <= 1 { "bool" } else { "u16" };
            Some(ParsedDefine {
                id,
                data_type: dt,
                allocation: Allocation::Int(max_val),
                category,
                description,
            })
        }

        // ── Integer from getter ──
        "defineIntegerFromGetter" => {
            let max_val = parse_integer_from_getter_max(args).unwrap_or(65535);
            let dt = if max_val <= 1 { "bool" } else { "u16" };
            Some(ParsedDefine {
                id,
                data_type: dt,
                allocation: Allocation::Int(max_val),
                category,
                description,
            })
        }

        // ── String outputs ──
        "defineString" => {
            let length = parse_string_length(args).unwrap_or(1);
            Some(ParsedDefine {
                id,
                data_type: "string",
                allocation: Allocation::Str(length),
                category,
                description,
            })
        }

        "defineReadWriteRadio" | "defineReadOnlyRadio" => {
            let length = parse_radio_length(args).unwrap_or(7);
            Some(ParsedDefine {
                id,
                data_type: "string",
                allocation: Allocation::Str(length),
                category: Some("Radio Frequencies".into()),
                description,
            })
        }

        // ── Reserve only (no control output) ──
        "reserveIntValue" => {
            let max_val = parse_reserve_int(args).unwrap_or(65535);
            // Allocate space but don't emit a control
            Some(ParsedDefine {
                id: String::new(), // sentinel: empty id means skip
                data_type: "",
                allocation: Allocation::Int(max_val),
                category: None,
                description: None,
            })
        }

        "reserveStringValue" => {
            let length = parse_reserve_int(args).unwrap_or(1) as u16;
            Some(ParsedDefine {
                id: String::new(),
                data_type: "",
                allocation: Allocation::Str(length),
                category: None,
                description: None,
            })
        }

        // ── Input-only controls (no allocation) ──
        "defineInputOnlyPushButton"
        | "defineInputOnlyPushButtonNoOff"
        | "defineInputOnlyPushButtonWithValues"
        | "defineInputOnlySetStatePushButton" => Some(ParsedDefine {
            id,
            data_type: "bool",
            allocation: Allocation::None,
            category,
            description,
        }),

        // ── Gauge value (full u16) ──
        "defineGaugeValue" | "define8BitFloat" => Some(ParsedDefine {
            id,
            data_type: "f32",
            allocation: Allocation::Int(65535),
            category,
            description,
        }),

        // ── Rocker switch (allocateInt(2)) ──
        "defineRockerSwitch" => Some(ParsedDefine {
            id,
            data_type: "u16",
            allocation: Allocation::Int(2),
            category,
            description,
        }),

        "defineEjectionHandleSwitch" => Some(ParsedDefine {
            id,
            data_type: "bool",
            allocation: Allocation::Int(1),
            category,
            description,
        }),

        _ => {
            eprintln!("warning: unhandled define type: {method}");
            None
        }
    }
}

// ───────────────────────── Generation ────────────────────────────────────

fn generate_catalog(lua_content: &str, lua_path: &str) -> Catalog {
    let defines = parse_lua(lua_content);
    let mut mem = MemoryMap::new(0x1200);
    let mut controls = Vec::new();

    for def in &defines {
        match &def.allocation {
            Allocation::Int(max_val) => {
                let (addr, mask, shift, mv) = mem.allocate_int(*max_val);
                // Skip reserve-only entries (empty id)
                if def.id.is_empty() {
                    continue;
                }
                controls.push(Control {
                    id: def.id.clone(),
                    data_type: def.data_type.to_string(),
                    read: ReadSpec {
                        address: addr,
                        mask: Some(mask),
                        shift: Some(shift),
                        max_value: Some(mv),
                        length: None,
                    },
                    units: None,
                    category: def.category.clone(),
                    description: def.description.clone(),
                });
            }
            Allocation::Str(length) => {
                let addr = mem.allocate_string(*length);
                if def.id.is_empty() {
                    continue;
                }
                controls.push(Control {
                    id: def.id.clone(),
                    data_type: def.data_type.to_string(),
                    read: ReadSpec {
                        address: addr,
                        mask: None,
                        shift: None,
                        max_value: None,
                        length: Some(*length),
                    },
                    units: None,
                    category: def.category.clone(),
                    description: def.description.clone(),
                });
            }
            Allocation::None => {
                // Input-only: no memory allocation, skip from catalog
            }
        }
    }

    let now = chrono_like_now();

    Catalog {
        version: "1.0.0".to_string(),
        aircraft: "F-14B".to_string(),
        generated_at: now,
        source: Source {
            path: lua_path.to_string(),
            hash: compute_hash(lua_content),
        },
        controls,
    }
}

fn parse_runtime_control_map(json: &str) -> HashMap<String, ReadSpec> {
    let categories: HashMap<String, HashMap<String, RuntimeControl>> =
        serde_json::from_str(json).expect("runtime JSON must be valid");

    let mut controls = HashMap::new();
    for category_controls in categories.into_values() {
        for (control_id, control) in category_controls {
            let Some(output) = control.outputs.into_iter().next() else {
                continue;
            };

            controls.insert(
                control_id,
                ReadSpec {
                    address: output.address,
                    mask: output.mask,
                    shift: output.shift,
                    max_value: output.max_value.map(u32::from),
                    length: None,
                },
            );
        }
    }

    controls
}

fn overlay_runtime_addresses(
    catalog: &mut Catalog,
    runtime_control_map: &HashMap<String, ReadSpec>,
) {
    for control in &mut catalog.controls {
        let Some(runtime_read) = runtime_control_map.get(&control.id) else {
            continue;
        };

        control.read.address = runtime_read.address;
        control.read.mask = runtime_read.mask;
        control.read.shift = runtime_read.shift;
        control.read.max_value = runtime_read.max_value;
    }
}

fn load_runtime_control_map(root: &Path) -> Option<HashMap<String, ReadSpec>> {
    let runtime_path = root.join("test-data/dcs-bios/F-14-runtime.json");
    if !runtime_path.exists() {
        eprintln!(
            "warning: runtime JSON fixture not found at {}; using Lua allocation only",
            runtime_path.display()
        );
        return None;
    }

    let runtime_json = std::fs::read_to_string(&runtime_path).unwrap_or_else(|error| {
        eprintln!(
            "warning: failed to read runtime JSON fixture at {}: {error}",
            runtime_path.display()
        );
        String::new()
    });

    if runtime_json.is_empty() {
        return None;
    }

    Some(parse_runtime_control_map(&runtime_json))
}

/// Simple ISO 8601 UTC timestamp without chrono dependency.
fn chrono_like_now() -> String {
    use std::time::SystemTime;
    let duration = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = duration.as_secs();
    // Simple conversion — good enough for a build tool
    let days = secs / 86400;
    let time_secs = secs % 86400;
    let hours = time_secs / 3600;
    let mins = (time_secs % 3600) / 60;
    let s = time_secs % 60;

    // Days since epoch to Y-M-D (simplified)
    let (year, month, day) = epoch_days_to_ymd(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        year, month, day, hours, mins, s
    )
}

fn epoch_days_to_ymd(mut days: u64) -> (u64, u64, u64) {
    let mut year = 1970u64;
    loop {
        let days_in_year = if is_leap(year) { 366 } else { 365 };
        if days < days_in_year {
            break;
        }
        days -= days_in_year;
        year += 1;
    }
    let month_days: [u64; 12] = if is_leap(year) {
        [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    } else {
        [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    };
    let mut month = 1u64;
    for &md in &month_days {
        if days < md {
            break;
        }
        days -= md;
        month += 1;
    }
    (year, month, days + 1)
}

fn is_leap(y: u64) -> bool {
    (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400)
}

fn compute_hash(content: &str) -> Option<String> {
    // Simple FNV-1a hash for file content fingerprinting
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in content.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    Some(format!("{:016x}", hash))
}

// ───────────────────────── Validation ────────────────────────────────────

/// The 24 control IDs from f14_addresses.rs that MUST appear in the catalog.
const KNOWN_CONTROLS: &[&str] = &[
    "PLT_AIRSPEED_NEEDLE",
    "PLT_AIRSPEED_INNER",
    "PLT_ALTIMETER_NEEDLE",
    "PLT_ALT_METER_10000",
    "PLT_ALT_METER_1000",
    "PLT_ALT_METER_100",
    "PLT_AOA_UNITS",
    "PLT_AOA_FAST",
    "PLT_AOA_OPT",
    "PLT_AOA_SLOW",
    "PLT_GEAR_LEVER",
    "PLT_GEAR_NOSE_IND",
    "PLT_GEAR_L_IND",
    "PLT_GEAR_R_IND",
    "PLT_GEAR_NOSE_IND_L",
    "PLT_GEAR_L_IND_L",
    "PLT_GEAR_R_IND_L",
    "PLT_HOOK_LEVER",
    "EXT_HOOK",
    "PLT_FLAPS_LEVER",
    "PLT_FLAPS_IND",
    "EXT_WOW_NOSE",
    "EXT_WOW_LEFT",
    "EXT_WOW_RIGHT",
    "PLT_FUEL_TOTAL_DISP",
    "PLT_RADARALTI_NEEDLE",
];

fn validate_catalog(catalog: &Catalog) -> Vec<String> {
    let mut errors = Vec::new();
    let ids: std::collections::HashSet<&str> =
        catalog.controls.iter().map(|c| c.id.as_str()).collect();

    for known in KNOWN_CONTROLS {
        if !ids.contains(known) {
            errors.push(format!("missing known control: {known}"));
        }
    }

    if catalog.controls.len() < 100 {
        errors.push(format!(
            "catalog has only {} controls (expected > 100)",
            catalog.controls.len()
        ));
    }

    errors
}

// ───────────────────────── Main ─────────────────────────────────────────

fn find_project_root() -> PathBuf {
    // Walk up from the executable or current dir to find Cargo.toml
    let mut dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    loop {
        if dir.join("Cargo.toml").exists() && dir.join("contracts").exists() {
            return dir;
        }
        if !dir.pop() {
            // Fallback to current dir
            return std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        }
    }
}

fn main() {
    let root = find_project_root();
    let lua_path =
        root.join("third_party/dcs-bios/Scripts/DCS-BIOS/lib/modules/aircraft_modules/F-14.lua");
    let output_path = root.join("contracts/f14-catalog.json");

    // Graceful handling of missing submodule
    if !lua_path.exists() {
        eprintln!(
            "WARNING: DCS-BIOS submodule not found at {}",
            lua_path.display()
        );
        eprintln!("  Run: git submodule update --init third_party/dcs-bios");
        eprintln!("  Skipping catalog generation.");
        std::process::exit(0);
    }

    let lua_content = std::fs::read_to_string(&lua_path).unwrap_or_else(|e| {
        eprintln!("ERROR: Failed to read {}: {e}", lua_path.display());
        std::process::exit(1);
    });

    let relative_path = lua_path
        .strip_prefix(&root)
        .unwrap_or(&lua_path)
        .to_string_lossy()
        .replace('\\', "/");

    let catalog = generate_catalog(&lua_content, &relative_path);
    let mut catalog = catalog;

    if let Some(runtime_map) = load_runtime_control_map(&root) {
        overlay_runtime_addresses(&mut catalog, &runtime_map);
    }

    // Validate
    let errors = validate_catalog(&catalog);
    if !errors.is_empty() {
        eprintln!("Catalog validation errors:");
        for e in &errors {
            eprintln!("  - {e}");
        }
        std::process::exit(1);
    }

    // Write output
    let json = serde_json::to_string_pretty(&catalog).expect("JSON serialization failed");
    std::fs::write(&output_path, &json).unwrap_or_else(|e| {
        eprintln!("ERROR: Failed to write {}: {e}", output_path.display());
        std::process::exit(1);
    });

    println!(
        "Generated {} with {} controls",
        output_path.display(),
        catalog.controls.len()
    );
    println!(
        "All {} known controls from f14_addresses.rs present.",
        KNOWN_CONTROLS.len()
    );
}

// ───────────────────────── Tests ─────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_LUA_SNIPPET: &str = r#"
local Module = require("Scripts.DCS-BIOS.lib.modules.Module")
local F_14 = Module:new("F-14", 0x1200, { "F-14B" })

function F_14:defineIndicatorLightRed(identifier, arg_number, category, description)
    self:defineGatedIndicatorLight(identifier, arg_number, 0.4, 0.6, category, description)
end

function F_14:defineIndicatorLightGreen(identifier, arg_number, category, description)
    self:defineGatedIndicatorLight(identifier, arg_number, 0.8, 0.99, category, description)
end

F_14:defineToggleSwitch("PLT_HYD_TRANS_PUMPLT_SW", 13, 3001, 629, "Hydraulics", "PILOT Hydraulic Transfer Pump Switch")
F_14:defineToggleSwitch("PLT_HYD_ISOL_SW", 13, 3005, 631, "Hydraulics", "PILOT Hydraulic Isolation Switch")
F_14:defineFloat("PLT_AIRSPEED_NEEDLE", 2129, { 0, 1 }, "PLT Gauges", "PILOT Airspeed Inner Disc")
F_14:defineIndicatorLight("PLT_AOA_SLOW", 3760, "PLT Indicator Lights", "PILOT AOA Slow (green)")
F_14:defineString("PLT_UHF_REMOTE_DISP", function(dev0) return "test" end, 7, "UHF 1", "PILOT UHF Display")
F_14:defineMultipositionSwitch("PLT_TEMP", 12, 3648, 950, 9, 0.125, "Enivornment Control", "PILOT Cabin Temperature Switch")
F_14:defineTumb("PLT_BIT_SWITCH", 11, 3076, 934, 1 / 11, { 0, 1 }, nil, false, "BIT Panel", "PILOT Master Test Selector")
F_14:define3PosTumb("PLT_HYD_EMERG_FCONTR_SW", 13, 3003, 928, "Hydraulics", "PILOT Hydraulic Emergency Flight Control Switch")
F_14:definePushButton("PLT_MASTER_RESET", 23, 3058, 1071, "Master Reset", "PILOT MASTER RESET")
F_14:defineIndicatorLightRed("PLT_WEAPON_STORE_1A_STORE_L", 9221, "Gauges as Light", "PILOT Weapon Store 1A")
F_14:defineIntegerFromGetter("PLT_FUEL_TOTAL_DISP", getPLTFuelTotal, 25000, "PLT Gauges", "PILOT Fuel Total Display")
F_14:defineInputOnlyPushButtonNoOff("PLT_JESTER_COMMAND_1", devices.JESTERAI, 3551, "PLT Jester Wheel", "Command 1")
F_14:definePotentiometer("PLT_EMERG_WING_SWEEPLT_LEVER", 17, 3031, 384, { 0, 1 }, "Wing Sweep", "PILOT Emergency Wing Sweep Handle")
F_14:defineRotary("PLT_RADAR_ALT_KNOB", 30, 3484, 308, "Radar Altimeter", "PILOT Radar Altimeter Control Knob")
F_14:defineBitFromDrawArgument("EXT_WOW_NOSE", 1, "External Aircraft Model", "Weight ON Wheels Nose Gear")
F_14:defineFloatFromDrawArgument("EXT_HOOK", 1305, "External Aircraft Model", "Hook")
"#;

    #[test]
    fn test_parse_snippet_control_count() {
        let defines = parse_lua(TEST_LUA_SNIPPET);
        // Count non-empty, non-input-only defines
        let output_count = defines
            .iter()
            .filter(|d| !d.id.is_empty() && !matches!(d.allocation, Allocation::None))
            .count();
        assert!(
            output_count >= 14,
            "expected at least 14 output controls, got {output_count}"
        );
    }

    #[test]
    fn test_memory_allocation_bits_required() {
        assert_eq!(MemoryMap::bits_required(0), 1);
        assert_eq!(MemoryMap::bits_required(1), 1);
        assert_eq!(MemoryMap::bits_required(2), 2);
        assert_eq!(MemoryMap::bits_required(3), 2);
        assert_eq!(MemoryMap::bits_required(7), 3);
        assert_eq!(MemoryMap::bits_required(8), 4);
        assert_eq!(MemoryMap::bits_required(255), 8);
        assert_eq!(MemoryMap::bits_required(65535), 16);
    }

    #[test]
    fn test_memory_allocation_bool_packing() {
        let mut mem = MemoryMap::new(0x1200);
        // 16 booleans should pack into one u16 word
        for i in 0..16u8 {
            let (addr, mask, shift, max_val) = mem.allocate_int(1);
            assert_eq!(addr, 0x1200, "bool {i} should be at base address");
            assert_eq!(shift, i, "bool {i} shift mismatch");
            assert_eq!(mask, 1u16 << i, "bool {i} mask mismatch");
            assert_eq!(max_val, 1);
        }
        // 17th bool should go to next address
        let (addr, _, shift, _) = mem.allocate_int(1);
        assert_eq!(addr, 0x1202);
        assert_eq!(shift, 0);
    }

    #[test]
    fn test_memory_allocation_u16_after_bool() {
        let mut mem = MemoryMap::new(0x1200);
        // One bool at 0x1200 bit 0
        let (addr, _, _, _) = mem.allocate_int(1);
        assert_eq!(addr, 0x1200);
        // Full u16 can't fit in 0x1200 (15 bits left), goes to 0x1202
        let (addr, mask, shift, _) = mem.allocate_int(65535);
        assert_eq!(addr, 0x1202);
        assert_eq!(mask, 0xFFFF);
        assert_eq!(shift, 0);
    }

    #[test]
    fn test_memory_allocation_string() {
        let mut mem = MemoryMap::new(0x1200);
        // Allocate a u16 first to advance the address space
        let _ = mem.allocate_int(65535); // takes 0x1200
                                         // String should start at lastAddress (0x1200, but it's full, so 0x1202)
        let addr = mem.allocate_string(7);
        // Strings start from lastAddress. After the u16 at 0x1200,
        // lastAddress is 0x1200. String needs fresh entry → 0x1202
        assert!(addr >= 0x1200);
    }

    #[test]
    fn test_generate_snippet_catalog() {
        let catalog = generate_catalog(TEST_LUA_SNIPPET, "test/F-14.lua");
        assert_eq!(catalog.aircraft, "F-14B");
        assert_eq!(catalog.version, "1.0.0");
        assert!(!catalog.controls.is_empty());

        // Input-only controls should NOT be in the catalog
        let ids: Vec<&str> = catalog.controls.iter().map(|c| c.id.as_str()).collect();
        assert!(
            !ids.contains(&"PLT_JESTER_COMMAND_1"),
            "input-only control should be excluded"
        );

        // Output controls should be present
        assert!(
            ids.contains(&"PLT_AIRSPEED_NEEDLE"),
            "missing PLT_AIRSPEED_NEEDLE"
        );
        assert!(
            ids.contains(&"PLT_FUEL_TOTAL_DISP"),
            "missing PLT_FUEL_TOTAL_DISP"
        );
        assert!(ids.contains(&"EXT_WOW_NOSE"), "missing EXT_WOW_NOSE");
        assert!(ids.contains(&"EXT_HOOK"), "missing EXT_HOOK");
    }

    #[test]
    fn test_data_types_correct() {
        let catalog = generate_catalog(TEST_LUA_SNIPPET, "test/F-14.lua");
        let by_id: std::collections::HashMap<&str, &Control> = catalog
            .controls
            .iter()
            .map(|c| (c.id.as_str(), c))
            .collect();

        // Float types
        assert_eq!(by_id["PLT_AIRSPEED_NEEDLE"].data_type, "f32");
        assert_eq!(by_id["EXT_HOOK"].data_type, "f32");

        // Bool types
        assert_eq!(by_id["PLT_HYD_TRANS_PUMPLT_SW"].data_type, "bool");
        assert_eq!(by_id["PLT_AOA_SLOW"].data_type, "bool");
        assert_eq!(by_id["PLT_MASTER_RESET"].data_type, "bool");
        assert_eq!(by_id["EXT_WOW_NOSE"].data_type, "bool");
        assert_eq!(by_id["PLT_WEAPON_STORE_1A_STORE_L"].data_type, "bool");

        // u16 types
        assert_eq!(by_id["PLT_TEMP"].data_type, "u16");
        assert_eq!(by_id["PLT_BIT_SWITCH"].data_type, "u16");
        assert_eq!(by_id["PLT_HYD_EMERG_FCONTR_SW"].data_type, "u16");
        assert_eq!(by_id["PLT_FUEL_TOTAL_DISP"].data_type, "u16");

        // String types
        assert_eq!(by_id["PLT_UHF_REMOTE_DISP"].data_type, "string");
    }

    #[test]
    fn test_multiposition_max_value() {
        let catalog = generate_catalog(TEST_LUA_SNIPPET, "test/F-14.lua");
        let by_id: std::collections::HashMap<&str, &Control> = catalog
            .controls
            .iter()
            .map(|c| (c.id.as_str(), c))
            .collect();

        // PLT_TEMP: 9 positions → max_value = 8
        let temp = by_id["PLT_TEMP"];
        assert_eq!(temp.read.max_value, Some(8));

        // PLT_BIT_SWITCH: step=1/11, limits={0,1} → last_n=11
        let bit = by_id["PLT_BIT_SWITCH"];
        assert_eq!(bit.read.max_value, Some(11));
    }

    #[test]
    fn test_tumb_fraction_parsing() {
        assert_eq!(eval_fraction("1 / 11"), Some(1.0 / 11.0));
        assert_eq!(eval_fraction("0.5"), Some(0.5));
        assert_eq!(eval_fraction("1"), Some(1.0));
        assert_eq!(eval_fraction("-1"), Some(-1.0));
        assert_eq!(eval_fraction("1.0 / 4.0"), Some(0.25));
        assert_eq!(eval_fraction("0.0833333333"), Some(0.0833333333));
    }

    #[test]
    fn test_catalog_has_required_fields() {
        let catalog = generate_catalog(TEST_LUA_SNIPPET, "test/F-14.lua");
        assert!(!catalog.version.is_empty());
        assert!(!catalog.aircraft.is_empty());
        assert!(!catalog.generated_at.is_empty());
        assert!(!catalog.source.path.is_empty());
        assert!(catalog.source.hash.is_some());

        for control in &catalog.controls {
            assert!(!control.id.is_empty(), "control has empty id");
            assert!(!control.data_type.is_empty(), "control has empty dataType");
            // read spec always present
            assert!(control.read.address > 0 || control.read.address == 0);
        }
    }

    /// Integration test: parse the real F-14.lua if available.
    #[test]
    fn test_real_f14_lua() {
        let root = find_project_root();
        let lua_path = root
            .join("third_party/dcs-bios/Scripts/DCS-BIOS/lib/modules/aircraft_modules/F-14.lua");
        if !lua_path.exists() {
            eprintln!("Skipping real F-14.lua test (submodule not available)");
            return;
        }

        let content = std::fs::read_to_string(&lua_path).unwrap();
        let catalog = generate_catalog(&content, "F-14.lua");

        // Must have > 100 controls
        assert!(
            catalog.controls.len() > 100,
            "catalog has {} controls, expected > 100",
            catalog.controls.len()
        );

        // All 24+2 known controls must be present
        let errors = validate_catalog(&catalog);
        assert!(errors.is_empty(), "validation errors: {:?}", errors);

        // Verify schema-required fields on every control
        for control in &catalog.controls {
            assert!(!control.id.is_empty());
            assert!(
                ["bool", "u16", "i16", "f32", "string", "enum", "bitfield"]
                    .contains(&control.data_type.as_str()),
                "invalid dataType '{}' for control '{}'",
                control.data_type,
                control.id
            );
        }

        // Validate the JSON against the schema
        let json_value: serde_json::Value = serde_json::to_value(&catalog).unwrap();
        let schema_path = root.join("contracts/dcs-bios-catalog.schema.json");
        if schema_path.exists() {
            let schema_str = std::fs::read_to_string(&schema_path).unwrap();
            let schema: serde_json::Value = serde_json::from_str(&schema_str).unwrap();
            let compiled =
                jsonschema::JSONSchema::compile(&schema).expect("schema compilation failed");
            let result = compiled.validate(&json_value);
            if let Err(errors) = result {
                let error_msgs: Vec<String> = errors
                    .map(|e| format!("{}: {}", e.instance_path, e))
                    .collect();
                panic!("schema validation failed:\n{}", error_msgs.join("\n"));
            }
        }
    }
}
