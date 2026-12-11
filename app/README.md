# TI-Boy Link (desktop app)

One app for macOS and Windows that replaces both TI Connect CE and `pc/tiboy_relay.py`
for TIBOYLNK players.

- **Link on one computer.** Plug in two calculators and they are linked automatically.
  Four calculators make two separate cables, six make three. A calculator that is
  unplugged and plugged back in gets its place back.
- **Link online.** One player hosts a room and sends the 8-letter room code; the other
  joins with it. Works across the internet, with no server to set up and no ports to open.
- **Save backups.** Every TI-Boy save on a calculator (`PokemSAV` and the like) is copied to
  `Documents/TI-Boy Link/Saves` whenever the calculator is plugged in at its home screen.
  Each backup is read twice and compared, then kept as the exact calculator file (`.8xv`)
  and as a plain `.sav` that other emulators open. Pokémon Crystal backups show the
  trainer, ID, badges and play time. Restore any backup, or import a `.sav` from another
  emulator. Before anything replaces a save, the current one is backed up and the result
  is read back to check it.
- **Files.** Send `.8xp`, `.8xv`, `.8xg` and other variable files (button or drag and drop),
  copy files from the calculator to the computer, and install the three TIBOYLNK files
  with one button.

## Using it

1. Install the app (`.dmg` on Mac, `.exe` on Windows). Quit TI Connect CE: only one
   program can use a calculator at a time.
2. **Windows only:** the calculator needs Windows' USB driver for it. Installing
   TI Connect CE once provides it. The app says so if the driver is missing.
3. On each calculator, start TIBOYLNK, load the game, press CLEAR, then
   **Link Cable → Connect Link Cable**. The LINK tab shows both calculators and the
   cable between them. Head to the Cable Club when both say "Crystal peer ready".
4. Online: one player presses **HOST A ROOM**, the other types the code and presses
   **JOIN**. Each player connects their own calculator as in step 3.

The macOS build is not notarized by Apple. The first time, right-click the app and
choose Open.

## How fast does an online connection need to be?

Measured with simulated calculators that follow TIBOYLNK link-rev16's rules and run
Pokémon Crystal's own link routines (`core/tests/link_play.rs`, 10 sessions per row):

| Round trip | Trades | 20-turn battles |
|---|---|---|
| up to ~190 ms | 10/10 | 10/10 |
| ~220 ms | 8–9/10 | 0–1/10 |
| 260–310 ms | 10/10 | 0/10 |

Most connections inside one country are well under 100 ms. The app shows the round
trip and what it means while you play.

Two limits come from the calculator and the game, not the app:

- TIBOYLNK gives up on a byte after 3 tries of 100 ms and ends the session with a link
  error.
- In battles, Crystal shows its move to the other game for only 10 frames (about 167 ms)
  after it has seen the other move. A delay longer than that makes the two games pick
  different moves.

When neither computer's network allows a direct connection, traffic goes through one of
iroh's relay servers. Measured on the real network, a relay server sometimes holds data
for 150–700 ms. Trades usually survive that and battles usually do not, so the app warns
about it.

## How it works

`core/` is a Rust library with no user interface, and `src-tauri/` + `ui/` is the
window (Tauri 2, plain HTML/CSS/JS).

| File | What it does |
|---|---|
| `core/src/frame.rs` | The 16-byte `TBL1` frame from `src/link_ram.asm`. |
| `core/src/cable.rs` | A virtual link cable with two ends. Passes frames through untouched, remembers a calculator's one-time "ready" announcement until the other end exists, and counts traffic. |
| `core/src/usb.rs` | Finds calculators with `nusb`. A calculator in TIBOYLNK identifies itself as `TIBoyLink`; the OS caches that name, so TI-OS calculators are never sent anything they do not expect. |
| `core/src/online.rs` | Online rooms over [iroh](https://iroh.computer) (encrypted QUIC, direct when possible). The room code is stretched with Argon2 into the host's network key and a password, so the guest can find the host, check it is the real host, and prove it has the code. |
| `core/src/arq.rs` | Sends frames as datagrams, repeating anything unconfirmed every 25 ms, so a lost packet costs 25 ms instead of a stream's growing retransmission timer. |
| `core/src/dusb.rs` | TI's USB file protocol, following the message layouts proven on hardware by `pc/dusb_tool.py`. |
| `core/src/save.rs`, `backup.rs` | TI-Boy's save format (raw or LZF) and the backup library. Crystal offsets come from PKHeX. |
| `core/src/engine.rs` | Ties it together and publishes one snapshot for the window. |
| `core/src/sim.rs`, `demo.rs` | Simulated calculators for tests and for demo mode. |

One more behaviour in `cable.rs`: when a calculator's request has waited nearly 300 ms, the
cable answers it with the byte the other calculator already announced, instead of letting
the session end in a link error. The request still reaches the other calculator.

## Building and testing

Needs Rust (`rustup`) and, for the installers, `cargo install tauri-cli --version "^2.13"`.

```sh
cd app
cargo test -p tiboy-link-core --features sim          # everything with simulated calculators
cargo test -p tiboy-link-core --features sim -- --ignored --nocapture   # also uses the real internet
TIBOY_LINK_DEMO=1 cargo run -p tiboy-link --features demo   # the app with pretend calculators
cargo tauri build                                       # installer for this computer
```

Opening `ui/index.html#local` (or `#online`, `#relay`, `#files`, `#saves`, `#empty`) from a
local web server shows the interface with sample data.

`ci/github-actions.yml` is a GitHub Actions workflow that runs the tests on macOS and Windows
and builds both installers; pushing a tag such as `app-v0.1.0` attaches them to a draft
release. To turn it on, copy it to `.github/workflows/app.yml` in the repository (GitHub only
accepts workflow files from a token with the `workflow` scope, or through its website).

## Not yet tested on real calculators

Everything above was tested against simulated calculators and the real internet, and the
file protocol against a strict simulated TI-OS. None of it has run on a physical TI-84
Plus CE yet, and the Windows version has not been built yet (that happens in the workflow above). The first hardware checks
should be:

1. Plug in one calculator at the home screen: it should appear on the FILES tab with its
   OS version, and its saves should appear on the SAVES tab.
2. Install the TIBOYLNK files from the FILES tab and check that TIBOYLNK starts.
3. Two calculators in Link Cable mode: a trade, then a battle, as with `tiboy_relay.py`.
4. The same over the internet between two computers.

The session's link traffic is written to `link-log.txt` in the app's data folder
(LOG tab → OPEN FULL LINK LOG), in the same style as `tiboy_relay.py`'s output.
