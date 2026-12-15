#!/usr/bin/env python3
"""wifi-caps: read-only dump of the Wi-Fi chip's capabilities straight from the kernel (nl80211),
for boards without `iw`. Prints interface modes, which interfaces can run at the same time and on
how many channels, the antennas, every channel per band with its flags, and the regulatory domain.
Needs no root. Run on the board: python3 wifi-caps.py   (or: ssh board 'python3 -' < wifi-caps.py)
  sudo python3 wifi-caps.py --set-country IN   ask the kernel to use country IN (a user regulatory hint,
  like `iw reg set IN`); runtime only, back to the default at the next boot. Then prints the dump.
Constants come from linux/nl80211.h (uapi)."""
import socket, struct

NETLINK_GENERIC = 16
NLM_F_REQUEST, NLM_F_ACK, NLM_F_DUMP = 1, 4, 0x300
NLMSG_ERROR, NLMSG_DONE = 2, 3
GENL_ID_CTRL, CTRL_CMD_GETFAMILY, CTRL_ATTR_FAMILY_ID, CTRL_ATTR_FAMILY_NAME = 0x10, 3, 1, 2

CMD_GET_WIPHY, CMD_GET_REG, CMD_REQ_SET_REG = 1, 31, 27
A_WIPHY, A_WIPHY_NAME, A_WIPHY_BANDS, A_SUPPORTED_IFTYPES = 1, 2, 22, 32
A_REG_ALPHA2, A_REG_RULES, A_ANT_AVAIL_TX, A_ANT_AVAIL_RX = 33, 34, 113, 114
A_IFACE_COMBS, A_SOFTWARE_IFTYPES, A_SPLIT_WIPHY_DUMP = 120, 121, 174
BAND_FREQS, BAND_HT_CAPA, BAND_VHT_CAPA = 1, 4, 8
F_FREQ, F_DISABLED, F_NO_IR, F_RADAR, F_MAX_TX, F_INDOOR = 1, 2, 3, 5, 6, 14
COMB_LIMITS, COMB_MAXNUM, COMB_STA_AP_BI, COMB_NUM_CH = 1, 2, 3, 4
LIM_MAX, LIM_TYPES = 1, 2
RR_FLAGS, RR_START, RR_END, RR_BW, RR_EIRP = 1, 2, 3, 4, 6
RRF = {1 << 3: "NO-OUTDOOR", 1 << 4: "DFS", 1 << 7: "NO-IR", 1 << 11: "AUTO-BW", 1 << 15: "NO-80MHZ"}
IFTYPES = {1: "IBSS", 2: "station", 3: "AP", 4: "AP/VLAN", 5: "WDS", 6: "monitor", 7: "mesh",
           8: "P2P-client", 9: "P2P-GO", 10: "P2P-device", 11: "OCB", 12: "NAN"}
BANDS = {0: "2.4 GHz", 1: "5 GHz", 2: "60 GHz", 3: "6 GHz"}


def attrs(buf):
    """Parse netlink attributes into {type: [payload, ...]} (types masked of nested/byteorder bits)."""
    out, i = {}, 0
    while i + 4 <= len(buf):
        ln, ty = struct.unpack_from("HH", buf, i)
        if ln < 4:
            break
        out.setdefault(ty & 0x3FFF, []).append(buf[i + 4:i + ln])
        i += (ln + 3) & ~3
    return out


def u32(b):
    return struct.unpack_from("I", b)[0]


def nested_list(b):
    """A nested attribute whose children are an indexed list: return the children payloads in order."""
    a = attrs(b)
    return [v for k in sorted(a) for v in a[k]]


def attr(ty, payload):
    return struct.pack("HH", 4 + len(payload), ty) + payload + b"\0" * ((4 - len(payload) % 4) % 4)


class Genl:
    def __init__(self):
        self.s = socket.socket(socket.AF_NETLINK, socket.SOCK_RAW, NETLINK_GENERIC)
        self.s.bind((0, 0))
        self.seq = 0

    def request(self, family, cmd, payload=b"", dump=False):
        self.seq += 1
        flags = NLM_F_REQUEST | NLM_F_ACK | (NLM_F_DUMP if dump else 0)
        body = struct.pack("BBH", cmd, 1, 0) + payload
        self.s.send(struct.pack("IHHII", 16 + len(body), family, flags, self.seq, 0) + body)
        msgs = []
        while True:
            data = self.s.recv(1 << 20)
            i = 0
            while i + 16 <= len(data):
                ln, ty, _fl, _seq, _pid = struct.unpack_from("IHHII", data, i)
                if ty == NLMSG_DONE:
                    return msgs
                if ty == NLMSG_ERROR:
                    err = struct.unpack_from("i", data, i + 16)[0]
                    if err:
                        raise OSError(-err, "netlink error")
                    if not dump:
                        return msgs
                else:
                    msgs.append(attrs(data[i + 20:i + ln]))
                i += (ln + 3) & ~3


def main():
    import sys, time
    g = Genl()
    fam = g.request(GENL_ID_CTRL, CTRL_CMD_GETFAMILY, attr(CTRL_ATTR_FAMILY_NAME, b"nl80211\0"))
    nl = struct.unpack_from("H", fam[0][CTRL_ATTR_FAMILY_ID][0])[0]
    if len(sys.argv) == 3 and sys.argv[1] == "--set-country":
        cc = sys.argv[2].upper()
        if len(cc) != 2 or not cc.isalpha():
            sys.exit("country must be two letters, e.g. IN")
        g.request(nl, CMD_REQ_SET_REG, attr(A_REG_ALPHA2, cc.encode() + b"\0"))
        print(f"requested country {cc}; waiting 3 s for the kernel to apply it")
        time.sleep(3)
    elif len(sys.argv) > 1:
        sys.exit("usage: wifi-caps.py [--set-country XX]")

    wiphys = {}
    for m in g.request(nl, CMD_GET_WIPHY, attr(A_SPLIT_WIPHY_DUMP, b""), dump=True):
        idx = u32(m[A_WIPHY][0])
        w = wiphys.setdefault(idx, {"bands": {}, "combs": [], "modes": set(), "sw": set()})
        if A_WIPHY_NAME in m:
            w["name"] = m[A_WIPHY_NAME][0].rstrip(b"\0").decode()
        for ty, key in ((A_SUPPORTED_IFTYPES, "modes"), (A_SOFTWARE_IFTYPES, "sw")):
            if ty in m:
                w[key] |= set(attrs(m[ty][0]))
        for ty, key in ((A_ANT_AVAIL_TX, "ant_tx"), (A_ANT_AVAIL_RX, "ant_rx")):
            if ty in m:
                w[key] = u32(m[ty][0])
        if A_IFACE_COMBS in m:
            for c in nested_list(m[A_IFACE_COMBS][0]):
                ca = attrs(c)
                limits = []
                for lim in nested_list(ca.get(COMB_LIMITS, [b""])[0]):
                    la = attrs(lim)
                    limits.append((u32(la[LIM_MAX][0]), sorted(attrs(la[LIM_TYPES][0]))))
                w["combs"].append({"limits": limits, "max": u32(ca[COMB_MAXNUM][0]),
                                   "channels": u32(ca[COMB_NUM_CH][0]), "bi_match": COMB_STA_AP_BI in ca})
        if A_WIPHY_BANDS in m:
            for bty, bands in attrs(m[A_WIPHY_BANDS][0]).items():
                b = w["bands"].setdefault(bty, {"freqs": {}})
                ba = attrs(bands[0])
                if BAND_HT_CAPA in ba:
                    b["ht"] = True
                if BAND_VHT_CAPA in ba:
                    b["vht"] = True
                for f in nested_list(ba.get(BAND_FREQS, [b""])[0]):
                    fa = attrs(f)
                    if F_FREQ not in fa:
                        continue
                    flags = [n for t, n in ((F_DISABLED, "disabled"), (F_NO_IR, "no-IR(no AP)"),
                                            (F_RADAR, "radar/DFS"), (F_INDOOR, "indoor-only")) if t in fa]
                    pwr = u32(fa[F_MAX_TX][0]) / 100 if F_MAX_TX in fa else None
                    b["freqs"][u32(fa[F_FREQ][0])] = (flags, pwr)

    for idx, w in sorted(wiphys.items()):
        print(f"== {w.get('name', idx)}")
        print("interface modes:", ", ".join(IFTYPES.get(t, str(t)) for t in sorted(w["modes"])))
        if "ant_tx" in w:
            print(f"antennas: tx mask 0x{w['ant_tx']:x}, rx mask 0x{w['ant_rx']:x}")
        print("can run at the same time (each line is one allowed combination):")
        for c in w["combs"]:
            parts = [f"{n} x {{{', '.join(IFTYPES.get(t, str(t)) for t in ts)}}}" for n, ts in c["limits"]]
            print(f"  {' + '.join(parts)}; total <= {c['max']}; different channels <= {c['channels']}"
                  + ("; STA/AP beacon intervals must match" if c["bi_match"] else ""))
        for bty, b in sorted(w["bands"].items()):
            caps = "+".join(k.upper() for k in ("ht", "vht") if b.get(k)) or "legacy"
            print(f"band {BANDS.get(bty, bty)} ({caps}):")
            for freq, (flags, pwr) in sorted(b["freqs"].items()):
                ch = (freq - 2407) // 5 if freq < 2484 else 14 if freq == 2484 else (freq - 5000) // 5
                print(f"  ch {ch:>3} {freq} MHz  {'' if pwr is None else f'{pwr:4.1f} dBm'}  {' '.join(flags)}")

    for m in g.request(nl, CMD_GET_REG):
        if A_REG_ALPHA2 in m:
            print("regulatory domain (country):", m[A_REG_ALPHA2][0].rstrip(b"\0").decode())
        for r in nested_list(m.get(A_REG_RULES, [b""])[0]):
            ra = attrs(r)
            fl = u32(ra[RR_FLAGS][0])
            names = [n for bit, n in RRF.items() if fl & bit]
            print(f"  {u32(ra[RR_START][0]) // 1000}-{u32(ra[RR_END][0]) // 1000} MHz @ {u32(ra[RR_BW][0]) // 1000} MHz,"
                  f" {u32(ra[RR_EIRP][0]) / 100:.0f} dBm  {' '.join(names)}")


if __name__ == "__main__":
    main()
