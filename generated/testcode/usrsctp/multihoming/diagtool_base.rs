// SPDX-License-Identifier: MIT OR Apache-2.0

//! A minimal SCTP endpoint over UDP that sends exactly what the test asks for. It
//! only talks to this computer and uses nothing but the Rust standard library.
//!
//! The tests share this code, but every one only contains the parts it needs.
//!
//! Automatic behavior is limited to the handshake, SACKs, HEARTBEAT-ACKs and an
//! ABORT at the end. There are no retransmissions, because nothing gets lost on
//! the loopback interface.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, TcpListener, TcpStream, UdpSocket};
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

// Addresses. All of them are local, nothing leaves this computer.
const CONTROL_ADDR: &str = "127.0.0.1:9898"; // TCP, reports of the testobject

// Ports for SCTP over UDP, see `Diagtool::addresses` for the addresses.
const DIAGTOOL_PORT: u16 = 9899;
const TESTOBJECT_PORT: u16 = 9900;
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

// Parameter types inside of chunks.
const IPV4_ADDRESS: u16 = 5;
const IPV6_ADDRESS: u16 = 6;
const STATE_COOKIE: u16 = 7;

/// Flags of a DATA chunk that contains a whole message, not just a fragment.
const WHOLE_MESSAGE: u8 = 3;

/// Result of a test that ran to its end.
pub enum Outcome {
    NotReproduced,
}

/// Any SCTP chunk. `value` is everything after type, flags and length.
#[derive(Clone)]
pub struct Chunk {
    pub kind: u8,
    pub flags: u8,
    pub value: Vec<u8>,
    /// Number of the path on which it has arrived, 0 if this program sends it.
    path: usize,
}

impl Chunk {
    /// Creates a chunk without flags, which is what most chunks need.
    pub fn new(kind: u8, value: Vec<u8>) -> Chunk {
        let (flags, path) = (0, 0);
        Chunk {
            kind,
            flags,
            value,
            path,
        }
    }

    /// Reads a 32 bit field. Returns 0 if the chunk is too short, so that a
    /// malformed packet cannot crash the program.
    pub fn u32_at(&self, offset: usize) -> u32 {
        match self.value.get(offset..offset + 4) {
            Some(field) => u32::from_be_bytes([field[0], field[1], field[2], field[3]]),
            None => 0,
        }
    }

    /// Returns the TSN of a DATA chunk or the cumulative TSN of a SACK. Both are at
    /// the same place.
    pub fn tsn(&self) -> u32 {
        self.u32_at(0)
    }

    /// Returns the stream of a DATA chunk and its sequence number there.
    fn sid_and_ssn(&self) -> [u16; 2] {
        let both = self.u32_at(4);
        [(both >> 16) as u16, both as u16]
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
            DATA => {
                let [sid, ssn] = self.sid_and_ssn();
                let (tsn, text) = (self.tsn(), self.text_from(12));
                format!("DATA tsn={tsn} sid={sid} ssn={ssn} \"{text}\"")
            }
            INIT => "INIT".into(),
            INIT_ACK => "INIT-ACK".into(),
            SACK => match self.text_of_gaps() {
                gaps if gaps.is_empty() => format!("SACK cum_tsn={}", self.tsn()),
                gaps => format!("SACK cum_tsn={} received after a gap={gaps}", self.tsn()),
            },
            HEARTBEAT => "HEARTBEAT".into(),
            HEARTBEAT_ACK => "HEARTBEAT-ACK".into(),
            ABORT => format!("ABORT {}", self.text_from(4)).trim_end().to_owned(),
            COOKIE_ECHO => "COOKIE-ECHO".into(),
            COOKIE_ACK => "COOKIE-ACK".into(),
            other => format!("chunk type {other}"),
        }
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
    /// An SCTP packet has arrived on the path with this number.
    Packet(usize, Vec<u8>),
    /// The testobject has reported something, one line of text.
    Report(String),
    /// The testobject has closed the control connection.
    TestobjectGone,
}

/// The SCTP endpoint and its connection to the testobject.
pub struct Diagtool {
    /// Local addresses, both sides use the same ones. Path 1 connects the first
    /// addresses, path 2 the second ones. Set by the test before `connect`.
    pub addresses: &'static [&'static str],
    /// One UDP socket per path.
    sockets: Vec<UdpSocket>,
    /// Numbers of the paths that do not work at the moment.
    stopped_paths: BTreeSet<usize>,
    control: TcpStream,
    events: Receiver<Event>,
    /// For the thread of every path.
    event_sender: Sender<Event>,
    started: Instant,
    /// All chunks received so far.
    received: Vec<Chunk>,
    /// How many of them had arrived when the test last sent something.
    received_before_send: usize,
    /// Everything the testobject has reported so far.
    reports: Vec<String>,
    peer_tag: u32,
    /// Last TSN received without a gap.
    pub peer_cum_tsn: u32,
    /// TSNs received after a gap.
    after_gap: BTreeSet<u32>,
    /// Path for SACKs, normally the one on which the last DATA has arrived.
    sack_path: usize,
    next_tsn: u32,
}

/// Runs a test, prints its result and turns it into the exit code.
///
/// `id` names the test. The testobject has to report the same one, so that
/// programs of different tests are not mixed up.
pub fn run(id: &str, test: fn(&mut Diagtool) -> Result<Outcome, String>) -> ExitCode {
    match start_and_test(id, test) {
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
    /// Waits until the testobject has connected.
    fn start(id: &str) -> Result<Diagtool, String> {
        // One thread per socket puts everything that arrives into one queue.
        let (event_sender, events) = channel();
        let listener = TcpListener::bind(CONTROL_ADDR).map_err(text)?;
        println!("waiting for the testobject on {CONTROL_ADDR}");
        let (control, _) = listener.accept().map_err(text)?;
        control.set_nodelay(true).map_err(text)?;

        let report_sender = event_sender.clone();
        let report_socket = control.try_clone().map_err(text)?;
        thread::spawn(move || receive_reports(report_socket, &report_sender));

        let mut diagtool = Diagtool {
            addresses: &[],
            sockets: vec![],
            stopped_paths: BTreeSet::new(),
            control,
            events,
            event_sender,
            started: Instant::now(),
            received: vec![],
            received_before_send: 0,
            reports: vec![],
            peer_tag: 0,
            peer_cum_tsn: 0,
            after_gap: BTreeSet::new(),
            sack_path: 1,
            next_tsn: MY_FIRST_TSN,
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
    /// Tests do not send anything there either, and SACKs take the other path.
    pub fn stop_path(&mut self, path: usize) {
        self.stopped_paths.insert(path);
        self.sack_path = if path == 1 { 2 } else { 1 };
    }

    /// The path works again.
    pub fn resume_path(&mut self, path: usize) {
        self.stopped_paths.remove(&path);
    }

    /// Establishes the association as SCTP client.
    pub fn connect(&mut self, streams: u16) -> Result<(), String> {
        for address in self.addresses {
            self.open_path(address)?;
        }
        let mut init = [
            &MY_TAG.to_be_bytes()[..],
            &RECEIVE_WINDOW.to_be_bytes(),
            &streams.to_be_bytes(), // outgoing
            &streams.to_be_bytes(), // incoming
            &MY_FIRST_TSN.to_be_bytes(),
        ]
        .concat();
        for address in self.addresses {
            init.extend(match address.parse() {
                Ok(IpAddr::V4(ip)) => parameter(IPV4_ADDRESS, &ip.octets())?,
                Ok(IpAddr::V6(ip)) => parameter(IPV6_ADDRESS, &ip.octets())?,
                Err(_) => return Err(format!("{address} is not an address")),
            });
        }
        self.send(&[&Chunk::new(INIT, init)])?;

        let init_ack = self.wait_chunk("INIT-ACK", |c| c.kind == INIT_ACK)?;
        self.peer_tag = init_ack.u32_at(0);
        self.peer_cum_tsn = init_ack.u32_at(12).wrapping_sub(1);
        let parameters = init_ack.value.get(16..).unwrap_or(&[]);
        let cookie = find_parameter(parameters, STATE_COOKIE).ok_or("INIT-ACK without cookie")?;

        self.send(&[&Chunk::new(COOKIE_ECHO, cookie)])?;
        self.wait_chunk("COOKIE-ACK", |c| c.kind == COOKIE_ACK)?;
        // The testobject only uses a further path after it has checked it.
        for path in 2..=self.sockets.len() {
            let is_check = |c: &Chunk| c.kind == HEARTBEAT && c.path == path;
            self.wait_chunk(&format!("HEARTBEAT on path {path}"), is_check)?;
        }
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
        let flags = WHOLE_MESSAGE;
        Chunk {
            flags,
            ..Chunk::new(DATA, value)
        }
    }

    /// Acknowledges all DATA received so far. Everything after a gap is listed in
    /// blocks, with the distances of the first and the last TSN to `peer_cum_tsn`.
    fn send_sack(&mut self) -> Result<(), String> {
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
        self.transmit(self.sack_path, &[&Chunk::new(SACK, value)])
    }

    /// Sends the chunks in one packet on path 1.
    pub fn send(&mut self, chunks: &[&Chunk]) -> Result<(), String> {
        self.send_on(1, chunks)
    }

    /// Sends the chunks in one packet on the given path. Later waits only consider
    /// what arrives from now on.
    pub fn send_on(&mut self, path: usize, chunks: &[&Chunk]) -> Result<(), String> {
        self.received_before_send = self.received.len();
        self.transmit(path, chunks)
    }

    /// Builds the packet and hands it to the UDP socket. Also used for
    /// automatic answers, which do not influence what `wait_chunk` considers.
    fn transmit(&mut self, path: usize, chunks: &[&Chunk]) -> Result<(), String> {
        let mut packet = [SCTP_PORT.to_be_bytes(), SCTP_PORT.to_be_bytes()].concat();
        packet.extend(self.peer_tag.to_be_bytes());
        packet.extend([0; 4]); // checksum, filled in below
        for chunk in chunks {
            self.log(&arrow_with_path("->", path), &chunk.describe());
            packet.extend([chunk.kind, chunk.flags]);
            packet.extend(length_field(&chunk.value)?);
            packet.extend(&chunk.value);
            packet.resize(packet.len().next_multiple_of(4), 0); // padding
        }
        let checksum = crc32c(&packet);
        packet[8..12].copy_from_slice(&checksum.to_le_bytes());
        // There is no socket if the test has failed before the association exists.
        let socket = self.sockets.get(path - 1).ok_or("not connected")?;
        let address = (self.addresses[path - 1], TESTOBJECT_PORT);
        socket.send_to(&packet, address).map_err(text)?;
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

    /// Waits for DATA with the given text on the given path and returns its TSN.
    /// Considers everything received since the program was started.
    pub fn wait_message_on(&mut self, path: usize, text: &str) -> Result<u32, String> {
        let message = self.find_chunk(0, TIMEOUT, |c| c.is_message(text) && c.path == path)?;
        let message = message.ok_or(format!("timeout, no DATA \"{text}\" on path {path}"))?;
        Ok(message.tsn())
    }

    /// Waits until the application has received the message with this text.
    pub fn wait_delivery(&mut self, text: &str) -> Result<(), String> {
        self.wait_report(&[&delivery_report(text)])?;
        Ok(())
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
            Ok(Event::Packet(path, packet)) => self.handle_packet(path, &packet)?,
            Ok(Event::Report(line)) => {
                self.log("  ", &format!("testobject: {line}"));
                self.reports.push(line);
            }
            Ok(Event::TestobjectGone) => {
                return Err("the testobject has ended".into());
            }
            Err(_) => return Ok(false),
        }
        Ok(true)
    }

    /// Stores the chunks of a packet for the test and answers HEARTBEAT and DATA,
    /// because the testobject would otherwise give up the association.
    fn handle_packet(&mut self, path: usize, packet: &[u8]) -> Result<(), String> {
        if packet.len() >= MAX_PACKET_SIZE {
            return Err("received a packet that does not fit into the buffer".into());
        }
        let chunks = parse_chunks(path, packet);
        let direction = arrow_with_path("<-", path);
        if self.stopped_paths.contains(&path) {
            for chunk in chunks {
                self.log(&direction, &format!("{} (lost)", chunk.describe()));
                // It gets no answer, but still shows that the testobject is idle.
                if chunk.kind == HEARTBEAT {
                    self.received.push(chunk);
                }
            }
            return Ok(());
        }
        let previous = (self.peer_cum_tsn, self.after_gap.len());
        for chunk in &chunks {
            self.log(&direction, &chunk.describe());
            if chunk.kind == HEARTBEAT {
                let answer = Chunk::new(HEARTBEAT_ACK, chunk.value.clone());
                self.transmit(path, &[&answer])?;
            }
            if chunk.kind == DATA {
                self.sack_path = path;
                self.take_tsn(chunk);
            }
        }
        let has_new_data = (self.peer_cum_tsn, self.after_gap.len()) != previous;
        if has_new_data {
            self.send_sack()?;
        }
        self.received.extend(chunks);
        Ok(())
    }

    /// Remembers that a DATA chunk has arrived.
    fn take_tsn(&mut self, data: &Chunk) {
        let distance = data.tsn().wrapping_sub(self.peer_cum_tsn);
        let is_new = distance > 0 && distance < u32::MAX / 2;
        if is_new {
            self.after_gap.insert(data.tsn());
            self.skip_to(self.peer_cum_tsn);
        }
    }

    /// Continues after the given TSN and everything that follows it without a gap.
    fn skip_to(&mut self, tsn: u32) {
        let is_newer = tsn.wrapping_sub(self.peer_cum_tsn) < u32::MAX / 2;
        if is_newer {
            self.peer_cum_tsn = tsn;
        }
        while self.after_gap.remove(&self.peer_cum_tsn.wrapping_add(1)) {
            self.peer_cum_tsn = self.peer_cum_tsn.wrapping_add(1);
        }
    }

    /// Prints one line with the time since the testobject has connected.
    fn log(&self, direction: &str, text: &str) {
        let time = self.started.elapsed().as_secs_f64() * 1000.0;
        println!("{time:9.3} ms {direction} {text}");
    }
}

/// Thread that queues all packets of a path. The sender's address does not matter:
/// which one it is depends on the system if the testobject has several addresses.
fn receive_packets(path: usize, socket: &UdpSocket, events: &Sender<Event>) {
    let mut buffer = [0; MAX_PACKET_SIZE];
    while let Ok(length) = socket.recv(&mut buffer) {
        // Sending only fails when the program is about to end.
        let _ = events.send(Event::Packet(path, buffer[..length].to_vec()));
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
fn parse_chunks(path: usize, packet: &[u8]) -> Vec<Chunk> {
    let mut chunks = vec![];
    let mut rest = packet.get(12..).unwrap_or(&[]); // after the common header
    while let [kind, flags, high, low, ..] = *rest {
        let length = usize::from(u16::from_be_bytes([high, low]));
        let Some(value) = rest.get(4..length) else {
            break;
        };
        let value = value.to_vec();
        chunks.push(Chunk {
            kind,
            flags,
            value,
            path,
        });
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
