#!/usr/bin/env python3
# routerd-fakedns: a tiny upstream DNS server for routerd-profiles-netns-test.sh (UDP + TCP).
#   python3 -I routerd-fakedns.py ADDR PORT
# Every A query is answered 203.0.113.80, AAAA 2001:db8::80, except the SafeSearch front ends:
# forcesafesearch.google.com / restrict.youtube.com / strict.bing.com A 216.239.38.120 (AAAA
# 2001:4860:4802:32::78). Other types: NOERROR without data. Logs each question to stdout.
import socket, struct, sys, threading

SAFE = {b"forcesafesearch.google.com", b"restrict.youtube.com", b"strict.bing.com", b"safe.duckduckgo.com"}


def qname(m, i):
    labels = []
    while True:
        n = m[i]
        if n == 0:
            return b".".join(labels).lower(), i + 1
        labels.append(m[i + 1:i + 1 + n])
        i += 1 + n


def answer(m):
    tid, flags, qd = struct.unpack("!HHH", m[:6])
    name, end = qname(m, 12)
    qtype, qclass = struct.unpack("!HH", m[end:end + 4])
    question = m[12:end + 4]
    rr = b""
    if qtype == 1:
        ip = bytes([216, 239, 38, 120]) if name in SAFE else bytes([203, 0, 113, 80])
        rr = b"\xc0\x0c" + struct.pack("!HHIH", 1, 1, 300, 4) + ip
    elif qtype == 28:
        ip = socket.inet_pton(socket.AF_INET6, "2001:4860:4802:32::78" if name in SAFE else "2001:db8::80")
        rr = b"\xc0\x0c" + struct.pack("!HHIH", 28, 1, 300, 16) + ip
    print("q", name.decode(), qtype, flush=True)
    hdr = struct.pack("!HHHHHH", tid, 0x8180 | (flags & 0x0100), 1, 1 if rr else 0, 0, 0)
    return hdr + question + rr


def udp(addr, port):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind((addr, port))
    while True:
        m, peer = s.recvfrom(4096)
        try:
            s.sendto(answer(m), peer)
        except Exception as e:  # malformed: ignore
            print("bad", e, flush=True)


def tcp(addr, port):
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    s.bind((addr, port))
    s.listen(8)
    while True:
        c, _ = s.accept()
        try:
            n = struct.unpack("!H", c.recv(2))[0]
            m = b""
            while len(m) < n:
                m += c.recv(n - len(m))
            r = answer(m)
            c.sendall(struct.pack("!H", len(r)) + r)
        except Exception as e:
            print("bad", e, flush=True)
        finally:
            c.close()


if __name__ == "__main__":
    a, p = sys.argv[1], int(sys.argv[2])
    threading.Thread(target=tcp, args=(a, p), daemon=True).start()
    udp(a, p)
