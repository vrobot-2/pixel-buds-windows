"""Read-only probe of Pixel Buds over the MAESTRO APP RFCOMM service. Sends no writes."""
import ctypes, socket, struct, sys, time, uuid, zlib
from ctypes import wintypes

# Your buds' Bluetooth address, 12 hex digits, as the first argument.
ADDR = int(sys.argv[1], 16)
SERVICE = uuid.UUID("25e97ff7-24ce-4c4c-8951-f764a708f7b5")


def connect():
    s = socket.socket(socket.AF_BLUETOOTH, socket.SOCK_STREAM, socket.BTPROTO_RFCOMM)
    ws2 = ctypes.WinDLL("ws2_32", use_last_error=True)
    ws2.connect.argtypes = [ctypes.c_size_t, ctypes.c_char_p, ctypes.c_int]
    # SOCKADDR_BTH is byte packed; port 0 makes Windows look the channel up by service UUID.
    sa = struct.pack("<HQ16sI", socket.AF_BLUETOOTH, ADDR, SERVICE.bytes_le, 0)
    if ws2.connect(s.fileno(), sa, len(sa)) != 0:
        raise OSError(f"connect failed, winsock error {ws2.WSAGetLastError()}")
    s.settimeout(0.5)
    return s


def varint(n):
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        out.append(b | (0x80 if n else 0))
        if not n:
            return bytes(out)


def parse(buf):
    """Protobuf bytes to {field: [values]}; length fields stay as bytes."""
    out, i = {}, 0

    def read():
        nonlocal i
        n = shift = 0
        while True:
            b = buf[i]
            i += 1
            n |= (b & 0x7F) << shift
            shift += 7
            if not b & 0x80:
                return n

    while i < len(buf):
        key = read()
        field, wire = key >> 3, key & 7
        if wire == 0:
            val = read()
        elif wire == 2:
            size = read()
            val, i = buf[i:i + size], i + size
        elif wire in (1, 5):
            size = 8 if wire == 1 else 4
            val, i = buf[i:i + size], i + size
        else:
            raise ValueError(f"wire type {wire}")
        out.setdefault(field, []).append(val)
    return out


def pw_hash(name):
    h, coef = len(name), 65599
    for c in name.encode():
        h = (h + coef * c) & 0xFFFFFFFF
        coef = (coef * 65599) & 0xFFFFFFFF
    return h


def hdlc(source, target, packet):
    addr = (source & 15) << 6 | (target & 15) << 10
    enc = bytearray()
    while True:
        low, addr = addr & 0x7F, addr >> 7
        enc.append(low << 1 | (0 if addr else 1))
        if not addr:
            break
    body = bytes(enc) + b"\x03" + packet
    body += struct.pack("<I", zlib.crc32(body))
    esc = body.replace(b"\x7d", b"\x7d\x5d").replace(b"\x7e", b"\x7d\x5e")
    return b"\x7e" + esc + b"\x7e"


def request(channel, method, payload=b"", call_id=1):
    pkt = b"\x08\x00\x10" + varint(channel)
    pkt += b"\x1d" + struct.pack("<I", pw_hash("maestro_pw.Maestro"))
    pkt += b"\x25" + struct.pack("<I", pw_hash(method))
    if payload:
        pkt += b"\x2a" + varint(len(payload)) + payload
    return pkt + b"\x38" + varint(call_id)


def packets(sock, seconds):
    buf, end = b"", time.time() + seconds
    while time.time() < end:
        try:
            chunk = sock.recv(4096)
            if not chunk:
                return
            buf += chunk
        except socket.timeout:
            continue
        *frames, buf = buf.split(b"\x7e")
        for f in frames:
            f = f.replace(b"\x7d\x5e", b"\x7e").replace(b"\x7d\x5d", b"\x7d")
            if len(f) < 7 or zlib.crc32(f[:-4]) != struct.unpack("<I", f[-4:])[0]:
                continue
            n = 0
            while not f[n] & 1:
                n += 1
            yield parse(f[n + 2:-4])


# (host peer, bud core) -> RPC channel id
ROUTES = {(10, 3): 19, (10, 4): 21, (13, 3): 24, (13, 4): 26}

if __name__ == "__main__":
    sock = connect()
    print("connected")
    for i, ((host, bud), channel) in enumerate(ROUTES.items()):
        sock.sendall(hdlc(host, bud, request(channel, "GetSoftwareInfo", call_id=i + 1)))
    route = None
    for p in packets(sock, 4):
        kind, ch = p.get(1, [0])[0], p.get(2, [0])[0]
        print("packet type", kind, "channel", ch, "status", p.get(6, [0])[0])
        if kind == 1 and not p.get(6, [0])[0]:
            route = next(k for k, v in ROUTES.items() if v == ch), ch
            print("software info:", p.get(5, [b""])[0])
            break
    if not route:
        sys.exit("no route answered")
    (host, bud), channel = route
    reads = [("SubscribeRuntimeInfo", b""), ("ReadSetting", b"\x20\x0d"), ("ReadSetting", b"\x20\x10")]
    for i, (method, payload) in enumerate(reads):
        sock.sendall(hdlc(host, bud, request(channel, method, payload, call_id=10 + i)))
    for p in packets(sock, 5):
        body = p.get(5, [b""])[0]
        print("call", p.get(7, [0])[0], "type", p.get(1, [0])[0], "status", p.get(6, [0])[0], parse(body))
    sock.close()
