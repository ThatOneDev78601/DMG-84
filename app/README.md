# DMG-84 Desktop App (`app/`)

One app for macOS and Windows (**DMG-84 — Desktop Manager & Gateway for TI-84 Plus CE**) that replaces TI Connect CE and `pc/tiboy_relay.py` for **TI-Boy CE (`TIBOYLNK`)** players.

- **Link on one computer.** Plug in two or more TI-84 Plus CE / TI-83 Premium CE calculators and they pair automatically (`4` calculators make two separate cables, `6` make three). Unplugging and replugging preserves each calculator's cable slot.
- **Link online.** Host an 8-letter room code (`ABCD-EFGH`) or join a friend's room over [iroh](https://iroh.computer) encrypted QUIC with recent rooms, lobby chat, ready pings, optional audio chimes, and live RTT/relay quality indicators.
- **Setup Wizard.** Detects connected TI-OS versions, installs the right `arTIfiCE` target (`v2.1` for OS `5.5–5.8.4` or `v3` staged payload for OS `5.8.5`), helps clear Archive space if needed, converts a `.gbc` Pokémon Crystal ROM into TI-Boy AppVars, and installs `TIBOYLNK`, `TIBoyLnk`, and `USBDRVCE`.
- **Save backups, Crystal Inspector & RTC Sync.** Automatically copies saves to `Documents/TI-Boy Link/Saves` (read twice and verified) as both `.8xv` and standard `.sav` files. Displays live & backed-up Pokémon Crystal Trainer Cards, diffs snapshots, syncs the 48-byte MBC3 RTC clock on import/restore, and offers an ask-once prompt to adopt your Crystal trainer name online.
- **Builds manager.** Snapshot calculator states (apps/programs/ROMs/saves) and switch cleanly between setups such as different games or math programs with storage estimates and automatic save backup.
- **Batch file transfer & GitHub updates.** Search, sort, multi-download, or multi-delete calculator variables, drag-and-drop files onto the window, and check/download new GitHub Releases right inside the app.

## Using it

1. Install DMG-84 (`.dmg` on Mac, `.exe` on Windows). Close **TI Connect CE**: only one program can access a calculator at a time.
2. **Windows only:** Windows needs TI's WinUSB driver (`needsDriver` prompt appears if missing; installing TI Connect CE once provides it).
3. On each calculator, launch `TIBOYLNK`, load the game, press `CLEAR`, then **Link Cable → Connect Link Cable**. Head to the Cable Club when both calculators report `Crystal peer ready`.
4. Online: one player clicks **HOST A ROOM** and shares the room code; the other enters it and clicks **JOIN**.

macOS builds are ad-hoc signed (`signingIdentity: "-"`) and not notarized, so Gatekeeper blocks the first launch. On macOS 15 and newer: open the app once, click **Done**, then **System Settings → Privacy & Security → Open Anyway**. On macOS 14 and older: right-click the app and choose **Open**. Or run `xattr -dr com.apple.quarantine /Applications/DMG-84.app`.

## Latency Characteristics

Measured against simulated calculators following `TIBOYLNK` `link-rev16` rules and Pokémon Crystal's serial routines (`core/tests/link_play.rs`, 10 sessions per row):

| Round trip | Trades | 20-turn battles |
|---|---|---|
| up to ~190 ms | 10/10 | 10/10 |
| ~220 ms | 8–9/10 | 0–1/10 |
| 260–310 ms | 10/10 | 0/10 |

TIBOYLNK times out a byte after 3 retries of 100 ms, and Crystal battles commit moves only within ~10 frames (~167 ms) of seeing the peer's move. When P2P hole-punching falls back to a public iroh relay, DMG-84 warns that battles may drop while trades generally succeed.

## Architecture

`core/` is the Rust backend engine, and `src-tauri/` + `ui/` host the Tauri 2 window (plain HTML/CSS/JS with no Node bundler needed):

| File | What it does |
|---|---|
| `core/src/frame.rs` | 16-byte `TBL1` frame codec matching `src/link_ram.asm` |
| `core/src/cable.rs` | Virtual link cable matching calculator ends and rescuing near-timeout frames |
| `core/src/usb.rs` | `nusb` USB device scanner (`0x0451:[0xE008, 0xE001]`, `TIBoyLink` link mode detection) |
| `core/src/dusb.rs` | TI DUSB variable transfer, OS/hardware info, and Archive deletion |
| `core/src/online.rs` | Encrypted iroh QUIC rooms, Argon2 room keys, and lobby chat/pings |
| `core/src/arq.rs` | Low-latency UDP-style datagram ARQ over QUIC for link frames |
| `core/src/save.rs`, `save/` | TI-Boy LZF/raw `.8xv` ↔ `.sav` conversion, Crystal Trainer/Pokedex/gender/RTC inspection |
| `core/src/backup.rs` | Verified backup library and `.sav`/`.8xv` import/export |
| `core/src/crystal_rom.rs` | In-app Pokémon Crystal `.gbc` ROM converter (`AppVar` chunk packer) |
| `core/src/engine/setup.rs` | OS-aware `arTIfiCE v2.1`/`v3` + ROM + bundle setup planner |
| `core/src/engine/builds.rs` | Calculator software profile snapshot, diff preview, and swapper |
| `core/src/update.rs` | `ThatOneDev78601/DMG-84` GitHub Releases checker & verified installer downloader |
| `core/src/engine.rs` | Coordinates USB, link cables, online rooms, backups, builds, setup, and `Snapshot` updates |
| `core/src/sim.rs`, `demo.rs` | Simulated calculators for automated tests and `TIBOY_LINK_DEMO=1` demo mode |

## Building and testing

Needs Rust (`rustup`) and `cargo install tauri-cli --version "^2.13"`:

```sh
cd app
cargo test --locked -p tiboy-link-core --features sim
cargo test --locked -p tiboy-link-core --features sim -- --ignored --nocapture   # real internet tests
TIBOY_LINK_DEMO=1 cargo run -p tiboy-link --features demo
cargo tauri build
```

Opening `ui/index.html#local` (`#online`, `#relay`, `#files`, `#saves`, `#empty`) from a local static web server previews the UI with sample data (`ui/mock.js`).

[`.github/workflows/app.yml`](../.github/workflows/app.yml) runs `cargo test` on macOS and Windows and builds universal `.dmg` + NSIS `.exe` installers on `app-v*` tags.
