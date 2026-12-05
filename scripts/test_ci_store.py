# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) lapoule.dev
"""Tests of scripts/ci-store.py: python3 -m unittest discover -s scripts -p 'test_*.py'

The signing vectors are the examples published in the S3 API reference
("Signature Calculations for the Authorization Header: Transferring Payload in
a Single Chunk" and "Authenticating Requests: Using Query Parameters"), with
its documented example key pair: public documentation values, not secrets.
"""

import contextlib
import hashlib
import importlib.util
import io
import os
import tempfile
import unittest
from unittest import mock

_SPEC = importlib.util.spec_from_file_location(
    "ci_store", os.path.join(os.path.dirname(os.path.abspath(__file__)), "ci-store.py"))
ci_store = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(ci_store)

EXAMPLE_KEY_ID = "AKIAIOSFODNN7EXAMPLE"
EXAMPLE_SECRET = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"
EXAMPLE_DATE = "20130524T000000Z"
EXAMPLE_HOST = "examplebucket.s3.amazonaws.com"
EMPTY_SHA256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"


def example_signature(method, uri, query, headers, payload_hash):
    request = ci_store.canonical_request(method, uri, query, headers, payload_hash)
    return ci_store.signature(EXAMPLE_SECRET, EXAMPLE_DATE, "us-east-1", request)


class PublishedExamples(unittest.TestCase):
    def test_get_object(self):
        headers = {"Host": EXAMPLE_HOST, "Range": "bytes=0-9",
                   "x-amz-content-sha256": EMPTY_SHA256, "x-amz-date": EXAMPLE_DATE}
        request = ci_store.canonical_request("GET", "/test.txt", "", headers, EMPTY_SHA256)
        self.assertEqual(
            ci_store.string_to_sign(EXAMPLE_DATE, "20130524/us-east-1/s3/aws4_request", request),
            "AWS4-HMAC-SHA256\n20130524T000000Z\n20130524/us-east-1/s3/aws4_request\n"
            "7344ae5b7ee6c3e7e6b0fe0640412a37625d1fbfff95c48bbb2dc43964946972")
        self.assertEqual(
            ci_store.authorization(EXAMPLE_KEY_ID, EXAMPLE_SECRET, "us-east-1", EXAMPLE_DATE,
                                   "GET", "/test.txt", "", headers, EMPTY_SHA256),
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, "
            "SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, "
            "Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41")

    def test_put_object(self):
        payload = hashlib.sha256(b"Welcome to Amazon S3.").hexdigest()
        uri = "/" + ci_store.uri_encode("test$file.text", True)
        self.assertEqual(uri, "/test%24file.text")
        headers = {"Date": "Fri, 24 May 2013 00:00:00 GMT", "Host": EXAMPLE_HOST,
                   "x-amz-content-sha256": payload, "x-amz-date": EXAMPLE_DATE,
                   "x-amz-storage-class": "REDUCED_REDUNDANCY"}
        self.assertEqual(example_signature("PUT", uri, "", headers, payload),
                         "98ad721746da40c64f1a55b78f14c238d841ea1380cd77a1b5971af0ece108bd")

    def test_get_bucket_lifecycle(self):
        headers = {"Host": EXAMPLE_HOST, "x-amz-content-sha256": EMPTY_SHA256,
                   "x-amz-date": EXAMPLE_DATE}
        query = ci_store.canonical_query([("lifecycle", "")])
        self.assertEqual(query, "lifecycle=")
        self.assertEqual(example_signature("GET", "/", query, headers, EMPTY_SHA256),
                         "fea454ca298b7da1c68078a5d1bdbfbbe0d65c699e0f91ac7a200a0136783543")

    def test_list_objects(self):
        headers = {"Host": EXAMPLE_HOST, "x-amz-content-sha256": EMPTY_SHA256,
                   "x-amz-date": EXAMPLE_DATE}
        query = ci_store.canonical_query([("prefix", "J"), ("max-keys", "2")])
        self.assertEqual(query, "max-keys=2&prefix=J")
        self.assertEqual(example_signature("GET", "/", query, headers, EMPTY_SHA256),
                         "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7")

    def test_presigned_get_signs_an_unsigned_payload(self):
        # The query-parameter example: the one published signature over
        # UNSIGNED-PAYLOAD.
        query = ci_store.canonical_query([
            ("X-Amz-Algorithm", "AWS4-HMAC-SHA256"),
            ("X-Amz-Credential", "AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request"),
            ("X-Amz-Date", EXAMPLE_DATE),
            ("X-Amz-Expires", "86400"),
            ("X-Amz-SignedHeaders", "host"),
        ])
        self.assertIn("X-Amz-Credential=AKIAIOSFODNN7EXAMPLE%2F20130524%2Fus-east-1%2Fs3%2F"
                      "aws4_request", query)
        self.assertEqual(
            example_signature("GET", "/test.txt", query, {"Host": EXAMPLE_HOST}, "UNSIGNED-PAYLOAD"),
            "aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404")


class CanonicalRequest(unittest.TestCase):
    def test_unsigned_payload_put(self):
        headers = {"Host": "b.s3.eu-west-3.amazonaws.com",
                   "x-amz-content-sha256": "UNSIGNED-PAYLOAD",
                   "x-amz-date": "20261205T101500Z"}
        self.assertEqual(
            ci_store.canonical_request("PUT", "/test-archive/o/r/42/test-archive.tar.zst", "",
                                       headers, "UNSIGNED-PAYLOAD"),
            "PUT\n/test-archive/o/r/42/test-archive.tar.zst\n\n"
            "host:b.s3.eu-west-3.amazonaws.com\n"
            "x-amz-content-sha256:UNSIGNED-PAYLOAD\n"
            "x-amz-date:20261205T101500Z\n\n"
            "host;x-amz-content-sha256;x-amz-date\n"
            "UNSIGNED-PAYLOAD")

    def test_header_values_are_trimmed_and_names_lowered(self):
        block, signed = ci_store.canonical_headers({"X-Amz-Meta-A": "  a   b ", "Host": "h"})
        self.assertEqual(block, "host:h\nx-amz-meta-a:a b\n")
        self.assertEqual(signed, "host;x-amz-meta-a")

    def test_request_headers_sign_unsigned_payload(self):
        store = ci_store.Store("b", "eu-west-3", None, "K", "S", "pre")
        with mock.patch.object(ci_store, "_amz_date", return_value="20261205T101500Z"):
            headers = ci_store.signed_headers(store, "PUT", "/pre/k", {"Content-Length": "3"})
        self.assertEqual(headers["x-amz-content-sha256"], "UNSIGNED-PAYLOAD")
        self.assertEqual(headers["Host"], "b.s3.eu-west-3.amazonaws.com")
        self.assertEqual(headers["Content-Length"], "3")
        request = ci_store.canonical_request(
            "PUT", "/pre/k", "",
            {"host": "b.s3.eu-west-3.amazonaws.com", "x-amz-content-sha256": "UNSIGNED-PAYLOAD",
             "x-amz-date": "20261205T101500Z"}, "UNSIGNED-PAYLOAD")
        expected = ci_store.signature("S", "20261205T101500Z", "eu-west-3", request)
        self.assertTrue(headers["Authorization"].endswith("Signature=" + expected))
        self.assertIn("Credential=K/20261205/eu-west-3/s3/aws4_request", headers["Authorization"])


class Addressing(unittest.TestCase):
    def test_regional_aws_host_without_endpoint(self):
        store = ci_store.Store("my-bucket", "eu-west-3", None, "K", "S", "test-archive")
        self.assertEqual(store.host, "my-bucket.s3.eu-west-3.amazonaws.com")
        self.assertEqual(store.path("o/r/7/a.tar.zst"), "/test-archive/o/r/7/a.tar.zst")

    def test_dotted_bucket_is_path_style_on_the_regional_host(self):
        store = ci_store.Store("my.bucket", "eu-west-3", None, "K", "S", "pre")
        self.assertEqual(store.host, "s3.eu-west-3.amazonaws.com")
        self.assertEqual(store.path("k"), "/my.bucket/pre/k")

    def test_endpoint_is_path_style(self):
        store = ci_store.Store("bkt", None, "https://store.example:9000/base/", "K", "S", "pre")
        self.assertEqual(store.host, "store.example:9000")
        self.assertEqual(store.region, "us-east-1")
        self.assertEqual(store.path("k"), "/base/bkt/pre/k")

    def test_endpoint_without_scheme_is_https(self):
        store = ci_store.Store("bkt", "auto", "store.example", "K", "S", "pre")
        self.assertEqual((store.host, store.region), ("store.example", "auto"))
        self.assertEqual(store.path("k"), "/bkt/pre/k")

    def test_plain_http_is_refused(self):
        with self.assertRaises(ci_store.StoreError):
            ci_store.Store("bkt", "r", "http://store.example", "K", "S", "pre")

    def test_no_region_and_no_endpoint_is_refused(self):
        with self.assertRaises(ci_store.StoreError):
            ci_store.Store("bkt", None, None, "K", "S", "pre")


class KeyEncoding(unittest.TestCase):
    def setUp(self):
        self.store = ci_store.Store("b", "r", None, "K", "S", "/test-archive/")

    def test_reserved_characters_are_encoded_and_slashes_kept(self):
        self.assertEqual(self.store.path("a b/c+d/e~f_g-h.i/$=&"),
                         "/test-archive/a%20b/c%2Bd/e~f_g-h.i/%24%3D%26")

    def test_utf8_is_percent_encoded_in_upper_case(self):
        self.assertEqual(self.store.path("café"), "/test-archive/caf%C3%A9")

    def test_empty_absolute_and_dot_segments_are_refused(self):
        for key in ("", "/abs", "a//b", "a/./b", "a/../b", "a/"):
            with self.subTest(key=key), self.assertRaises(ci_store.StoreError):
                self.store.path(key)


# The compile cache's store, as linux-host exports it.
CACHE_ENV = {
    "SCCACHE_BUCKET": "cache-bucket",
    "SCCACHE_REGION": "eu-west-3",
    "SCCACHE_ENDPOINT": "https://cache.example",
    "AWS_ACCESS_KEY_ID": "CACHEKEYID",
    "AWS_SECRET_ACCESS_KEY": "cache/secret+value",
}


class StoreFromEnvironment(unittest.TestCase):
    def test_a_bucket_given_alone_takes_credentials_and_region_of_the_compile_cache(self):
        store = ci_store.store_from_env(dict(CACHE_ENV, TUILE_CI_STORE_BUCKET="archive-bucket"))
        self.assertEqual((store.bucket, store.region, store.endpoint, store.key_id, store.secret,
                          store.prefix),
                         ("archive-bucket", "eu-west-3", None, "CACHEKEYID",
                          "cache/secret+value", "test-archive"))
        # Never the cache's endpoint: the bucket's regional AWS host.
        self.assertEqual(store.host, "archive-bucket.s3.eu-west-3.amazonaws.com")
        self.assertEqual(store.path("o/r/7/test-archive.tar.zst"),
                         "/test-archive/o/r/7/test-archive.tar.zst")

    def test_the_bucket_never_falls_back_to_the_compile_cache(self):
        with self.assertRaises(ci_store.StoreError) as raised:
            ci_store.store_from_env(dict(CACHE_ENV))
        self.assertEqual(str(raised.exception),
                         "the runner's object store is not configured; the job must be given "
                         "TUILE_CI_STORE_BUCKET")

    def test_an_empty_variable_counts_as_absent(self):
        with self.assertRaises(ci_store.StoreError) as raised:
            ci_store.store_from_env(dict(CACHE_ENV, TUILE_CI_STORE_BUCKET=""))
        self.assertIn("TUILE_CI_STORE_BUCKET", str(raised.exception))
        store = ci_store.store_from_env(dict(
            CACHE_ENV, TUILE_CI_STORE_BUCKET="a", TUILE_CI_STORE_REGION="",
            TUILE_CI_STORE_KEY_ID="", TUILE_CI_STORE_SECRET="", TUILE_CI_STORE_ENDPOINT="",
            TUILE_CI_STORE_PREFIX=""))
        self.assertEqual((store.region, store.endpoint, store.key_id, store.secret, store.prefix),
                         ("eu-west-3", None, "CACHEKEYID", "cache/secret+value", "test-archive"))

    def test_everything_given_wins_over_the_compile_cache(self):
        store = ci_store.store_from_env(dict(
            CACHE_ENV,
            TUILE_CI_STORE_BUCKET="a", TUILE_CI_STORE_REGION="auto",
            TUILE_CI_STORE_ENDPOINT="https://archive.example", TUILE_CI_STORE_KEY_ID="AK",
            TUILE_CI_STORE_SECRET="AS", TUILE_CI_STORE_PREFIX="other"))
        self.assertEqual((store.bucket, store.region, store.endpoint, store.key_id, store.secret,
                          store.prefix, store.host),
                         ("a", "auto", "https://archive.example", "AK", "AS", "other",
                          "archive.example"))

    def test_nothing_at_all_names_every_variable_in_one_line(self):
        with self.assertRaises(ci_store.StoreError) as raised:
            ci_store.store_from_env({})
        text = str(raised.exception)
        self.assertNotIn("\n", text)
        for name in ("TUILE_CI_STORE_BUCKET", "TUILE_CI_STORE_KEY_ID", "AWS_ACCESS_KEY_ID",
                     "TUILE_CI_STORE_SECRET", "AWS_SECRET_ACCESS_KEY", "TUILE_CI_STORE_REGION",
                     "SCCACHE_REGION"):
            self.assertIn(name, text)
        self.assertNotIn("SCCACHE_BUCKET", text)

    def test_the_repr_shows_no_credential(self):
        store = ci_store.store_from_env(dict(CACHE_ENV, TUILE_CI_STORE_BUCKET="a"))
        self.assertNotIn("CACHEKEYID", repr(store))
        self.assertNotIn("cache/secret+value", repr(store))


# --- A fake store connection, to see what goes out and what is printed ---

class FakeResponse:
    def __init__(self, status, body=b"", headers=None):
        self.status = status
        self._body = io.BytesIO(body)
        self._headers = headers or {}

    def read(self, n=-1):
        return self._body.read(n)

    def getheader(self, name):
        return self._headers.get(name)


class FakeConnection:
    """Answers each request with the next of `responses` (an exception is
    raised instead) and records what was sent."""
    responses = []
    sent = []

    def __init__(self, *args, **kwargs):
        pass

    def request(self, method, path, body=None, headers=None):
        streamed = body.read() if hasattr(body, "read") else body
        FakeConnection.sent.append((method, path, dict(headers or {}), body, streamed))
        self._next = FakeConnection.responses.pop(0)
        if isinstance(self._next, BaseException):
            raise self._next

    def getresponse(self):
        return self._next

    def close(self):
        pass


SECRET_ENV = dict(CACHE_ENV, TUILE_CI_STORE_BUCKET="archive-bucket",
                  AWS_ACCESS_KEY_ID="LEAKYKEYID", AWS_SECRET_ACCESS_KEY="leaky/secret")
# What a store may echo in an error body: the key id and the string it signed.
LEAKY_BODY = (b"<?xml version='1.0'?><Error><Code>SignatureDoesNotMatch</Code>"
              b"<Message>The request signature we calculated does not match LEAKYKEYID</Message>"
              b"<AWSAccessKeyId>LEAKYKEYID</AWSAccessKeyId>"
              b"<StringToSign>AWS4-HMAC-SHA256 leaky/secret</StringToSign></Error>")


class AgainstAFakeStore(unittest.TestCase):
    def setUp(self):
        FakeConnection.responses = []
        FakeConnection.sent = []
        patches = [mock.patch.object(ci_store, "_connect", lambda store: FakeConnection()),
                   mock.patch.object(ci_store.time, "sleep", lambda s: None)]
        for p in patches:
            p.start()
            self.addCleanup(p.stop)
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)

    def run_main(self, *argv, env=SECRET_ENV):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = ci_store.main(list(argv), env)
        return code, out.getvalue() + err.getvalue()

    def assert_no_credential(self, text):
        for leak in ("LEAKYKEYID", "leaky/secret", "Signature=", "AWS4-HMAC-SHA256",
                     "Authorization", "Credential="):
            self.assertNotIn(leak, text)

    def file(self, content):
        path = os.path.join(self.dir.name, "archive")
        with open(path, "wb") as f:
            f.write(content)
        return path

    def test_put_streams_the_file_with_its_length(self):
        FakeConnection.responses = [FakeResponse(200)]
        code, text = self.run_main("put", self.file(b"abc"), "o/r/42/test-archive.tar.zst")
        self.assertEqual(code, 0, text)
        method, path, headers, body, streamed = FakeConnection.sent[0]
        self.assertEqual((method, path), ("PUT", "/test-archive/o/r/42/test-archive.tar.zst"))
        self.assertEqual(headers["Content-Length"], "3")
        self.assertEqual(headers["x-amz-content-sha256"], "UNSIGNED-PAYLOAD")
        self.assertTrue(hasattr(body, "read"), "the body is the open file, not its bytes")
        self.assertEqual(streamed, b"abc")
        self.assertIn("3 bytes in", text)
        self.assert_no_credential(text)

    def test_a_refused_put_prints_status_code_and_message_only(self):
        FakeConnection.responses = [FakeResponse(403, LEAKY_BODY)]
        code, text = self.run_main("put", self.file(b"abc"), "k")
        self.assertEqual(code, 1)
        self.assertIn("HTTP 403 SignatureDoesNotMatch", text)
        self.assert_no_credential(text)

    def test_5xx_and_connection_errors_are_retried_then_fail(self):
        FakeConnection.responses = [FakeResponse(503, LEAKY_BODY),
                                    ConnectionResetError(104, "reset by peer leaky/secret")]
        FakeConnection.responses += [ConnectionResetError(104, "reset")] * 3
        code, text = self.run_main("put", self.file(b"abc"), "k")
        self.assertEqual(code, 1)
        self.assertEqual(len(FakeConnection.sent), ci_store.ATTEMPTS)
        self.assertIn("after 5 attempts", text)
        self.assert_no_credential(text)

    def test_a_retried_put_sends_the_whole_file_again(self):
        FakeConnection.responses = [FakeResponse(500), FakeResponse(200)]
        code, text = self.run_main("put", self.file(b"abc"), "k")
        self.assertEqual(code, 0, text)
        self.assertEqual([s[4] for s in FakeConnection.sent], [b"abc", b"abc"])

    def test_an_unexpected_exception_prints_its_type_only(self):
        FakeConnection.responses = [ValueError("Invalid header AWS4-HMAC-SHA256 Signature=00 "
                                               "leaky/secret LEAKYKEYID")]
        code, text = self.run_main("put", self.file(b"abc"), "k")
        self.assertEqual(code, 1)
        self.assertIn("ValueError", text)
        self.assert_no_credential(text)

    def test_get_writes_the_file_whole(self):
        FakeConnection.responses = [FakeResponse(200, b"hello", {"Content-Length": "5"})]
        target = os.path.join(self.dir.name, "out")
        code, text = self.run_main("get", "o/r/1/a", target)
        self.assertEqual(code, 0, text)
        with open(target, "rb") as f:
            self.assertEqual(f.read(), b"hello")
        self.assertEqual(FakeConnection.sent[0][:2], ("GET", "/test-archive/o/r/1/a"))
        self.assertEqual(os.listdir(self.dir.name), ["out"])

    def test_a_short_get_leaves_no_file(self):
        FakeConnection.responses = [FakeResponse(200, b"hel", {"Content-Length": "5"})] * 5
        target = os.path.join(self.dir.name, "out")
        code, text = self.run_main("get", "k", target)
        self.assertEqual(code, 1)
        self.assertIn("3 bytes received, Content-Length 5", text)
        self.assertEqual(os.listdir(self.dir.name), [])

    def test_a_missing_object_fails_at_once(self):
        FakeConnection.responses = [FakeResponse(404, b"<Error><Code>NoSuchKey</Code>"
                                                      b"<Message>gone</Message></Error>")]
        code, text = self.run_main("get", "k", os.path.join(self.dir.name, "out"))
        self.assertEqual(code, 1)
        self.assertEqual(len(FakeConnection.sent), 1)
        self.assertIn("HTTP 404 NoSuchKey: gone", text)

    def test_check_writes_and_reads_back(self):
        stored = []

        class Echo(FakeConnection):
            def request(self, method, path, body=None, headers=None):
                if method == "PUT":
                    stored.append(body.read())
                    self._next = FakeResponse(200)
                else:
                    self._next = FakeResponse(200, stored[0],
                                              {"Content-Length": str(len(stored[0]))})

        with mock.patch.object(ci_store, "_connect", lambda store: Echo()):
            code, text = self.run_main("check", "o/r/1/check")
        self.assertEqual(code, 0, text)
        self.assertIn("answers", text)

    def test_no_store_is_one_line_and_exit_1(self):
        code, text = self.run_main("check", "k", env={})
        self.assertEqual(code, 1)
        self.assertEqual(text.count("\n"), 1)
        self.assertIn("TUILE_CI_STORE_BUCKET", text)


if __name__ == "__main__":
    unittest.main()
