use regex::Regex;

/// Represents the allocation effect of a define* call.
pub enum Allocation {
    /// Allocate integer with given max_value
    Int(u32),
    /// Allocate string with given max_length
    Str(u16),
    /// No output allocation (input-only)
    None,
}

pub struct ParsedDefine {
    pub id: String,
    pub data_type: &'static str,
    pub allocation: Allocation,
    pub category: Option<String>,
    pub description: Option<String>,
}

pub fn parse_lua(content: &str) -> Vec<ParsedDefine> {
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
pub fn eval_fraction(s: &str) -> Option<f64> {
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
        // -- Boolean controls (1 bit) --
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
            // definePushButton -> defineTumb(step=1, limits={0,1}) -> last_n=1
            allocation: Allocation::Int(1),
            category,
            description,
        }),

        // -- 3-position switches (2 bits) --
        "define3PosTumb" => Some(ParsedDefine {
            id,
            data_type: "u16",
            // define3PosTumb -> defineTumb(step=1, limits={-1,1}) -> last_n=2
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

        // -- Full u16 float controls (16 bits) --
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

        // -- Variable-size switches --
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

        // -- Integer from getter --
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

        // -- String outputs --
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

        // -- Reserve only (no control output) --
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

        // -- Input-only controls (no allocation) --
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

        // -- Gauge value (full u16) --
        "defineGaugeValue" | "define8BitFloat" => Some(ParsedDefine {
            id,
            data_type: "f32",
            allocation: Allocation::Int(65535),
            category,
            description,
        }),

        // -- Rocker switch (allocateInt(2)) --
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
