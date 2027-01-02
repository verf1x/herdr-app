"""Run with python3 -m unittest discover -s scripts -p test_desktop_network.py."""
import unittest

from desktop_network import check


class StartupTrace(unittest.TestCase):
    local = b'123 connect(5, {sa_family=AF_UNIX, sun_path="/tmp/engine"}, 23) = 0'

    def test_local_calls_and_unaddressed_writes(self):
        self.assertEqual(check([
            self.local,
            b'124 sendto(5, ""..., 89, MSG_NOSIGNAL, NULL, 0) = 89',
            b'125 sendmsg(5, {msg_name={sa_family=AF_UNIX}, ...}, 0) = 1',
        ]), 2)

    def test_missing_trace_or_unrelated_family_does_not_pass(self):
        for lines in ([], [b'125 connect(3, {sa_family=AF_NETLINK}, 12) = 0']):
            with self.assertRaisesRegex(ValueError, "AF_UNIX"):
                check(lines)

    def test_failed_or_unfinished_internet_attempt_in_a_child_fails(self):
        for attempt in (
            b'321 connect(6, {sa_family=AF_INET6, sin6_port=htons(443)}, 28) = -1 ENETUNREACH',
            b'322 sendto(3, ""..., 33, 0, {sa_family=AF_INET, sin_port=htons(53)}, 16) = -1',
            b'323 sendmsg(9, {msg_name={sa_family=AF_INET6, ...}}, 0 <unfinished ...>',
        ):
            with self.subTest(attempt=attempt), self.assertRaisesRegex(ValueError, "AF_INET"):
                check([self.local, attempt])
