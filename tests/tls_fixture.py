import base64
import datetime
import hashlib
import secrets
from dataclasses import dataclass

type Point = tuple[int, int]

P = 0xFFFFFFFF00000001000000000000000000000000FFFFFFFFFFFFFFFFFFFFFFFF
N = 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551
A = P - 3
B = 0x5AC635D8AA3A93E7B3EBBD55769886BC651D06B0CC53B0F63BCE3C3E27D2604B
G = (
    0x6B17D1F2E12C4247F8BCE6E563A440F277037D812DEB33A0F4A13945D898C296,
    0x4FE342E2FE1A7F9B8EE7EB4A7C0F9E162BCE33576B315ECECBB6406837BF51F5,
)

ECDSA_SHA256 = bytes.fromhex("2a8648ce3d040302")
EC_PUBLIC_KEY = bytes.fromhex("2a8648ce3d0201")
PRIME256V1 = bytes.fromhex("2a8648ce3d030107")
COMMON_NAME = bytes.fromhex("550403")
SUBJECT_ALT_NAME = bytes.fromhex("551d11")
KEY_USAGE = bytes.fromhex("551d0f")
BASIC_CONSTRAINTS = bytes.fromhex("551d13")
EXT_KEY_USAGE = bytes.fromhex("551d25")
SERVER_AUTH = bytes.fromhex("2b06010505070301")


@dataclass(frozen=True)
class Identity:
    certificate_pem: str
    key_pem: str


def _add(p: Point | None, q: Point | None) -> Point | None:
    if p is None:
        return q
    if q is None:
        return p
    if p[0] == q[0]:
        if (p[1] + q[1]) % P == 0:
            return None
        slope = (3 * p[0] * p[0] + A) * pow(2 * p[1], -1, P) % P
    else:
        slope = (q[1] - p[1]) * pow(q[0] - p[0], -1, P) % P
    x = (slope * slope - p[0] - q[0]) % P
    return x, (slope * (p[0] - x) - p[1]) % P


def _multiply(k: int, point: Point) -> Point:
    result = None
    while k:
        if k & 1:
            result = _add(result, point)
        point = _add(point, point)
        k >>= 1
    return result


def _der(tag: int, body: bytes) -> bytes:
    size = len(body)
    if size < 0x80:
        head = bytes([tag, size])
    else:
        encoded = size.to_bytes((size.bit_length() + 7) // 8, "big")
        head = bytes([tag, 0x80 | len(encoded)]) + encoded
    return head + body


def _integer(value: int) -> bytes:
    raw = value.to_bytes(value.bit_length() // 8 + 1, "big")
    return _der(0x02, raw)


def _sequence(*parts: bytes) -> bytes:
    return _der(0x30, b"".join(parts))


def _oid(encoded: bytes) -> bytes:
    return _der(0x06, encoded)


def _bit_string(data: bytes) -> bytes:
    return _der(0x03, b"\x00" + data)


def _utc_time(moment: datetime.datetime) -> bytes:
    return _der(0x17, moment.strftime("%y%m%d%H%M%SZ").encode())


def _name(common_name: str) -> bytes:
    attribute = _sequence(_oid(COMMON_NAME), _der(0x0C, common_name.encode()))
    return _sequence(_der(0x31, attribute))


def _extension(oid: bytes, value: bytes, critical: bool = False) -> bytes:
    flag = _der(0x01, b"\xff") if critical else b""
    return _sequence(_oid(oid), flag, _der(0x04, value))


def _sign(private: int, message: bytes) -> bytes:
    digest = int.from_bytes(hashlib.sha256(message).digest(), "big")
    while True:
        k = secrets.randbelow(N - 1) + 1
        r = _multiply(k, G)[0] % N
        if r == 0:
            continue
        s = pow(k, -1, N) * (digest + r * private) % N
        if s:
            return _sequence(_integer(r), _integer(s))


def _pem(label: str, data: bytes) -> str:
    body = base64.encodebytes(data).decode().replace("\n", "")
    lines = [body[i : i + 64] for i in range(0, len(body), 64)]
    return "\n".join([f"-----BEGIN {label}-----", *lines, f"-----END {label}-----", ""])


def self_signed_identity(host: str, now: datetime.datetime | None = None) -> Identity:
    now = now or datetime.datetime.now(datetime.timezone.utc)
    private = secrets.randbelow(N - 1) + 1
    x, y = _multiply(private, G)
    public = b"\x04" + x.to_bytes(32, "big") + y.to_bytes(32, "big")
    algorithm = _sequence(_oid(ECDSA_SHA256))
    name = _name(host)
    extensions = _sequence(
        _extension(BASIC_CONSTRAINTS, _sequence(), critical=True),
        _extension(KEY_USAGE, _bit_string(b"\x80"), critical=True),
        _extension(EXT_KEY_USAGE, _sequence(_oid(SERVER_AUTH))),
        _extension(SUBJECT_ALT_NAME, _sequence(_der(0x82, host.encode()))),
    )
    tbs = _sequence(
        _der(0xA0, _integer(2)),
        _integer(secrets.randbits(120) + 1),
        algorithm,
        name,
        _sequence(_utc_time(now - datetime.timedelta(hours=1)), _utc_time(now + datetime.timedelta(days=1))),
        name,
        _sequence(_sequence(_oid(EC_PUBLIC_KEY), _oid(PRIME256V1)), _bit_string(public)),
        _der(0xA3, extensions),
    )
    certificate = _sequence(tbs, algorithm, _bit_string(_sign(private, tbs)))
    key = _sequence(
        _integer(1),
        _der(0x04, private.to_bytes(32, "big")),
        _der(0xA1, _bit_string(public)),
    )
    pkcs8 = _sequence(
        _integer(0),
        _sequence(_oid(EC_PUBLIC_KEY), _oid(PRIME256V1)),
        _der(0x04, key),
    )
    return Identity(_pem("CERTIFICATE", certificate), _pem("PRIVATE KEY", pkcs8))
