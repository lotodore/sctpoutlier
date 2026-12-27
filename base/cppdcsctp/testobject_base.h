// SPDX-License-Identifier: MIT OR Apache-2.0
//
//# if ipv6
// An SCTP server based on dcsctp, the C++ implementation of WebRTC. It only talks
// to ::1 and 127.0.0.1 and reports to the diagtool what the application sees.
//# else
// An SCTP server based on dcsctp, the C++ implementation of WebRTC. It only talks
// to 127.0.0.1 and reports to the diagtool what the application sees.
//# end
//
// The tests share this code, but every one only contains the parts it needs. The
// functions are explained in testobject_base.cc.
#ifndef TESTOBJECT_BASE_H
#define TESTOBJECT_BASE_H

#include <cstddef>
#include <cstdint>
//# if reports_messages
#include <deque>
//# end
#include <memory>
#include <set>
#include <span>
#include <string>
#include <utility>

#include "net/dcsctp/public/dcsctp_options.h"
#include "net/dcsctp/public/dcsctp_socket.h"

void check(bool ok, const std::string& what);
std::string filled_up(const std::string& name, size_t length);

// The running timers of dcsctp: when they expire, in the time of now_ms(), and
// their numbers. The one that expires first is at the beginning.
using RunningTimers = std::set<std::pair<int64_t, dcsctp::TimeoutID>>;

// The SCTP server and its connection to the diagtool.
class Testobject : private dcsctp::DcSctpSocketCallbacks {
 public:
  Testobject(const std::string& id, const dcsctp::DcSctpOptions& options);
//# if crash
  ~Testobject() override;
//# end

  // What the application does
  void report_messages();
  bool send_message(uint16_t sid, const std::string& text);
  bool send_unreliable_message(uint16_t sid, const std::string& text, size_t max_rtx);
  bool send_expiring_message(uint16_t sid, const std::string& text, int milliseconds);
  void wait_until_abandoned();
  void wait_until_acknowledged();
  void report_status();

  // Staying in step with the diagtool
  bool diagtool_is_waiting();
  void sync_with_diagtool(const std::string& name);

 private:
  void connect_to_diagtool();
  void open_udp_socket();
  void report(const std::string& line);
  void report_received_messages();
  bool send_text(uint16_t sid, const std::string& text, dcsctp::SendOptions options);
  size_t unacknowledged();
  void wait();
//# if flood
  bool process_event(int max_wait);
//# else
  void process_event();
//# end
  void handle_expired_timers();
  void receive_packet();
  void receive_from_diagtool();

  // What dcsctp needs from the program
  dcsctp::SendPacketStatus SendPacketWithStatus(std::span<const uint8_t> packet) override;
  std::unique_ptr<dcsctp::Timeout> CreateTimeout(webrtc::TaskQueueBase::DelayPrecision) override;
  webrtc::Timestamp Now() override;
  uint32_t GetRandomInt(uint32_t low, uint32_t high) override;

  // What dcsctp reports to the application
  void OnError(dcsctp::ErrorKind kind, absl::string_view text) override;
  void OnConnected() override { connected_ = true; }
//# if reports_messages
  void OnMessageReceived(dcsctp::DcSctpMessage message) override;
  void OnClosed() override { association_ended_ = true; }
  void OnAborted(dcsctp::ErrorKind, absl::string_view) override { association_ended_ = true; }
//# end
//# if abandoned
  void OnLifecycleMessageExpired(dcsctp::LifecycleId, bool) override { message_abandoned_ = true; }
//# end

  // Not needed here, but dcsctp requires these functions
//# if not reports_messages
  void OnMessageReceived(dcsctp::DcSctpMessage) override {}
  void OnClosed() override {}
  void OnAborted(dcsctp::ErrorKind, absl::string_view) override {}
//# end
  void OnConnectionRestarted() override {}
  void OnStreamsResetFailed(std::span<const dcsctp::StreamID>, absl::string_view) override {}
  void OnStreamsResetPerformed(std::span<const dcsctp::StreamID>) override {}
  void OnIncomingStreamsReset(std::span<const dcsctp::StreamID>) override {}

  int control_socket_ = -1;  // TCP, connection to the diagtool
  int udp_socket_ = -1;      // carries the SCTP packets
  RunningTimers timers_;
//# if sync
  std::string received_lines_;  // from the diagtool, not looked at yet
//# end
//# if reports_messages
  std::deque<dcsctp::DcSctpMessage> messages_;  // the application has not looked at them yet
//# end
//# if abandoned
  bool message_abandoned_ = false;
//# end
  bool connected_ = false;
//# if reports_messages
  bool association_ended_ = false;
//# end
  bool diagtool_gone_ = false;
  // The last one, so that it is deleted first. It uses the others until then.
  std::unique_ptr<dcsctp::DcSctpSocketInterface> socket_;
};

#endif
