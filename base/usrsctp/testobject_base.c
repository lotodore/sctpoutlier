/* SPDX-License-Identifier: MIT OR Apache-2.0 */
/*
 * The functions of testobject_base.h.
//# if not own_addresses
 *
 * usrsctp does not open any network sockets here. It hands its packets to
 * send_packet(), and receive_packets() hands the packets of the diagtool to
 * usrsctp.
//# end
 */
#include "testobject_base.h"

#include <arpa/inet.h>
#include <errno.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
//# if flood
#include <poll.h>
//# end
//# if not own_addresses
#include <pthread.h>
//# end
#include <stdlib.h>
#include <string.h>
//# if sync
#include <unistd.h>
//# end

/* Ports. All of them are used on local addresses only, nothing leaves this computer. */
#define CONTROL_PORT 9898    /* TCP, connection to the diagtool */
#define DIAGTOOL_PORT 9899   /* SCTP over UDP, the diagtool */
#define TESTOBJECT_PORT 9900 /* SCTP over UDP, this program */
#define SCTP_PORT 5000       /* in the SCTP header, inside of UDP, for both sides */

/* Buffer sizes in bytes. */
#define MAX_PACKET_SIZE 65536     /* larger than any UDP packet (65507) */
//# if filled_up
#define MAX_MESSAGE_SIZE 2048     /* every message fits into one packet of 1500 bytes */
//# else
#define MAX_MESSAGE_SIZE 1024     /* the tests only send short texts */
//# end
#define MAX_NOTIFICATION_SIZE 1024
#define MAX_LINE_SIZE 100         /* one line from the diagtool */
#define MAX_TEXT_LENGTH 65536     /* longest message a test can send */

FILE *to_diagtool;
//# if sync
static FILE *from_diagtool;
//# end
//# if flood
static int control_socket; /* the same connection as to_diagtool and from_diagtool */
//# end
//# if not own_addresses
static int udp_socket; /* carries the SCTP packets */
//# end

/*
 * Ends the program if something failed that always has to work. The test would
//# if crash
 * be worthless otherwise. The diagtool is told about it, so that it does not
 * mistake the end for a crash.
//# else
 * be worthless otherwise.
//# end
 */
void check(bool ok, const char *what)
{
	if (!ok) {
		fprintf(stderr, "error: %s (last system error: %s)\n", what, strerror(errno));
//# if crash
		if (to_diagtool != NULL)
			fprintf(to_diagtool, "exit, error: %s\n", what);
//# end
		exit(EXIT_FAILURE);
	}
}

/* Returns the address of a port on this computer. */
static struct sockaddr_in localhost(uint16_t port)
{
	struct sockaddr_in addr = { .sin_family = AF_INET, .sin_port = htons(port) };

	addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
	return addr;
}

/*
 * Called by usrsctp to send a packet. An error is ignored: the packet is lost
 * then, and SCTP has to cope with lost packets anyway.
 */
static int send_packet(void *addr, void *packet, size_t length, uint8_t tos, uint8_t set_df)
{
	(void)addr;
	(void)tos;
	(void)set_df;
	send(udp_socket, packet, length, 0);
	return 0;
}

/*
 * Thread that passes the packets of the diagtool to usrsctp. Ends when the
 * socket reports an error, which happens after the diagtool has exited.
 */
static void *receive_packets(void *unused)
{
	static char packet[MAX_PACKET_SIZE];
	ssize_t length;

	while ((length = recv(udp_socket, packet, MAX_PACKET_SIZE, 0)) > 0) {
		check(length < MAX_PACKET_SIZE, "received packet does not fit into the buffer");
		usrsctp_conninput(&udp_socket, packet, (size_t)length, 0);
	}
	return unused;
}

/* Connects to the diagtool, which has to be started first. */
static void connect_to_diagtool(void)
{
	struct sockaddr_in addr = localhost(CONTROL_PORT);
//# if flood
	int on = 1;
//# else
	int on = 1, control_socket;
//# end

	control_socket = socket(AF_INET, SOCK_STREAM, 0);
	check(control_socket >= 0, "socket");
	check(connect(control_socket, (struct sockaddr *)&addr, sizeof addr) == 0, "connect, is the diagtool running?");
	/* Send every line immediately, the diagtool is waiting for it. */
	check(setsockopt(control_socket, IPPROTO_TCP, TCP_NODELAY, &on, sizeof on) == 0, "TCP_NODELAY");
//# if sync
	from_diagtool = fdopen(control_socket, "r");
	to_diagtool = fdopen(dup(control_socket), "w");
	check(from_diagtool != NULL && to_diagtool != NULL, "fdopen");
//# else
	to_diagtool = fdopen(control_socket, "w");
	check(to_diagtool != NULL, "fdopen");
//# end
//# if flood
	/* No buffer for reading, otherwise poll() in diagtool_is_waiting() misses lines. */
	check(setvbuf(from_diagtool, NULL, _IONBF, 0) == 0, "setvbuf");
//# end
	check(setvbuf(to_diagtool, NULL, _IOLBF, 0) == 0, "setvbuf");
}

/* Opens the UDP socket. It only accepts packets of the diagtool. */
static void open_udp_socket(void)
{
	struct sockaddr_in own_addr = localhost(TESTOBJECT_PORT), diagtool_addr = localhost(DIAGTOOL_PORT);

	udp_socket = socket(AF_INET, SOCK_DGRAM, 0);
	check(udp_socket >= 0, "socket");
	check(bind(udp_socket, (struct sockaddr *)&own_addr, sizeof own_addr) == 0, "bind");
	check(connect(udp_socket, (struct sockaddr *)&diagtool_addr, sizeof diagtool_addr) == 0, "connect");
}

/* Starts usrsctp and returns an SCTP socket that uses the UDP socket above. */
//# if callback
static struct socket *open_sctp_socket(receive_callback *callback)
//# else
static struct socket *open_sctp_socket(void)
//# end
{
	struct sockaddr_conn addr = { .sconn_family = AF_CONN, .sconn_port = htons(SCTP_PORT) };
	struct socket *sock;
	pthread_t thread;
	int on = 1;

	usrsctp_init(0, send_packet, NULL);
	/* AF_CONN needs any unique pointer as address. */
	usrsctp_register_address(&udp_socket);
	addr.sconn_addr = &udp_socket;
	check(pthread_create(&thread, NULL, receive_packets, NULL) == 0, "pthread_create");

//# if callback
	sock = usrsctp_socket(AF_CONN, SOCK_STREAM, IPPROTO_SCTP, callback, NULL, 0, NULL);
//# else
	sock = usrsctp_socket(AF_CONN, SOCK_STREAM, IPPROTO_SCTP, NULL, NULL, 0, NULL);
//# end
	check(sock != NULL, "usrsctp_socket");
	check(usrsctp_bind(sock, (struct sockaddr *)&addr, sizeof addr) == 0, "usrsctp_bind");
	/* Provides stream and sequence number of every received message. */
	set_option(sock, IPPROTO_SCTP, SCTP_RECVRCVINFO, &on, sizeof on);
	return sock;
}

//# if callback
/*
 * Prepares everything and returns an SCTP socket. usrsctp calls the callback for
 * every message and event.
 */
struct socket *start(receive_callback *callback)
//# else
/* Prepares everything and returns an SCTP socket. */
struct socket *start(void)
//# end
{
	connect_to_diagtool();
	open_udp_socket();
//# if callback
	return open_sctp_socket(callback);
//# else
	return open_sctp_socket();
//# end
}

/*
 * Prepares everything and returns an SCTP socket. Its addresses have to be added
 * with add_address(). usrsctp only knows them if it opens the UDP sockets itself.
 * They then receive on all network interfaces, but the SCTP socket only accepts
 * packets for the addresses that were added.
//# if callback
 *
 * usrsctp calls the callback for every message and event.
//# end
 */
//# if callback
struct socket *start_without_address(receive_callback *callback)
//# else
struct socket *start_without_address(void)
//# end
{
	struct socket *sock;
	int on = 1;

	connect_to_diagtool();
	usrsctp_init(TESTOBJECT_PORT, NULL, NULL);
	/* An IPv6 socket of usrsctp can use IPv4 addresses, too. */
//# if callback
	sock = usrsctp_socket(AF_INET6, SOCK_STREAM, IPPROTO_SCTP, callback, NULL, 0, NULL);
//# else
	sock = usrsctp_socket(AF_INET6, SOCK_STREAM, IPPROTO_SCTP, NULL, NULL, 0, NULL);
//# end
	check(sock != NULL, "usrsctp_socket");
	/* Provides stream and sequence number of every received message. */
	set_option(sock, IPPROTO_SCTP, SCTP_RECVRCVINFO, &on, sizeof on);
	return sock;
}

/*
//# if paths
 * Lets the SCTP socket use an IPv4 or IPv6 address of this computer. usrsctp tells
 * the diagtool about all of them.
//# else
 * Lets the SCTP socket use an IPv4 or IPv6 address of this computer.
//# end
 */
void add_address(struct socket *sock, const char *ip)
{
	union sctp_sockstore addr = { 0 };

	if (inet_pton(AF_INET, ip, &addr.sin.sin_addr) == 1) {
		addr.sin.sin_family = AF_INET;
		addr.sin.sin_port = htons(SCTP_PORT);
	} else {
		check(inet_pton(AF_INET6, ip, &addr.sin6.sin6_addr) == 1, "inet_pton");
		addr.sin6.sin6_family = AF_INET6;
		addr.sin6.sin6_port = htons(SCTP_PORT);
	}
#ifdef SIN6_LEN /* this system also stores the size of an address in it */
	addr.sa.sa_len = addr.sa.sa_family == AF_INET ? sizeof addr.sin : sizeof addr.sin6;
#endif
	check(usrsctp_bindx(sock, &addr.sa, 1, SCTP_BINDX_ADD_ADDR) == 0, "cannot use an address, see README.md");
}

/* Sets a socket option. A test makes no sense if one of its settings is missing. */
void set_option(struct socket *sock, int level, int option, const void *value, socklen_t size)
{
	check(usrsctp_setsockopt(sock, level, option, value, size) == 0, "usrsctp_setsockopt");
}

/*
 * Waits until the diagtool has established the association. The diagtool starts
 * as soon as it receives the id. This has to be after usrsctp_listen(), because
 * usrsctp rejects an association before. The diagtool compares the id with its
 * own one, so that programs of different tests are not mixed up.
 */
struct socket *accept_association(struct socket *sock, const char *id)
{
	struct socket *assoc;

	check(usrsctp_listen(sock, 1) == 0, "usrsctp_listen");
	fprintf(to_diagtool, "test %s\n", id);
	assoc = usrsctp_accept(sock, NULL, NULL);
	check(assoc != NULL, "usrsctp_accept");
	return assoc;
}

/*
 * Waits for the next message and returns its length. Returns 0 or less when the
 * association has ended.
 */
static ssize_t receive_message(struct socket *assoc, char *text, size_t size, struct sctp_rcvinfo *info)
{
	socklen_t info_size = sizeof *info, addr_size = 0;
	unsigned int info_type;
	int flags = 0;
	ssize_t length;

	length = usrsctp_recvv(assoc, text, size, NULL, &addr_size, info, &info_size, &info_type, &flags);
	if (length > 0)
		check(flags & MSG_EOR, "received message does not fit into the buffer");
	return length;
}

//# if filled_up
/*
 * Returns the length of a text without the dots at its end. They only fill up the
 * message to the size the test needs.
 */
static int length_without_dots(const char *text, ssize_t length)
{
	while (length > 0 && text[length - 1] == '.')
		length--;
	return (int)length;
}

/*
 * Reports every message the application receives until the association ends, with its
 * whole length.
 */
//# else
/* Reports every message the application receives until the association ends. */
//# end
void report_messages(struct socket *assoc)
{
	char text[MAX_MESSAGE_SIZE];
	struct sctp_rcvinfo info;
	ssize_t length;

	while ((length = receive_message(assoc, text, sizeof text, &info)) > 0)
//# if filled_up
		fprintf(to_diagtool, "received \"%.*s\" length=%zd sid=%u ssn=%u\n", length_without_dots(text, length), text, length, info.rcv_sid, info.rcv_ssn);
//# else
		fprintf(to_diagtool, "received \"%.*s\" sid=%u ssn=%u\n", (int)length, text, info.rcv_sid, info.rcv_ssn);
//# end
	fprintf(to_diagtool, "association ended\n");
}

/*
 * Creates the text of a message with the given length in bytes. It starts with the
 * name, so that the diagtool can recognize the message, and dots fill it up. The text
 * is valid until the next call.
 */
const char *filled_up(const char *name, size_t length)
{
	static char text[MAX_TEXT_LENGTH + 1]; /* and the 0 at the end */
	size_t name_length = strlen(name);

	check(name_length <= length && length <= MAX_TEXT_LENGTH, "length of a message");
	memcpy(text, name, name_length);
	memset(text + name_length, '.', length - name_length);
	text[length] = '\0';
	return text;
}

/*
//# if flood
 * Sends a text as one message. Returns false if that was not possible, for
 * example because the send buffer of a non-blocking socket is full.
//# else
 * Sends a text as one message. Returns false if that was not possible.
//# end
 */
bool send_message(struct socket *assoc, uint16_t sid, const char *text)
{
	struct sctp_sndinfo info = { .snd_sid = sid };

	return usrsctp_sendv(assoc, text, strlen(text), NULL, 0, &info, sizeof info, SCTP_SENDV_SNDINFO, 0) > 0;
}

/*
 * Sends a text as one message, which usrsctp retransmits at most max_rtx times.
 * After that, it abandons the message (partial reliability, RFC 7496). Returns
 * false if sending was not possible.
 */
bool send_unreliable_message(struct socket *assoc, uint16_t sid, const char *text, uint32_t max_rtx)
{
	struct sctp_sendv_spa info = { .sendv_flags = SCTP_SEND_SNDINFO_VALID | SCTP_SEND_PRINFO_VALID };

	info.sendv_sndinfo.snd_sid = sid;
	info.sendv_prinfo.pr_policy = SCTP_PR_SCTP_RTX;
	info.sendv_prinfo.pr_value = max_rtx;
	return usrsctp_sendv(assoc, text, strlen(text), NULL, 0, &info, sizeof info, SCTP_SENDV_SPA, 0) > 0;
}

/*
 * Sends a text as one message with a limited lifetime. When this time has passed,
 * usrsctp abandons the message instead of retransmitting it (partial reliability,
 * RFC 7496). Returns false if sending was not possible.
 */
bool send_expiring_message(struct socket *assoc, uint16_t sid, const char *text, uint32_t milliseconds)
{
	struct sctp_sendv_spa info = { .sendv_flags = SCTP_SEND_SNDINFO_VALID | SCTP_SEND_PRINFO_VALID };

	info.sendv_sndinfo.snd_sid = sid;
	info.sendv_prinfo.pr_policy = SCTP_PR_SCTP_TTL;
	info.sendv_prinfo.pr_value = milliseconds;
	return usrsctp_sendv(assoc, text, strlen(text), NULL, 0, &info, sizeof info, SCTP_SENDV_SPA, 0) > 0;
}

/*
 * Waits until everything has been sent and acknowledged. usrsctp reports this
 * with an event. If it is already the case, switching on the event triggers it.
 */
void wait_until_acknowledged(struct socket *assoc)
{
	struct sctp_event event = { .se_type = SCTP_SENDER_DRY_EVENT, .se_on = 1 };
	char notification[MAX_NOTIFICATION_SIZE];
	struct sctp_rcvinfo info;

	set_option(assoc, IPPROTO_SCTP, SCTP_EVENT, &event, sizeof event);
	check(receive_message(assoc, notification, sizeof notification, &info) > 0, "the association has ended");
	event.se_on = 0;
	set_option(assoc, IPPROTO_SCTP, SCTP_EVENT, &event, sizeof event);
}

/*
 * Reports what usrsctp itself knows about the association: how many DATA chunks
 * are unacknowledged, and whether it considers the path to the diagtool usable.
 */
void report_status(struct socket *assoc)
{
	struct sctp_status status = { 0 };
	const struct sctp_paddrinfo *path = &status.sstat_primary;
	socklen_t size = sizeof status;

	check(usrsctp_getsockopt(assoc, IPPROTO_SCTP, SCTP_STATUS, &status, &size) == 0, "SCTP_STATUS");
	fprintf(to_diagtool, "status unacknowledged=%u path=%s rto=%u ms\n", status.sstat_unackdata,
	        path->spinfo_state & SCTP_INACTIVE ? "inactive" : "active", path->spinfo_rto);
}

/*
 * Whether the diagtool has already arrived at the next sync point. Allows a test
 * to do something until then.
 */
bool diagtool_is_waiting(void)
{
	struct pollfd fd = { .fd = control_socket, .events = POLLIN };

	return poll(&fd, 1, 0) > 0;
}

/*
 * Continues when the diagtool has arrived at the same point. This way both
 * programs stay in step without fixed delays.
 */
void sync_with_diagtool(const char *name)
{
	char expected[MAX_LINE_SIZE], line[MAX_LINE_SIZE];
	int length = snprintf(expected, sizeof expected, "sync %s\n", name);

	check(length > 0 && length < MAX_LINE_SIZE, "name of the sync point does not fit into the buffer");
	fputs(expected, to_diagtool);
	check(fgets(line, sizeof line, from_diagtool) != NULL, "the diagtool has ended the test");
	check(strcmp(line, expected) == 0, "the diagtool is at a different sync point");
}
