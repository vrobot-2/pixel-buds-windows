"""Read-only: asks the Buds for every setting number and prints what they answer."""
from probe import *

sock = connect()
for i, ((host, bud), channel) in enumerate(ROUTES.items()):
    sock.sendall(hdlc(host, bud, request(channel, "GetSoftwareInfo", call_id=i + 1)))
for p in packets(sock, 4):
    if p.get(1, [0])[0] == 1:
        channel = p[2][0]
        host, bud = next(k for k, v in ROUTES.items() if v == channel)
        break
for n in range(1, 40):
    call = 100 + n
    sock.sendall(hdlc(host, bud, request(channel, "ReadSetting", b"\x20" + varint(n), call_id=call)))
    for p in packets(sock, 1.5):
        if p.get(7, [0])[0] != call:
            continue
        body = p.get(5, [b""])[0]
        value = parse(body).get(4, [b""])[0]
        if p.get(6, [0])[0] or not value:
            print(n, "-- status", p.get(6, [0])[0])
        else:
            print(n, parse(value))
        break
    else:
        print(n, "-- no reply")
sock.close()
