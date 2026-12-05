#!/usr/bin/env python3
"""Real native verifier negative tests, entirely offline synthetic CMS.

OpenSSL is used only to make disposable test material; never as a trust verifier.
No system identity, private key, provisioning profile or Keychain is read.
"""

import importlib.util
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("acceptance_build", Path(__file__).with_name("build.py"))
b = importlib.util.module_from_spec(spec)
spec.loader.exec_module(b)


def der(tag, value):
    length = len(value)
    encoded = bytes([length]) if length < 128 else (
        bytes([0x80 | ((length.bit_length() + 7) // 8)]) +
        length.to_bytes((length.bit_length() + 7) // 8, "big"))
    return bytes([tag]) + encoded + value


def oid(last):
    return der(0x06, bytes.fromhex("2a864886f70d0107") + bytes([last]))


def unsigned_cms(*, detached=False, payload=b"synthetic unsigned payload"):
    content = der(0x30, oid(1) + (b"" if detached else der(0xa0, der(0x04, payload))))
    signed_data = der(0x02, b"\x01") + der(0x31, b"") + content + der(0x31, b"")
    return der(0x30, oid(2) + der(0xa0, der(0x30, signed_data)))


@unittest.skipUnless(sys.platform == "darwin", "native Security.framework requires macOS")
class NativeVerifierTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.scratch = tempfile.TemporaryDirectory(prefix="synthetic-profile-tests-")
        cls.addClassCleanup(cls.scratch.cleanup)
        cls.directory = Path(cls.scratch.name)
        cls.executable = b.compile_verifier(cls.directory)

    def verify(self, cms):
        result = subprocess.run([str(self.executable)], input=cms, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, timeout=30, check=False)
        self.assertEqual(result.stdout, b"", "rejected content must never be emitted")
        self.assertEqual(result.stderr, b"", "native diagnostics must not expose profile data")
        return result.returncode

    def test_malformed_input_rejected(self):
        for cms in (b"malformed synthetic CMS", b"\x30\x80\x00\x00", unsigned_cms() + b"extra"):
            with self.subTest(cms=cms[:8]):
                self.assertEqual(self.verify(cms), 11)

    def test_unsigned_cms_rejected_by_real_signature_check(self):
        self.assertEqual(self.verify(unsigned_cms()), 13)

    def test_detached_or_encrypted_cms_rejected_before_decoder(self):
        self.assertEqual(self.verify(unsigned_cms(detached=True)), 11)
        self.assertEqual(self.verify(der(0x30, oid(3) + der(0xa0, der(0x30, b"")))), 11)

    def test_empty_or_oversized_input_rejected(self):
        self.assertEqual(self.verify(b""), 10)
        self.assertEqual(self.verify(b"x" * (b.MAX_PROFILE_BYTES + 1)), 10)

    def synthetic_command(self, arguments):
        try:
            result = subprocess.run(["/usr/bin/openssl", *map(str, arguments)], stdout=subprocess.DEVNULL,
                                    stderr=subprocess.DEVNULL, timeout=30, check=False)
        except OSError:
            self.skipTest("system OpenSSL unavailable for synthetic CMS generation")
        self.assertEqual(result.returncode, 0, "synthetic CMS generation failed (diagnostics suppressed)")

    def test_valid_signature_by_unauthorized_authority_rejected_and_tampering_rejected(self):
        directory = self.directory
        key, cert = directory / "synthetic-key.pem", directory / "synthetic-cert.pem"
        data, cms = directory / "synthetic-payload", directory / "synthetic.cms"
        payload = b"offline synthetic content; never a real provisioning profile"
        data.write_bytes(payload)
        self.synthetic_command(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-sha256",
                                "-subj", "/CN=Offline Synthetic Unauthorized Profile Signer",
                                "-days", "1", "-keyout", key, "-out", cert])
        self.synthetic_command(["smime", "-sign", "-binary", "-nodetach", "-in", data,
                                "-signer", cert, "-inkey", key, "-outform", "DER", "-out", cms])
        signed = cms.read_bytes()
        self.assertEqual(self.verify(signed), 14,
                         "valid cryptography must still fail Apple provisioning-authority trust")
        self.assertEqual(signed.count(payload), 1)
        self.assertEqual(self.verify(signed.replace(payload, b"X" + payload[1:], 1)), 13)


if __name__ == "__main__":
    unittest.main()
