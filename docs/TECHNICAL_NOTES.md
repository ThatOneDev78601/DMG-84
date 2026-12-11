# Technical Architecture & Link-Cable Notes (`link-rev16`)

## 1. Design Overview

A real Game Boy DMG/GBC Link Cable exchanges 8 bits over a shared clock (`SB = $FF01`, `SC = $FF02`) in ~122–244 µs. Two TI-84 Plus CE calculators running a JIT Game Boy emulator cannot stay cycle-locked over USB, so `TIBOYLNK` synchronizes **per serial byte transfer** using fixed 16-byte **`TBL1`** frames over bulk USB endpoints (`0x81` IN, `0x02` OUT), decoupled from the Game Boy serial logic:

```text
Game Boy Z80 (SB/SC)
   │  ports.asm / events.asm
   ▼
RAM Serial Engine (link_ram.asm)
   │  16-byte TBL1 frames (HELLO, SLAVE_RDY, MASTER_REQ, SLAVE_RSP, PING, BYE, SLAVE_CAN)
   ▼
USBDRVCE Non-Blocking Driver (loaded dynamically into RAM from USBDRVCE.8xv)
   ├── PC/Device Mode ──► PC USB Relay (tiboy_relay.py) ──► Second Calculator
   └── Host Mode      ──► Direct Mini-A ↔ Mini-B Peer
```

---

## 2. Modified Files & Responsibilities (`work/link/`)

| File | Role in `LINK_EXPERIMENTAL` |
|---|---|
| `tiboyce.asm` | Gates link build under `LINK_EXPERIMENTAL`; switches target AppVar name to `TIBoyLnk`; includes `link_ram.asm` in RAM and `link.asm` in Flash (`arc_start`). |
| `launcher.asm` | Launches `TIBoyLnk` AppVar when `LINK_EXPERIMENTAL` is defined (leaving `TIBOYCE`/`TIBoyDat` untouched). |
| `link_ram.asm` | Mutable session state (`link_state_start..link_state_end`), 17-entry `USBDRVCE` jump vector table (`link_usb_vecs`), USB descriptors (`TI-Boy Link` / `TIBoyLink` / `TIBoyLink1`), Z80 serial hooks (`link_z80_wait_sc`, `link_z80_poll_slave`), per-frame pump (`link_pump_frame`), and USB transfer pump (`link_pump_usb`). |
| `link.asm` | Dynamic `USBDRVCE.8xv` loader/relocator (`LinkLoadUSBDRVCE`, `LinkUnloadUSBDRVCE`), TI-OS-mode USB initialization (`LinkStartUSB`), `<ROM>Bk0` compressed backup & byte-for-byte verification (`LinkSaveBackupAndVerify`, `LinkRestoreBackup`), `HandleLinkPendingOp`, `LinkCableMenu` callbacks (`ItemDisplayLinkInfo`, `CmdLinkConnect`, `CmdLinkRestore`), USB event and Host enumeration handlers. |
| `ports.asm` | Hooks writes to `SC` (`$FF02`) to dispatch master clock transfers (`$81`) and arm/cancel slave readiness (`$80`). |
| `events.asm` | Hooks `serial_counter_checker` / `serial_slave_checker` to complete master/slave byte exchanges with `link_ram.asm`. |
| `vblank.asm` | Calls `link_pump_frame` inside `parse_menu_keys` (preserving `AF`) to pump USB events, keepalive `HELLO` packets, peer TTL, and unexpected-disconnect overlays. |
| `menu.asm` | Adds `Link Cable` (`LinkCableMenu`, rows `y=55..155`, `ITEM_LINK_INFO` items) and `Restore Save Backup` confirmation flow. |
| `setup.asm` | Refreshes `link_backup_present` (`LinkRefreshBackupFlag`) before `SetCustomHardwareSettings`, routes `RestartExitReason` to `HandleLinkPendingOp`, and adjusts `NoRomMenuLoop` selection index (`8`). |

---

## 3. Why Non-Blocking `USBDRVCE` Is Required

TI-Boy CE runs with custom hardware settings (`di`, `MBASE = $D4`, custom `Stack Protector`, `mpIntEnable = $000C01` with `intTmr3 = 0`). Blocking `usbdrvce` helpers (`usb_Transfer`, `usb_ControlTransfer`, `usb_WaitForEvents`) execute `ei; halt` and depend on `intTmr3`, which would break TI-Boy CE's scheduler and interrupt state.

Instead, `TIBOYLNK`:
1. Loads and relocates `USBDRVCE.8xv` into RAM only when starting a link session.
2. Clears bit 3 (`intTmr3`) of `mpIntEnable` and runs `usb_Init` (`$008D0C`) **in TI-OS hardware mode** (`LinkStartUSB`) *before* `SetCustomHardwareSettings`.
3. Pumps transfers non-blockingly with `usb_HandleEvents`, `usb_PollTransfers`, `usb_ScheduleTransfer`, and `usb_ScheduleControlTransfer`.

---

## 4. `TBL1` 16-Byte Wire Protocol

Each bulk packet is 16 bytes starting with ASCII `"TBL1"` (`0x54 0x42 0x4C 0x31`):

| Byte(s) | Field | Description |
|---|---|---|
| `0..3` | Magic | `"TBL1"` |
| `4` | `kind` | `1=HELLO`, `2=SLAVE_RDY`, `3=MASTER_REQ`, `4=SLAVE_RSP`, `5=PING`, `6=BYE`, `7=SLAVE_CAN` |
| `5` | `seq` | Monotonic sequence number for matching `MASTER_REQ` ↔ `SLAVE_RSP` |
| `6` | `sb` | Game Boy `SB` (`$FF01`) byte |
| `7` | `sc` | Game Boy `SC` (`$FF02`) byte |
| `8..15` | Reserved | Zero-padded |

### PC Relay Discovery (`tiboy_relay.py`)
1. Scans TI USB devices (`VID=0x0451`, `PID in {0xE008, 0xE001}`).
2. Checks `iProduct` contains `"TIBoyLink"` (avoiding control transfers against standard TI-OS DUSB calculators).
3. Claims the `"TIBoyLink1"` vendor interface (`bInterfaceClass == 0xFF`).
4. Sends vendor control handshake `0x40 / 0xFF` (`wValue=1`).
5. Bridges bulk IN (`0x81`) ↔ bulk OUT (`0x02`) between the two calculators.

---

## 5. Save Backup & Verification Flow (`<ROM>Bk0`)

1. Before starting `USBDRVCE`, `HandleLinkPendingOp` switches to TI-OS hardware mode and calls `LinkSaveBackupAndVerify`.
2. `LinkWriteCompressedAppVar` compresses live save RAM `(cram_start, cram_size)` with `lzf_compress` (falling back to uncompressed `comp_type=0` if LZF is not smaller).
3. If `<ROM>Bk0` already exists in Archive with identical bytes, it is kept untouched; otherwise any stale RAM/Archive copy is removed with `DelVarByName` (after `InsertMemSafe` succeeds) and the new copy is archived with `Arc_Unarc_Safe`.
4. `LinkSaveBackupAndVerify` immediately looks up `<ROM>Bk0` in Archive (`nz`), decompresses it via `DecompressFile`, and runs `memcmp` byte-for-byte against `(cram_start)`. Any mismatch aborts the link session with `Backup verify failed!`.
5. `Restore Save Backup` prompts for confirmation, decompresses `<ROM>Bk0` back into `(cram_start)` and `<ROM>SAV`, preserves `<ROM>Bk0`, and restarts emulation cleanly.

---

## 6. Key Fixes Through `link-rev16`

- **Early bring-up:** Preserved `DE` in `ItemDisplayLinkInfo`, moved TI-OS syscalls (`LinkRefreshBackupFlag`) before `SetCustomHardwareSettings`, moved `link_pump_frame` inside `parse_menu_keys`, started `LinkStartUSB` in TI-OS mode before `SetCustomHardwareSettings`, and deleted stale `PokemBk0` via `DelVarByName` before `ConvertMemToFile`.
- **Revisions 6–15:** Resolved role negotiation races, stale slave-arm state, duplicate-response caching, and host enumeration issues (validated full 32-byte config descriptor before `SET_CONFIGURATION`, deferred blocking `SET_CONFIGURATION` into menu pump with OS timer, moved bulk RX/TX requeue out of completion callbacks, bounded host keypad wait).
- **Revision 16:** Preserved and restored `mpKeypadScanMode` across synchronous `SET_CONFIGURATION` (fixing host keypad stuck in mode `01`) and fixed `ItemDisplayLinkInfo` callback index branching for `Peer` and `Backup` lines.
