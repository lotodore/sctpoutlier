// SPDX-License-Identifier: MIT OR Apache-2.0
//
// The functions of testobject_base.h.
//
// dcsctp does not open any network sockets, has no threads and no clock.
// process_event() hands it the packets of the diagtool and the expired timers.
// While dcsctp works on them, it calls the functions at the end of this file, for
// example SendPacketWithStatus() to send a packet.
#include "testobject_base.h"

#include <arpa/inet.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <sys/socket.h>

#include <algorithm>
#include <cerrno>
#include <chrono>
#include <climits>
#include <csignal>
#include <cstring>
#include <iostream>
#include <random>
#include <stdexcept>
#include <vector>

#include "net/dcsctp/public/dcsctp_socket_factory.h"

// Ports. All of them are used on local addresses only, nothing leaves this
// computer. The SCTP port is 5000, the default of dcsctp.
constexpr uint16_t CONTROL_PORT = 9898;     // TCP, connection to the diagtool
constexpr uint16_t DIAGTOOL_PORT = 9899;    // SCTP over UDP, the diagtool
constexpr uint16_t TESTOBJECT_PORT = 9900;  // SCTP over UDP, this program

// Buffer sizes in bytes.
constexpr size_t MAX_PACKET_SIZE = 65536;  // larger than any UDP packet (65507)
constexpr size_t MAX_CONTROL_SIZE = 100;   // read at once, the rest follows later

// Ends the test if something failed that always has to work. The test would be
// worthless otherwise. main() prints the error.
void check(bool ok, const std::string& what) {
  if (!ok) {
    throw std::runtime_error(what + " (last system error: " + strerror(errno) + ")");
  }
}

// Creates the text of a message with the given length in bytes. It starts with the
// name, so that the diagtool can recognize the message, and dots fill it up.
std::string filled_up(const std::string& name, size_t length) {
  std::string text = name;
  text.resize(length, '.');
  return text;
}

// The current time in milliseconds, from any starting point.
static int64_t now_ms() {
  const auto time = std::chrono::steady_clock::now().time_since_epoch();
  return std::chrono::duration_cast<std::chrono::milliseconds>(time).count();
}

// Returns the address of a port on this computer.
static sockaddr_in localhost(uint16_t port) {
  sockaddr_in addr = {};
  addr.sin_family = AF_INET;
  addr.sin_port = htons(port);
  addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
  return addr;
}

// Returns the IPv6 address of a port on this computer.
static sockaddr_in6 localhost_ipv6(uint16_t port) {
  sockaddr_in6 addr = {};
  addr.sin6_family = AF_INET6;
  addr.sin6_port = htons(port);
  addr.sin6_addr = in6addr_loopback;
  return addr;
}

// A timer of dcsctp. It only notes when it expires, handle_expired_timers() does
// the rest.
class Timer : public dcsctp::Timeout {
 public:
  explicit Timer(RunningTimers& timers) : timers_(timers) {}

  void Start(dcsctp::DurationMs duration, dcsctp::TimeoutID number) override {
    entry_ = {now_ms() + *duration, number};
    timers_.insert(entry_);
  }

  void Stop() override { timers_.erase(entry_); }

 private:
  RunningTimers& timers_;
  RunningTimers::value_type entry_ = {};
};

// Connects to the diagtool, which has to be started first, and waits until it has
// established the association.
//
// The diagtool starts as soon as it receives the id. It compares the id with its
// own one, so that programs of different tests are not mixed up.
Testobject::Testobject(const std::string& id, const dcsctp::DcSctpOptions& options) {
  connect_to_diagtool();
  open_udp_socket();
  socket_ = dcsctp::DcSctpSocketFactory().Create("testobject", *this, nullptr, options);
  report("test " + id);
  while (!connected_) {
    wait();
  }
}

//# if crash
// Tells the diagtool that the program is about to end, so that it does not
// mistake the end for a crash. This also happens after an error.
Testobject::~Testobject() {
  report("exit");
}

//# end
// Connects to the diagtool.
void Testobject::connect_to_diagtool() {
  const sockaddr_in addr = localhost(CONTROL_PORT);
  const int on = 1;

  control_socket_ = socket(AF_INET, SOCK_STREAM, 0);
  check(control_socket_ >= 0, "socket");
  check(connect(control_socket_, (const sockaddr*)&addr, sizeof addr) == 0,
        "connect, is the diagtool running?");
  // Send every line immediately, the diagtool is waiting for it.
  check(setsockopt(control_socket_, IPPROTO_TCP, TCP_NODELAY, &on, sizeof on) == 0, "TCP_NODELAY");
  // Otherwise, sending a line would end this program if the diagtool is gone.
  signal(SIGPIPE, SIG_IGN);
}

// Opens the UDP socket. It only accepts packets of the diagtool.
void Testobject::open_udp_socket() {
//# if ipv6
  const sockaddr_in6 own_addr = localhost_ipv6(TESTOBJECT_PORT);
  const sockaddr_in6 diagtool_addr = localhost_ipv6(DIAGTOOL_PORT);

  udp_socket_ = socket(AF_INET6, SOCK_DGRAM, 0);
//# else
  const sockaddr_in own_addr = localhost(TESTOBJECT_PORT);
  const sockaddr_in diagtool_addr = localhost(DIAGTOOL_PORT);

  udp_socket_ = socket(AF_INET, SOCK_DGRAM, 0);
//# end
  check(udp_socket_ >= 0, "socket");
  check(bind(udp_socket_, (const sockaddr*)&own_addr, sizeof own_addr) == 0, "bind");
  check(connect(udp_socket_, (const sockaddr*)&diagtool_addr, sizeof diagtool_addr) == 0,
        "connect");
}

// Reports every message the application receives until the association ends.
void Testobject::report_messages() {
  while (!association_ended_ && !diagtool_gone_) {
    report_received_messages();
//# if flood
    process_event(INT_MAX);
//# else
    process_event();
//# end
  }
  report_received_messages();
  report("association ended");
}

// Reports the messages that have arrived so far. dcsctp does not provide their
// sequence numbers (SSN).
//# if filled_up
//
// The dots at the end of a text only fill up the message to the size the test needs.
// The report contains the whole length instead.
//# end
void Testobject::report_received_messages() {
  while (!messages_.empty()) {
    const dcsctp::DcSctpMessage& message = messages_.front();
    const std::string text(message.payload().begin(), message.payload().end());
//# if filled_up
    const std::string beginning = text.substr(0, text.find_last_not_of('.') + 1);
    report("received \"" + beginning + "\" length=" + std::to_string(text.size()) +
        " sid=" + std::to_string(*message.stream_id()));
//# else
    report("received \"" + text + "\" sid=" + std::to_string(*message.stream_id()));
//# end
    messages_.pop_front();
  }
}

//# if flood
// Sends a text as one message. Returns false if that was not possible, for example
// because the send buffer is full.
//# else
// Sends a text as one message. Returns false if that was not possible.
//# end
bool Testobject::send_message(uint16_t sid, const std::string& text) {
  return send_text(sid, text, dcsctp::SendOptions());
}

// Sends a text as one message, which dcsctp retransmits at most max_rtx times.
// After that, it abandons the message (partial reliability, RFC 3758). Returns
// false if sending was not possible.
bool Testobject::send_unreliable_message(uint16_t sid, const std::string& text, size_t max_rtx) {
  dcsctp::SendOptions options;
  options.max_retransmissions = max_rtx;
//# if abandoned
  // Any number. Without it, dcsctp does not report the abandonment.
  options.lifecycle_id = dcsctp::LifecycleId(1);
//# end
  return send_text(sid, text, options);
}

// Sends a text as one message with a limited lifetime. When this time has passed,
// dcsctp abandons the message instead of retransmitting it (partial reliability,
// RFC 3758). Returns false if sending was not possible.
bool Testobject::send_expiring_message(uint16_t sid, const std::string& text, int milliseconds) {
  dcsctp::SendOptions options;
  options.lifetime = dcsctp::DurationMs(milliseconds);
//# if abandoned
  // Any number. Without it, dcsctp does not report the abandonment.
  options.lifecycle_id = dcsctp::LifecycleId(1);
//# end
  return send_text(sid, text, options);
}

// Hands a text to dcsctp as one message.
bool Testobject::send_text(uint16_t sid, const std::string& text, dcsctp::SendOptions options) {
  const std::vector<uint8_t> payload(text.begin(), text.end());
  dcsctp::DcSctpMessage message(dcsctp::StreamID(sid), dcsctp::PPID(0), payload);
  return socket_->Send(std::move(message), options) == dcsctp::SendStatus::kSuccess;
}

// Waits until dcsctp has abandoned a message.
void Testobject::wait_until_abandoned() {
  while (!message_abandoned_) {
    wait();
  }
  report("a message was abandoned");
}

// Waits until everything has been sent and acknowledged.
void Testobject::wait_until_acknowledged() {
  while (unacknowledged() > 0) {
    wait();
  }
}

// Reports what dcsctp itself knows about the association: how many DATA chunks are
// not acknowledged, including those that have not been sent yet.
void Testobject::report_status() {
  report("status unacknowledged=" + std::to_string(unacknowledged()));
}

// Asks dcsctp for the number of unacknowledged DATA chunks.
size_t Testobject::unacknowledged() {
  const auto metrics = socket_->GetMetrics();
  check(metrics.has_value(), "the association has ended");
  return metrics->unack_data_count;
}

// Whether the diagtool has already arrived at the next sync point, or has ended.
// Allows a test to do something until then. Handles everything that has happened
// in the meantime.
bool Testobject::diagtool_is_waiting() {
  while (!diagtool_gone_ && process_event(0)) {
  }
  return !received_lines_.empty() || diagtool_gone_;
}

// Continues when the diagtool has arrived at the same point. This way both programs
// stay in step without fixed delays.
void Testobject::sync_with_diagtool(const std::string& name) {
  const std::string expected = "sync " + name;
  report(expected);
  while (received_lines_.find('\n') == std::string::npos) {
    wait();
  }
  check(received_lines_.starts_with(expected + "\n"), "the diagtool is at a different sync point");
  received_lines_.erase(0, expected.size() + 1);
}

// Sends one line to the diagtool. It appears in the log of the diagtool.
//
// An error is ignored: the diagtool has ended then, which is normal after the last
// step of a test. receive_from_diagtool() notices it as well.
void Testobject::report(const std::string& line) {
  const std::string text = line + "\n";
  send(control_socket_, text.data(), text.size(), 0);
}

// Waits until something happens. Fails if that is pointless, because the diagtool
// has already ended.
void Testobject::wait() {
  check(!diagtool_gone_, "the diagtool has ended the test");
//# if flood
  process_event(INT_MAX);
//# else
  process_event();
//# end
}

//# if flood
// Waits for the next packet or line, but not longer than max_wait milliseconds or
// until a timer of dcsctp expires. Returns whether a packet or line has arrived.
bool Testobject::process_event(int max_wait) {
//# else
//# if sync
// Waits for the next packet or line, or until a timer of dcsctp expires.
//# else
// Waits for the next packet, or until a timer of dcsctp expires.
//# end
void Testobject::process_event() {
  int max_wait = INT_MAX;
//# end
  if (!timers_.empty()) {
    const int64_t next_timer = timers_.begin()->first - now_ms();
    max_wait = std::clamp<int64_t>(next_timer, 0, max_wait);
  }
  pollfd sockets[] = {{udp_socket_, POLLIN, 0}, {control_socket_, POLLIN, 0}};
//# if flood
  const bool has_arrived = poll(sockets, 2, max_wait) > 0;
//# else
  poll(sockets, 2, max_wait);
//# end
  handle_expired_timers();
  if (sockets[0].revents != 0) {
    receive_packet();
  }
  if (sockets[1].revents != 0) {
    receive_from_diagtool();
  }
//# if flood
  return has_arrived;
//# end
}

// Tells dcsctp about the timers that have expired. It may start or stop others
// meanwhile, so this looks for the next one every time.
void Testobject::handle_expired_timers() {
  while (!timers_.empty() && timers_.begin()->first <= now_ms()) {
    const dcsctp::TimeoutID number = timers_.begin()->second;
    timers_.erase(timers_.begin());
    socket_->HandleTimeout(number);
  }
}

// Passes a packet of the diagtool to dcsctp. An error is ignored, it only means
// that the diagtool has exited.
void Testobject::receive_packet() {
  std::vector<uint8_t> packet(MAX_PACKET_SIZE);
  const ssize_t length = recv(udp_socket_, packet.data(), packet.size(), 0);
  if (length > 0) {
    socket_->ReceivePacket(std::span(packet.data(), length));
  }
}

//# if sync
// Stores what the diagtool has sent, see sync_with_diagtool(), or notices that it
// has closed the connection.
//# else
// Notices that the diagtool has closed the connection. It does not send anything
// in this test.
//# end
void Testobject::receive_from_diagtool() {
  char text[MAX_CONTROL_SIZE];
  const ssize_t length = recv(control_socket_, text, sizeof text, 0);
  if (length <= 0) {
    diagtool_gone_ = true;
//# if sync
  } else {
    received_lines_.append(text, length);
//# end
  }
}

// Called by dcsctp to send a packet. An error is ignored: the packet is lost then,
// and SCTP has to cope with lost packets anyway.
dcsctp::SendPacketStatus Testobject::SendPacketWithStatus(std::span<const uint8_t> packet) {
  send(udp_socket_, packet.data(), packet.size(), 0);
  return dcsctp::SendPacketStatus::kSuccess;
}

// Called by dcsctp once for every timer it needs.
std::unique_ptr<dcsctp::Timeout> Testobject::CreateTimeout(webrtc::TaskQueueBase::DelayPrecision) {
  return std::make_unique<Timer>(timers_);
}

// Called by dcsctp to get the current time.
webrtc::Timestamp Testobject::Now() {
  return webrtc::Timestamp::Millis(now_ms());
}

// Called by dcsctp to get a random number, which is less than high.
uint32_t Testobject::GetRandomInt(uint32_t low, uint32_t high) {
  std::random_device random;
  return std::uniform_int_distribution<uint32_t>(low, high - 1)(random);
}

// Called by dcsctp if something went wrong, but the association still exists.
void Testobject::OnError(dcsctp::ErrorKind kind, absl::string_view text) {
//# if flood
  // A full send buffer is already known from the result of send_message().
  if (kind == dcsctp::ErrorKind::kResourceExhaustion) {
    return;
  }
//# end
  std::cerr << "dcsctp: " << dcsctp::ToString(kind) << ", " << text << "\n";
}

//# if reports_messages
// Called by dcsctp for every received message.
void Testobject::OnMessageReceived(dcsctp::DcSctpMessage message) {
  messages_.push_back(std::move(message));
}
//# end
