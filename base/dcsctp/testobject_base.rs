// SPDX-License-Identifier: MIT OR Apache-2.0

//# if ipv6
//! An SCTP server based on dcsctp. It only talks to ::1 and 127.0.0.1 and reports
//! to the diagtool what the application sees. The tests share this code, but every
//! one only contains the parts it needs.
//# else
//! An SCTP server based on dcsctp. It only talks to 127.0.0.1 and reports to the
//! diagtool what the application sees. The tests share this code, but every one
//! only contains the parts it needs.
//# end
//!
//! dcsctp does not open any network sockets, has no threads and no clock.
//! `process_event` hands it the packets of the diagtool and the current time, and
//! `handle_socket_events` sends the packets that dcsctp has created.

use dcsctp::api::{
    DcSctpSocket, ErrorKind, LifecycleId, Message, Options, PpId, SendOptions, SocketEvent,
    SocketTime, StreamId,
};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, UdpSocket};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

// Addresses. All of them are local, nothing leaves this computer. The SCTP port is
// 5000, the default of dcsctp.
const CONTROL_ADDR: &str = "127.0.0.1:9898"; // TCP, connection to the diagtool
//# if ipv6
const DIAGTOOL_ADDR: &str = "[::1]:9899"; // SCTP over UDP, the diagtool
const TESTOBJECT_ADDR: &str = "[::1]:9900"; // SCTP over UDP, this program
//# else
const DIAGTOOL_ADDR: &str = "127.0.0.1:9899"; // SCTP over UDP, the diagtool
const TESTOBJECT_ADDR: &str = "127.0.0.1:9900"; // SCTP over UDP, this program
//# end

/// Size of the receive buffer. Larger than any UDP packet (65507 bytes).
const MAX_PACKET_SIZE: usize = 65536;

/// Everything the program waits for, except for the timers of dcsctp.
enum Event {
    /// An SCTP packet has arrived.
    Packet(Vec<u8>),
//# if sync
    /// The diagtool has sent a line of text, see `sync_with_diagtool`.
    Line(String),
//# end
    /// The diagtool has closed the control connection.
    DiagtoolGone,
}

/// The SCTP server and its connection to the diagtool.
pub struct Testobject {
    socket: Box<dyn DcSctpSocket>,
    udp: UdpSocket,
    control: TcpStream,
    events: Receiver<Event>,
    /// The time of dcsctp starts here.
    started: Instant,
//# if reports_messages
    /// Received messages the application has not looked at yet.
    messages: VecDeque<Message>,
//# end
//# if sync
    /// Received lines the test has not looked at yet.
    lines: VecDeque<String>,
//# end
//# if abandoned
    /// Whether dcsctp has abandoned a message.
    message_abandoned: bool,
//# end
    connected: bool,
//# if reports_messages
    association_ended: bool,
//# end
    diagtool_gone: bool,
}

impl Testobject {
    /// Connects to the diagtool, which has to be started first, and waits until it
    /// has established the association.
    ///
    /// The diagtool starts as soon as it receives the id. It compares the id with
    /// its own one, so that programs of different tests are not mixed up.
    pub fn start(id: &str, options: &Options) -> Result<Testobject, String> {
        let control = TcpStream::connect(CONTROL_ADDR)
            .map_err(|error| format!("{error}, is the diagtool running?"))?;
        // Send every line immediately, the diagtool is waiting for it.
        control.set_nodelay(true).map_err(text)?;
        let udp = UdpSocket::bind(TESTOBJECT_ADDR).map_err(text)?;
        // From now on, the system discards packets from any other address.
        udp.connect(DIAGTOOL_ADDR).map_err(text)?;

        // One thread per socket puts everything that arrives into one queue.
        let (sender, events) = channel();
        let packet_sender = sender.clone();
        let packet_socket = udp.try_clone().map_err(text)?;
        let receiving_socket = control.try_clone().map_err(text)?;
        thread::spawn(move || receive_packets(&packet_socket, &packet_sender));
//# if sync
        thread::spawn(move || receive_lines(receiving_socket, &sender));
//# else
        thread::spawn(move || wait_for_end(receiving_socket, &sender));
//# end

        let mut testobject = Testobject {
            socket: dcsctp::new_socket("testobject", options),
            udp,
            control,
            events,
            started: Instant::now(),
//# if reports_messages
            messages: VecDeque::new(),
//# end
//# if sync
            lines: VecDeque::new(),
//# end
//# if abandoned
            message_abandoned: false,
//# end
            connected: false,
//# if reports_messages
            association_ended: false,
//# end
            diagtool_gone: false,
        };
        testobject.report(&format!("test {id}"));
        while !testobject.connected {
            testobject.wait()?;
        }
        Ok(testobject)
    }

    /// Reports every message the application receives until the association ends.
    pub fn report_messages(&mut self) {
        while !self.association_ended && !self.diagtool_gone {
            self.report_received_messages();
//# if flood
            self.process_event(Duration::MAX);
        }
//# else
            self.process_event();
        }
//# end
        self.report_received_messages();
        self.report("association ended");
    }

    /// Reports the messages that have arrived so far. dcsctp does not provide their
    /// sequence numbers (SSN).
//# if filled_up
    ///
    /// The dots at the end of a text only fill up the message to the size the test needs.
    /// The report contains the whole length instead.
//# end
    fn report_received_messages(&mut self) {
        while let Some(message) = self.messages.pop_front() {
            let text = String::from_utf8_lossy(&message.payload);
//# if filled_up
            let (text, length) = (text.trim_end_matches('.'), message.payload.len());
            let sid = message.stream_id;
            self.report(&format!("received \"{text}\" length={length} sid={sid}"));
//# else
            self.report(&format!("received \"{text}\" sid={}", message.stream_id));
//# end
        }
    }

//# if flood
    /// Sends a text as one message. Fails if that is not possible, for example
    /// because the send buffer is full.
//# else
    /// Sends a text as one message.
//# end
    pub fn send_message(&mut self, sid: u16, text: &str) -> Result<(), String> {
        self.send_with_options(sid, text, &SendOptions::default())
    }

    /// Sends a text as one message, which dcsctp retransmits at most `max_rtx` times.
    /// After that, it abandons the message (partial reliability, RFC 3758).
    pub fn send_unreliable_message(
        &mut self,
        sid: u16,
        text: &str,
        max_rtx: u16,
    ) -> Result<(), String> {
        let options = SendOptions {
            max_retransmissions: Some(max_rtx),
//# if abandoned
            // Any number. Without it, dcsctp does not report the abandonment.
            lifecycle_id: LifecycleId::new(1),
//# end
            ..SendOptions::default()
        };
        self.send_with_options(sid, text, &options)
    }

    /// Sends a text as one message with a limited lifetime. When this time has passed,
    /// dcsctp abandons the message instead of retransmitting it (partial reliability,
    /// RFC 3758).
    pub fn send_expiring_message(
        &mut self,
        sid: u16,
        text: &str,
        lifetime: Duration,
    ) -> Result<(), String> {
        let options = SendOptions {
            lifetime: Some(lifetime),
//# if abandoned
            // Any number. Without it, dcsctp does not report the abandonment.
            lifecycle_id: LifecycleId::new(1),
//# end
            ..SendOptions::default()
        };
        self.send_with_options(sid, text, &options)
    }

    /// Hands a message to dcsctp and sends the packets that result from it.
    fn send_with_options(
        &mut self,
        sid: u16,
        text: &str,
        options: &SendOptions,
    ) -> Result<(), String> {
        let payload = text.as_bytes().to_vec().into();
        let message = Message::new(StreamId(sid), PpId(0), payload);
        self.socket.advance_time(self.now());
        let result = self.socket.send(message, options);
        self.handle_socket_events();
        result.map_err(|error| error.to_string())
    }

    /// Waits until dcsctp has abandoned a message.
    pub fn wait_until_abandoned(&mut self) -> Result<(), String> {
        while !self.message_abandoned {
            self.wait()?;
        }
        self.report("a message was abandoned");
        Ok(())
    }

    /// Waits until everything has been sent and acknowledged.
    pub fn wait_until_acknowledged(&mut self) -> Result<(), String> {
        while self.unacknowledged()? > 0 {
            self.wait()?;
        }
        Ok(())
    }

    /// Reports what dcsctp itself knows about the association: how many DATA chunks
    /// are not acknowledged, including those that have not been sent yet.
    pub fn report_status(&mut self) -> Result<(), String> {
        let unacknowledged = self.unacknowledged()?;
        self.report(&format!("status unacknowledged={unacknowledged}"));
        Ok(())
    }

    /// Asks dcsctp for the number of unacknowledged DATA chunks.
    fn unacknowledged(&self) -> Result<usize, String> {
        let metrics = self.socket.get_metrics();
        let metrics = metrics.ok_or("the association has ended")?;
        Ok(metrics.unack_data_count)
    }

    /// Whether the diagtool has already arrived at the next sync point, or has
    /// ended. Allows a test to do something until then. Handles everything that has
    /// happened in the meantime.
    pub fn diagtool_is_waiting(&mut self) -> bool {
        while self.process_event(Duration::ZERO) {}
        !self.lines.is_empty() || self.diagtool_gone
    }

    /// Continues when the diagtool has arrived at the same point. This way both
    /// programs stay in step without fixed delays.
    pub fn sync_with_diagtool(&mut self, name: &str) -> Result<(), String> {
        let expected = format!("sync {name}");
        self.report(&expected);
        while self.lines.is_empty() {
            self.wait()?;
        }
        if self.lines.pop_front() != Some(expected) {
            return Err("the diagtool is at a different sync point".into());
        }
        Ok(())
    }

    /// Sends one line to the diagtool. It appears in the log of the diagtool.
    ///
    /// An error is ignored: the diagtool has ended then, which is normal after the
//# if sync
    /// last step of a test. `receive_lines` notices it as well.
//# else
    /// last step of a test. `wait_for_end` notices it as well.
//# end
    fn report(&mut self, line: &str) {
        let _ = writeln!(self.control, "{line}");
    }

    /// Waits until something happens. Fails if that is pointless, because the
    /// diagtool has already ended.
    fn wait(&mut self) -> Result<(), String> {
        if self.diagtool_gone {
            return Err("the diagtool has ended the test".into());
        }
//# if flood
        self.process_event(Duration::MAX);
        Ok(())
//# else
        self.process_event();
        Ok(())
//# end
    }

//# if flood
    /// Waits for the next packet or line, but not longer than `max_wait` or until a
    /// timer of dcsctp expires. Returns whether a packet or line has arrived.
    fn process_event(&mut self, max_wait: Duration) -> bool {
        let next_timer = self.socket.poll_timeout() - self.now();
        let event = self.events.recv_timeout(next_timer.min(max_wait));
        let has_arrived = event.is_ok();
//# else
//# if sync
    /// Waits for the next packet or line, or until a timer of dcsctp expires.
//# else
    /// Waits for the next packet, or until a timer of dcsctp expires.
//# end
    fn process_event(&mut self) {
        let next_timer = self.socket.poll_timeout() - self.now();
        let event = self.events.recv_timeout(next_timer);
//# end
        // Also handles the timers that have expired.
        self.socket.advance_time(self.now());
        match event {
            Ok(Event::Packet(packet)) => self.socket.handle_input(packet.into()),
//# if sync
            Ok(Event::Line(line)) => self.lines.push_back(line),
//# end
            Ok(Event::DiagtoolGone) => self.diagtool_gone = true,
            Err(_) => {} // nothing except the timers
        }
        self.handle_socket_events();
//# if flood
        has_arrived
//# end
    }

    /// Sends the packets that dcsctp has created and stores everything the
    /// application needs to know.
    fn handle_socket_events(&mut self) {
        while let Some(event) = self.socket.poll_event() {
            match event {
                // An error is ignored: the packet is lost then, and SCTP has to
                // cope with lost packets anyway.
                SocketEvent::SendPacket(packet) => drop(self.udp.send(&packet)),
                SocketEvent::OnConnected() => self.connected = true,
//# if reports_messages
                SocketEvent::OnClosed() | SocketEvent::OnAborted(..) => {
                    self.association_ended = true;
                }
//# end
//# if abandoned
                SocketEvent::OnLifecycleMessageExpired(_)
                | SocketEvent::OnLifecycleMessageMaybeExpired(_) => self.message_abandoned = true,
//# end
//# if flood
                // Already known from the result of `send_message`.
                SocketEvent::OnError(ErrorKind::ResourceExhaustion, _) => {}
//# end
                SocketEvent::OnError(kind, text) => eprintln!("dcsctp: {kind:?}, {text}"),
                _ => {}
            }
        }
//# if reports_messages
        while let Some(message) = self.socket.get_next_message() {
            self.messages.push_back(message);
        }
//# end
    }

    /// The current time in the form dcsctp needs.
    fn now(&self) -> SocketTime {
        SocketTime::zero() + self.started.elapsed()
    }
}

//# if crash
impl Drop for Testobject {
    /// Tells the diagtool that the program is about to end, so that it does not
    /// mistake the end for a crash.
    fn drop(&mut self) {
        if !thread::panicking() {
            self.report("exit");
        }
    }
}

//# end
/// Thread that queues all packets. Ends when the socket reports an error, which
/// happens after the diagtool has exited.
fn receive_packets(socket: &UdpSocket, events: &Sender<Event>) {
    let mut buffer = [0; MAX_PACKET_SIZE];
    while let Ok(length) = socket.recv(&mut buffer) {
        // Sending only fails when the program is about to end.
        let _ = events.send(Event::Packet(buffer[..length].to_vec()));
    }
}

/// Thread that queues all lines of the diagtool. Ends when the diagtool closes the
/// connection.
fn receive_lines(control: TcpStream, events: &Sender<Event>) {
    for line in BufReader::new(control).lines().map_while(Result::ok) {
        let _ = events.send(Event::Line(line));
    }
    let _ = events.send(Event::DiagtoolGone);
}

/// Thread that waits until the diagtool closes the connection. It does not send
/// anything in this test.
fn wait_for_end(mut control: TcpStream, events: &Sender<Event>) {
    let _ = control.read(&mut [0]);
    let _ = events.send(Event::DiagtoolGone);
}

/// Creates the text of a message with the given length in bytes. It starts with the
/// name, so that the diagtool can recognize the message, and dots fill it up.
pub fn filled_up(name: &str, length: usize) -> String {
    let mut text = name.to_owned();
    while text.len() < length {
        text.push('.');
    }
    text
}

/// Turns an error of the standard library into text.
fn text(error: std::io::Error) -> String {
    error.to_string()
}
