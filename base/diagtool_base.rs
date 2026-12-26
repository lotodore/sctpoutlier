// SPDX-License-Identifier: MIT OR Apache-2.0

//! A minimal SCTP endpoint over UDP that sends exactly what the test asks for. It
//! only talks to this computer and uses nothing but the Rust standard library.
//!
//! The tests share this code, but every one only contains the parts it needs.
//!
//# if receives_data
//! Automatic behavior is limited to the handshake, SACKs, HEARTBEAT-ACKs and an
//! ABORT at the end. There are no retransmissions, because nothing gets lost on
//! the loopback interface.
//# else
//! Automatic behavior is limited to the handshake, HEARTBEAT-ACKs and an ABORT at
//! the end. There are no retransmissions, because nothing gets lost on the loopback
//! interface.
//# end

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, TcpListener, TcpStream, UdpSocket};
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

// Addresses. All of them are local, nothing leaves this computer.
const CONTROL_ADDR: &str = "127.0.0.1:9898"; // TCP, reports of the testobject
//# if paths

// Ports for SCTP over UDP, see `Diagtool::addresses` for the addresses.
const DIAGTOOL_PORT: u16 = 9899;
const TESTOBJECT_PORT: u16 = 9900;
//# else
//# if ipv6
const DIAGTOOL_ADDR: &str = "[::1]:9899"; // SCTP over UDP, this program
const TESTOBJECT_ADDR: &str = "[::1]:9900"; // SCTP over UDP, the testobject
//# else
const DIAGTOOL_ADDR: &str = "127.0.0.1:9899"; // SCTP over UDP, this program
const TESTOBJECT_ADDR: &str = "127.0.0.1:9900"; // SCTP over UDP, the testobject
//# end
//# end
const SCTP_PORT: u16 = 5000; // in the SCTP header, inside of UDP, for both sides

/// How long to wait for something the test needs before giving up.
const TIMEOUT: Duration = Duration::from_secs(10);

/// Size of the receive buffer. Larger than any UDP packet (65507 bytes).
const MAX_PACKET_SIZE: usize = 65536;

/// Receive window announced to the testobject, in bytes.
const RECEIVE_WINDOW: u32 = 1024 * 1024;

// Fixed instead of random, so that the logs of several runs can be compared.
const MY_TAG: u32 = 0x11223344;
const MY_FIRST_TSN: u32 = 1000;

// Chunk types, see RFC 9260 unless noted otherwise.
pub const DATA: u8 = 0;
pub const INIT: u8 = 1;
pub const INIT_ACK: u8 = 2;
pub const SACK: u8 = 3;
pub const HEARTBEAT: u8 = 4;
pub const HEARTBEAT_ACK: u8 = 5;
pub const ABORT: u8 = 6;
pub const COOKIE_ECHO: u8 = 10;
pub const COOKIE_ACK: u8 = 11;
pub const RE_CONFIG: u8 = 130; // RFC 6525
pub const FORWARD_TSN: u8 = 192; // RFC 3758

// Parameter types inside of chunks.
const IPV4_ADDRESS: u16 = 5;
const IPV6_ADDRESS: u16 = 6;
const STATE_COOKIE: u16 = 7;
const OUTGOING_STREAM_RESET: u16 = 13;
const RESET_RESPONSE: u16 = 16;
const SUPPORTED_EXTENSIONS: u16 = 0x8008;

/// Flags of a DATA chunk that contains a whole message, not just a fragment.
const WHOLE_MESSAGE: u8 = 3;
/// Flag of a DATA chunk whose message does not wait for others. Its SSN has no meaning.
const UNORDERED: u8 = 4;

/// Result of a test that ran to its end.
pub enum Outcome {
//# if checks
    Reproduced,
//# end
    NotReproduced,
}

//# if set_sack
/// When received DATA is acknowledged. This decides what the testobject
/// has to retransmit.
#[derive(Clone, Copy)]
pub enum Sack {
//# if sack_never
    /// Not at all.
    Never,
//# end
    /// As soon as it arrives.
    Immediately,
//# if sack_after
    /// After a delay, which imitates a longer way through the network.
    After(Duration),
//# end
//# if sack_after_rtx
    /// Only when a packet repeats DATA, as if the first one had been lost.
    AfterRetransmission,
//# end
}

//# end
/// Any SCTP chunk. `value` is everything after type, flags and length.
#[derive(Clone)]
pub struct Chunk {
    pub kind: u8,
    pub flags: u8,
    pub value: Vec<u8>,
//# if paths
    /// Number of the path on which it has arrived, 0 if this program sends it.
    path: usize,
//# end
}

impl Chunk {
    /// Creates a chunk without flags, which is what most chunks need.
    pub fn new(kind: u8, value: Vec<u8>) -> Chunk {
//# if paths
        let (flags, path) = (0, 0);
        Chunk {
            kind,
            flags,
            value,
            path,
        }
//# else
        let flags = 0;
        Chunk { kind, flags, value }
//# end
    }

    /// Reads a 32 bit field. Returns 0 if the chunk is too short, so that a
    /// malformed packet cannot crash the program.
    pub fn u32_at(&self, offset: usize) -> u32 {
        match self.value.get(offset..offset + 4) {
            Some(field) => u32::from_be_bytes([field[0], field[1], field[2], field[3]]),
            None => 0,
        }
    }

//# if forward_tsn
    /// Returns the TSN of a DATA chunk or the cumulative TSN of a SACK or a
    /// FORWARD-TSN. All of them are at the same place.
//# else
    /// Returns the TSN of a DATA chunk or the cumulative TSN of a SACK. Both are at
    /// the same place.
//# end
    pub fn tsn(&self) -> u32 {
        self.u32_at(0)
    }

    /// Returns the stream of a DATA chunk and its sequence number there.
    fn sid_and_ssn(&self) -> [u16; 2] {
        let both = self.u32_at(4);
        [(both >> 16) as u16, both as u16]
    }

    /// Whether this is the answer to a stream reset, and not a request for one.
    fn is_reset_response(&self) -> bool {
        self.kind == RE_CONFIG && self.value.starts_with(&RESET_RESPONSE.to_be_bytes())
    }

    /// Whether this is a DATA chunk with the given text.
    fn is_message(&self, text: &str) -> bool {
        self.kind == DATA && self.text_from(12) == text
    }

    /// Returns everything after the given offset as text.
    fn text_from(&self, offset: usize) -> String {
        let bytes = self.value.get(offset..).unwrap_or(&[]);
        String::from_utf8_lossy(bytes).into_owned()
    }

    /// Describes the chunk in one line, for the log.
    fn describe(&self) -> String {
        match self.kind {
//# if sends_unordered
            DATA if self.flags & UNORDERED != 0 => {
                let [sid, _] = self.sid_and_ssn();
                let (tsn, text) = (self.tsn(), self.text_from(12));
                format!("DATA tsn={tsn} sid={sid} unordered \"{text}\"")
            }
//# end
            DATA => {
                let [sid, ssn] = self.sid_and_ssn();
                let (tsn, text) = (self.tsn(), self.text_from(12));
                format!("DATA tsn={tsn} sid={sid} ssn={ssn} \"{text}\"")
            }
            INIT => "INIT".into(),
            INIT_ACK => "INIT-ACK".into(),
//# if gaps_in_log
            SACK => match self.text_of_gaps() {
                gaps if gaps.is_empty() => format!("SACK cum_tsn={}", self.tsn()),
                gaps => format!("SACK cum_tsn={} received after a gap={gaps}", self.tsn()),
            },
//# else
            SACK => format!("SACK cum_tsn={}", self.tsn()),
//# end
            HEARTBEAT => "HEARTBEAT".into(),
            HEARTBEAT_ACK => "HEARTBEAT-ACK".into(),
            ABORT => format!("ABORT {}", self.text_from(4)).trim_end().to_owned(),
            COOKIE_ECHO => "COOKIE-ECHO".into(),
            COOKIE_ACK => "COOKIE-ACK".into(),
//# if reconfig
            RE_CONFIG => {
                let (request, detail) = (self.u32_at(4), self.u32_at(8));
                match self.is_reset_response() {
                    true => format!("RE-CONFIG response request={request} result={detail}"),
                    false => format!("RE-CONFIG reset request={request}"),
                }
            }
//# end
//# if forward_tsn
            FORWARD_TSN => {
                let mut text = format!("FORWARD-TSN new_cum_tsn={}", self.tsn());
                for [sid, ssn] in self.skipped_streams() {
                    text.push_str(&format!(" skipped sid={sid} ssn={ssn}"));
                }
                text
            }
//# end
            other => format!("chunk type {other}"),
        }
    }

    /// Returns the entries of a FORWARD-TSN: every stream with abandoned messages and
    /// the last SSN to skip there.
    fn skipped_streams(&self) -> Vec<[u16; 2]> {
        let entries = self.value.get(4..).unwrap_or(&[]).chunks_exact(4);
        let entries = entries.map(|e| [[e[0], e[1]], [e[2], e[3]]].map(u16::from_be_bytes));
        entries.collect()
    }

    /// Lists the TSNs a SACK reports as received after a gap, for the log.
    fn text_of_gaps(&self) -> String {
        let blocks = self.value.get(12..).unwrap_or(&[]).chunks_exact(4);
        let blocks = blocks.map(|b| {
            let [first, last] = [[b[0], b[1]], [b[2], b[3]]].map(u16::from_be_bytes);
            let tsn = |offset| self.tsn().wrapping_add(u32::from(offset));
            format!("{}-{}", tsn(first), tsn(last))
        });
        blocks.collect::<Vec<_>>().join(",")
    }
}

/// Everything that can happen while the test is waiting.
enum Event {
//# if paths
    /// An SCTP packet has arrived on the path with this number.
    Packet(usize, Vec<u8>),
//# else
    /// An SCTP packet has arrived.
    Packet(Vec<u8>),
//# end
    /// The testobject has reported something, one line of text.
    Report(String),
    /// The testobject has closed the control connection.
    TestobjectGone,
}

/// The SCTP endpoint and its connection to the testobject.
pub struct Diagtool {
//# if paths
    /// Local addresses, both sides use the same ones. Path 1 connects the first
    /// addresses, path 2 the second ones. Set by the test before `connect`.
    pub addresses: &'static [&'static str],
    /// One UDP socket per path.
    sockets: Vec<UdpSocket>,
//# if stop_path
    /// Numbers of the paths that do not work at the moment.
    stopped_paths: BTreeSet<usize>,
//# end
//# else
    udp: UdpSocket,
//# end
//# if sync
    control: TcpStream,
//# end
    events: Receiver<Event>,
//# if paths
    /// For the thread of every path.
    event_sender: Sender<Event>,
//# end
    started: Instant,
    /// All chunks received so far.
    received: Vec<Chunk>,
//# if arrival_times
    /// When each of them has arrived, in the same order.
    received_at: Vec<Instant>,
//# end
    /// How many of them had arrived when the test last sent something.
    received_before_send: usize,
    /// Everything the testobject has reported so far.
    reports: Vec<String>,
    peer_tag: u32,
//# if peer_tsn
    /// Last TSN received without a gap.
    pub peer_cum_tsn: u32,
//# end
//# if drop
    /// Texts of the messages to drop, see `drop_first_transmission`.
    to_drop: &'static [&'static str],
//# end
//# if gaps
    /// TSNs received after a gap.
    after_gap: BTreeSet<u32>,
//# end
//# if set_sack
    /// Last TSN this program has acknowledged.
    acknowledged_tsn: u32,
//# end
//# if sack_path
    /// Path for SACKs, normally the one on which the last DATA has arrived.
    sack_path: usize,
//# end
//# if sends_data
    next_tsn: u32,
//# end
//# if sends_reset
    next_request: u32,
//# end
//# if set_sack
    sack: Sack,
//# end
//# if crash
    /// Whether the testobject has ended without announcing it.
    testobject_crashed: bool,
//# end
//# if log_off
    /// Whether every packet is printed. Off while there is a lot of traffic.
    pub verbose: bool,
//# end
}

/// Runs a test, prints its result and turns it into the exit code.
///
/// `id` names the test. The testobject has to report the same one, so that
/// programs of different tests are not mixed up.
pub fn run(id: &str, test: fn(&mut Diagtool) -> Result<Outcome, String>) -> ExitCode {
    match start_and_test(id, test) {
//# if checks
        Ok(Outcome::Reproduced) => {
            println!("RESULT: REPRODUCED");
            ExitCode::from(0)
        }
//# end
        Ok(Outcome::NotReproduced) => {
            println!("RESULT: NOT REPRODUCED");
            ExitCode::from(1)
        }
        Err(error) => {
            println!("RESULT: ERROR, {error}");
            ExitCode::from(2)
        }
    }
}

/// Runs the test and aborts the association afterwards, even if the test has
/// failed. The testobject ends when it receives the ABORT.
fn start_and_test(
    id: &str,
    test: fn(&mut Diagtool) -> Result<Outcome, String>,
) -> Result<Outcome, String> {
    let mut diagtool = Diagtool::start(id)?;
    let outcome = test(&mut diagtool);
    // It does not matter if this fails: the testobject may have ended already.
    let _ = diagtool.send(&[&Chunk::new(ABORT, vec![])]);
    outcome
}

impl Diagtool {
//# if paths
    /// Waits until the testobject has connected.
    fn start(id: &str) -> Result<Diagtool, String> {
        // One thread per socket puts everything that arrives into one queue.
        let (event_sender, events) = channel();
//# else
    /// Opens the sockets and waits until the testobject has connected.
    fn start(id: &str) -> Result<Diagtool, String> {
//# if ipv6
        let udp = UdpSocket::bind(DIAGTOOL_ADDR)
            .map_err(|error| format!("cannot use {DIAGTOOL_ADDR}, see README.md ({error})"))?;
//# else
        let udp = UdpSocket::bind(DIAGTOOL_ADDR).map_err(text)?;
//# end
        // From now on, the system discards packets from any other address.
        udp.connect(TESTOBJECT_ADDR).map_err(text)?;
//# end
        let listener = TcpListener::bind(CONTROL_ADDR).map_err(text)?;
        println!("waiting for the testobject on {CONTROL_ADDR}");
        let (control, _) = listener.accept().map_err(text)?;
//# if sync
        control.set_nodelay(true).map_err(text)?;
//# end

//# if paths
        let report_sender = event_sender.clone();
//# if sync
        let report_socket = control.try_clone().map_err(text)?;
        thread::spawn(move || receive_reports(report_socket, &report_sender));
//# else
        thread::spawn(move || receive_reports(control, &report_sender));
//# end
//# else
        // One thread per socket puts everything that arrives into one queue.
        let (sender, events) = channel();
        let packet_sender = sender.clone();
        let packet_socket = udp.try_clone().map_err(text)?;
//# if sync
        let report_socket = control.try_clone().map_err(text)?;
        thread::spawn(move || receive_packets(&packet_socket, &packet_sender));
        thread::spawn(move || receive_reports(report_socket, &sender));
//# else
        thread::spawn(move || receive_packets(&packet_socket, &packet_sender));
        thread::spawn(move || receive_reports(control, &sender));
//# end
//# end

        let mut diagtool = Diagtool {
//# if paths
            addresses: &[],
            sockets: vec![],
//# if stop_path
            stopped_paths: BTreeSet::new(),
//# end
//# else
            udp,
//# end
//# if sync
            control,
//# end
            events,
//# if paths
            event_sender,
//# end
            started: Instant::now(),
            received: vec![],
//# if arrival_times
            received_at: vec![],
//# end
            received_before_send: 0,
            reports: vec![],
            peer_tag: 0,
//# if peer_tsn
            peer_cum_tsn: 0,
//# end
//# if drop
            to_drop: &[],
//# end
//# if gaps
            after_gap: BTreeSet::new(),
//# end
//# if set_sack
            acknowledged_tsn: 0,
//# end
//# if sack_path
            sack_path: 1,
//# end
//# if sends_data
            next_tsn: MY_FIRST_TSN,
//# end
//# if sends_reset
            next_request: MY_FIRST_TSN,
//# end
//# if set_sack
            sack: Sack::Immediately,
//# end
//# if crash
            testobject_crashed: false,
//# end
//# if log_off
            verbose: true,
//# end
        };
        diagtool.wait_report(&[&format!("test {id}")])?;
        Ok(diagtool)
    }

    /// Opens the UDP socket of the next path and starts the thread that receives there.
    fn open_path(&mut self, address: &str) -> Result<(), String> {
        let socket = UdpSocket::bind((address, DIAGTOOL_PORT))
            .map_err(|error| format!("cannot use {address}, see README.md ({error})"))?;
        let receiving_socket = socket.try_clone().map_err(text)?;
        let events = self.event_sender.clone();
        self.sockets.push(socket);
        let path = self.sockets.len();
        thread::spawn(move || receive_packets(path, &receiving_socket, &events));
        Ok(())
    }

    /// From now on, nothing arrives on this path, as if a cable had been unplugged.
//# if sack_path
    /// Tests do not send anything there either, and SACKs take the other path.
//# else
    /// Tests do not send anything there either.
//# end
    pub fn stop_path(&mut self, path: usize) {
        self.stopped_paths.insert(path);
//# if sack_path
        self.sack_path = if path == 1 { 2 } else { 1 };
//# end
    }

    /// The path works again.
    pub fn resume_path(&mut self, path: usize) {
        self.stopped_paths.remove(&path);
    }

//# if extensions
    /// Establishes the association as SCTP client. `extensions` are the chunk
    /// types to announce, because the testobject only uses them if announced.
    pub fn connect(&mut self, streams: u16, extensions: &[u8]) -> Result<(), String> {
//# else
    /// Establishes the association as SCTP client.
    pub fn connect(&mut self, streams: u16) -> Result<(), String> {
//# end
//# if paths
        for address in self.addresses {
            self.open_path(address)?;
        }
//# end
//# if init_parameters
        let mut init = [
//# else
        let init = [
//# end
            &MY_TAG.to_be_bytes()[..],
            &RECEIVE_WINDOW.to_be_bytes(),
            &streams.to_be_bytes(), // outgoing
            &streams.to_be_bytes(), // incoming
            &MY_FIRST_TSN.to_be_bytes(),
        ]
        .concat();
//# if extensions
        init.extend(parameter(SUPPORTED_EXTENSIONS, extensions)?);
//# end
//# if paths
        for address in self.addresses {
            init.extend(match address.parse() {
                Ok(IpAddr::V4(ip)) => parameter(IPV4_ADDRESS, &ip.octets())?,
                Ok(IpAddr::V6(ip)) => parameter(IPV6_ADDRESS, &ip.octets())?,
                Err(_) => return Err(format!("{address} is not an address")),
            });
        }
//# end
        self.send(&[&Chunk::new(INIT, init)])?;

        let init_ack = self.wait_chunk("INIT-ACK", |c| c.kind == INIT_ACK)?;
        self.peer_tag = init_ack.u32_at(0);
//# if peer_tsn
        self.peer_cum_tsn = init_ack.u32_at(12).wrapping_sub(1);
//# end
//# if set_sack
        self.acknowledged_tsn = self.peer_cum_tsn;
//# end
        let parameters = init_ack.value.get(16..).unwrap_or(&[]);
        let cookie = find_parameter(parameters, STATE_COOKIE).ok_or("INIT-ACK without cookie")?;

        self.send(&[&Chunk::new(COOKIE_ECHO, cookie)])?;
        self.wait_chunk("COOKIE-ACK", |c| c.kind == COOKIE_ACK)?;
//# if paths
        // The testobject only uses a further path after it has checked it.
        for path in 2..=self.sockets.len() {
            let is_check = |c: &Chunk| c.kind == HEARTBEAT && c.path == path;
            self.wait_chunk(&format!("HEARTBEAT on path {path}"), is_check)?;
        }
//# end
        Ok(())
    }

    /// Creates a DATA chunk with the next TSN, but does not send it. This way a
    /// test can hold a message back or change the order.
    pub fn data(&mut self, sid: u16, ssn: u16, text: &str) -> Chunk {
        let tsn = self.next_tsn;
        self.next_tsn += 1;
        let value = [
            &tsn.to_be_bytes()[..],
            &sid.to_be_bytes(),
            &ssn.to_be_bytes(),
            &[0; 4], // payload protocol identifier, not used
            text.as_bytes(),
        ]
        .concat();
//# if paths
        let flags = WHOLE_MESSAGE;
        Chunk {
            flags,
            ..Chunk::new(DATA, value)
        }
//# else
        let (kind, flags) = (DATA, WHOLE_MESSAGE);
        Chunk { kind, flags, value }
//# end
    }

    /// Like `data`, but creates an unordered message. The receiver does not look at its
    /// SSN and delivers it without waiting for other messages of the stream.
    pub fn unordered_data(&mut self, sid: u16, text: &str) -> Chunk {
        let mut chunk = self.data(sid, 0, text);
        chunk.flags |= UNORDERED;
        chunk
    }

    /// Tells the testobject that the given streams of this program start again
    /// with SSN 0 after `last_tsn`. Returns the number of the request, which is
    /// needed to recognize the answer.
    pub fn send_stream_reset(&mut self, sids: &[u16], last_tsn: u32) -> Result<u32, String> {
        let request = self.next_request;
        self.next_request += 1;
        let mut value = [request, 0, last_tsn].map(u32::to_be_bytes).concat();
        for sid in sids {
            value.extend(sid.to_be_bytes());
        }
        let reset = parameter(OUTGOING_STREAM_RESET, &value)?;
        self.send(&[&Chunk::new(RE_CONFIG, reset)])?;
        Ok(request)
    }

    /// Waits for the answer to a stream reset and returns its result code.
    pub fn wait_stream_reset_result(&mut self, request: u32) -> Result<u32, String> {
        let response = self.wait_chunk("answer to the stream reset", |c| {
            c.is_reset_response() && c.u32_at(4) == request
        })?;
        Ok(response.u32_at(8))
    }

//# if sack_without_catch_up
    /// Selects when received DATA is acknowledged from now on. If this includes
    /// what has already arrived, it is acknowledged immediately.
//# else
    /// Selects when received DATA is acknowledged from now on. What has already
    /// arrived is acknowledged immediately.
//# end
    pub fn set_sack(&mut self, sack: Sack) -> Result<(), String> {
        self.sack = sack;
//# if sack_without_catch_up
//# if sack_never
//# if sack_after_rtx
        let catch_up = !matches!(sack, Sack::Never | Sack::AfterRetransmission);
//# else
        let catch_up = !matches!(sack, Sack::Never);
//# end
//# else
        let catch_up = !matches!(sack, Sack::AfterRetransmission);
//# end
        if catch_up && self.acknowledged_tsn != self.peer_cum_tsn {
//# else
        if self.acknowledged_tsn != self.peer_cum_tsn {
//# end
            self.send_sack()?;
        }
        Ok(())
    }

    /// From now on, treats messages with these texts as if they had been lost on
    /// their way, until they are retransmitted. Meanwhile, every SACK reports that
    /// they are missing.
    pub fn drop_first_transmission(&mut self, texts: &'static [&'static str]) {
        self.to_drop = texts;
    }

//# if gaps
    /// Acknowledges all DATA received so far. Everything after a gap is listed in
    /// blocks, with the distances of the first and the last TSN to `peer_cum_tsn`.
//# else
    /// Acknowledges all DATA received so far.
//# end
    fn send_sack(&mut self) -> Result<(), String> {
//# if gaps
        let mut blocks: Vec<[u16; 2]> = vec![];
        for tsn in &self.after_gap {
            let distance = u16::try_from(tsn.wrapping_sub(self.peer_cum_tsn))
                .map_err(|_| "the gap does not fit into a SACK")?;
            match blocks.last_mut() {
                Some([_, last]) if *last + 1 == distance => *last = distance,
                _ => blocks.push([distance, distance]),
            }
        }
        let number_of_blocks = blocks.len() as u32;
        let no_duplicates = 0;
        let counts = number_of_blocks << 16 | no_duplicates;
        let fields = [self.peer_cum_tsn, RECEIVE_WINDOW, counts];
        let mut value = fields.map(u32::to_be_bytes).concat();
        value.extend(blocks.iter().flatten().flat_map(|d| d.to_be_bytes()));
//# else
        let no_gaps_or_duplicates = 0;
        let fields = [self.peer_cum_tsn, RECEIVE_WINDOW, no_gaps_or_duplicates];
        let value = fields.map(u32::to_be_bytes).concat();
//# end
//# if set_sack
        self.acknowledged_tsn = self.peer_cum_tsn;
//# end
//# if paths
        self.transmit(self.sack_path, &[&Chunk::new(SACK, value)])
//# else
        self.transmit(&[&Chunk::new(SACK, value)])
//# end
    }

//# if paths
    /// Sends the chunks in one packet on path 1.
//# else
    /// Sends the chunks in one packet. Later waits only consider what arrives
    /// from now on.
//# end
    pub fn send(&mut self, chunks: &[&Chunk]) -> Result<(), String> {
//# if paths
        self.send_on(1, chunks)
//# else
        self.received_before_send = self.received.len();
        self.transmit(chunks)
//# end
    }

    /// Sends the chunks in one packet on the given path. Later waits only consider
    /// what arrives from now on.
    pub fn send_on(&mut self, path: usize, chunks: &[&Chunk]) -> Result<(), String> {
        self.received_before_send = self.received.len();
        self.transmit(path, chunks)
    }

    /// Builds the packet and hands it to the UDP socket. Also used for
    /// automatic answers, which do not influence what `wait_chunk` considers.
//# if paths
    fn transmit(&mut self, path: usize, chunks: &[&Chunk]) -> Result<(), String> {
//# else
    fn transmit(&mut self, chunks: &[&Chunk]) -> Result<(), String> {
//# end
        let mut packet = [SCTP_PORT.to_be_bytes(), SCTP_PORT.to_be_bytes()].concat();
        packet.extend(self.peer_tag.to_be_bytes());
        packet.extend([0; 4]); // checksum, filled in below
        for chunk in chunks {
//# if paths
            self.log(&arrow_with_path("->", path), &chunk.describe());
//# else
            self.log("->", &chunk.describe());
//# end
            packet.extend([chunk.kind, chunk.flags]);
            packet.extend(length_field(&chunk.value)?);
            packet.extend(&chunk.value);
            packet.resize(packet.len().next_multiple_of(4), 0); // padding
        }
        let checksum = crc32c(&packet);
        packet[8..12].copy_from_slice(&checksum.to_le_bytes());
//# if paths
        // There is no socket if the test has failed before the association exists.
        let socket = self.sockets.get(path - 1).ok_or("not connected")?;
        let address = (self.addresses[path - 1], TESTOBJECT_PORT);
        socket.send_to(&packet, address).map_err(text)?;
//# else
        self.udp.send(&packet).map_err(text)?;
//# end
        Ok(())
    }

    /// Waits for a chunk the test needs. It is an error if there is none in time.
    /// Chunks that have arrived since the test last sent something count, too.
    pub fn wait_chunk(
        &mut self,
        what: &str,
        matches: impl FnMut(&Chunk) -> bool,
    ) -> Result<Chunk, String> {
        let found = self.find_chunk(self.received_before_send, TIMEOUT, matches)?;
        found.ok_or(format!("timeout, no {what}"))
    }

    /// Looks for a chunk, first among those that have already been received,
    /// without the first `skip` ones. Returns `None` if there is no such chunk
    /// within the given time.
    fn find_chunk(
        &mut self,
        skip: usize,
        time: Duration,
        mut matches: impl FnMut(&Chunk) -> bool,
    ) -> Result<Option<Chunk>, String> {
        let deadline = Instant::now() + time;
        let mut checked = skip; // number of received chunks already looked at
        let mut found = None;
        let mut time_left = true;
        while found.is_none() && time_left {
            let new_chunks = &self.received[checked..];
            found = new_chunks.iter().find(|c| matches(c)).cloned();
            checked = self.received.len();
            if found.is_none() {
                time_left = self.process_event(deadline)?;
            }
        }
        Ok(found)
    }

    /// Waits until the testobject has acknowledged everything up to `tsn`.
    pub fn wait_sack(&mut self, tsn: u32) -> Result<(), String> {
        self.wait_chunk("SACK", |c| c.kind == SACK && c.tsn() >= tsn)?;
        Ok(())
    }

    /// Waits for DATA with the given text and returns its TSN. Considers everything
    /// received since the program was started.
    pub fn wait_message(&mut self, text: &str) -> Result<u32, String> {
        let message = self.find_chunk(0, TIMEOUT, |c| c.is_message(text))?;
        let message = message.ok_or(format!("timeout, no DATA \"{text}\""))?;
        Ok(message.tsn())
    }

    /// Waits for DATA with the given text on the given path and returns its TSN.
    /// Considers everything received since the program was started.
    pub fn wait_message_on(&mut self, path: usize, text: &str) -> Result<u32, String> {
        let message = self.find_chunk(0, TIMEOUT, |c| c.is_message(text) && c.path == path)?;
        let message = message.ok_or(format!("timeout, no DATA \"{text}\" on path {path}"))?;
        Ok(message.tsn())
    }

//# if paths
    /// Whether DATA with the given text has arrived or does so before the next
    /// HEARTBEAT on each path.
    ///
    /// An SCTP implementation sends a HEARTBEAT on a path when it has not sent
    /// anything else there for some time. This shows that it had nothing to send,
    /// without a fixed time to wait for.
    pub fn is_sent_before_heartbeat(&mut self, text: &str) -> Result<bool, String> {
        let already_sent = self.received.iter().any(|c| c.is_message(text));
        if already_sent {
            return Ok(true);
        }
        let number_of_paths = self.sockets.len();
        let mut idle_paths = BTreeSet::new();
        let next = self.find_chunk(self.received.len(), TIMEOUT, |c| {
            if c.kind == HEARTBEAT {
                idle_paths.insert(c.path);
            }
            c.is_message(text) || idle_paths.len() == number_of_paths
        })?;
        let next = next.ok_or(format!("timeout, neither DATA \"{text}\" nor a HEARTBEAT"))?;
        Ok(next.kind == DATA)
    }

    /// Whether DATA with the given text has arrived on any path, or does so before the
    /// second HEARTBEAT on the given one.
    ///
    /// An SCTP implementation sends a HEARTBEAT on a path when it has not sent
    /// anything else there for some time. The first one may already have been due when
    /// the message was sent on another path. Before the second one, there was enough
    /// time to change the path.
    pub fn is_sent_before_second_heartbeat(
        &mut self,
        text: &str,
        path: usize,
    ) -> Result<bool, String> {
        let already_sent = self.received.iter().any(|c| c.is_message(text));
        if already_sent {
            return Ok(true);
        }
        let mut heartbeats = 0;
        let next = self.find_chunk(self.received.len(), TIMEOUT, |c| {
            if c.kind == HEARTBEAT && c.path == path {
                heartbeats += 1;
            }
            c.is_message(text) || heartbeats == 2
        })?;
        let next = next.ok_or(format!(
            "timeout, neither DATA \"{text}\" nor two HEARTBEATs"
        ))?;
        Ok(next.kind == DATA)
    }
//# else
    /// Whether DATA with the given text has arrived or does so before the next
    /// HEARTBEAT.
    ///
    /// An SCTP implementation sends a HEARTBEAT when it has not sent anything else for
    /// some time. This shows that it had nothing to send, without a fixed time to wait
    /// for.
    pub fn is_sent_before_heartbeat(&mut self, text: &str) -> Result<bool, String> {
        let already_sent = self.received.iter().any(|c| c.is_message(text));
        if already_sent {
            return Ok(true);
        }
        let next = self.find_chunk(self.received.len(), TIMEOUT, |c| {
            c.is_message(text) || c.kind == HEARTBEAT
        })?;
        let next = next.ok_or(format!("timeout, neither DATA \"{text}\" nor a HEARTBEAT"))?;
        Ok(next.kind == DATA)
    }
//# end

    /// Waits until the testobject abandons the DATA with the given text. Returns
    /// whether the FORWARD-TSN contains the stream and the SSN of this DATA, which
    /// the receiver needs to go on with the next message.
    pub fn is_skipped_with_its_ssn(&mut self, text: &str) -> Result<bool, String> {
        let message = self.find_chunk(0, TIMEOUT, |c| c.is_message(text))?;
        let message = message.ok_or(format!("timeout, no DATA \"{text}\""))?;
        let skip = self.find_chunk(0, TIMEOUT, |c| {
            let is_included = c.tsn().wrapping_sub(message.tsn()) < u32::MAX / 2;
            c.kind == FORWARD_TSN && is_included
        })?;
        let skip = skip.ok_or(format!("timeout, no FORWARD-TSN for \"{text}\""))?;
        Ok(skip.skipped_streams().contains(&message.sid_and_ssn()))
    }

    /// Waits until the testobject abandons the DATA with the given text. Returns
    /// whether the FORWARD-TSN, which tells the receiver not to wait for this DATA any
    /// longer, arrives at least `delay` after the first transmission of the DATA.
    pub fn is_skipped_late(&mut self, text: &str, delay: Duration) -> Result<bool, String> {
        let tsn = self.wait_message(text)?;
        let sent_at = self.wait_arrival_time("DATA", |c| c.kind == DATA && c.tsn() == tsn)?;
        let skip = format!("FORWARD-TSN for \"{text}\"");
        let skipped_at = self.wait_arrival_time(&skip, |c| {
            let is_included = c.tsn().wrapping_sub(tsn) < u32::MAX / 2;
            c.kind == FORWARD_TSN && is_included
        })?;
        Ok(skipped_at - sent_at >= delay)
    }

    /// Waits for a chunk and returns when it has arrived, which may have been long
    /// before this function is called. `name` is for the error message.
    fn wait_arrival_time(
        &mut self,
        name: &str,
        matches: impl Fn(&Chunk) -> bool,
    ) -> Result<Instant, String> {
        self.find_chunk(0, TIMEOUT, &matches)?;
        let index = self.received.iter().position(matches);
        let index = index.ok_or(format!("timeout, no {name}"))?;
        Ok(self.received_at[index])
    }

    /// Whether the testobject crashes before DATA with the given text arrives.
    pub fn crashes_before(&mut self, text: &str) -> Result<bool, String> {
        // Waiting fails if the testobject ends, but not every end is a crash.
        let message = self.wait_message(text);
        if self.testobject_crashed {
            return Ok(true);
        }
        message?;
        Ok(false)
    }

    /// Waits until the DATA with this TSN has been retransmitted `times` times.
    pub fn wait_retransmissions(&mut self, tsn: u32, times: u32) -> Result<(), String> {
        let mut copies = 0; // including the original
        let retransmission = self.find_chunk(0, TIMEOUT, |c| {
            if c.kind == DATA && c.tsn() == tsn {
                copies += 1;
            }
            copies > times
        })?;
        retransmission.ok_or("timeout, no retransmission")?;
        Ok(())
    }

//# if paths
    /// Whether the DATA with this TSN is retransmitted before the testobject sends
    /// a HEARTBEAT on each path, which shows that it had nothing to send. Only
    /// HEARTBEATs after the original DATA count.
    pub fn is_retransmitted_before_heartbeat(&mut self, tsn: u32) -> Result<bool, String> {
        let number_of_paths = self.sockets.len();
        let mut copies = 0; // including the original
        let mut idle_paths = BTreeSet::new();
        let next = self.find_chunk(0, TIMEOUT, |c| {
            if c.kind == DATA && c.tsn() == tsn {
                copies += 1;
            }
            if copies == 1 && c.kind == HEARTBEAT {
                idle_paths.insert(c.path);
            }
            copies > 1 || idle_paths.len() == number_of_paths
        })?;
        let next = next.ok_or("timeout, neither a retransmission nor a HEARTBEAT")?;
        Ok(next.kind == DATA)
    }

    /// Whether the DATA with this TSN is retransmitted on any path before the second
    /// HEARTBEAT on the given one. Only HEARTBEATs after the original DATA count.
    ///
    /// The first one may already have been due when the DATA was sent on another path.
    /// Before the second one, there was enough time to change the path.
    pub fn is_retransmitted_before_second_heartbeat(
        &mut self,
        tsn: u32,
        path: usize,
    ) -> Result<bool, String> {
        let mut copies = 0; // including the original
        let mut heartbeats = 0;
        let next = self.find_chunk(0, TIMEOUT, |c| {
            if c.kind == DATA && c.tsn() == tsn {
                copies += 1;
            }
            if copies == 1 && c.kind == HEARTBEAT && c.path == path {
                heartbeats += 1;
            }
            copies > 1 || heartbeats == 2
        })?;
        let next = next.ok_or("timeout, neither a retransmission nor two HEARTBEATs")?;
        Ok(next.kind == DATA)
    }

    /// Whether the DATA with this TSN is retransmitted `times` times before the
    /// testobject sends a HEARTBEAT on each path, which shows that it had nothing to
    /// send. Only HEARTBEATs after retransmission number `times` - 1 count.
    pub fn is_retransmitted_again_before_heartbeat(
        &mut self,
        tsn: u32,
        times: u32,
    ) -> Result<bool, String> {
        let number_of_paths = self.sockets.len();
        let mut copies = 0; // including the original
        let mut idle_paths = BTreeSet::new();
        let next = self.find_chunk(0, TIMEOUT, |c| {
            if c.kind == DATA && c.tsn() == tsn {
                copies += 1;
            }
            if copies == times && c.kind == HEARTBEAT {
                idle_paths.insert(c.path);
            }
            copies > times || idle_paths.len() == number_of_paths
        })?;
        let next = next.ok_or("timeout, neither a retransmission nor a HEARTBEAT")?;
        Ok(next.kind == DATA)
    }

    /// Whether the DATA with this TSN is retransmitted `times` times on any path before
    /// the second HEARTBEAT on the given one. Only HEARTBEATs after retransmission number
    /// `times` - 1 count.
    ///
    /// The first one may already have been due when the DATA was sent on another path.
    /// Before the second one, there was enough time to change the path.
    pub fn is_retransmitted_again_before_second_heartbeat(
        &mut self,
        tsn: u32,
        times: u32,
        path: usize,
    ) -> Result<bool, String> {
        let mut copies = 0; // including the original
        let mut heartbeats = 0;
        let next = self.find_chunk(0, TIMEOUT, |c| {
            if c.kind == DATA && c.tsn() == tsn {
                copies += 1;
            }
            if copies == times && c.kind == HEARTBEAT && c.path == path {
                heartbeats += 1;
            }
            copies > times || heartbeats == 2
        })?;
        let next = next.ok_or("timeout, neither a retransmission nor two HEARTBEATs")?;
        Ok(next.kind == DATA)
    }
//# else
    /// Whether the DATA with this TSN is retransmitted before the testobject sends
    /// a HEARTBEAT, which shows that it had nothing to send. Earlier HEARTBEATs do
    /// not count, only those after the original DATA.
    pub fn is_retransmitted_before_heartbeat(&mut self, tsn: u32) -> Result<bool, String> {
        let mut copies = 0; // including the original
        let next = self.find_chunk(0, TIMEOUT, |c| {
            if c.kind == DATA && c.tsn() == tsn {
                copies += 1;
            }
            copies > 1 || (copies == 1 && c.kind == HEARTBEAT)
        })?;
        let next = next.ok_or("timeout, neither a retransmission nor a HEARTBEAT")?;
        Ok(next.kind == DATA)
    }

    /// Whether the DATA with this TSN is retransmitted `times` times before the
    /// testobject sends a HEARTBEAT, which shows that it had nothing to send. Earlier
    /// HEARTBEATs do not count, only those after retransmission number `times` - 1.
    pub fn is_retransmitted_again_before_heartbeat(
        &mut self,
        tsn: u32,
        times: u32,
    ) -> Result<bool, String> {
        let mut copies = 0; // including the original
        let next = self.find_chunk(0, TIMEOUT, |c| {
            if c.kind == DATA && c.tsn() == tsn {
                copies += 1;
            }
            copies > times || (copies == times && c.kind == HEARTBEAT)
        })?;
        let next = next.ok_or("timeout, neither a retransmission nor a HEARTBEAT")?;
        Ok(next.kind == DATA)
    }
//# end

    /// Waits until the application has received the message with this text.
    pub fn wait_delivery(&mut self, text: &str) -> Result<(), String> {
        self.wait_report(&[&delivery_report(text)])?;
        Ok(())
    }

    /// Waits until the application has received the message with this text, or until
    /// the association has ended, so that it cannot be delivered any more.
    pub fn wait_delivery_or_end(&mut self, text: &str) -> Result<(), String> {
        self.wait_report(&[&delivery_report(text), "association ended"])?;
        Ok(())
    }

    /// Whether the application has received the message with this text so far.
    pub fn was_delivered(&self, text: &str) -> bool {
        let report = delivery_report(text);
        self.reports.iter().any(|r| r.starts_with(&report))
    }

    /// Waits for a report of the testobject that starts with one of the given
    /// texts. Considers all reports since the program was started.
    pub fn wait_report(&mut self, starts: &[&str]) -> Result<String, String> {
        let deadline = Instant::now() + TIMEOUT;
        let mut found = None;
        let mut time_left = true;
        while found.is_none() && time_left {
            let is_wanted = |r: &&String| starts.iter().any(|s| r.starts_with(s));
            found = self.reports.iter().find(is_wanted).cloned();
            if found.is_none() {
                time_left = self.process_event(deadline)?;
            }
        }
        found.ok_or(format!("timeout, no report {starts:?}"))
    }

    /// Continues when the testobject has arrived at the same point. This way
    /// both programs stay in step without fixed delays.
    pub fn sync(&mut self, name: &str) -> Result<(), String> {
        writeln!(self.control, "sync {name}").map_err(text)?;
        self.wait_report(&[&format!("sync {name}")])?;
        Ok(())
    }

    /// Waits for the next packet or report and handles it. Returns false if there
    /// is none before the deadline.
    ///
    /// What is already in the queue is handled even after the deadline. Otherwise
    /// a busy computer could be mistaken for a silent testobject.
    fn process_event(&mut self, deadline: Instant) -> Result<bool, String> {
        let time_left = deadline.saturating_duration_since(Instant::now());
        match self.events.recv_timeout(time_left) {
//# if paths
            Ok(Event::Packet(path, packet)) => self.handle_packet(path, &packet)?,
//# else
            Ok(Event::Packet(packet)) => self.handle_packet(&packet)?,
//# end
            Ok(Event::Report(line)) => {
                self.log("  ", &format!("testobject: {line}"));
                self.reports.push(line);
            }
            Ok(Event::TestobjectGone) => {
//# if crash
                // It would have reported any other reason to end.
                let announced = |r: &String| r.starts_with("exit") || r == "association ended";
                if self.reports.last().is_some_and(announced) {
                    return Err("the testobject has exited".into());
                }
                self.testobject_crashed = true;
                return Err("the testobject has crashed".into());
//# else
                return Err("the testobject has ended".into());
//# end
            }
            Err(_) => return Ok(false),
        }
        Ok(true)
    }

//# if receives_data
    /// Stores the chunks of a packet for the test and answers HEARTBEAT and DATA,
    /// because the testobject would otherwise give up the association.
//# else
    /// Stores the chunks of a packet for the test and answers HEARTBEAT, because the
    /// testobject would otherwise give up the association.
//# end
//# if paths
    fn handle_packet(&mut self, path: usize, packet: &[u8]) -> Result<(), String> {
//# else
    fn handle_packet(&mut self, packet: &[u8]) -> Result<(), String> {
//# end
        if packet.len() >= MAX_PACKET_SIZE {
            return Err("received a packet that does not fit into the buffer".into());
        }
//# if paths
        let chunks = parse_chunks(path, packet);
        let direction = arrow_with_path("<-", path);
//# else
        let chunks = parse_chunks(packet);
//# end
//# if stop_path
        if self.stopped_paths.contains(&path) {
            for chunk in chunks {
                self.log(&direction, &format!("{} (lost)", chunk.describe()));
                // It gets no answer, but still shows that the testobject is idle.
                if chunk.kind == HEARTBEAT {
                    self.received.push(chunk);
//# if arrival_times
                    self.received_at.push(Instant::now());
//# end
                }
            }
            return Ok(());
        }
//# end
//# if gaps
        let previous = (self.peer_cum_tsn, self.after_gap.len());
//# end
//# if receives_data_in_order
        let previous = self.peer_cum_tsn;
//# end
        for chunk in &chunks {
//# if paths
            self.log(&direction, &chunk.describe());
            if chunk.kind == HEARTBEAT {
                let answer = Chunk::new(HEARTBEAT_ACK, chunk.value.clone());
                self.transmit(path, &[&answer])?;
            }
//# else
            self.log("<-", &chunk.describe());
            if chunk.kind == HEARTBEAT {
                self.transmit(&[&Chunk::new(HEARTBEAT_ACK, chunk.value.clone())])?;
            }
//# end
//# if receives_data
            if chunk.kind == DATA {
//# if sack_path
                self.sack_path = path;
//# end
                self.take_tsn(chunk);
            }
//# if forward_tsn
            if chunk.kind == FORWARD_TSN {
                self.skip_to(chunk.tsn());
            }
//# end
//# end
        }
//# if gaps
        let has_new_data = (self.peer_cum_tsn, self.after_gap.len()) != previous;
//# end
//# if receives_data_in_order
        let has_new_data = self.peer_cum_tsn != previous;
//# end
//# if sack_after_rtx
        let only_repeats_data = !has_new_data && chunks.iter().any(|c| c.kind == DATA);
//# end
//# if set_sack
        match self.sack {
            Sack::Immediately if has_new_data => self.send_sack()?,
//# if sack_after
            Sack::After(delay) if has_new_data => {
                thread::sleep(delay);
                self.send_sack()?;
            }
//# end
//# if sack_after_rtx
            Sack::AfterRetransmission if only_repeats_data => self.send_sack()?,
//# end
            _ => {}
        }
//# end
//# if sack_only_immediately
        if has_new_data {
            self.send_sack()?;
        }
//# end
        self.received.extend(chunks);
//# if arrival_times
        self.received_at.resize(self.received.len(), Instant::now());
//# end
        Ok(())
    }

//# if gaps
//# if drop
    /// Remembers that a DATA chunk has arrived, unless the test drops it.
//# else
    /// Remembers that a DATA chunk has arrived.
//# end
    fn take_tsn(&mut self, data: &Chunk) {
        let distance = data.tsn().wrapping_sub(self.peer_cum_tsn);
        let is_new = distance > 0 && distance < u32::MAX / 2;
//# if drop
        let same_tsn = |c: &Chunk| c.kind == DATA && c.tsn() == data.tsn();
        let is_dropped = self.to_drop.contains(&data.text_from(12).as_str())
            && !self.received.iter().any(same_tsn);
        if is_new && !is_dropped {
//# else
        if is_new {
//# end
            self.after_gap.insert(data.tsn());
            self.skip_to(self.peer_cum_tsn);
        }
    }
//# else
    /// Remembers that a DATA chunk has arrived. One after a gap does not count, the
    /// testobject has to send it again.
    fn take_tsn(&mut self, data: &Chunk) {
        if data.tsn() == self.peer_cum_tsn.wrapping_add(1) {
            self.peer_cum_tsn = data.tsn();
        }
    }
//# end

//# if forward_tsn
//# if gaps
    /// Continues after the given TSN and everything that follows it without a gap.
    /// With FORWARD-TSN, the testobject says that it has abandoned what is missing.
//# else
    /// Continues after the given TSN. With FORWARD-TSN, the testobject says that it
    /// has abandoned what is missing.
//# end
//# else
    /// Continues after the given TSN and everything that follows it without a gap.
//# end
    fn skip_to(&mut self, tsn: u32) {
        let is_newer = tsn.wrapping_sub(self.peer_cum_tsn) < u32::MAX / 2;
        if is_newer {
            self.peer_cum_tsn = tsn;
        }
//# if gaps
        while self.after_gap.remove(&self.peer_cum_tsn.wrapping_add(1)) {
            self.peer_cum_tsn = self.peer_cum_tsn.wrapping_add(1);
        }
//# end
    }

    /// Prints one line with the time since the testobject has connected.
    fn log(&self, direction: &str, text: &str) {
//# if log_off
        if self.verbose {
            let time = self.started.elapsed().as_secs_f64() * 1000.0;
            println!("{time:9.3} ms {direction} {text}");
        }
//# else
        let time = self.started.elapsed().as_secs_f64() * 1000.0;
        println!("{time:9.3} ms {direction} {text}");
//# end
    }
}

//# if paths
/// Thread that queues all packets of a path. The sender's address does not matter:
/// which one it is depends on the system if the testobject has several addresses.
fn receive_packets(path: usize, socket: &UdpSocket, events: &Sender<Event>) {
//# else
/// Thread that queues all packets. Ends when the socket reports an error, which
/// happens after the testobject has exited.
fn receive_packets(socket: &UdpSocket, events: &Sender<Event>) {
//# end
    let mut buffer = [0; MAX_PACKET_SIZE];
    while let Ok(length) = socket.recv(&mut buffer) {
        // Sending only fails when the program is about to end.
//# if paths
        let _ = events.send(Event::Packet(path, buffer[..length].to_vec()));
//# else
        let _ = events.send(Event::Packet(buffer[..length].to_vec()));
//# end
    }
}

/// Describes the direction and the path of a packet for the log.
fn arrow_with_path(arrow: &str, path: usize) -> String {
    format!("{arrow} path {path}:")
}

/// Thread that queues all reports. Ends when the testobject closes the
/// connection.
fn receive_reports(control: TcpStream, events: &Sender<Event>) {
    for line in BufReader::new(control).lines().map_while(Result::ok) {
        let _ = events.send(Event::Report(line));
    }
    let _ = events.send(Event::TestobjectGone);
}

/// Returns how the testobject reports that its application received a message.
fn delivery_report(text: &str) -> String {
    format!("received \"{text}\"")
}

/// Turns an error of the standard library into text.
fn text(error: std::io::Error) -> String {
    error.to_string()
}

/// Splits a packet into its chunks. Stops at the first malformed one.
//# if paths
fn parse_chunks(path: usize, packet: &[u8]) -> Vec<Chunk> {
//# else
fn parse_chunks(packet: &[u8]) -> Vec<Chunk> {
//# end
    let mut chunks = vec![];
    let mut rest = packet.get(12..).unwrap_or(&[]); // after the common header
    while let [kind, flags, high, low, ..] = *rest {
        let length = usize::from(u16::from_be_bytes([high, low]));
        let Some(value) = rest.get(4..length) else {
            break;
        };
        let value = value.to_vec();
//# if paths
        chunks.push(Chunk {
            kind,
            flags,
            value,
            path,
        });
//# else
        chunks.push(Chunk { kind, flags, value });
//# end
        rest = rest.get(length.next_multiple_of(4)..).unwrap_or(&[]);
    }
    chunks
}

/// Builds a parameter, the format of optional fields inside of chunks.
fn parameter(kind: u16, value: &[u8]) -> Result<Vec<u8>, String> {
    Ok([&kind.to_be_bytes()[..], &length_field(value)?, value].concat())
}

/// Returns the value of the first parameter of the wanted type, if there is one.
fn find_parameter(parameters: &[u8], wanted: u16) -> Option<Vec<u8>> {
    let mut rest = parameters;
    while let [kind_high, kind_low, high, low, ..] = *rest {
        let length = usize::from(u16::from_be_bytes([high, low]));
        let value = rest.get(4..length)?;
        if u16::from_be_bytes([kind_high, kind_low]) == wanted {
            return Some(value.to_vec());
        }
        rest = rest.get(length.next_multiple_of(4)..)?;
    }
    None
}

/// Returns the length field of a chunk or parameter. It includes the 4 bytes of
/// the header, and it is an error if the length does not fit into 16 bits.
fn length_field(value: &[u8]) -> Result<[u8; 2], String> {
    match u16::try_from(value.len() + 4) {
        Ok(length) => Ok(length.to_be_bytes()),
        Err(_) => Err("chunk or parameter too long".into()),
    }
}

/// Calculates the checksum every SCTP packet needs (CRC32c, see RFC 9260).
fn crc32c(bytes: &[u8]) -> u32 {
    let mut crc = !0;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let lowest_bit_set = crc & 1 == 1;
            crc >>= 1;
            if lowest_bit_set {
                crc ^= 0x82f63b78; // the polynomial of CRC32c, bits reversed
            }
        }
    }
    !crc
}
