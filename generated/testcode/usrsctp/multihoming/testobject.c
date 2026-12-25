/* SPDX-License-Identifier: MIT OR Apache-2.0 */
/*
 * Smoke test of an association with two paths.
 *
 * This program, the testobject, is a small application on top of usrsctp. It
 * reports to the diagtool what the application sees. Start the diagtool first,
 * then this program. The test is explained in diagtool.rs.
 *
 * Generated from a test specification. Its lines are quoted with "SPEC:", the
 * text below explains them.
 */
#include "testobject_base.h"

/* Name of the test and start of the SHA-256 of its specification. */
#define TEST_ID "multihoming 86d5ce31"

#define RTO 20 /* retransmission timeout in milliseconds */

/* The test from the point of view of the application. */
int main(void)
{
	struct sctp_rtoinfo rto = { .srto_initial = RTO, .srto_min = RTO, .srto_max = RTO };
	struct socket *sock, *assoc;

	/*
	 * SPEC: setup   testobj   role=server
	 * SPEC: setup   testobj   sctp.addrs=2
	 * SPEC: setup   testobj   sctp.rto=20ms
	 */
	sock = start_without_address();
	add_address(sock, "127.0.0.1");
	add_address(sock, "127.0.0.2");
	set_option(sock, IPPROTO_SCTP, SCTP_RTOINFO, &rto, sizeof rto);

	/* Wait until the diagtool has established the association. */
	assoc = accept_association(sock, TEST_ID);

	/*
	 * SPEC: send    testobj   sctp.message sid=0 as direct
	 *
	 * As long as the first path works, usrsctp uses it.
	 */
	check(send_message(assoc, 0, "direct"), "usrsctp_sendv");

	/*
	 * SPEC: sync    path_failed
	 * SPEC: send    testobj   sctp.message sid=0 as moved
	 *
	 * The first path fails. usrsctp still tries it first, but the
	 * retransmission has to arrive on the second path.
	 */
	sync_with_diagtool("path_failed");
	check(send_message(assoc, 0, "moved"), "usrsctp_sendv");

	/*
	 * SPEC: sync    path_works
	 * SPEC: send    testobj   sctp.message sid=0 as back
	 *
	 * The first path works again, and usrsctp returns to it.
	 */
	sync_with_diagtool("path_works");
	check(send_message(assoc, 0, "back"), "usrsctp_sendv");

	/*
	 * SPEC: wait    testobj   sctp.message of=second
	 *
	 * The application has received the messages of both paths.
	 *
	 * Report every message until the association ends.
	 */
	report_messages(assoc);
	return 0;
}
