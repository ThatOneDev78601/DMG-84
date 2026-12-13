# DMG-84 — Desktop Manager & Gateway for TI-84 Plus CE

> Link cables, save backups, Crystal trainer cards, OS-aware setup, build swapping, and file transfer for **TI-Boy CE (`TIBOYLNK`)** on the **TI-84 Plus CE family**.

Based on [ElliotSoftaren/tiboyce-link](https://github.com/ElliotSoftaren/tiboyce-link) and [calc84maniac/tiboyce](https://github.com/calc84maniac/tiboyce) (**GPLv3**).

---

## Supported Calculators

- **Supported (eZ80 CE family):** **TI-84 Plus CE**, **TI-84 Plus CE Python**, **TI-84 Plus CE-T**, and **TI-83 Premium CE** (all hardware revisions).
- **Unsupported (Z80 models):** Original **TI-84 Plus**, **TI-84 Plus Silver Edition**, and **TI-84 Plus C Silver Edition** use the older Z80 architecture and cannot run TI-Boy CE, `USBDRVCE`, `arTIfiCE`, or `TIBOYLNK`.

---

## What DMG-84 Does

- **One-Computer USB Link Cable:** Plug in two or more calculators over USB (`TIBOYLNK` → `CLEAR` → `Link Cable` → `Connect Link Cable`) and they pair automatically—no CLI script needed. Supports multiple simultaneous pairs (`4` calculators = `2` links) and preserves slots across replugs.
- **Encrypted Online Link Rooms (P2P + Relay):** Click **HOST A ROOM** to generate a short room code (`ABCD-EFGH`), or **JOIN** a friend's room over [iroh](https://iroh.computer) QUIC (`recent rooms`, lobby chat, ready pings, audio chime toggle, live RTT/relay quality verdict, and late-frame rescue).
- **Setup Wizard (`arTIfiCE` + Pokémon Crystal ROM Packager):** Automatically detects the plugged-in calculator's TI-OS version, installs the matching `arTIfiCE` target (`v2.1` for OS `5.5–5.8.4` or `v3` staged trigger for OS `5.8.5`), checks Archive space with cleanup suggestions, converts a user-supplied `.gbc` Crystal ROM directly into TI-Boy AppVars, and installs `TIBOYLNK` (`TIBOYLNK.8xp`, `TIBoyLnk.8xv`, `USBDRVCE.8xv`).
- **Save Vault, Crystal Inspector & RTC Clock Sync:** Automatically reads saves twice at the home screen and archives `.8xv` + plain `.sav` copies in `Documents/TI-Boy Link/Saves`. Displays a Pokémon Crystal **Full Trainer Card** (badges, Pokedex, money, party sprites, gender-matched trainer sprite), lets you inspect/diff/annotate backups, and syncs the 48-byte MBC3 RTC clock on `.sav` import or restore.
- **Calculator Builds Manager:** Snapshot and swap entire calculator software profiles (e.g., *Crystal Setup* vs *Math & Science*) while estimating Archive/RAM usage and backing up live saves before switching.
- **Batch Calculator File Browser & Drag-and-Drop:** Browse Archive/RAM variables, search/sort/select multiple files to download or delete, and send `.8xp`/`.8xv`/`.8xg` bundles by button or drag-and-drop.
- **Built-in GitHub Update Checker:** Checks `ThatOneDev78601/DMG-84` GitHub Releases on launch and in **Settings**, downloads the matching installer for your OS with SHA-256 verification, and launches it cleanly.

---

## Quick Start

1. **Install DMG-84** from [Releases](https://github.com/ThatOneDev78601/DMG-84/releases) (Windows `.exe` installer or macOS `.dmg`).
   - **macOS first launch:** builds are not Apple-notarized, so macOS blocks the first open. On **macOS 15 Sequoia and newer**, open DMG-84 once, click **Done**, then go to **System Settings → Privacy & Security** and click **Open Anyway** (right-click → **Open** no longer skips this on macOS 15). On macOS 14 and older, right-click the app → **Open**. Terminal alternative: `xattr -dr com.apple.quarantine /Applications/DMG-84.app`.
   - **Windows driver note:** Close **TI Connect CE** whenever using DMG-84 so both apps don't fight for USB access. If Windows reports a missing driver on a fresh PC, installing TI Connect CE once provides TI's WinUSB driver.
2. **Set up your calculator:** Open **FILES → Run setup** (or follow the first-run wizard) with your calculator plugged in at the TI-OS home screen.
3. **Play together:**
   - Start **`TIBOYLNK`** on each calculator, load Pokémon Crystal, and open `CLEAR` → **`Link Cable`** → **`Connect Link Cable`**.
   - On one PC, both calculators appear linked on the **LINK** tab; online, one player hosts a room code and the other joins.
   - Wait for **`Crystal peer ready`** on both screens, resume the game, and head to the **Pokémon Center 2F Cable Club**.

---

## Legacy CLI Tools & Direct OTG Mode

The standalone tools used during `TIBOYLNK` protocol bring-up remain in [`pc/`](pc/) and [`release/`](release/):

- **Standalone Python relay:** `pip install -r requirements.txt` (`pyusb`, `libusb-package`), close TI Connect CE, and run `python pc/tiboy_relay.py --wait 600 --log-hello`.
- **CLI DUSB uploader:** `python pc/dusb_tool.py`
- **Direct Mini-A ↔ Mini-B OTG mode (experimental):** Start `Connect Link Cable` on both calculators unplugged, then connect a mini-B ↔ mini-A OTG cable between them.

---

## Repository Layout

```text
.
├── .github/workflows/app.yml  # CI tests (macOS & Windows) + tagged release installer builds
├── app/                       # DMG-84 desktop application (Tauri 2 + Rust + plain HTML/CSS/JS)
│   ├── core/                  # USB/DUSB, cable relay, online rooms, saves, setups, builds, updater
│   ├── src-tauri/             # Tauri desktop host & installer bundling
│   └── ui/                    # Retro Game Boy-inspired frontend (zero npm runtime deps)
├── docs/
│   └── TECHNICAL_NOTES.md     # TBL1 protocol framing, emulator hooks, link revisions
├── pc/                        # Legacy Python USB relay & DUSB CLI tools
├── release/                   # Bundled TIBOYLNK.8xp, TIBoyLnk.8xv, usbdrvce.8xv & arTIfiCE payloads
├── src/                       # Modified TI-Boy CE Z80/eZ80 assembly source (TIBOYLNK link build)
└── tools/                     # Optional CE C link diagnostic tools
```

---

## Building from Source

### Desktop App (`app/`)

Requires [Rust](https://rustup.rs/) (`stable`) and, for installers, `cargo install tauri-cli --version "^2.13"`:

```sh
cd app
cargo test --locked -p tiboy-link-core --features sim
TIBOY_LINK_DEMO=1 cargo run -p tiboy-link --features demo   # run with simulated calculators
cargo tauri build                                            # build Windows .exe / macOS .dmg installer
```

### On-Calculator Assembly (`src/`)

Windows `spasm.exe` crashes on TI-Boy CE's full assembly; build `TIBOYLNK` using WSL `spasm-ng`:

```bash
wsl spasm -E -A -L -DLINK_EXPERIMENTAL '-DVERSION="link-rev16"' src/tiboyce.asm src/build/TIBoyLnk.8xv
wsl spasm -E -A -DLINK_EXPERIMENTAL src/launcher.asm src/build/TIBOYLNK.8xp
```

---

## Troubleshooting

- **Returning to TI Connect CE after Link Play:** After `TIBOYLNK` loads `USBDRVCE`, unplug the cable, turn the calculator OFF (`2nd` → `ON`) and back ON (`ON`), then replug.
- **Calculator save safety:** Before entering a Link Cable session, `TIBOYLNK` creates and byte-verifies an archived backup (`<ROM>Bk0`, e.g. `PokemBk0`) you can restore in `CLEAR → Link Cable → Restore Save Backup`. DMG-84 also auto-backs up saves before any restore or `.sav` import.
- **Slow online battle warning:** Online trades handle 250–300+ ms latency, while live battles require fast direct connections (~under 190 ms RTT). DMG-84 warns when traffic falls back to a public iroh relay.

---

## Credits & License

- **TI-Boy CE:** [calc84maniac](https://github.com/calc84maniac/tiboyce) (**GPLv3**)
- **tiboyce-link:** [ElliotSoftaren](https://github.com/ElliotSoftaren/tiboyce-link)
- **USBDRVCE:** [CE-Programming / toolchain](https://github.com/CE-Programming/toolchain)
- **arTIfiCE (`v2.1` & `v3`):** YvanTT
- **Fonts:** *Press Start 2P* & *VT323* (SIL Open Font License)
- **Online transport:** [iroh](https://iroh.computer) (encrypted QUIC + PKHeX Crystal save offsets reference; optional Crystal party sprites fetched via PokeAPI)

Licensed under **GPL-3.0-only** — see [LICENSE.md](LICENSE.md).
