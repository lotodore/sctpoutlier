// SPDX-License-Identifier: MIT OR Apache-2.0

//! The testobject based on the C++ implementation of dcsctp in WebRTC.

use super::{LINE_WIDTH, base, comment, prefixed, testobject_blocks, testobject_header};
use crate::spec::{Action, Limit, Size, Spec, Stack, Time};

/// Reduced to what a test needs, see `base`.
const BASE: &str = include_str!("../../base/cppdcsctp/testobject_base.cc");
const BASE_HEADER: &str = include_str!("../../base/cppdcsctp/testobject_base.h");

/// What the C++ code needs besides the test itself.
#[derive(Default)]
struct CppParts {
    /// Type, name, value and meaning.
    constants: Vec<(&'static str, String, String, &'static str)>,
    flood: bool,
}

/// The files of the testobject.
pub fn files(spec: &Spec, id: &str) -> Vec<(&'static str, String)> {
    let testobject = testobject(spec, id);
    let [base, header] = base::cpp(BASE, BASE_HEADER, spec, &testobject);
    vec![
        ("testobject.cc", testobject),
        ("testobject_base.cc", base),
        ("testobject_base.h", header),
    ]
}

fn testobject(spec: &Spec, id: &str) -> String {
    let mut parts = CppParts::default();
    let accept = ["Testobject testobject(TEST_ID, options);"];
    let report = "testobject.report_messages();";
    let blocks = testobject_blocks(spec, &accept, report, |action| {
        testobject_code(action, &mut parts)
    });

    let mut text = String::from("// SPDX-License-Identifier: MIT OR Apache-2.0\n//\n");
    let header = testobject_header(spec, Stack::Cppdcsctp, LINE_WIDTH - 3);
    text.push_str(&prefixed("//", &header));
    text.push_str(&format!(
        "#include <exception>\n#include <iostream>\n\n#include \"testobject_base.h\"\n\n\
         // Name of the test and start of the SHA-256 of its specification.\n\
         constexpr char TEST_ID[] = \"{id}\";\n"
    ));
    for (kind, name, value, meaning) in &parts.constants {
        text.push_str(&format!(
            "\n// {meaning}\nconstexpr {kind} {name} = {value};\n"
        ));
    }
    if parts.flood {
        text.push_str(FLOOD_FUNCTION);
    }
    text.push_str("\n// The test from the point of view of the application.\nstatic void test() {");
    for block in &blocks {
        let lines = comment(&block.quotes, &block.explanation, LINE_WIDTH - 5);
        text.push('\n');
        text.push_str(&prefixed("  //", &lines));
        for line in &block.code {
            text.push_str(&format!("  {line}\n"));
        }
    }
    text.push_str("}\n");
    text.push_str(MAIN_FUNCTION);
    text
}

const MAIN_FUNCTION: &str = r#"
// Runs the test above and prints the error if it fails.
int main() {
  try {
    test();
    return 0;
  } catch (const std::exception& error) {
    std::cerr << "error: " << error.what() << "\n";
    return 1;
  }
}
"#;

const FLOOD_FUNCTION: &str = r#"
// Sends the same message again and again until the diagtool has seen enough. A full
// send buffer is no reason to stop, therefore the result of send_message() does not
// matter.
//
// dcsctp has no threads of its own. It handles received packets and expired timers
// in diagtool_is_waiting(), after every block of messages.
static void send_without_break(Testobject& testobject, uint16_t sid, const char* text) {
  while (!testobject.diagtool_is_waiting()) {
    for (int i = 0; i < MESSAGES_PER_CHECK; i++) {
      testobject.send_message(sid, text);
    }
  }
}
"#;

/// The C++ code of one statement. Waiting for a message needs none, because the
/// application reports all of them at the end.
fn testobject_code(action: &Action, parts: &mut CppParts) -> Vec<String> {
    let line = match action {
        Action::BeServer => "dcsctp::DcSctpOptions options;".to_owned(),
        Action::EnableStreamReset => {
            "// Nothing to do, dcsctp accepts stream resets by default.".to_owned()
        }
        Action::EnableInterleaving => "options.enable_message_interleaving = true;".to_owned(),
        Action::DisableNagle => "// Nothing to do, dcsctp has no such option.".to_owned(),
        Action::SetAddresses(_) => {
            "// Nothing to do here, see open_udp_socket() in testobject_base.cc.".to_owned()
        }
        Action::SetRto(rto) => {
            let (name, millis) = ("RTO".to_owned(), rto.as_millis().to_string());
            let meaning = "Retransmission timeout (RTO) in milliseconds.";
            parts.constants.push(("int", name, millis, meaning));
            let options = ["rto_initial", "rto_min", "rto_max"];
            return options
                .map(|o| format!("options.{o} = dcsctp::DurationMs(RTO);"))
                .into();
        }
        Action::SetHeartbeat(time) => {
            let name = "HEARTBEAT_INTERVAL".to_owned();
            let meaning = "In milliseconds, without sending anything else.";
            parts
                .constants
                .push(("int", name, cpp_time(*time), meaning));
            "options.heartbeat_interval = dcsctp::DurationMs(HEARTBEAT_INTERVAL);".to_owned()
        }
        Action::SetSendBuffer(size) => {
            let name = "SEND_BUFFER_SIZE".to_owned();
            let meaning = "Size of the send buffer in bytes.";
            parts
                .constants
                .push(("size_t", name, cpp_size(*size), meaning));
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
                .push(("size_t", name, cpp_size(*size), meaning));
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
                let constant = format!("{}_LENGTH", name.to_uppercase());
                code.push(format!(
                    "const std::string {name}_text = filled_up({text}, {constant});"
                ));
                text = format!("{name}_text");
                let meaning = "Length of the message in bytes.";
                parts
                    .constants
                    .push(("size_t", constant, cpp_size(*size), meaning));
            }
            let call = match limit {
                Some(Limit::Retransmissions(times)) => {
                    format!("send_unreliable_message({sid}, {text}, {times})")
                }
                Some(Limit::Lifetime(time)) => {
                    let constant = format!("{}_LIFETIME", name.to_uppercase());
                    let call = format!("send_expiring_message({sid}, {text}, {constant})");
                    let meaning = "In milliseconds, then the message is abandoned.";
                    parts
                        .constants
                        .push(("int", constant, cpp_time(*time), meaning));
                    call
                }
                None => format!("send_message({sid}, {text})"),
            };
            let send = format!("check(testobject.{call}, \"cannot send\");");
            let Some(count) = count else {
                code.push(send);
                return code;
            };
            let constant = format!("{}_MESSAGES", name.to_uppercase());
            code.push(format!("for (int i = 0; i < {constant}; i++) {{"));
            code.push(format!("  {send}"));
            if *each_acknowledged {
                code.push("  testobject.wait_until_acknowledged();".to_owned());
            }
            code.push("}".to_owned());
            let meaning = "How many messages to send.";
            parts
                .constants
                .push(("int", constant, count.to_string(), meaning));
            return code;
        }
        Action::Flood { name, sid, .. } => {
            if !parts.flood {
                let constant = "MESSAGES_PER_CHECK".to_owned();
                let meaning = "See send_without_break().";
                parts
                    .constants
                    .push(("int", constant, "1000".to_owned(), meaning));
            }
            parts.flood = true;
            format!("send_without_break(testobject, {sid}, \"{name}\");")
        }
        Action::WaitAcknowledged => "testobject.wait_until_acknowledged();".to_owned(),
        Action::WaitAbandoned => "testobject.wait_until_abandoned();".to_owned(),
        Action::Sync(name) => format!("testobject.sync_with_diagtool(\"{name}\");"),
        Action::CheckUnacknowledged(_) => "testobject.report_status();".to_owned(),
        _ => return Vec::new(),
    };
    vec![line]
}

/// A time in milliseconds.
fn cpp_time(time: Time) -> String {
    match time {
        Time::Fixed(duration) => duration.as_millis().to_string(),
        Time::RtoMultipliedBy(1) => "RTO".to_owned(),
        Time::RtoMultipliedBy(factor) => format!("{factor} * RTO"),
        Time::RtoDividedBy(divisor) => format!("RTO / {divisor}"),
    }
}

fn cpp_size(size: Size) -> String {
    format!("{}{}", size.number, " * 1024".repeat(size.kilo))
}
