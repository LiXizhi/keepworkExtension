"""Fake ADB and local relay. No device, production configuration or network."""
from unittest import TestCase
from unittest.mock import MagicMock, patch

import voice_usb as usb


DEVICE = ["adb", "-s", "fixture"]
PATH = "usb:fixture"
PACKAGE = f"package:{usb.PACKAGE} versionCode:101"
MAPPING = f"usb {usb.SOCKET} {usb.SOCKET}"


class Transfer(TestCase):
    def test_usb_only(self):
        for path in (None, "", "tcp:fixture"):
            with patch.object(usb, "invoke", return_value=path) as call:
                self.assertIn("USB", usb.forward(DEVICE))
                call.assert_called_once_with(DEVICE + ["get-devpath"])

    def test_variant_and_version(self):
        for listing in (None, PACKAGE.replace(".v5qa", ""), PACKAGE.replace("101", "100")):
            with patch.object(usb, "invoke", side_effect=[PATH, listing]):
                self.assertIn("未找到", usb.forward(DEVICE))

    def test_preserves_existing_rules(self):
        for row, result in ((MAPPING, "已连接"), (f"usb {usb.SOCKET} tcp:1234", "未改动")):
            with patch.object(usb, "invoke", side_effect=[PATH, PACKAGE, row]) as call:
                self.assertIn(result, usb.forward(DEVICE))
                call.assert_called_with(DEVICE + ["reverse", "--list"])

    def test_connect_and_verify(self):
        for state, result in ((MAPPING, "已恢复"), ("", "等待 USB 转发")):
            with patch.object(usb, "invoke", side_effect=[PATH, PACKAGE, "", "", state]) as call:
                self.assertEqual(usb.forward(DEVICE), result)
                self.assertEqual(call.call_args_list[3].args[0],
                                 DEVICE + ["reverse", "--no-rebind", usb.SOCKET, usb.SOCKET])

    def test_reuse_without_start_or_stop(self):
        with patch.object(usb, "local_voice", return_value=True), patch("subprocess.Popen") as popen:
            with usb.relay(True):
                pass
            popen.assert_not_called()

    def test_stop_own_child_on_exception(self):
        process = MagicMock()
        process.poll.return_value = None
        with patch.object(usb, "local_voice", side_effect=[False, True]), patch("time.sleep"), \
                patch("subprocess.Popen", return_value=process) as popen:
            with self.assertRaises(KeyboardInterrupt):
                with usb.relay(True):
                    raise KeyboardInterrupt
            popen.assert_called_once_with([usb.HERE / "relayctl", "serve", "--loopback-only", "--trial"])
            process.terminate.assert_called_once()
            process.wait.assert_called_once()

    def test_certificate_must_match_app(self):
        with patch.object(usb, "PHONE_CERT") as cert, patch("ssl.SSLContext") as tls, \
                patch("socket.create_connection"), patch("ssl.PEM_cert_to_DER_cert", return_value=b"pin"):
            peer = tls.return_value.wrap_socket.return_value.__enter__.return_value
            for value, matched in ((b"pin", True), (b"other", False)):
                peer.getpeercert.return_value = value
                self.assertEqual(usb.local_voice(), matched)
                tls.return_value.load_verify_locations.assert_called_with(cafile=str(cert))
