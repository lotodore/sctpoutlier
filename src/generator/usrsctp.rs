// SPDX-License-Identifier: MIT OR Apache-2.0

//! The testobject based on usrsctp, in C.

use super::{Block, LINE_WIDTH, base, comment, prefixed, testobject_blocks, testobject_header};
use crate::spec::{Action, Addresses, Limit, Size, Spec, Stack, Time};

/// Reduced to what a test needs, see `base`.
const BASE: &str = include_str!("../../base/usrsctp/testobject_base.c");
const BASE_HEADER: &str = include_str!("../../base/usrsctp/testobject_base.h");

/// Width of a tab in the C code.
const TAB_WIDTH: usize = 8;

/// What the C code needs besides the test itself.
#[derive(Default)]
struct CParts {
    constants: Vec<(String, String, &'static str)>,
    variables: Vec<&'static str>,
    flood: bool,
    /// Whether usrsctp calls a function for messages and events.
    callback: bool,
    /// Whether usrsctp has to know the addresses of the testobject.
    needs_addresses: bool,
    /// Whether the code of the next statement belongs into this function.
    in_callback: bool,
}

/// The files of the testobject.
pub fn files(spec: &Spec, id: &str) -> Vec<(&'static str, String)> {
    let testobject = testobject(spec, id);
    let [base, header] = base::c(BASE, BASE_HEADER, spec, &testobject);
    vec![
        ("testobject.c", testobject),
        ("testobject_base.c", base),
        ("testobject_base.h", header),
    ]
}

fn testobject(spec: &Spec, id: &str) -> String {
    let mut parts = CParts {
        callback: spec.statements().any(|s| s.action == Action::WaitAbandoned),
        needs_addresses: spec.addresses != Addresses::default(),
        ..CParts::default()
    };
    let mut accept = vec!["assoc = accept_association(sock, TEST_ID);"];
    if parts.callback {
        accept.extend([
            "/* From now on, usrsctp reports every abandoned message to handle_event(). */",
            "set_option(assoc, IPPROTO_SCTP, SCTP_EVENT, &send_failed, sizeof send_failed);",
        ]);
    }
    let report = "report_messages(assoc);";
    let blocks = testobject_blocks(spec, &accept, report, |action| {
        testobject_code(action, &mut parts)
    });
    let (callback, mut blocks): (Vec<_>, Vec<_>) =
        blocks.into_iter().partition(|b| b.after_abandonment);
    if parts.callback
        && let Some(end) = blocks.last_mut()
    {
        let hint = "The next step of the test is in handle_event().";
        end.explanation.insert(0, hint.to_owned());
    }
    if parts.flood {
        parts.constants.push((
            "MESSAGES_PER_CHECK".to_owned(),
            "1000".to_owned(),
            "see send_without_break()",
        ));
    }

    let mut text = String::from("/* SPDX-License-Identifier: MIT OR Apache-2.0 */\n/*\n");
    let header = testobject_header(spec, Stack::Usrsctp, LINE_WIDTH - 3);
    text.push_str(&prefixed(" *", &header));
    let stdlib = if parts.callback {
        "\n#include <stdlib.h>\n"
    } else {
        ""
    };
    text.push_str(&format!(
        " */\n#include \"testobject_base.h\"\n{stdlib}\n\
         /* Name of the test and start of the SHA-256 of its specification. */\n\
         #define TEST_ID \"{id}\"\n"
    ));
    if !parts.constants.is_empty() {
        text.push('\n');
        let width = |(name, value, _): &(String, String, &str)| name.len() + value.len() + 1;
        let widest = parts.constants.iter().map(width).max().unwrap_or_default();
        for (name, value, meaning) in &parts.constants {
            let definition = format!("{name} {value}");
            text.push_str(&format!("#define {definition:<widest$} /* {meaning} */\n"));
        }
    }
    if parts.flood {
        text.push_str(FLOOD_FUNCTION);
    }
    for block in &callback {
        text.push_str(&callback_function(block));
    }
    text.push_str(
        "\n/* The test from the point of view of the application. */\nint main(void)\n{\n",
    );
    for variable in &parts.variables {
        text.push_str(&format!("\t{variable}\n"));
    }
    text.push_str("\tstruct socket *sock, *assoc;\n");
    for block in &blocks {
        text.push('\n');
        text.push_str(&c_block(block, 1));
    }
    text.push_str("\treturn 0;\n}\n");
    text
}

const FLOOD_FUNCTION: &str = r#"
/*
 * Sends the same message again and again until the diagtool has seen enough. The
 * socket does not block meanwhile, because sending would otherwise wait forever
 * as soon as the send buffer is full. A full buffer is no reason to stop,
 * therefore the result of send_message() does not matter.
 *
 * Looking for the diagtool after every single message would slow this down so
 * much that a race with the timers of usrsctp becomes unlikely.
 */
static void send_without_break(struct socket *assoc, uint16_t sid, const char *text)
{
	check(usrsctp_set_non_blocking(assoc, 1) == 0, "usrsctp_set_non_blocking");
	while (!diagtool_is_waiting())
		for (int i = 0; i < MESSAGES_PER_CHECK; i++)
			send_message(assoc, sid, text);
	check(usrsctp_set_non_blocking(assoc, 0) == 0, "usrsctp_set_non_blocking");
}
"#;

/// The function that continues the test as soon as a message has been abandoned.
fn callback_function(block: &Block) -> String {
    CALLBACK_FUNCTION.replace("<block>\n", &c_block(block, 2))
}

const CALLBACK_FUNCTION: &str = r#"
/*
 * usrsctp calls this function for every message and event. When usrsctp reports
 * for the first time that it has abandoned a message, the test continues here,
 * while usrsctp is waiting. Everything else is ignored.
 */
static int handle_event(struct socket *assoc, union sctp_sockstore addr, void *data, size_t length,
                        struct sctp_rcvinfo info, int flags, void *context)
{
	static bool has_continued;
	const union sctp_notification *event = data;

	(void)addr;
	(void)length;
	(void)info;
	(void)context;
	/* There is no data when the association has ended. */
	if (data != NULL && (flags & MSG_NOTIFICATION) && event->sn_header.sn_type == SCTP_SEND_FAILED_EVENT &&
	    !has_continued) {
		has_continued = true;
		fprintf(to_diagtool, "a message was abandoned\n");
<block>
	}
	free(data); /* usrsctp leaves this to the application */
	return 1;
}
"#;

/// A block with its comment, indented by the given number of tabs.
fn c_block(block: &Block, tabs: usize) -> String {
    let lines = comment(
        &block.quotes,
        &block.explanation,
        LINE_WIDTH - tabs * TAB_WIDTH - 3,
    );
    let indent = "\t".repeat(tabs);
    let mut text = match &lines[..] {
        [] => String::new(),
        [line] => format!("{indent}/* {line} */\n"),
        _ => {
            let lines = prefixed(&format!("{indent} *"), &lines);
            format!("{indent}/*\n{lines}{indent} */\n")
        }
    };
    for line in &block.code {
        text.push_str(&format!("{indent}{line}\n"));
    }
    text
}

/// The C code of one statement. Waiting for a message needs none, because the
/// application reports all of them at the end.
fn testobject_code(action: &Action, parts: &mut CParts) -> Vec<String> {
    let set_option = |level: &str, option: &str, variable: &str| {
        format!("set_option(sock, {level}, {option}, &{variable}, sizeof {variable});")
    };
    let line = match action {
        Action::BeServer => {
            let callback = if parts.callback { "handle_event" } else { "" };
            let start = if parts.needs_addresses {
                "start_without_address"
            } else {
                "start"
            };
            format!("sock = {start}({callback});")
        }
        Action::SetAddresses(addresses) => {
            let addresses = addresses.list().iter();
            return addresses
                .map(|ip| format!("add_address(sock, \"{ip}\");"))
                .collect();
        }
        Action::EnableStreamReset => {
            parts.variables.push(
                "struct sctp_assoc_value allow_reset = { .assoc_value = SCTP_ENABLE_RESET_STREAM_REQ };",
            );
            set_option("IPPROTO_SCTP", "SCTP_ENABLE_STREAM_RESET", "allow_reset")
        }
        // usrsctp rejects the second option without the first one.
        Action::EnableInterleaving => {
            parts.variables.extend([
                "int level = FRAGMENTS_OF_ANY_STREAM;",
                "struct sctp_assoc_value interleaving = { .assoc_value = 1 };",
            ]);
            return vec![
                set_option("IPPROTO_SCTP", "SCTP_FRAGMENT_INTERLEAVE", "level"),
                set_option(
                    "IPPROTO_SCTP",
                    "SCTP_INTERLEAVING_SUPPORTED",
                    "interleaving",
                ),
            ];
        }
        Action::SetRto(rto) => {
            let (name, millis) = ("RTO".to_owned(), rto.as_millis().to_string());
            let meaning = "retransmission timeout in milliseconds";
            parts.constants.push((name, millis, meaning));
            parts.variables.push(
                "struct sctp_rtoinfo rto = { .srto_initial = RTO, .srto_min = RTO, .srto_max = RTO };",
            );
            set_option("IPPROTO_SCTP", "SCTP_RTOINFO", "rto")
        }
        Action::SetHeartbeat(time) => {
            let name = "HEARTBEAT_INTERVAL".to_owned();
            let meaning = "in milliseconds, without sending anything else";
            parts.constants.push((name, c_time(*time), meaning));
            parts.variables.push(
                "struct sctp_paddrparams heartbeat = { .spp_flags = SPP_HB_ENABLE, .spp_hbinterval = HEARTBEAT_INTERVAL };",
            );
            set_option("IPPROTO_SCTP", "SCTP_PEER_ADDR_PARAMS", "heartbeat")
        }
        Action::DisableNagle => {
            parts.variables.push("int on = 1;");
            set_option("IPPROTO_SCTP", "SCTP_NODELAY", "on")
        }
        Action::SetSendBuffer(size) => {
            let name = "SEND_BUFFER_SIZE".to_owned();
            parts.constants.push((name, c_size(*size), "in bytes"));
            parts.variables.push("int send_buffer = SEND_BUFFER_SIZE;");
            set_option("SOL_SOCKET", "SO_SNDBUF", "send_buffer")
        }
        Action::SetReceiveBuffer(size) => {
            let name = "RECEIVE_BUFFER_SIZE".to_owned();
            parts.constants.push((name, c_size(*size), "in bytes"));
            parts
                .variables
                .push("int receive_buffer = RECEIVE_BUFFER_SIZE;");
            set_option("SOL_SOCKET", "SO_RCVBUF", "receive_buffer")
        }
        Action::WaitAbandoned => {
            parts.in_callback = true;
            parts.variables.push(
                "struct sctp_event send_failed = { .se_type = SCTP_SEND_FAILED_EVENT, .se_on = 1 };",
            );
            return Vec::new();
        }
        // The function must return to usrsctp, even after an error.
        Action::Send {
            name, sid, size, ..
        } if parts.in_callback => {
            let mut code = Vec::new();
            let text = c_text(name, *size, &mut code, parts);
            code.push(format!("if (!send_message(assoc, {sid}, {text}))"));
            code.push(format!(
                "\tfprintf(to_diagtool, \"cannot send \\\"{name}\\\"\\n\");"
            ));
            return code;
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
            let text = c_text(name, *size, &mut code, parts);
            let call = match limit {
                Some(Limit::Retransmissions(times)) => {
                    format!("send_unreliable_message(assoc, {sid}, {text}, {times})")
                }
                Some(Limit::Lifetime(time)) => {
                    let constant = format!("{}_LIFETIME", name.to_uppercase());
                    let call = format!("send_expiring_message(assoc, {sid}, {text}, {constant})");
                    let meaning = "in milliseconds, then it is abandoned";
                    parts.constants.push((constant, c_time(*time), meaning));
                    call
                }
                None => format!("send_message(assoc, {sid}, {text})"),
            };
            let send = format!("check({call}, \"usrsctp_sendv\");");
            let Some(count) = count else {
                code.push(send);
                return code;
            };
            let constant = format!("{}_MESSAGES", name.to_uppercase());
            let head = format!("for (int i = 0; i < {constant}; i++)");
            parts
                .constants
                .push((constant, count.to_string(), "how many to send"));
            code.extend(if *each_acknowledged {
                vec![
                    format!("{head} {{"),
                    format!("\t{send}"),
                    "\twait_until_acknowledged(assoc);".to_owned(),
                    "}".to_owned(),
                ]
            } else {
                vec![head, format!("\t{send}")]
            });
            return code;
        }
        Action::Flood { name, sid, .. } => {
            parts.flood = true;
            format!("send_without_break(assoc, {sid}, \"{name}\");")
        }
        Action::WaitAcknowledged => "wait_until_acknowledged(assoc);".to_owned(),
        Action::Sync(name) => format!("sync_with_diagtool(\"{name}\");"),
        Action::CheckUnacknowledged(_) => "report_status(assoc);".to_owned(),
        _ => return Vec::new(),
    };
    vec![line]
}

/// The text of a message. If it is longer than the name, one more line of code creates it.
fn c_text(name: &str, size: Option<Size>, code: &mut Vec<String>, parts: &mut CParts) -> String {
    let Some(size) = size else {
        return format!("\"{name}\"");
    };
    let constant = format!("{}_LENGTH", name.to_uppercase());
    code.push(format!(
        "const char *{name}_text = filled_up(\"{name}\", {constant});"
    ));
    let meaning = "length of the message in bytes";
    parts.constants.push((constant, c_size(size), meaning));
    format!("{name}_text")
}

/// A time in milliseconds.
fn c_time(time: Time) -> String {
    match time {
        Time::Fixed(duration) => duration.as_millis().to_string(),
        Time::RtoMultipliedBy(1) => "RTO".to_owned(),
        Time::RtoMultipliedBy(factor) => format!("({factor} * RTO)"),
        Time::RtoDividedBy(divisor) => format!("(RTO / {divisor})"),
    }
}

fn c_size(size: Size) -> String {
    match size.kilo {
        0 => size.number.to_string(),
        kilo => format!("({}{})", size.number, " * 1024".repeat(kilo)),
    }
}
