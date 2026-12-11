# TI-Boy CE USB Link Cable (`TIBOYLNK`)

USB Game Boy / Game Boy Color Link Cable support for **TI-Boy CE** on the **TI-84 Plus CE** (and TI-83 Premium CE), enabling two calculators running **Pokémon Crystal** (with independent save files) to battle and trade over USB.

> Based on [ElliotSoftaren/tiboyce-link](https://github.com/ElliotSoftaren/tiboyce-link) and [calc84maniac/tiboyce](https://github.com/calc84maniac/tiboyce) (GPLv3).

---

## Desktop App: TI-Boy Link (macOS & Windows)

[`app/`](app/README.md) holds a desktop app that replaces TI Connect CE and `tiboy_relay.py`:
automatic link cables for any number of calculators on one computer, online rooms for playing
with a friend on another computer, save backups (`.sav` export/import, restore), and file
transfer including one-button TIBOYLNK install. See [app/README.md](app/README.md).

---

## Features

- **Isolated Experimental Build (`TIBOYLNK.8xp` + `TIBoyLnk.8xv`)**
  - Installs alongside standard `TIBOYCE.8xp` / `TIBoyDat.8xv` without overwriting your existing TI-Boy CE installation or `<ROM>SAV` save files.
  - Zero `USBDRVCE` RAM overhead during normal solo play (`USBDRVCE` is only loaded into RAM when you start a link session).
- **Decoupled `"TBL1"` USB Link Protocol**
  - **PC USB Relay (`tiboy_relay.py`)**: Connect two calculators to a PC with standard mini-B USB cables; verified with **Pokémon Crystal Cable Club trades and battles**.
  - **Direct Calc-to-Calc Host/Device Mode (experimental)**: Supports USB Host / Device role negotiation over `USBDRVCE` for mini-A ↔ mini-B OTG connections (tested up to `Crystal peer ready` and entering the battle UI in CEmu + hardware testing; full two-calculator physical mini-A ↔ mini-B regression still pending).
- **Automatic On-Calculator Save Backup (`<ROM>Bk0`)**
  - Before opening any link session, `TIBOYLNK` automatically compresses, archives, and byte-verifies your live save RAM into `<ROM>Bk0` (e.g., `PokemBk0`).
  - If backup creation or verification fails, the link session is refused before any link transfer occurs.
  - Includes a confirmed **Restore Save Backup** option in the Link Cable menu (preserves `<ROM>Bk0` so you can roll back safely after a failed or interrupted session).

---

## Repository Contents (What Goes in This Folder)

```text
.
├── README.md                  # Main project guide (rename GITHUB_README.md -> README.md)
├── docs/
│   └── TECHNICAL_NOTES.md     # Architecture, TBL1 protocol, hooks, rev1-rev16 notes
├── LICENSE.md                 # GPLv3 license (from TI-Boy CE)
├── build_link.bat             # Builds TIBOYLNK.8xp & TIBoyLnk.8xv via WSL spasm-ng
├── requirements.txt           # Python deps for PC relay & DUSB tool (pyusb, libusb-package)
├── pc/
│   ├── tiboy_relay.py         # PC USB relay for two TIBOYLNK calculators
│   └── dusb_tool.py           # Optional CLI DUSB uploader/lister for TI-84 Plus CE
├── release/                   # Prebuilt calculator binaries (for Releases tab / quick install)
│   ├── TIBOYLNK.8xp           # Launcher program (Archive recommended)
│   ├── TIBoyLnk.8xv           # Emulator AppVar (link-rev16, Archive required)
│   └── usbdrvce.8xv           # Required USB driver library (Archive required)
├── src/                       # Modified TI-Boy CE assembly source (from work/link/)
│   ├── tiboyce.asm
│   ├── launcher.asm
│   ├── link.asm               # USBDRVCE loader, Link Cable menu, <ROM>Bk0 backup/restore
│   ├── link_ram.asm           # RAM state, USB descriptors, Z80 serial hooks, frame/USB pump
│   ├── menu.asm               # Pause -> Link Cable menu & No-ROM handling
│   ├── setup.asm              # Safe hardware-mode USB startup & pending op dispatch
│   ├── ports.asm              # SB/SC serial port hooks
│   ├── events.asm             # Serial counter & slave poll hooks
│   ├── vblank.asm             # Per-frame link_pump_frame hook
│   └── ...                    # Remaining TI-Boy CE .asm, font.bin, skins, build.bat/sh
└── tools/                     # Optional CE C test tools (linktest / crystal)
```

*(Do **not** commit personal `.gb`/`.gbc` ROMs, `<ROM>SAV` / `<ROM>Bk0` save AppVars, TI-OS ROM images, or bundled binary `libs/` / `CEdev/` / `ce-src/` archives.)*

---

## Quick Start (Prebuilt Binaries)

### 1. Calculator Setup (Both Calculators)
Using **TI Connect CE** (or `dusb_tool.py`), send these three files to **Archive** on both calculators:
1. `TIBOYLNK.8xp`
2. `TIBoyLnk.8xv`
3. `usbdrvce.8xv` (from `CE-Programming/clibs`)

Keep your own Pokémon Crystal ROM chunks (`Pokem`, `PokemR*`) and independent save file (`PokemSAV`) on each calculator.

### 2. PC Setup (For PC Relay Mode)
Install Python 3.10+ and the USB dependencies:
```bash
pip install pyusb libusb-package
```
> **Important on Windows:** Close **TI Connect CE** before running `tiboy_relay.py` so it does not hold exclusive access to the calculator USB handles.

### 3. Playing Together (PC Relay)
1. Plug both calculators into the PC (direct PC USB ports are more reliable than unpowered hubs/docks).
2. Start the relay on your PC:
   ```bash
   python pc/tiboy_relay.py --wait 600 --log-hello
   ```
3. On **both calculators**, launch `TIBOYLNK` (via `arTIfiCE` / shell) and load **Pokémon Crystal**.
4. Open the TI-Boy pause menu (`CLEAR`) → **`Link Cable`** → **`Connect Link Cable`**.
   - `TIBOYLNK` creates and verifies `PokemBk0` in Archive.
   - Wait until `Status` shows **`Connected (PC/Dev)`** and `Peer` shows **`Crystal peer ready`**.
5. Select **`Resume Game`** on both calculators, walk to the **Pokémon Center 2F Cable Club**, save when prompted, and start a **Battle** or **Trade**.

---

## Direct Mini-A ↔ Mini-B Cable Mode (Experimental)

1. Start `Link Cable → Connect Link Cable` on both calculators with the link cable **unplugged**.
2. Plug the **mini-B** end into one calculator and the **mini-A** end into the other (mini-B ↔ mini-B cannot negotiate USB Host).
3. Wait for **`Crystal peer ready`** on both screens before selecting **`Resume Game`** and entering the Cable Club.

---

## Building from Source

Windows `spasm.exe` crashes on TI-Boy CE's full assembly; use **WSL `spasm-ng`**:

```bash
wsl /mnt/c/Users/masoo/Documents/TIPokemonMods/work/spasm-ng/spasm -E -A -L -DLINK_EXPERIMENTAL '-DVERSION="link-rev16"' tiboyce.asm build/TIBoyLnk.8xv
wsl /mnt/c/Users/masoo/Documents/TIPokemonMods/work/spasm-ng/spasm -E -A -DLINK_EXPERIMENTAL launcher.asm build/TIBOYLNK.8xp
```

Or on Windows with WSL configured, run `build_link.bat`.

To verify the unmodified solo build (`TIBoyDat.8xv`) still compiles cleanly without `-DLINK_EXPERIMENTAL`:
```bash
wsl /mnt/c/Users/masoo/Documents/TIPokemonMods/work/spasm-ng/spasm -E -A -L tiboyce.asm build/TIBoyDat.8xv
```

---

## Known Limitations & Troubleshooting

- **Returning to TI-OS after USB link use:** Exiting `TIBOYLNK` after initializing `USBDRVCE` can leave TI-OS's DUSB interface unavailable to TI Connect CE until you unplug/replug the cable or turn the calculator OFF (`2nd` → `ON`) and back ON (`ON`). If a calculator gets stuck or leaks RAM, holding the rear **`RESET`** pinhole for ~3 seconds clears RAM while preserving all archived programs and saves (`PokemSAV`, `PokemBk0`).
- **Low RAM / launcher allocation (~17 KB):** If TI-OS reports low free RAM, check `2nd → Mem` or reset RAM (Archive stays safe).
- **Mid-battle unplugging:** If a cable is unplugged mid-transfer, Crystal may wait on the link screen. Open the TI-Boy pause menu (`CLEAR`), disconnect or restart the game, and use **`Restore Save Backup`** if you want to revert to `PokemBk0`.
- **Windows `"Device Descriptor Request Failed"` (`VID_0000&PID_0002`):** Unplug the calculator, cycle power (`2nd` → `ON`, then `ON` — or rear `RESET`), and plug directly into a PC USB port.

---

## Credits

- **TI-Boy CE:** [calc84maniac](https://github.com/calc84maniac/tiboyce) (GPLv3)
- **tiboyce-link:** [ElliotSoftaren](https://github.com/ElliotSoftaren/tiboyce-link)
- **USBDRVCE:** [CE-Programming / toolchain](https://github.com/CE-Programming/toolchain)
