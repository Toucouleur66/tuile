#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) lapoule.dev
"""Put and get the CI's files in the runner's object store (S3 API).

    ci-store.py check <key>        write a tiny object at <key>, read it back
    ci-store.py put <file> <key>   upload <file> to <key>
    ci-store.py get <key> <file>   download <key> to <file>

<key> is relative to the store's prefix: `put f a/b` writes `<prefix>/a/b`.

The store, setting by setting: each one is read from the first variable of
its line that is set and not empty (an empty variable counts as absent: a
workflow's `env` set from an unset repository variable is an empty string):

    bucket     TUILE_CI_STORE_BUCKET    (required: no fallback)
    region     TUILE_CI_STORE_REGION    SCCACHE_REGION
    endpoint   TUILE_CI_STORE_ENDPOINT  (none: the regional AWS host)
    key id     TUILE_CI_STORE_KEY_ID    AWS_ACCESS_KEY_ID
    secret     TUILE_CI_STORE_SECRET    AWS_SECRET_ACCESS_KEY
    prefix     TUILE_CI_STORE_PREFIX    `test-archive`

The bucket is the archives' own, never the compile cache's. The credentials
and the region may be the compile cache's (SCCACHE_REGION, AWS_*, as
`.github/actions/linux-host` exports them); the endpoint never is, since
another bucket may live elsewhere. Without an endpoint the bucket's regional
AWS host is used (virtual-hosted style; path style when the bucket name has
a dot, which TLS cannot match); with one, path-style addressing on it. HTTPS
only.

Requests are signed with AWS Signature Version 4 (service `s3`) over an
`UNSIGNED-PAYLOAD`: the file is streamed with its Content-Length, never read
whole. Nothing here prints a credential, a signature or a request header,
even on an error: a failure prints the HTTP status and the store's error code
and message, and any text that would contain a credential is redacted.

Python standard library only.
"""

import hashlib
import hmac
import http.client
import os
import re
import socket
import ssl
import sys
import tempfile
import time
import urllib.parse

ALGORITHM = "AWS4-HMAC-SHA256"
SERVICE = "s3"
UNSIGNED_PAYLOAD = "UNSIGNED-PAYLOAD"
DEFAULT_PREFIX = "test-archive"
# The region signed for when an endpoint is given without one: what
# S3-compatible stores accept by default.
DEFAULT_ENDPOINT_REGION = "us-east-1"
# A single PUT is refused above 5 GiB; past that the upload must be multipart.
MAX_SINGLE_PUT = 5 * 1024**3
ATTEMPTS = 5
TIMEOUT_SECONDS = 120
CHUNK = 1024 * 1024
# The most of an error body that is read, to find its code and message.
MAX_ERROR_BODY = 64 * 1024

# (setting, its own variable, the compile cache's variable or None)
SETTINGS = (
    ("bucket", "TUILE_CI_STORE_BUCKET", None),
    ("region", "TUILE_CI_STORE_REGION", "SCCACHE_REGION"),
    ("endpoint", "TUILE_CI_STORE_ENDPOINT", None),
    ("key_id", "TUILE_CI_STORE_KEY_ID", "AWS_ACCESS_KEY_ID"),
    ("secret", "TUILE_CI_STORE_SECRET", "AWS_SECRET_ACCESS_KEY"),
    ("prefix", "TUILE_CI_STORE_PREFIX", None),
)


class StoreError(Exception):
    """A failure whose text is safe to print."""


# --- Signature Version 4 ---------------------------------------------------


def uri_encode(text, keep_slash):
    """S3's URI encoding: every byte but A-Z a-z 0-9 - . _ ~ is %XX (upper
    case), and `/` too unless it separates the segments of a path."""
    return urllib.parse.quote(text, safe="/" if keep_slash else "", encoding="utf-8")


def canonical_query(params):
    """The canonical query string of (name, value) pairs."""
    encoded = sorted((uri_encode(k, False), uri_encode(v, False)) for k, v in params)
    return "&".join(f"{k}={v}" for k, v in encoded)


def canonical_headers(headers):
    """(canonical header block, signed header list) of a {name: value}."""
    lowered = {}
    for name, value in headers.items():
        lowered[name.strip().lower()] = " ".join(str(value).split())
    names = sorted(lowered)
    block = "".join(f"{n}:{lowered[n]}\n" for n in names)
    return block, ";".join(names)


def canonical_request(method, canonical_uri, query, headers, payload_hash):
    """The canonical request; `canonical_uri` is already encoded, `query` is
    the canonical query string."""
    block, signed = canonical_headers(headers)
    return "\n".join([method, canonical_uri, query, block, signed, payload_hash])


def credential_scope(amz_date, region, service=SERVICE):
    return f"{amz_date[:8]}/{region}/{service}/aws4_request"


def string_to_sign(amz_date, scope, request):
    digest = hashlib.sha256(request.encode("utf-8")).hexdigest()
    return "\n".join([ALGORITHM, amz_date, scope, digest])


def _hmac(key, text):
    return hmac.new(key, text.encode("utf-8"), hashlib.sha256).digest()


def signing_key(secret, date, region, service=SERVICE):
    key = _hmac(("AWS4" + secret).encode("utf-8"), date)
    key = _hmac(key, region)
    key = _hmac(key, service)
    return _hmac(key, "aws4_request")


def signature(secret, amz_date, region, request, service=SERVICE):
    """The hex signature of a canonical request."""
    scope = credential_scope(amz_date, region, service)
    key = signing_key(secret, amz_date[:8], region, service)
    to_sign = string_to_sign(amz_date, scope, request)
    return hmac.new(key, to_sign.encode("utf-8"), hashlib.sha256).hexdigest()


def authorization(key_id, secret, region, amz_date, method, canonical_uri, query, headers,
                  payload_hash, service=SERVICE):
    """The Authorization header's value."""
    request = canonical_request(method, canonical_uri, query, headers, payload_hash)
    _, signed = canonical_headers(headers)
    scope = credential_scope(amz_date, region, service)
    sig = signature(secret, amz_date, region, request, service)
    return f"{ALGORITHM} Credential={key_id}/{scope}, SignedHeaders={signed}, Signature={sig}"


# --- The store -------------------------------------------------------------


class Store:
    """Where the objects go. Its repr never shows a credential."""

    def __init__(self, bucket, region, endpoint, key_id, secret, prefix):
        self.bucket = bucket
        self.endpoint = endpoint
        self.key_id = key_id
        self.secret = secret
        self.prefix = prefix.strip("/")
        if not self.prefix:
            raise StoreError("the store's prefix is empty")
        if endpoint:
            parsed = urllib.parse.urlsplit(endpoint if "://" in endpoint else "https://" + endpoint)
            if parsed.scheme != "https":
                raise StoreError("the store's endpoint must be https")
            if not parsed.hostname or parsed.query or parsed.fragment:
                raise StoreError("the store's endpoint must be https://host[:port][/path]")
            self.host = parsed.netloc
            self.base_path = parsed.path.rstrip("/") + "/" + uri_encode(bucket, False)
            self.region = region or DEFAULT_ENDPOINT_REGION
            self.addressing = "path-style"
        else:
            if not region:
                raise StoreError("the store has no region and no endpoint")
            self.region = region
            if "." in bucket:
                self.host = f"s3.{region}.amazonaws.com"
                self.base_path = "/" + uri_encode(bucket, False)
                self.addressing = "path-style"
            else:
                self.host = f"{bucket}.s3.{region}.amazonaws.com"
                self.base_path = ""
                self.addressing = "virtual-hosted"

    def __repr__(self):
        return f"Store(addressing={self.addressing!r}, prefix={self.prefix!r})"

    def full_key(self, key):
        segments = key.split("/")
        if not key or any(s in ("", ".", "..") for s in segments):
            raise StoreError(f"invalid key {key!r}: empty, absolute or with an empty, . or .. segment")
        return f"{self.prefix}/{key}"

    def path(self, key):
        """The encoded request path (also the canonical URI) of a key."""
        return self.base_path + "/" + uri_encode(self.full_key(key), True)

    def redact(self, text):
        for value in (self.secret, self.key_id):
            if value:
                text = text.replace(value, "***")
        return text


def store_from_env(env):
    """The store, each setting from the first variable of its line that is
    set and not empty (see the module's doc)."""
    values = {}
    names = {}
    for setting, own, fallback in SETTINGS:
        values[setting] = env.get(own) or (env.get(fallback) if fallback else None) or None
        names[setting] = f"{own} or {fallback}" if fallback else own
    values["prefix"] = values["prefix"] or DEFAULT_PREFIX
    missing = [names[s] for s in ("bucket", "key_id", "secret") if not values[s]]
    if not values["region"] and not values["endpoint"]:
        missing.append(f"{names['region']} (or TUILE_CI_STORE_ENDPOINT)")
    if missing:
        raise StoreError(
            "the runner's object store is not configured; the job must be given "
            + ", ".join(missing))
    return Store(**values)


# --- Requests --------------------------------------------------------------


def _amz_date():
    return time.strftime("%Y%m%dT%H%M%SZ", time.gmtime())


def signed_headers(store, method, path, extra=None):
    amz_date = _amz_date()
    signed = {
        "host": store.host,
        "x-amz-content-sha256": UNSIGNED_PAYLOAD,
        "x-amz-date": amz_date,
    }
    auth = authorization(store.key_id, store.secret, store.region, amz_date, method, path, "",
                         signed, UNSIGNED_PAYLOAD)
    headers = {"Host": store.host, "x-amz-content-sha256": UNSIGNED_PAYLOAD,
               "x-amz-date": amz_date, "Authorization": auth}
    headers.update(extra or {})
    return headers


def _connect(store):
    return http.client.HTTPSConnection(store.host, timeout=TIMEOUT_SECONDS,
                                       context=ssl.create_default_context(), blocksize=CHUNK)


def _error_text(store, response):
    """`HTTP <status> <code>: <message>`, from the store's XML error body."""
    body = response.read(MAX_ERROR_BODY).decode("utf-8", "replace")
    found = {}
    for tag in ("Code", "Message"):
        match = re.search(rf"<{tag}>(.*?)</{tag}>", body, re.S)
        found[tag] = match.group(1).strip()[:300] if match else ""
    text = f"HTTP {response.status}"
    if found["Code"]:
        text += f" {found['Code']}"
    if found["Message"]:
        text += f": {found['Message']}"
    return store.redact(text)


def describe(error):
    """The exception's type and, for a system error, its errno text only:
    never the exception's own text, which may quote a request or a host."""
    text = type(error).__name__
    strerror = getattr(error, "strerror", None) if isinstance(error, OSError) else None
    return f"{text}: {strerror}" if isinstance(strerror, str) and strerror else text


class _Retry(Exception):
    """A failure worth another attempt; its text is already safe."""


def _with_retries(store, what, attempt):
    """Runs `attempt()` up to ATTEMPTS times on connection errors and 5xx."""
    for n in range(1, ATTEMPTS + 1):
        try:
            return attempt()
        except (_Retry, OSError, http.client.HTTPException) as error:
            reason = str(error) if isinstance(error, _Retry) else store.redact(describe(error))
            if n == ATTEMPTS:
                raise StoreError(f"{what}: {reason}, after {ATTEMPTS} attempts") from None
            delay = 2**n
            print(f"ci-store: {what}: {reason}; attempt {n + 1} of {ATTEMPTS} in {delay} s",
                  file=sys.stderr, flush=True)
            time.sleep(delay)


def put(store, source, key):
    size = os.path.getsize(source)
    if size > MAX_SINGLE_PUT:
        raise StoreError(f"{source} is {size} bytes, more than one PUT takes (5 GiB)")
    path = store.path(key)
    what = f"put {store.full_key(key)}"

    def attempt():
        with open(source, "rb") as body:
            conn = _connect(store)
            try:
                headers = signed_headers(store, "PUT", path, {"Content-Length": str(size)})
                conn.request("PUT", path, body=body, headers=headers)
                response = conn.getresponse()
                if response.status >= 500:
                    raise _Retry(_error_text(store, response))
                if response.status != 200:
                    raise StoreError(f"{what}: {_error_text(store, response)}")
                response.read()
            finally:
                conn.close()

    started = time.monotonic()
    _with_retries(store, what, attempt)
    _report(what, size, time.monotonic() - started)


def get(store, key, destination):
    path = store.path(key)
    what = f"get {store.full_key(key)}"
    directory = os.path.dirname(os.path.abspath(destination))
    if not os.path.isdir(directory):
        raise StoreError(f"{what}: no directory {directory}")

    def attempt():
        conn = _connect(store)
        fd, partial = tempfile.mkstemp(dir=directory, prefix=".ci-store-", suffix=".partial")
        try:
            with os.fdopen(fd, "wb") as out:
                conn.request("GET", path, headers=signed_headers(store, "GET", path))
                response = conn.getresponse()
                if response.status >= 500:
                    raise _Retry(_error_text(store, response))
                if response.status != 200:
                    raise StoreError(f"{what}: {_error_text(store, response)}")
                expected = response.getheader("Content-Length")
                if expected is None or not expected.isdigit():
                    raise StoreError(f"{what}: the response has no Content-Length")
                received = 0
                while True:
                    chunk = response.read(CHUNK)
                    if not chunk:
                        break
                    out.write(chunk)
                    received += len(chunk)
            if received != int(expected):
                raise _Retry(f"{received} bytes received, Content-Length {expected}")
            os.replace(partial, destination)
            return received
        finally:
            conn.close()
            if os.path.exists(partial):
                os.unlink(partial)

    started = time.monotonic()
    size = _with_retries(store, what, attempt)
    _report(what, size, time.monotonic() - started)


def check(store, key):
    """Writes a few bytes at `key` and reads them back."""
    payload = f"ci-store check {_amz_date()}\n".encode("ascii")
    with tempfile.TemporaryDirectory(prefix="ci-store-check-") as scratch:
        sent = os.path.join(scratch, "sent")
        back = os.path.join(scratch, "back")
        with open(sent, "wb") as f:
            f.write(payload)
        put(store, sent, key)
        get(store, key, back)
        with open(back, "rb") as f:
            if f.read() != payload:
                raise StoreError(f"check {store.full_key(key)}: read back other bytes than written")
    print(f"ci-store: the runner's object store answers ({store.addressing} addressing, "
          f"prefix {store.prefix})", flush=True)


def _report(what, size, seconds):
    rate = size / seconds / 1e6 if seconds > 0 else 0.0
    print(f"ci-store: {what}: {size} bytes in {seconds:.1f} s ({rate:.0f} MB/s)", flush=True)


USAGE = "usage: ci-store.py check <key> | put <file> <key> | get <key> <file>"


def main(argv, env):
    if len(argv) == 2 and argv[0] == "check":
        command = lambda store: check(store, argv[1])  # noqa: E731
    elif len(argv) == 3 and argv[0] == "put":
        command = lambda store: put(store, argv[1], argv[2])  # noqa: E731
    elif len(argv) == 3 and argv[0] == "get":
        command = lambda store: get(store, argv[1], argv[2])  # noqa: E731
    else:
        print(USAGE, file=sys.stderr)
        return 2
    store = None
    try:
        store = store_from_env(env)
        command(store)
        return 0
    except StoreError as error:
        text = store.redact(str(error)) if store else str(error)
        print(f"ci-store: {text}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        return 130
    except BaseException as error:  # noqa: BLE001 - no traceback: it could quote a header
        text = describe(error)
        print(f"ci-store: {store.redact(text) if store else text}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:], os.environ))
