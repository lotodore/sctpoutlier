/* SPDX-License-Identifier: MIT OR Apache-2.0 */
/*
 * An SCTP server based on usrsctp. It only talks to this computer and reports to
 * the diagtool what the application sees.
 *
 * The tests share this code, but every one only contains the parts it needs. The
 * functions are explained in testobject_base.c.
 */
#ifndef TESTOBJECT_BASE_H
#define TESTOBJECT_BASE_H

#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <sys/socket.h>
#include <usrsctp.h>

//# if idata
/*
 * Message interleaving (RFC 8260): fragments of messages of other streams may be
 * between the fragments of a message. usrsctp supports this, but usrsctp.h does not
 * contain the two values. They are from netinet/sctp.h and netinet/sctp_uio.h there.
 */
#ifndef SCTP_INTERLEAVING_SUPPORTED
#define SCTP_INTERLEAVING_SUPPORTED 0x00001206
#endif
#define FRAGMENTS_OF_ANY_STREAM 2 /* for SCTP_FRAGMENT_INTERLEAVE */

//# end
/* Connection to the diagtool. Everything written to it appears in its log. */
extern FILE *to_diagtool;

void check(bool ok, const char *what);

//# if callback
/* The type usrsctp expects for a function that receives messages and events. */
typedef int receive_callback(struct socket *assoc, union sctp_sockstore addr, void *data, size_t length,
                             struct sctp_rcvinfo info, int flags, void *context);

//# end
/* Start and association */
//# if callback
struct socket *start(receive_callback *callback);
//# else
struct socket *start(void);
//# end
//# if callback
struct socket *start_without_address(receive_callback *callback);
//# else
struct socket *start_without_address(void);
//# end
void add_address(struct socket *sock, const char *ip);
void set_option(struct socket *sock, int level, int option, const void *value, socklen_t size);
struct socket *accept_association(struct socket *sock, const char *id);

/* What the application does */
void report_messages(struct socket *assoc);
const char *filled_up(const char *name, size_t length);
bool send_message(struct socket *assoc, uint16_t sid, const char *text);
bool send_unreliable_message(struct socket *assoc, uint16_t sid, const char *text, uint32_t max_rtx);
bool send_expiring_message(struct socket *assoc, uint16_t sid, const char *text, uint32_t milliseconds);
void wait_until_acknowledged(struct socket *assoc);
void report_status(struct socket *assoc);

/* Staying in step with the diagtool */
bool diagtool_is_waiting(void);
void sync_with_diagtool(const char *name);

#endif
