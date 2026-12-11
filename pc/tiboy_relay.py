#!/usr/bin/env python3
"""PC USB relay for two TI-84 Plus CE calculators running TIBOYLNK ("TIBoyLink1").

Discovers both calculators exposing the TIBoyLink1 vendor USB interface,
performs the 0x40/0xFF vendor handshake, and relays 16-byte TBL1 Game Boy
serial link frames bidirectionally while logging serial traffic and latency.
"""

import argparse
import queue
import sys
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent
LIBS_DIR = ROOT / "libs"
if LIBS_DIR.exists():
    sys.path.insert(0, str(LIBS_DIR))

import usb.core
import usb.util

try:
    import libusb_package
    BACKEND = libusb_package.get_libusb1_backend()
except Exception:
    BACKEND = None

TI_VID = 0x0451
TI_PIDS = {0xE008, 0xE001}
LINK_IFACE_KEY = "TIBoyLink1"
TBL_MAGIC = b"TBL1"
PKT_SIZE = 16

KIND_NAMES = {
    1: "HELLO",
    2: "SLAVE_RDY",
    3: "MASTER_REQ",
    4: "SLAVE_RSP",
    5: "PING",
    6: "BYE",
    7: "SLAVE_CAN",
}


class CalcEndpoint:
    def __init__(self, idx, dev, ep_in, ep_out, port_path):
        self.idx = idx
        self.dev = dev
        self.ep_in = ep_in
        self.ep_out = ep_out
        self.port_path = port_path
        self.tx_queue = queue.Queue()
        self.alive = True
        self.tx_count = 0
        self.rx_count = 0
        self.serial_count = 0


def _try_open_link_calc(dev, side_hint):
    """Return (ep_in, ep_out, port_path) if dev exposes TIBoyLink1, else None."""
    try:
        prod = usb.util.get_string(dev, dev.iProduct) if dev.iProduct else ""
    except (ValueError, NotImplementedError, usb.core.USBError):
        return None
    if not prod or "TIBoyLink" not in prod:
        return None

    try:
        cfg = dev.get_active_configuration()
    except usb.core.USBError:
        try:
            dev.set_configuration()
            cfg = dev.get_active_configuration()
        except usb.core.USBError:
            return None

    for intf in cfg:
        if intf.bInterfaceClass != 0xFF:
            continue
        is_tiboy = False
        if intf.iInterface:
            try:
                s = usb.util.get_string(dev, intf.iInterface)
                if s and LINK_IFACE_KEY in s:
                    is_tiboy = True
            except (ValueError, usb.core.USBError):
                pass

        if not is_tiboy:
            # Fallback caps probe only on confirmed TIBoyLink product devices
            try:
                resp = bytes(dev.ctrl_transfer(0xC0, 0xFE, 0, 0, 4, timeout=300))
                if resp == TBL_MAGIC:
                    is_tiboy = True
            except usb.core.USBError:
                pass

        if not is_tiboy:
            continue

        ep_in = None
        ep_out = None
        for ep in intf:
            addr = ep.bEndpointAddress
            if addr & 0x80:
                if ep_in is None:
                    ep_in = ep
            else:
                if ep_out is None:
                    ep_out = ep

        if ep_in is None or ep_out is None:
            continue

        try:
            usb.util.claim_interface(dev, intf.bInterfaceNumber)
        except usb.core.USBError:
            return None

        # Vendor handshake 0x40/0xFF wValue=side_hint
        try:
            dev.ctrl_transfer(0x40, 0xFF, side_hint, 0, b"", timeout=500)
        except usb.core.USBError:
            try:
                usb.util.release_interface(dev, intf.bInterfaceNumber)
            except Exception:
                pass
            return None

        port_path = tuple(dev.port_numbers) if dev.port_numbers else (dev.bus, dev.address)
        return (ep_in, ep_out, port_path)

    return None


def find_link_calcs(already_claimed):
    devs = list(usb.core.find(find_all=True, idVendor=TI_VID, backend=BACKEND))
    found = []
    for dev in devs:
        if dev.idProduct not in TI_PIDS:
            continue
        pp = tuple(dev.port_numbers) if dev.port_numbers else (dev.bus, dev.address)
        if pp in already_claimed:
            continue
        # The first calculator clocks Crystal's initial handshake, and
        # the second holds its receive window open.
        side_hint = len(already_claimed) + len(found) + 1
        if side_hint > 2:
            break
        opened = _try_open_link_calc(dev, side_hint)
        if opened is not None:
            found.append((dev, opened[0], opened[1], opened[2]))
    return found


def format_pkt(pkt):
    if len(pkt) >= PKT_SIZE and pkt[:4] == TBL_MAGIC:
        kind = pkt[4]
        seq = pkt[5]
        sb = pkt[6]
        sc = pkt[7]
        kname = KIND_NAMES.get(kind, f"K{kind}")
        detail = f", link-rev={pkt[8]}" if kind == 1 else ""
        if kind == 3:
            detail = f", target-arm={pkt[8]}"
        return kind, seq, sb, sc, f"{kname}(seq={seq}, sb=0x{sb:02X}, sc=0x{sc:02X}{detail})"
    return 0, 0, 0, 0, f"RAW({pkt.hex()})"


def main():
    ap = argparse.ArgumentParser(description="PC USB relay for two TI-84 Plus CE TIBOYLNK sessions")
    ap.add_argument("--wait", type=float, default=300.0, help="Seconds to wait for both calculators (default: 300)")
    ap.add_argument("--log-hello", action="store_true", help="Log HELLO/PING keepalive packets too")
    ap.add_argument("--quiet", action="store_true", help="Only print summary and errors")
    args = ap.parse_args()

    t0 = time.perf_counter()
    print(f"Waiting up to {args.wait:.0f}s for 2 calculators in Link Cable -> Connect...")
    sys.stdout.flush()

    calcs = []
    claimed_ports = set()
    deadline = time.monotonic() + args.wait

    while len(calcs) < 2 and time.monotonic() < deadline:
        newly = find_link_calcs(claimed_ports)
        for dev, ep_in, ep_out, pp in newly:
            idx = len(calcs)
            c = CalcEndpoint(idx, dev, ep_in, ep_out, pp)
            calcs.append(c)
            claimed_ports.add(pp)
            print(f"[{time.perf_counter()-t0:7.3f}s] Connected calc{idx}: port={pp} IN=0x{ep_in.bEndpointAddress:02X} OUT=0x{ep_out.bEndpointAddress:02X}")
            sys.stdout.flush()
            if len(calcs) >= 2:
                break
        if len(calcs) < 2:
            time.sleep(0.15)

    if len(calcs) < 2:
        print(f"Timed out with {len(calcs)} calculator(s) ready.")
        return 1

    print("Both calculators connected! Relaying TBL1 serial frames (Ctrl+C to stop)...")
    sys.stdout.flush()

    stop_event = threading.Event()
    stats_lock = threading.Lock()
    pending_req = {}  # (master_idx, seq) -> timestamp
    rtts_ms = []

    def rx_worker(src: CalcEndpoint, dst: CalcEndpoint):
        while not stop_event.is_set() and src.alive:
            try:
                data = bytes(src.ep_in.read(64, timeout=250))
            except usb.core.USBTimeoutError:
                continue
            except usb.core.USBError as exc:
                print(f"[{time.perf_counter()-t0:7.3f}s] calc{src.idx} RX error: {exc}")
                sys.stdout.flush()
                src.alive = False
                stop_event.set()
                break

            if not data:
                continue
            # Handle concatenated or single 16-byte TBL1 frames cleanly
            pos = 0
            while pos < len(data):
                chunk = data[pos:pos + PKT_SIZE]
                pos += len(chunk)
                now = time.perf_counter()
                kind, seq, _sb, _sc, desc = format_pkt(chunk)
                with stats_lock:
                    src.rx_count += 1
                    if kind in (2, 3, 4, 7):
                        src.serial_count += 1
                    if kind == 3:
                        pending_req[(src.idx, seq)] = now
                    elif kind == 4:
                        req_t = pending_req.pop((dst.idx, seq), None)
                        if req_t is not None:
                            rtts_ms.append((now - req_t) * 1000.0)
                    if kind == 6:
                        print(f"[{now-t0:7.3f}s] calc{src.idx} -> calc{dst.idx}: {desc}")
                        sys.stdout.flush()
                    elif (not args.quiet) and (args.log_hello or kind not in (1, 5)):
                        print(f"[{now-t0:7.3f}s] calc{src.idx} -> calc{dst.idx}: {desc}")
                        sys.stdout.flush()
                dst.tx_queue.put(chunk)

    def tx_worker(dst: CalcEndpoint):
        while not stop_event.is_set() and dst.alive:
            try:
                pkt = dst.tx_queue.get(timeout=0.2)
            except queue.Empty:
                continue
            try:
                dst.ep_out.write(pkt, timeout=500)
                with stats_lock:
                    dst.tx_count += 1
            except usb.core.USBError as exc:
                print(f"[{time.perf_counter()-t0:7.3f}s] calc{dst.idx} TX error: {exc}")
                sys.stdout.flush()
                dst.alive = False
                stop_event.set()
                break

    threads = []
    for src, dst in ((calcs[0], calcs[1]), (calcs[1], calcs[0])):
        t_rx = threading.Thread(target=rx_worker, args=(src, dst), daemon=True)
        t_tx = threading.Thread(target=tx_worker, args=(dst,), daemon=True)
        t_rx.start()
        t_tx.start()
        threads.extend([t_rx, t_tx])

    try:
        while not stop_event.is_set():
            time.sleep(0.25)
    except KeyboardInterrupt:
        print("\nStopping relay...")
        stop_event.set()

    for t in threads:
        t.join(timeout=1.0)

    for c in calcs:
        try:
            usb.util.dispose_resources(c.dev)
        except Exception:
            pass

    print("\n--- Relay Summary ---")
    for c in calcs:
        print(f"calc{c.idx} port={c.port_path}: rx={c.rx_count} pkts ({c.serial_count} serial), tx={c.tx_count} pkts")
    if rtts_ms:
        print(f"Master<->Slave RTT ({len(rtts_ms)} exchanges): avg={sum(rtts_ms)/len(rtts_ms):.2f} ms, min={min(rtts_ms):.2f} ms, max={max(rtts_ms):.2f} ms")
    else:
        print("Master<->Slave RTT: no completed serial exchanges observed.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
