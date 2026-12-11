import argparse
import hashlib
import pathlib
import struct
import sys
import zlib

LIBS_DIR = pathlib.Path(__file__).resolve().parent / "libs"
if str(LIBS_DIR) not in sys.path:
    sys.path.insert(0, str(LIBS_DIR))

import libusb_package as usb

TI_VID = 0x0451
TI_PID = 0xE008

P = struct.pack
N = lambda b: int.from_bytes(b, "big")
H = lambda x: P(">H", x)
I = lambda x: P(">I", x)


class DusbDevice:
    def __init__(self, dev):
        self.dev = dev
        self.address = dev.address
        self.bus = dev.bus
        self.ports = tuple(getattr(dev, "port_numbers", ()) or ())
        self.limit = 250
        self._init_dusb()

    @property
    def port_id(self):
        return ".".join(str(x) for x in self.ports) if self.ports else str(self.address)

    def raw_write(self, pkt_type, body):
        pkt = I(len(body)) + bytes([pkt_type]) + body
        wrote = self.dev.write(2, pkt, 5000)
        if wrote != len(pkt):
            raise RuntimeError(f"Short USB write: {wrote} != {len(pkt)}")
        if len(pkt) % 64 == 0:
            self.dev.write(2, b"", 5000)

    def raw_read(self, timeout=120000):
        data = bytes(self.dev.read(129, 4096, timeout))
        while not data:
            data = bytes(self.dev.read(129, 4096, timeout))
        if N(data[:4]) != len(data) - 5:
            raise RuntimeError(f"Bad raw DUSB header: {data[:16].hex()}")
        return data[4], data[5:]

    def send_vpkt(self, vtype, body=b""):
        pkt = I(len(body)) + H(vtype) + body
        while pkt:
            part, pkt = pkt[: self.limit], pkt[self.limit :]
            self.raw_write(3 if pkt else 4, part)
            ack = self.raw_read()
            if ack != (5, b"\xe0\x00"):
                raise RuntimeError(f"Unexpected raw ack: {ack}")

    def recv_vpkt(self, *expected_types):
        buf = b""
        while True:
            ptype, body = self.raw_read()
            if ptype not in (3, 4):
                raise RuntimeError(f"Unexpected raw packet type {ptype}: {body[:16].hex()}")
            buf += body
            self.raw_write(5, b"\xe0\x00")
            if ptype == 4:
                break
        if len(buf) < 6 or N(buf[:4]) != len(buf) - 6:
            raise RuntimeError(f"Malformed vpkt: {buf[:24].hex()}")
        vtype = N(buf[4:6])
        payload = buf[6:]
        if vtype == 0xBB00:  # DELAY_ACK
            return self.recv_vpkt(*expected_types)
        if vtype == 0xEE00:  # ERROR
            code = N(payload[:2]) if len(payload) >= 2 else -1
            raise RuntimeError(f"Calculator returned DUSB error 0x{code:04X}")
        if expected_types and vtype not in expected_types:
            raise RuntimeError(f"Unexpected vpkt 0x{vtype:04X} (expected {[hex(t) for t in expected_types]})")
        return vtype, payload

    def _init_dusb(self):
        self.raw_write(1, I(250))
        ptype, body = self.raw_read()
        if ptype != 2 or len(body) < 4:
            raise RuntimeError(f"Unexpected buffer allocation response: {ptype} {body.hex()}")
        self.limit = min(250, N(body))
        if self.limit <= 6:
            raise RuntimeError(f"Negotiated buffer limit too small: {self.limit}")
        self.send_vpkt(1, P(">5H", 3, 1, 0, 0, 2000))
        self.recv_vpkt(0x0012)  # MODE_ACK

    def get_params(self, pids=(0x000E, 0x0011, 0x0052, 0x0053, 0x005D)):
        self.send_vpkt(7, H(len(pids)) + b"".join(H(x) for x in pids))
        _, b = self.recv_vpkt(0x0008)
        n = N(b[:2])
        pos = 2
        out = {}
        for _ in range(n):
            pid = N(b[pos : pos + 2])
            err = b[pos + 2]
            pos += 3
            if not err:
                sz = N(b[pos : pos + 2])
                out[pid] = b[pos + 2 : pos + 2 + sz]
                pos += 2 + sz
        return out

    def list_vars(self):
        self.send_vpkt(9, I(4) + H(1) + H(2) + H(3) + H(8) + bytes.fromhex("00010001000101"))
        out = {}
        while True:
            k, b = self.recv_vpkt(0x000A, 0xDD00)
            if k != 0x000A:
                return out
            assert b[0] == 0
            nlen = b[1]
            name = b[2 : 2 + nlen]
            pos = 3 + nlen if name else 2
            nattr = N(b[pos : pos + 2])
            pos += 2
            attrs = {}
            for _ in range(nattr):
                aid = N(b[pos : pos + 2])
                err = b[pos + 2]
                pos += 3
                if not err:
                    sz = N(b[pos : pos + 2])
                    attrs[aid] = b[pos + 2 : pos + 2 + sz]
                    pos += 2 + sz
            out[(name, attrs[2][-1])] = attrs

    def fetch_var(self, name_bytes, attrs):
        pkt = (
            bytes([0, len(name_bytes)])
            + name_bytes
            + b"\x00\x01"
            + b"\xff\xff\xff\xff"
            + H(3)
            + H(3)
            + H(8)
            + H(1)
            + H(1)
            + H(0x0011)
            + H(4)
            + attrs[2]
            + H(0)
        )
        self.send_vpkt(0x000C, pkt)
        _, hdr = self.recv_vpkt(0x000A)
        assert hdr[2 : 2 + hdr[1]] == name_bytes
        _, data = self.recv_vpkt(0x000D)
        if len(data) != N(attrs[1]):
            raise RuntimeError(f"Fetched size mismatch for {name_bytes}: {len(data)} != {N(attrs[1])}")
        return data

    def send_entry(self, name_bytes, var_type, data, archived=True, version=0):
        attrs = [
            (0x0002, bytes([0xF0, 0x0F, 0x00, var_type])),
            (0x0003, bytes([1 if archived else 0])),
            (0x0008, bytes([0, 0, 0, version])),
        ]
        rts = bytearray()
        rts.append(0)  # empty folder
        rts.append(len(name_bytes))
        rts.extend(name_bytes)
        rts.append(0)
        rts.extend(I(len(data)))
        rts.append(1)  # silent
        rts.extend(H(len(attrs)))
        for aid, aval in attrs:
            rts.extend(H(aid))
            rts.extend(H(len(aval)))
            rts.extend(aval)
        self.send_vpkt(0x000B, bytes(rts))
        self.recv_vpkt(0xAA00)
        self.send_vpkt(0x000D, data)
        self.recv_vpkt(0xAA00)
        self.send_vpkt(0xDD00, b"")

    def screenshot_png(self, out_path: pathlib.Path):
        self.send_vpkt(7, H(1) + H(0x0022))
        _, b = self.recv_vpkt(0x0008)
        buf = b[7:]
        w, h = 320, 240
        if len(buf) != w * h * 2:
            raise RuntimeError(f"Unexpected screenshot size: {len(buf)}")
        rows = []
        for y in range(h):
            row = bytearray([0])
            off = y * w * 2
            for x in range(w):
                v = struct.unpack_from("<H", buf, off + x * 2)[0]
                row.extend((((v >> 11) & 31) * 255 // 31, ((v >> 5) & 63) * 255 // 63, (v & 31) * 255 // 31))
            rows.append(bytes(row))

        def chunk(tag, data):
            return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

        png = (
            b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(b"".join(rows), 6))
            + chunk(b"IEND", b"")
        )
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_bytes(png)

    def send_key(self, key_code: int):
        self.send_vpkt(0x0011, b"\x00\x00\x03" + H(key_code))
        # Delay ack or data ack
        self.recv_vpkt(0xAA00)


def parse_ti_file(path: pathlib.Path):
    raw = path.read_bytes()
    if raw[:8] != b"**TI83F*":
        raise ValueError(f"Not a TI83F file: {path}")
    data_len = struct.unpack_from("<H", raw, 53)[0]
    body = raw[55:-2]
    if len(body) != data_len:
        raise ValueError(f"Body length mismatch in {path}: {len(body)} != {data_len}")
    chk = struct.unpack_from("<H", raw, len(raw) - 2)[0]
    if (sum(body) & 0xFFFF) != chk:
        raise ValueError(f"Checksum mismatch in {path}")
    pos = 0
    entries = []
    while pos < len(body):
        hdr_len = struct.unpack_from("<H", body, pos)[0]
        vlen, vtype = struct.unpack_from("<HB", body, pos + 2)
        vname = body[pos + 5 : pos + 13].split(b"\x00", 1)[0]
        if hdr_len == 13:
            version, flags = struct.unpack_from("<BB", body, pos + 13)
            archived = bool(flags & 0x80)
        elif hdr_len == 11:
            version, archived = 0, False
        else:
            raise ValueError(f"Unsupported var header length {hdr_len} in {path}")
        vlen2 = struct.unpack_from("<H", body, pos + 2 + hdr_len)[0]
        if vlen2 != vlen:
            raise ValueError(f"Var length mismatch in {path}: {vlen} != {vlen2}")
        start = pos + 2 + hdr_len + 2
        payload = body[start : start + vlen]
        if len(payload) != vlen:
            raise ValueError(f"Truncated payload in {path}")
        entries.append((vname, vtype, payload, archived, version))
        pos = start + vlen
    return entries


def find_dusb_devices(target=None):
    out = []
    for d in usb.find(find_all=True, idVendor=TI_VID, idProduct=TI_PID):
        eps = {e.bEndpointAddress for e in d[0][0, 0]}
        if eps != {129, 2}:
            continue
        ports = tuple(d.port_numbers) if d.port_numbers else (d.address,)
        port_id = ".".join(str(p) for p in ports)
        if target not in (None, "all"):
            if target.startswith("port:"):
                if port_id != target.split(":", 1)[1]:
                    continue
            elif target.startswith("addr:"):
                if str(d.address) != target.split(":", 1)[1]:
                    continue
            elif port_id != target:
                continue
        dev = DusbDevice(d)
        out.append(dev)
    out.sort(key=lambda x: (x.bus, x.ports, x.address))
    return out


def main():
    ap = argparse.ArgumentParser(description="TI-84 Plus CE DUSB tool")
    sub = ap.add_subparsers(dest="cmd", required=True)

    sub.add_parser("list")

    sp_send = sub.add_parser("send")
    sp_send.add_argument("target", help="'all', port id (e.g. '4' or '5'), or USB address")
    sp_send.add_argument("files", nargs="+", type=pathlib.Path)
    mode = sp_send.add_mutually_exclusive_group()
    mode.add_argument("--ram", action="store_true")
    mode.add_argument("--arc", action="store_true")

    sp_scr = sub.add_parser("screenshot")
    sp_scr.add_argument("target")
    sp_scr.add_argument("out_dir", type=pathlib.Path)

    sp_key = sub.add_parser("key")
    sp_key.add_argument("target")
    sp_key.add_argument("codes", nargs="+")

    args = ap.parse_args()
    if args.cmd == "list":
        devs = find_dusb_devices()
        for dev in devs:
            p = dev.get_params()
            os_ver = p.get(0x52, b"?").decode("ascii", "replace")
            boot_ver = p.get(0x53, b"?").decode("ascii", "replace")
            free_ram = N(p.get(0x0E, b""))
            free_flash = N(p.get(0x11, b""))
            is_py = bool(N(p.get(0x5D, b"\x00")))
            vars_map = dev.list_vars()
            has_libload = (b"LibLoad", 21) in vars_map
            has_usbdrvce = (b"USBDRVCE", 21) in vars_map
            print(
                f"port={dev.port_id} addr={dev.address} python={is_py} "
                f"OS={os_ver} Boot={boot_ver} FreeRAM={free_ram} FreeFlash={free_flash} "
                f"LibLoad={has_libload} USBDRVCE={has_usbdrvce}"
            )
    elif args.cmd == "send":
        devs = find_dusb_devices(args.target)
        if not devs:
            raise SystemExit(f"No matching DUSB calculators found for target={args.target!r}")
        for fpath in args.files:
            entries = parse_ti_file(fpath)
            for dev in devs:
                for name_bytes, vtype, payload, archived, version in entries:
                    if args.ram:
                        arc = False
                    elif args.arc:
                        arc = True
                    else:
                        arc = archived
                    dev.send_entry(name_bytes, vtype, payload, archived=arc, version=version)
                    print(
                        f"Sent {name_bytes.decode('ascii', 'replace')} (type={vtype}, {len(payload)}B, "
                        f"{'ARC' if arc else 'RAM'}) -> port={dev.port_id} addr={dev.address}"
                    )
    elif args.cmd == "screenshot":
        devs = find_dusb_devices(args.target)
        for dev in devs:
            out = args.out_dir / f"calc_port{dev.port_id}.png"
            dev.screenshot_png(out)
            print(f"Saved {out}")
    elif args.cmd == "key":
        devs = find_dusb_devices(args.target)
        for dev in devs:
            for c in args.codes:
                dev.send_key(int(c, 0))
            print(f"Sent {len(args.codes)} keys -> port={dev.port_id}")


if __name__ == "__main__":
    main()
