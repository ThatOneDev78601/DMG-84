// TI-Boy Link window. Everything shown comes from the engine's snapshot; every button
// calls one engine command. Nothing here talks to a calculator directly.

const T = window.__TAURI__ ?? window.__MOCK_TAURI__;
const invoke = (cmd, args) => T.core.invoke(cmd, args);
const $ = (id) => document.getElementById(id);

let snap = null;
let tab = "link";
let lastBytes = new Map();
let busyUntil = new Map();

// ---------- small helpers ---------------------------------------------------------

const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
const kb = (n) => (n >= 1024 * 1024 ? `${(n / 1048576).toFixed(1)} MB` : `${Math.max(1, Math.round(n / 1024))} KB`);
const num = (n) => Number(n).toLocaleString();
const calcName = (port) => `CALC ${snap.calcs.findIndex((c) => c.port === port) + 1}`;
const homeCalcs = () => snap.calcs.filter((c) => !c.linkMode && !c.needsDriver);

function when(secs) {
  const d = new Date(secs * 1000);
  const today = new Date();
  const time = d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  if (d.toDateString() === today.toDateString()) return `Today ${time}`;
  return `${d.toLocaleDateString([], { month: "short", day: "numeric", year: d.getFullYear() === today.getFullYear() ? undefined : "numeric" })} ${time}`;
}

function setHTML(el, html) {
  if (el.__html !== html) {
    el.__html = html;
    el.innerHTML = html;
  }
}

let toastTimer;
function toast(text) {
  const t = $("toast");
  t.textContent = text;
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (t.hidden = true), 7000);
}
$("toast").addEventListener("click", () => ($("toast").hidden = true));

async function run(cmd, args, done) {
  try {
    const result = await invoke(cmd, args);
    if (done) toast(typeof done === "function" ? done(result) : done);
    return result;
  } catch (e) {
    toast(String(e));
    return undefined;
  }
}

// ---------- pixel calculator ----------------------------------------------------------

function calcSvg(lit) {
  const screen = lit ? "var(--ink)" : "var(--lcd-2)";
  const keys = [];
  for (let y = 0; y < 4; y++) for (let x = 0; x < 3; x++) keys.push(`<rect x="${2 + x * 3}" y="${11 + y * 2}" width="2" height="1"/>`);
  return `<svg viewBox="0 0 12 20" shape-rendering="crispEdges" aria-hidden="true">
    <rect x="0" y="0" width="12" height="20" rx="1" fill="var(--ink)"/>
    <rect x="1" y="1" width="10" height="18" fill="var(--lcd-3)"/>
    <rect x="2" y="2" width="8" height="6" fill="${screen}"/>
    ${lit ? `<rect x="3" y="3" width="2" height="1" fill="var(--lcd)"/><rect x="6" y="5" width="3" height="1" fill="var(--lcd)"/>` : ""}
    <g fill="var(--ink)">${keys.join("")}</g>
  </svg>`;
}

function wire(id, connected, busy) {
  return `<svg class="wire ${busy ? "busy" : ""}" viewBox="0 0 200 40" preserveAspectRatio="none" aria-hidden="true">
    <path id="w${id}" class="${connected ? "" : "gap"}" d="M0 20 C 50 20, 60 34, 100 34 S 150 20, 200 20"/>
    ${connected ? `<circle class="spark" r="4" style="offset-path: path('M0 20 C 50 20, 60 34, 100 34 S 150 20, 200 20')"/>
    <circle class="spark back" r="4" style="offset-path: path('M0 20 C 50 20, 60 34, 100 34 S 150 20, 200 20'); animation-delay: -.45s"/>` : ""}
  </svg>`;
}

// ---------- LINK page ------------------------------------------------------------------

function trafficBusy(key, bytes) {
  const now = Date.now();
  if (lastBytes.has(key) && bytes > lastBytes.get(key)) busyUntil.set(key, now + 1500);
  lastBytes.set(key, bytes);
  return (busyUntil.get(key) ?? 0) > now;
}

function endView(end, port, label) {
  if (!port) {
    return `<div class="calc empty">${calcSvg(false)}<span class="who">${label}</span>Plug in a calculator</div>`;
  }
  const state = end.alive ? "Ready" : "Starting…";
  return `<div class="calc">${calcSvg(end.alive)}<span class="who">${calcName(port)}</span>${state}</div>`;
}

function stats(c) {
  if (!c.exchanged) return c.a.alive && c.b.alive ? "Connected. Head to the Cable Club." : "";
  const parts = [`${num(c.exchanged)} bytes swapped`, `${c.averageMs < 1 ? "<1" : Math.round(c.averageMs)} ms each`];
  if (c.retries) parts.push(`${num(c.retries)} repeated`);
  return parts.join(" · ");
}

function revisionWarning(c) {
  const ra = c.a.revision, rb = c.b.revision;
  if (ra != null && rb != null && ra !== rb) {
    return `<div class="error">The two calculators run different versions of TIBOYLNK (link protocol ${ra} and ${rb}). Install the same TIBoyLnk on both from the FILES tab.</div>`;
  }
  return "";
}

function renderLocal() {
  const cables = snap.cables.map((c, n) => {
    const at = (side) => snap.calcs.find((k) => k.plugged?.kind === "cable" && k.plugged.cable === n && k.plugged.side === side)?.port;
    const [pa, pb] = [at("a"), at("b")];
    if (!pa && !pb) return "";
    const connected = c.a.alive && c.b.alive;
    return `${snap.cables.length > 1 ? `<p class="cable-label">CABLE ${n + 1}</p>` : ""}
      <div class="cable">${endView(c.a, pa, "PLAYER 1")}${wire(n, connected, trafficBusy(`c${n}`, c.exchanged))}${endView(c.b, pb, "PLAYER 2")}</div>
      <div class="cable-stats">${esc(stats(c))}</div>${revisionWarning(c)}`;
  }).join("");

  const idle = snap.calcs.filter((c) => !c.plugged);
  const others = idle.map((c) => {
    if (c.needsDriver) return `<p><strong>${calcName(c.port)}</strong> needs a USB driver first. See the FILES tab.</p>`;
    if (c.linkMode) return `<p><strong>${calcName(c.port)}</strong> ${esc(c.error ?? "is connecting…")}</p>`;
    return `<p><strong>${calcName(c.port)}</strong> is at the home screen. Start TIBOYLNK, press CLEAR, then Link Cable → Connect.</p>`;
  }).join("");

  const inRoom = snap.calcs.find((c) => c.plugged?.kind === "online");
  if (!cables && inRoom) {
    setHTML($("local"), `<p class="lead"><strong>${calcName(inRoom.port)}</strong> is linked to the online room.</p>
      <p class="note">Leave the room to link two calculators on this computer instead.</p>
      ${others ? `<div class="other-calcs">${others}</div>` : ""}`);
    return;
  }
  if (!cables) {
    setHTML($("local"), `
      <p class="lead">Link two calculators plugged into this computer.</p>
      <ol class="steps">
        <li>Plug both calculators into this computer with their USB cables.</li>
        <li>On each one, start TIBOYLNK and load your game.</li>
        <li>Press CLEAR, choose Link Cable, then Connect Link Cable.</li>
        <li>When both say "Crystal peer ready", resume and visit the Cable Club.</li>
      </ol>
      ${others ? `<div class="other-calcs">${others}</div>` : ""}`);
    return;
  }
  setHTML($("local"), cables + (others ? `<div class="other-calcs">${others}</div>` : ""));
}

// Limits measured with simulated calculators running Crystal's own link code
// (core/tests/link_play.rs): battles hold up to about 190 ms round trip, trades to about 300.
function verdict(rtt, direct) {
  if (direct === false) {
    return [1, "Your connection goes through a relay server, which sometimes holds data for a moment. Trades usually work. Battles often get out of sync. A different Wi-Fi network or a phone hotspot may connect directly."];
  }
  if (rtt == null) return [0, "Measuring…"];
  if (rtt < 120) return [4, "Great for trades and battles."];
  if (rtt < 190) return [3, "Good for trades and battles. Each step of a battle takes a little longer."];
  if (rtt < 230) return [2, "Trades are fine. Battles may get out of sync."];
  if (rtt < 300) return [2, "Trades only. Battles will get out of sync at this distance."];
  return [1, "Very slow. Trades may fail with a link error."];
}

function renderOnline() {
  const o = snap.online;
  $("online-off").hidden = !!o;
  setHTML($("you-appear"), `Your friend will see you as <strong>${esc(snap.settings.name)}</strong>. Change it in SETTINGS.`);
  if (!o) return setHTML($("online"), "");

  const code = o.code.split("").map((ch) => (ch === "-" ? `<span class="dash">-</span>` : `<span>${esc(ch)}</span>`)).join("");
  const mine = snap.calcs.find((c) => c.plugged?.kind === "online");
  const myEnd = o.role === "host" ? o.cable.a : o.cable.b;
  const theirEnd = o.role === "host" ? o.cable.b : o.cable.a;
  let body = "";
  switch (o.phase) {
    case "starting":
      body = `<p class="center waiting">Getting ready</p>`;
      break;
    case "waiting":
      body = o.role === "host"
        ? `<p class="center">Send this room code to your friend:</p>
           <div class="code" aria-label="Room code ${esc(o.code)}">${code}</div>
           <div class="row"><button class="btn" data-action="copy-code">COPY CODE</button></div>
           <p class="center waiting" style="margin-top:12px">Waiting for your friend</p>`
        : `<div class="code">${code}</div><p class="center waiting">Looking for the room</p>
           <p class="note center">This keeps trying until your friend's room is open.</p>`;
      break;
    case "reconnecting":
      body = `<div class="code">${code}</div><p class="center waiting">Your friend's connection dropped. Waiting for them to come back</p>`;
      break;
    case "failed":
      body = `<div class="error">${esc(o.detail)}</div>`;
      break;
    case "connected": {
      const [bars, text] = verdict(o.rttMs, o.direct);
      const barHtml = [1, 2, 3, 4].map((i) => `<i class="${i <= bars ? "on" : ""}"></i>`).join("");
      const rtt = o.rttMs == null ? "" : `${Math.round(o.rttMs)} ms`;
      const calcLine = !mine
        ? "Plug in your calculator and turn on Link Cable."
        : !myEnd.alive ? "Your calculator is starting its link…"
        : !theirEnd.alive ? "Waiting for your friend's calculator…"
        : o.cable.exchanged ? stats(o.cable) : "Both calculators are linked. Head to the Cable Club.";
      body = `
        <div class="friend"><span class="friend-name">${esc(o.friend ?? "FRIEND")}</span>
          <span class="bars" title="Connection quality">${barHtml}</span><span class="muted">${rtt}${o.direct === false ? " · via relay" : o.direct ? " · direct" : ""}</span></div>
        <p class="verdict">${esc(text)}</p>
        <div class="cable" style="grid-template-columns: 88px 1fr 88px">
          ${endView(myEnd, mine?.port, "YOU")}${wire("net", myEnd.alive && theirEnd.alive, trafficBusy("net", o.cable.exchanged))}
          <div class="calc ${theirEnd.alive ? "" : "empty"}">${calcSvg(theirEnd.alive)}<span class="who">${esc((o.friend ?? "FRIEND").slice(0, 10))}</span>${theirEnd.alive ? "Ready" : "Not yet"}</div>
        </div>
        <p class="cable-stats">${esc(calcLine)}</p>${revisionWarning(o.cable)}`;
      break;
    }
  }
  setHTML($("online"), `${body}<div class="row" style="margin-top:14px"><button class="btn" data-action="leave">LEAVE ROOM</button></div>`);
}

// ---------- SAVES page -----------------------------------------------------------------

function trainerLine(b) {
  const t = b.trainer;
  if (!t) return `<div class="trainer">${esc(b.saveName)} <small>${kb(b.size)} save</small></div>`;
  const badges = Array.from({ length: 8 }, (_, i) => `<i class="${i < Math.min(t.badges, 8) ? "on" : ""}"></i>`).join("");
  return `<div class="trainer">${esc(t.name)} <small>ID ${String(t.id).padStart(5, "0")}</small>
    <small><span class="badges" title="${t.badges} badges">${badges}</span></small></div>`;
}

function renderSaves() {
  const homes = homeCalcs();
  setHTML($("saves-toolbar"), `
    ${homes.map((c) => `<button class="btn primary" data-action="backup" data-port="${esc(c.port)}" ${c.job ? "disabled" : ""}>BACK UP ${calcName(c.port)}</button>`).join("")}
    ${homes.length ? `<button class="btn" data-action="import-sav">IMPORT .SAV…</button>` : ""}
    <span class="toolbar-text">${homes.length ? "" : "Plug in a calculator at its home screen to back it up."}
      ${snap.settings.autoBackup ? "Saves are backed up automatically when a calculator is plugged in." : ""}</span>
    <button class="btn" data-action="reveal" data-what="saves">OPEN FOLDER</button>`);

  if (!snap.backups.length) {
    setHTML($("saves"), `<div class="box"><p class="lead">No backups yet.</p>
      <p>Plug a calculator into this computer while it shows the home screen. Each game's save
      (such as PokemSAV) is copied here twice and checked, then kept as a .sav that other
      emulators can open.</p></div>`);
    return;
  }
  const groups = new Map();
  for (const b of snap.backups) {
    if (!groups.has(b.saveName)) groups.set(b.saveName, []);
    groups.get(b.saveName).push(b);
  }
  let html = "";
  for (const [name, list] of groups) {
    html += `<div class="game-title">${esc(name)}</div>`;
    for (const b of list) {
      const t = b.trainer;
      const facts = [
        `<span>${when(b.savedAt)}</span>`,
        t ? `<span>Played ${t.hours}:${String(t.minutes).padStart(2, "0")}</span>` : "",
        t ? `<span>Party of ${t.party} · ${t.caught} caught</span>` : "",
        b.reason !== "backup" ? `<span class="tag">${b.reason === "before restore" ? "KEPT BEFORE A RESTORE" : esc(b.reason.toUpperCase())}</span>` : "",
      ].join("");
      html += `<div class="card">${trainerLine(b)}
        <div class="actions">
          <button class="btn small" data-action="restore" data-id="${esc(b.id)}" ${homes.length ? "" : "disabled title=\"Plug in a calculator at its home screen\""}>RESTORE</button>
          <button class="btn small" data-action="export" data-id="${esc(b.id)}">EXPORT</button>
          <button class="btn small" data-action="reveal" data-what="${esc(b.id)}">SHOW</button>
        </div>
        <div class="facts">${facts}</div></div>`;
    }
  }
  setHTML($("saves"), html);
}

// ---------- FILES page -----------------------------------------------------------------

// The filled part is the free space. Totals are what a TI-84 Plus CE offers to the user.
function meter(label, free, total) {
  const share = total ? Math.min(100, Math.max(2, (free / total) * 100)) : 0;
  return `<div>${label} ${kb(free)} free<div class="meter" title="Filled part is free space"><i style="width:${share}%"></i></div></div>`;
}

function installBlock(c) {
  const states = {
    installed: ["TI-Boy Link calculator files are installed.", null],
    different: ["Different TI-Boy Link calculator files are installed. Updating keeps every save.", "UPDATE"],
    missing: ["This calculator does not have the TI-Boy Link files (TIBOYLNK, TIBoyLnk, USBDRVCE) yet.", "INSTALL"],
  };
  const [text, button] = states[c.bundle] ?? ["Checking…", null];
  return `<div class="install"><p>${text}</p>${button ? `<button class="btn primary" data-action="install" data-port="${esc(c.port)}" ${c.job ? "disabled" : ""}>${button}</button>` : ""}</div>`;
}

function progress(job) {
  if (!job) return "";
  const pct = job.total ? Math.round((job.done / job.total) * 100) : null;
  return `<p>${esc(job.label)}${pct != null ? ` · ${pct}%` : "…"}</p>
    <div class="progress ${pct == null ? "unknown" : ""}"><i style="width:${pct ?? 30}%"></i></div>`;
}

function renderFiles() {
  if (!snap.calcs.length) {
    setHTML($("files"), `<div class="box"><p class="lead">No calculator is plugged in.</p>
      <p>Connect a TI-84 Plus CE with its USB cable and leave it at the home screen.
      You can then send programs and AppVars, copy files to this computer, and install the
      TI-Boy Link files. TI Connect CE is not needed, and it should stay closed while this app is open.</p></div>`);
    return;
  }
  setHTML($("files"), snap.calcs.map((c) => {
    const title = `<h3>${calcName(c.port)}${c.model ? ` · ${esc(c.model)}` : ""}</h3>`;
    if (c.needsDriver) {
      return `<div class="box calc-card">${title}<p>Windows has no USB driver for this calculator yet.
        Install TI Connect CE once (it adds the driver), then quit it and replug the calculator.</p></div>`;
    }
    if (c.linkMode) {
      return `<div class="box calc-card">${title}<p class="muted">In Link Cable mode. To send or receive files, quit TI-Boy to the home screen.</p></div>`;
    }
    const rows = c.files.slice().sort((a, b) => a.name.localeCompare(b.name)).map((f) => `
      <tr><td>${esc(f.name)}</td><td>${esc(f.kind)}${f.isSave ? " (save)" : ""}</td>
      <td class="num">${kb(f.size)}</td><td>${f.archived ? "Archive" : "RAM"}</td>
      <td class="num"><button class="btn small" data-action="receive" data-port="${esc(c.port)}" data-index="${f.index}" data-name="${esc(f.name)}" data-kind="${esc(f.kind)}" ${c.job ? "disabled" : ""}>SAVE TO COMPUTER</button></td></tr>`).join("");
    return `<div class="box calc-card">
      <div class="calc-head"><div>${title}<span class="muted">${c.os ? `OS ${esc(c.os)}` : "Reading…"}</span></div>
        ${c.os ? `<div class="meters">${meter("RAM", c.freeRam, 154000)}${meter("Archive", c.freeArchive, 3000000)}</div>` : ""}
        <div style="margin-left:auto" class="row">
          <button class="btn" data-action="send" data-port="${esc(c.port)}" ${c.job ? "disabled" : ""}>SEND FILES…</button>
          <button class="btn" data-action="refresh" data-port="${esc(c.port)}" ${c.job ? "disabled" : ""}>REFRESH</button>
        </div></div>
      ${progress(c.job)}
      ${c.error ? `<div class="error">${esc(c.error)}</div>` : ""}
      ${c.bundle ? installBlock(c) : ""}
      <div class="drop">Drop .8xp, .8xv or .8xg files anywhere on this window to send them${homeCalcs().length > 1 ? ` (you will be asked which calculator)` : ""}.</div>
      ${c.files.length ? `<table class="filelist"><thead><tr><th>NAME</th><th>TYPE</th><th>SIZE</th><th>WHERE</th><th></th></tr></thead><tbody>${rows}</tbody></table>` : ""}
    </div>`;
  }).join(""));
}

// ---------- LOG page and the frame around everything ---------------------------------

function renderLog() {
  const el = $("log");
  const atEnd = el.parentElement.scrollTop + el.parentElement.clientHeight >= el.parentElement.scrollHeight - 30;
  setHTML(el, snap.log.map((l) => `<li>${esc(l)}</li>`).join("") || `<li class="muted">Nothing yet.</li>`);
  if (atEnd) el.parentElement.scrollTop = el.parentElement.scrollHeight;
}

function renderFrame() {
  const n = snap.calcs.length;
  $("calc-count").textContent = snap.usbError ? "USB problem" : n ? `${n} calculator${n > 1 ? "s" : ""}` : "No calculators";
  const linked = snap.cables.some((c) => c.a.alive && c.b.alive) || (snap.online?.cable.a.alive && snap.online?.cable.b.alive);
  const moving = [...busyUntil.values()].some((t) => t > Date.now());
  $("led").className = `led ${linked ? "on" : ""} ${moving ? "flicker" : ""}`;
}

function render() {
  if (!snap) return;
  renderFrame();
  renderLocal();
  renderOnline();
  renderSaves();
  renderFiles();
  renderLog();
}

// ---------- dialogs ----------------------------------------------------------------------

function dialog(title, bodyHtml, buttons) {
  return new Promise((resolve) => {
    const d = $("dialog");
    $("dialog-title").textContent = title;
    $("dialog-body").innerHTML = bodyHtml;
    $("dialog-buttons").innerHTML = buttons
      .map((b, i) => `<button class="btn ${b.primary ? "primary" : ""}" value="${i}">${esc(b.label)}</button>`)
      .join("");
    d.onclose = () => resolve(d.returnValue === "" ? null : buttons[Number(d.returnValue)]?.value ?? null);
    d.returnValue = "";
    d.showModal();
    d.querySelector(".btn.primary")?.focus();
  });
}

const confirm = (title, text, yes) =>
  dialog(title, `<p>${text}</p>`, [{ label: "CANCEL", value: false }, { label: yes, value: true, primary: true }]);

async function pickCalc(verb) {
  const homes = homeCalcs();
  if (homes.length === 0) {
    toast("Plug in a calculator at its home screen first.");
    return null;
  }
  if (homes.length === 1) return homes[0].port;
  const choices = homes.map((c) => ({ label: `${calcName(c.port)}${c.model ? ` · ${c.model}` : ""}`, value: c.port }));
  return dialog(`${verb} WHICH CALCULATOR?`, "", [{ label: "CANCEL", value: null }, ...choices]);
}

async function openSettings() {
  const s = snap.settings;
  const result = await dialog("SETTINGS", `
    <label class="field"><span>Your name, shown to friends online (up to 10 letters)</span>
      <input id="set-name" maxlength="10" value="${esc(s.name)}"></label>
    <label class="check"><input type="checkbox" id="set-auto" ${s.autoBackup ? "checked" : ""}>
      <span>Back up saves automatically whenever a calculator is plugged in at its home screen</span></label>
    <p class="credits">TI-Boy Link 0.1.0. Uses TI-Boy CE by calc84maniac and the TIBOYLNK link build.
    Online rooms use iroh's free public servers to find each other; game data is end-to-end encrypted.
    Fonts: Press Start 2P and VT323 (SIL Open Font License).</p>`,
    [{ label: "CANCEL", value: false }, { label: "SAVE", value: true, primary: true }]);
  if (!result) return;
  await run("set_settings", { settings: { name: $("set-name").value, autoBackup: $("set-auto").checked } }, "Settings saved.");
}

function openHelp() {
  dialog("HELP", `
    <h3>LINK ON ONE COMPUTER</h3>
    <ol class="help-list">
      <li>Plug in both calculators. Keep TI Connect CE closed.</li>
      <li>On each: start TIBOYLNK, load the game, press CLEAR → Link Cable → Connect Link Cable.</li>
      <li>Wait for "Crystal peer ready" on both, resume, and go to the Cable Club upstairs in a Pokémon Center.</li>
    </ol>
    <h3>LINK ONLINE</h3>
    <ol class="help-list">
      <li>One player chooses HOST A ROOM and sends the room code. The other types it and chooses JOIN.</li>
      <li>Each player turns on Link Cable on their own calculator, as above.</li>
      <li>The bars show if your connection is good enough for battles. Trades work on slower connections too.</li>
    </ol>
    <h3>SAVES</h3>
    <p>Saves are copied to your Documents folder (TI-Boy Link / Saves) as .sav files. RESTORE
    always backs up the calculator's current save first, then reads the result back to check it.</p>
    <h3>IF SOMETHING GOES WRONG</h3>
    <p>If the computer stops seeing a calculator after link play, unplug it, turn it off
    (2nd, ON) and on again, and plug it back in. TIBOYLNK also keeps its own backup on the
    calculator (Link Cable → Restore Save Backup).</p>`,
    [{ label: "OK", value: true, primary: true }]);
}

// ---------- actions ----------------------------------------------------------------------

const SEND_TYPES = [{ name: "Calculator files", extensions: ["8xp", "8xv", "8xg", "8xl", "8xm", "8xs", "8xy", "8xn", "8xi", "8ca", "8ci"] }];

async function sendPaths(paths, port) {
  port = port ?? (await pickCalc("SEND TO"));
  if (!port || !paths?.length) return;
  await run("send_files", { port, paths }, (n) => `Sent ${n} file${n === 1 ? "" : "s"} to ${calcName(port)}.`);
}

const actions = {
  host: () => run("host"),
  leave: () => run("leave"),
  "copy-code": async () => {
    try {
      await navigator.clipboard.writeText(snap.online.code);
      toast("Room code copied. Send it to your friend.");
    } catch {
      toast(`Room code: ${snap.online.code}`);
    }
  },
  settings: openSettings,
  help: openHelp,
  reveal: (el) => run("reveal", { what: el.dataset.what }),
  refresh: (el) => run("refresh", { port: el.dataset.port }),
  backup: (el) =>
    run("backup", { port: el.dataset.port }, (n) => (n ? `Backed up ${n} new save${n === 1 ? "" : "s"}.` : "Nothing new: the saves match earlier backups.")),
  install: async (el) => {
    const port = el.dataset.port;
    const ok = await confirm("INSTALL TI-BOY LINK",
      `This sends TIBOYLNK, TIBoyLnk and USBDRVCE to the Archive of ${calcName(port)}. Saves and games are not touched. It needs about 61 KB of Archive space.`,
      "INSTALL");
    if (ok) run("install", { port }, `TI-Boy Link files installed on ${calcName(port)}.`);
  },
  send: async (el) => {
    const paths = await T.dialog.open({ multiple: true, filters: SEND_TYPES, title: "Send to the calculator" });
    if (paths) sendPaths(Array.isArray(paths) ? paths : [paths], el.dataset.port);
  },
  receive: async (el) => {
    const ext = { Program: "8xp", AppVar: "8xv", List: "8xl", Matrix: "8xm", String: "8xs", Picture: "8xi", Image: "8ca", Group: "8xg" }[el.dataset.kind] ?? "8xv";
    const path = await T.dialog.save({ defaultPath: `${el.dataset.name}.${ext}`, title: "Save the file on this computer" });
    if (path) run("receive", { port: el.dataset.port, index: Number(el.dataset.index), path }, `Saved ${el.dataset.name}.`);
  },
  export: async (el) => {
    const b = snap.backups.find((x) => x.id === el.dataset.id);
    const base = `${b.trainer?.name ?? b.saveName} ${new Date(b.savedAt * 1000).toISOString().slice(0, 10)}`;
    const path = await T.dialog.save({
      defaultPath: `${base}.sav`,
      title: "Export the save",
      filters: [{ name: "Emulator save", extensions: ["sav"] }, { name: "Calculator file", extensions: ["8xv"] }],
    });
    if (path) run("export", { id: b.id, path }, "Exported.");
  },
  restore: async (el) => {
    const b = snap.backups.find((x) => x.id === el.dataset.id);
    const port = await pickCalc("RESTORE TO");
    if (!port) return;
    const who = b.trainer ? `${b.trainer.name}'s save from ${when(b.savedAt)}` : `the save from ${when(b.savedAt)}`;
    const ok = await confirm("RESTORE THIS SAVE?",
      `This puts ${esc(who)} on ${calcName(port)} as ${esc(b.saveName)}. The save on the calculator now is backed up first, so you can switch back.`,
      "RESTORE");
    if (ok) run("restore", { port, id: b.id }, `Restored. Load the game and choose CONTINUE.`);
  },
  "import-sav": async () => {
    const file = await T.dialog.open({ multiple: false, filters: [{ name: "Game Boy save", extensions: ["sav", "srm"] }], title: "Choose a .sav file" });
    if (!file) return;
    const port = await pickCalc("IMPORT TO");
    if (!port) return;
    const saves = snap.calcs.find((c) => c.port === port).files.filter((f) => f.isSave);
    if (!saves.length) return toast(`${calcName(port)} has no game save yet. Play the game once first so it creates one.`);
    const target = saves.length === 1 ? saves[0].name
      : await dialog("WHICH GAME?", "", [{ label: "CANCEL", value: null }, ...saves.map((s) => ({ label: s.name, value: s.name }))]);
    if (!target) return;
    const ok = await confirm("IMPORT THIS SAVE?",
      `This replaces ${esc(target)} on ${calcName(port)}. The save there now is backed up first.`, "IMPORT");
    if (ok) run("import_sav", { port, path: file, target }, "Imported. Load the game and choose CONTINUE.");
  },
};

document.addEventListener("click", (e) => {
  const el = e.target.closest("[data-action]");
  if (el && !el.disabled && actions[el.dataset.action]) {
    e.preventDefault();
    actions[el.dataset.action](el);
  }
  const t = e.target.closest("[data-tab]");
  if (t) showTab(t.dataset.tab);
});

function showTab(name) {
  tab = name;
  for (const b of document.querySelectorAll("[data-tab]")) b.setAttribute("aria-selected", String(b.dataset.tab === name));
  for (const p of document.querySelectorAll(".page")) p.hidden = p.id !== `page-${name}`;
}

document.addEventListener("keydown", (e) => {
  if ((e.metaKey || e.ctrlKey) && ["1", "2", "3", "4"].includes(e.key)) {
    showTab(["link", "saves", "files", "log"][Number(e.key) - 1]);
    e.preventDefault();
  }
});

$("join-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const code = $("join-code").value.trim();
  if (!code) return $("join-code").focus();
  if ((await run("join", { code })) !== undefined) $("join-code").value = "";
});

// ---------- start --------------------------------------------------------------------------

async function start() {
  snap = await invoke("snapshot");
  render();
  await T.event.listen("snapshot", (e) => {
    snap = e.payload;
    render();
  });
  await T.event.listen("confirm-close", async () => {
    const ok = await confirm("QUIT TI-BOY LINK?",
      "A link cable or file transfer is running. Quitting now cuts it off, and a game in the middle of a trade or battle will show a link error.",
      "QUIT");
    if (ok) invoke("quit");
  });
  T.webview?.getCurrentWebview().onDragDropEvent((e) => {
    const type = e.payload.type;
    document.body.classList.toggle("dragging", type === "over" || type === "enter");
    if (type === "drop") {
      showTab("files");
      sendPaths(e.payload.paths);
    }
  });
  setInterval(renderFrame, 500);
}

start();
