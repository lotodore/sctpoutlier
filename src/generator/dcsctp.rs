// SPDX-License-Identifier: MIT OR Apache-2.0

//! The testobject based on dcsctp, in Rust.

use std::time::Duration;

use super::{
    LINE_WIDTH, base, comment, prefixed, rust_duration, testobject_blocks, testobject_header,
};
use crate::spec::{Action, Limit, Size, Spec, Stack, Time};

/// Reduced to what a test needs, see `base`.
const BASE: &str = include_str!("../../base/dcsctp/testobject_base.rs");
/// These two are the same for all tests.
const CARGO_TOML: &str = include_str!("../../base/dcsctp/Cargo.toml");
const CARGO_LOCK: &str = include_str!("../../base/dcsctp/Cargo.lock");

/// The release of dcsctp that `Cargo.toml` and `Cargo.lock` select.
pub fn locked_release() -> &'static str {
    let mut lines = CARGO_TOML.lines();
    let release = lines.find_map(|line| line.strip_prefix("dcsctp = \"=")?.strip_suffix('"'));
    release.expect("Cargo.toml selects one release")
}

/// What the code needs besides the test itself.
#[derive(Default)]
struct Parts {
    rto: Option<Duration>,
    /// Whether a fixed duration occurs, or the RTO.
    duration: bool,
    /// Whether an option differs from its default value.
    changed_options: bool,
    /// Name, type, value and meaning.
    constants: Vec<(String, &'static str, String, &'static str)>,
    flood: bool,
    /// Whether a message is longer than its name.
    filled_up: bool,
}

/// The files of the testobject.
pub fn files(spec: &Spec, id: &str) -> Vec<(&'static str, String)> {
    let testobject = testobject(spec, id);
    vec![
        ("testobject_base.rs", base::rust(BASE, spec, &testobject)),
        ("testobject.rs", testobject),
        ("Cargo.toml", CARGO_TOML.to_owned()),
        ("Cargo.lock", CARGO_LOCK.to_owned()),
    ]
}

fn testobject(spec: &Spec, id: &str) -> String {
    let mut parts = Parts {
        changed_options: spec.statements().any(|s| {
            use Action::*;
            let action = &s.action;
            matches!(
                action,
                SetRto(_)
                    | SetHeartbeat(_)
                    | SetSendBuffer(_)
                    | SetReceiveBuffer(_)
                    | EnableInterleaving
            )
        }),
        ..Parts::default()
    };
    let accept = ["let mut testobject = Testobject::start(TEST_ID, &options)?;"];
    let report = "testobject.report_messages();";
    let blocks = testobject_blocks(spec, &accept, report, |action| {
        testobject_code(action, &mut parts)
    });

    let mut text = String::from("// SPDX-License-Identifier: MIT OR Apache-2.0\n\n");
    let header = testobject_header(spec, Stack::Dcsctp, LINE_WIDTH - 4);
    text.push_str(&prefixed("//!", &header));
    text.push_str(
        "\n#![forbid(unsafe_code)]\n\n\
         mod testobject_base;\n\
         use dcsctp::api::Options;\n",
    );
    if parts.duration {
        text.push_str("use std::time::Duration;\n");
    }
    let imports = if parts.filled_up {
        "{Testobject, filled_up}"
    } else {
        "Testobject"
    };
    text.push_str(&format!(
        "use testobject_base::{imports};\n\n\
         /// Name of the test and start of the SHA-256 of its specification.\n\
         const TEST_ID: &str = \"{id}\";\n"
    ));
    if let Some(rto) = parts.rto {
        let rto = rust_duration(rto);
        text.push_str(&format!(
            "\n/// Retransmission timeout (RTO).\nconst RTO: Duration = {rto};\n"
        ));
    }
    for (name, kind, value, meaning) in &parts.constants {
        text.push_str(&format!(
            "\n/// {meaning}\nconst {name}: {kind} = {value};\n"
        ));
    }
    text.push_str(
        "\n/// The test from the point of view of the application.\n\
         fn main() -> Result<(), String> {\n",
    );
    for block in &blocks {
        let lines = comment(&block.quotes, &block.explanation, LINE_WIDTH - 7);
        text.push_str(&prefixed("    //", &lines));
        for line in &block.code {
            text.push_str(&format!("    {line}\n"));
        }
        text.push('\n');
    }
    text.push_str("    Ok(())\n}\n");
    if parts.flood {
        text.push_str(FLOOD_FUNCTION);
    }
    text
}

const FLOOD_FUNCTION: &str = r#"
/// Sends the same message again and again until the diagtool has seen enough. A
/// full send buffer is no reason to stop, therefore the result of `send_message`
/// does not matter.
///
/// dcsctp has no threads of its own. It handles received packets and expired
/// timers in `diagtool_is_waiting`, after every block of messages.
fn send_without_break(testobject: &mut Testobject, sid: u16, text: &str) {
    while !testobject.diagtool_is_waiting() {
        for _ in 0..MESSAGES_PER_CHECK {
            let _ = testobject.send_message(sid, text);
        }
    }
}
"#;

/// The Rust code of one statement. Waiting for a message needs none, because the
/// application reports all of them at the end.
fn testobject_code(action: &Action, parts: &mut Parts) -> Vec<String> {
    let line = match action {
        Action::BeServer => {
            let mutable = if parts.changed_options { "mut " } else { "" };
            format!("let {mutable}options = Options::default();")
        }
        Action::EnableStreamReset => {
            "// Nothing to do, dcsctp accepts stream resets by default.".to_owned()
        }
        Action::EnableInterleaving => "options.enable_message_interleaving = true;".to_owned(),
        Action::DisableNagle => "// Nothing to do, dcsctp has no such option.".to_owned(),
        Action::SetAddresses(_) => {
            "// Nothing to do here, see `TESTOBJECT_ADDR` in testobject_base.rs.".to_owned()
        }
        Action::SetRto(rto) => {
            parts.rto = Some(*rto);
            parts.duration = true;
            let options = ["rto_initial", "rto_min", "rto_max"];
            return options.map(|o| format!("options.{o} = RTO;")).into();
        }
        Action::SetHeartbeat(time) => {
            parts.duration = true;
            format!("options.heartbeat_interval = {};", rust_time(*time))
        }
        Action::SetSendBuffer(size) => {
            let name = "SEND_BUFFER_SIZE".to_owned();
            let meaning = "Size of the send buffer in bytes.";
            parts
                .constants
                .push((name, "usize", rust_size(*size), meaning));
            let options = ["max_send_buffer_size", "per_stream_send_queue_limit"];
            return options
                .map(|o| format!("options.{o} = SEND_BUFFER_SIZE;"))
                .into();
        }
        Action::SetReceiveBuffer(size) => {
            let name = "RECEIVE_BUFFER_SIZE".to_owned();
            let meaning = "Size of the receive buffer in bytes.";
            parts
                .constants
                .push((name, "usize", rust_size(*size), meaning));
            "options.max_receiver_window_buffer_size = RECEIVE_BUFFER_SIZE;".to_owned()
        }
        Action::Send {
            name,
            sid,
            count,
            each_acknowledged,
            size,
            limit,
        } => {
            let mut code = Vec::new();
            let mut text = format!("\"{name}\"");
            if let Some(size) = size {
                parts.filled_up = true;
                let constant = format!("{}_LENGTH", name.to_uppercase());
                code.push(format!("let {name}_text = filled_up({text}, {constant});"));
                text = format!("&{name}_text");
                let meaning = "Length of the message in bytes.";
                parts
                    .constants
                    .push((constant, "usize", rust_size(*size), meaning));
            }
            let send = match limit {
                Some(Limit::Retransmissions(times)) => {
                    format!("testobject.send_unreliable_message({sid}, {text}, {times})?;")
                }
                Some(Limit::Lifetime(time)) => {
                    parts.duration = true;
                    let time = rust_time(*time);
                    format!("testobject.send_expiring_message({sid}, {text}, {time})?;")
                }
                None => format!("testobject.send_message({sid}, {text})?;"),
            };
            let Some(count) = count else {
                code.push(send);
                return code;
            };
            let constant = format!("{}_MESSAGES", name.to_uppercase());
            code.push(format!("for _ in 0..{constant} {{"));
            code.push(format!("    {send}"));
            if *each_acknowledged {
                code.push("    testobject.wait_until_acknowledged()?;".to_owned());
            }
            code.push("}".to_owned());
            let meaning = "How many messages to send.";
            parts
                .constants
                .push((constant, "u32", count.to_string(), meaning));
            return code;
        }
        Action::Flood { name, sid, .. } => {
            if !parts.flood {
                let constant = "MESSAGES_PER_CHECK".to_owned();
                let meaning = "See `send_without_break`.";
                parts
                    .constants
                    .push((constant, "u32", "1000".to_owned(), meaning));
            }
            parts.flood = true;
            format!("send_without_break(&mut testobject, {sid}, \"{name}\");")
        }
        Action::WaitAcknowledged => "testobject.wait_until_acknowledged()?;".to_owned(),
        Action::WaitAbandoned => "testobject.wait_until_abandoned()?;".to_owned(),
        Action::Sync(name) => format!("testobject.sync_with_diagtool(\"{name}\")?;"),
        Action::CheckUnacknowledged(_) => "testobject.report_status()?;".to_owned(),
        _ => return Vec::new(),
    };
    vec![line]
}

fn rust_time(time: Time) -> String {
    match time {
        Time::Fixed(duration) => rust_duration(duration),
        Time::RtoMultipliedBy(1) => "RTO".to_owned(),
        Time::RtoMultipliedBy(factor) => format!("{factor} * RTO"),
        Time::RtoDividedBy(divisor) => format!("RTO / {divisor}"),
    }
}

fn rust_size(size: Size) -> String {
    format!("{}{}", size.number, " * 1024".repeat(size.kilo))
}
