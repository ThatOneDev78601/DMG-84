// DMG-84 window. Everything shown comes from the engine's snapshot; every button
// calls one engine command. Nothing here talks to a calculator directly.

import { createSetupWizard } from "./setup.js";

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

function pcSvg(lit) {
  const screen = lit ? "var(--ink)" : "var(--lcd-2)";
  return `<svg viewBox="0 0 16 20" shape-rendering="crispEdges" aria-hidden="true">
    <rect x="1" y="2" width="14" height="11" rx="1" fill="var(--ink)"/>
    <rect x="2" y="3" width="12" height="9" fill="var(--lcd-3)"/>
    <rect x="3" y="4" width="10" height="7" fill="${screen}"/>
    ${lit ? `<rect x="4" y="5" width="3" height="1" fill="var(--lcd)"/><rect x="8" y="5" width="3" height="1" fill="var(--lcd)"/><rect x="4" y="7" width="6" height="1" fill="var(--lcd)"/><rect x="12" y="11" width="1" height="1" fill="var(--lcd)"/>` : ""}
    <rect x="6" y="13" width="4" height="2" fill="var(--ink)"/>
    <rect x="7" y="13" width="2" height="2" fill="var(--lcd-3)"/>
    <rect x="1" y="15" width="14" height="4" rx="1" fill="var(--ink)"/>
    <rect x="2" y="16" width="12" height="2" fill="var(--lcd-3)"/>
    <rect x="10" y="16" width="3" height="1" fill="var(--ink)"/>
    <rect x="3" y="16" width="1" height="1" fill="${lit ? "var(--lcd)" : "var(--ink)"}"/>
  </svg>`;
}

const setup = createSetupWizard({
  getSnapshot: () => snap, invoke, openFile: (options) => T.dialog.open(options),
  calcName, calcSvg, pcSvg, wire, progress, setHTML, esc, showTab,
});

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
  const parts = [];
  if (c.exchanged) {
    parts.push(`${num(c.exchanged)} bytes swapped`, `${c.averageMs < 1 ? "<1" : Math.round(c.averageMs)} ms each`);
  }
  if (c.retries) parts.push(`${num(c.retries)} repeated`);
  if (c.rescued > 0) parts.push(`${num(c.rescued)} rescued`);
  if (c.worstMs > 0) parts.push(`${Math.round(c.worstMs)} ms worst`);
  return parts.join(" · ") || (c.a.alive && c.b.alive ? "Connected. Head to the Cable Club." : "");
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

function renderRecentRooms() {
  const rooms = snap.settings.recentRooms ?? [];
  const list = $("recent-rooms");
  list.hidden = !rooms.length;
  setHTML(list, rooms.length ? `<h3>RECENT ROOMS</h3><ul>${rooms.map((room) => {
    const action = room.role === "host" ? "Reopen" : "Rejoin";
    const key = `data-code="${esc(room.code)}" data-role="${esc(room.role)}"`;
    return `<li><button class="btn recent-room" type="button" data-action="use-recent-room" ${key}>
      <span>${esc(room.friend ?? "Room")} <small>${esc(room.code)}</small></span><strong>${action}</strong>
      </button><button class="btn icon-button" type="button" data-action="remove-recent-room" ${key}
        aria-label="Remove ${esc(room.code)} from recent rooms" title="Remove from recent rooms"><span class="file-trash-icon" aria-hidden="true"></span></button></li>`;
  }).join("")}</ul>` : "");
}

let lobbyRoom = "";
function renderLobby(o) {
  const scope = o ? `${o.role}:${o.code}` : "";
  if (scope !== lobbyRoom) {
    lobbyRoom = scope;
    $("lobby-text").value = "";
  }
  const connected = o?.phase === "connected";
  $("online-lobby").hidden = !connected;
  const ready = connected && o.lobby === "ready";
  $("lobby-chat").hidden = !ready;
  const status = $("lobby-status");
  status.hidden = ready;
  status.textContent = !connected ? "" : o.lobby === "connecting"
    ? "Connecting room chat…" : "Room chat is unavailable with this peer.";
  if (!ready) return;
  const list = $("lobby-messages");
  const stickToEnd = list.scrollHeight - list.clientHeight - list.scrollTop < 20;
  const messages = o.messages ?? [];
  list.hidden = !messages.length;
  setHTML(list, messages.map((m) => `<li class="${m.kind === "ping" ? "lobby-ping" : ""}">
    <strong>${m.incoming ? esc(m.sender) : "You"}</strong> <span>${esc(m.text)}</span></li>`).join(""));
  if (stickToEnd) list.scrollTop = list.scrollHeight;
}

let chimeAudio;
function unlockChime() {
  try {
    chimeAudio ??= new AudioContext();
    if (chimeAudio.state === "suspended") void chimeAudio.resume().catch(() => {});
  } catch {
    // Audio can be disabled by the webview or OS.
  }
}

let lastOnline = {};
function updateChime(o) {
  const connected = o?.phase === "connected";
  const key = connected ? `${o.role}:${o.code}` : "";
  const ready = connected && o.cable.a.alive && o.cable.b.alive;
  const lastPing = connected ? (o.messages ?? []).findLast((m) => m.incoming && m.kind === "ping")?.id ?? 0 : 0;
  const sameRoom = connected && key === lastOnline.key;
  const sameConnection = sameRoom && o.connectionId === lastOnline.connectionId;
  const ping = lastPing > (sameRoom && o.friend === lastOnline.friend ? lastOnline.lastPing : 0);
  const shouldRing = connected && (!sameConnection || (ready && !lastOnline.ready) || ping);
  lastOnline = { key, ready, lastPing, connectionId: o?.connectionId, friend: o?.friend };
  if (!snap.settings.soundChime || !shouldRing || chimeAudio?.state !== "running") return;
  const start = chimeAudio.currentTime;
  const envelope = chimeAudio.createGain();
  envelope.connect(chimeAudio.destination);
  envelope.gain.setValueAtTime(0.001, start);
  envelope.gain.linearRampToValueAtTime(0.055, start + 0.012);
  envelope.gain.exponentialRampToValueAtTime(0.001, start + 0.23);
  const tone = chimeAudio.createOscillator();
  tone.type = "square";
  tone.frequency.setValueAtTime(523.25, start);
  tone.frequency.setValueAtTime(783.99, start + 0.09);
  tone.connect(envelope);
  tone.start(start);
  tone.stop(start + 0.24);
  tone.onended = () => envelope.disconnect();
}

function cleanSuggestedTrainerName(raw) {
  // Crystal Gen 2 text decoding turns unknown/terminator tiles into '·' or '?'.
  const cleaned = (raw ?? "").replace(/[·?]/g, "").replace(/\s+/g, " ").trim().slice(0, 10).trim();
  if (!cleaned || cleaned.toUpperCase() === "PLAYER") return null;
  if (cleaned.length >= 2 && /^(.)\1+$/u.test(cleaned)) return null;
  return cleaned;
}

function suggestedTrainerName() {
  if (snap.settings.namePrompted) return null;
  if ((snap.settings.name ?? "").trim().toUpperCase() !== "PLAYER") return null;
  const connected = snap.calcs.filter((c) => !c.needsDriver);
  const homes = homeCalcs();
  if (connected.length !== 1 || homes.length !== 1) return null;
  for (const active of homes[0].activeSaves ?? []) {
    const name = cleanSuggestedTrainerName(active.trainer?.name);
    if (name) return name;
  }
  return null;
}

function renderNamePrompt(el, name) {
  el.hidden = !name;
  setHTML(el, name ? `<div class="notice name-prompt" role="status">
    <p>Use your Crystal trainer name <strong>${esc(name)}</strong> as your online name?</p>
    <div class="row name-prompt-actions">
      <button class="btn primary" type="button" data-action="accept-trainer-name" data-name="${esc(name)}">Use ${esc(name)}</button>
      <button class="btn" type="button" data-action="dismiss-trainer-name">Keep PLAYER</button>
    </div>
  </div>` : "");
}

function renderOnline() {
  const o = snap.online;
  $("online-off").hidden = !!o;
  $("online-leave").hidden = !o;
  renderRecentRooms();
  renderLobby(o);
  updateChime(o);
  setHTML($("you-appear"), `Your friend will see you as <strong>${esc(snap.settings.name)}</strong>. Change it in SETTINGS.`);
  renderNamePrompt($("link-name-prompt"), o ? null : suggestedTrainerName());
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
        : stats(o.cable);
      const battleRisk = o.direct === false ||
        (o.cable.exchanged > 0 && (o.cable.worstMs >= 190 || o.cable.rescued > 0));
      body = `
        <div class="friend"><span class="friend-name">${esc(o.friend ?? "FRIEND")}</span>
          <span class="bars" title="Connection quality">${barHtml}</span><span class="muted">${rtt}${o.direct === false ? " · via relay" : o.direct ? " · direct" : ""}</span></div>
        <p class="verdict">${esc(text)}</p>
        ${battleRisk ? `<p class="notice"><strong>Battle risk.</strong> Delays on this link may interrupt a live battle.</p>` : ""}
        <div class="cable" style="grid-template-columns: 88px 1fr 88px">
          ${endView(myEnd, mine?.port, "YOU")}${wire("net", myEnd.alive && theirEnd.alive, trafficBusy("net", o.cable.exchanged))}
          <div class="calc ${theirEnd.alive ? "" : "empty"}">${calcSvg(theirEnd.alive)}<span class="who">${esc((o.friend ?? "FRIEND").slice(0, 10))}</span>${theirEnd.alive ? "Ready" : "Not yet"}</div>
        </div>
        <p class="cable-stats">${esc(calcLine)}</p>${revisionWarning(o.cable)}`;
      break;
    }
  }
  setHTML($("online"), body);
}

// ---------- SAVES page -----------------------------------------------------------------

function trainerLine(b) {
  const t = b.trainer;
  if (!t) return `<div class="trainer">${esc(b.saveName)} <small>${kb(b.size)} save</small></div>`;
  return `<div class="trainer"><span>${esc(t.name)}</span><small>ID No. ${trainerId(t)}</small></div>`;
}

const trainerId = (trainer) => String(trainer.id).padStart(5, "0");
const playTime = (trainer) => `${trainer.hours}:${String(trainer.minutes).padStart(2, "0")}`;
const badgeCount = (mask) => Array.from({ length: 8 }, (_, i) => (mask >> i) & 1).reduce((a, b) => a + b, 0);

function badgePips(region, mask) {
  const earned = badgeCount(mask);
  return `<span class="badges" role="img" aria-label="${region}: ${earned} of 8 badges" title="${region}: ${earned}/8">
    ${Array.from({ length: 8 }, (_, i) => `<i class="${mask & (1 << i) ? "on" : ""}"><b></b></i>`).join("")}</span>`;
}

const saveIcon = (paths) => `<svg viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">${paths}</svg>`;
const saveActions = [
  ["inspect-backup", "Inspect backup", saveIcon('<circle cx="7" cy="7" r="4"/><path d="m10 10 4 4"/>')],
  ["restore", "Restore backup", saveIcon('<path d="M2 2v5h5M2 7l2.4-2.4a5.5 5.5 0 1 1 .5 8.4"/>')],
  ["export", "Export save", '<span class="file-download-icon" aria-hidden="true"></span>'],
  ["reveal", "Show backup in folder", saveIcon('<path d="M1.5 5V3.5H6l1.5 2h7v7h-13zM2 7h12"/>')],
  ["note-backup", "Edit backup note", saveIcon('<path d="m3 9.5 7.5-7.5 3 3L6 12.5l-4 1zM9 3.5l3 3"/>')],
  ["delete-backup", "Delete backup", '<span class="file-trash-icon" aria-hidden="true"></span>'],
];

function saveActionButtons(id, canRestore) {
  return saveActions.map(([action, label, icon]) => {
    const disabled = action === "restore" && !canRestore;
    const title = disabled ? "Restore backup · calculator must be at the TI-OS home screen" : label;
    return `<button class="btn icon-button ${action === "inspect-backup" ? "primary" : ""}" type="button"
      data-action="${action}" ${action === "reveal" ? "data-what" : "data-id"}="${esc(id)}"
      aria-label="${label}" title="${title}" ${disabled ? "disabled" : ""}>${icon}</button>`;
  }).join("");
}

let saveCalculator = "";

function renderSaves() {
  const calcs = new Map(snap.calcs.filter((c) => c.deviceId).map((c) => [c.deviceId, c]));
  const backupSources = new Map();
  for (const backup of snap.backups) {
    for (const source of backup.calculators ?? []) backupSources.set(source.id, source);
  }
  const filterIds = new Set([...calcs.keys(), ...backupSources.keys()]);
  if (!filterIds.has(saveCalculator)) saveCalculator = "";
  const sidebar = $("save-calculators");
  sidebar.hidden = !filterIds.size;
  setHTML(sidebar, sidebar.hidden ? "" : `
    <button class="file-calc-option" type="button" data-action="filter-saves" data-id="" aria-pressed="${!saveCalculator}">
      <span>ALL BACKUPS</span>
    </button>${[...filterIds].map((id) => {
      const c = calcs.get(id);
      const model = c?.model ?? backupSources.get(id)?.model;
      return `<button class="file-calc-option" type="button" data-action="filter-saves" data-id="${esc(id)}" aria-pressed="${saveCalculator === id}">
        <span>${c ? calcName(c.port) : esc(id.slice(0, 6).toUpperCase())}</span><span>${esc(model)}</span>
      </button>`;
    }).join("")}`);
  const homes = homeCalcs();
  const linking = snap.calcs.filter((c) => c.linkMode);
  const linkStatus = $("saves-link-status");
  linkStatus.hidden = !linking.length;
  setHTML(linkStatus, linking.length ? `<h3>${linking.map((c) => calcName(c.port)).join(", ")}</h3>
    <p>In Link Cable mode. Return to the TI-OS home screen to back up, import, or restore saves on ${linking.length === 1 ? "this calculator" : "these calculators"}.</p>
    <p class="muted">You can still browse and export backups stored on this computer.</p>` : "");
  const backupTargets = saveCalculator ? homes.filter((c) => c.deviceId === saveCalculator) : homes;
  const backupHint = !homes.length && !linking.length ? "Connect a calculator at the TI-OS home screen to back it up."
    : homes.length && snap.settings.autoBackup ? "Auto-backup runs when a calculator connects at the TI-OS home screen." : "";
  setHTML($("saves-toolbar"), `
    ${backupTargets.map((c) => `<button class="btn primary" data-action="backup" data-port="${esc(c.port)}" ${c.job ? "disabled" : ""}>BACK UP ${calcName(c.port)}</button>`).join("")}
    ${homes.length ? `<button class="btn" data-action="import-sav">IMPORT .SAV…</button>` : ""}
    <button class="btn saves-folder" data-action="reveal" data-what="saves">OPEN FOLDER</button>
    ${backupHint ? `<span class="toolbar-text">${backupHint}</span>` : ""}`);

  const activeByHash = new Map();
  const liveRows = [];
  for (const calc of homes) {
    for (const active of calc.activeSaves ?? []) {
      const list = activeByHash.get(active.sha256) ?? [];
      list.push(calcName(calc.port));
      activeByHash.set(active.sha256, list);
      if (!saveCalculator || calc.deviceId === saveCalculator) liveRows.push({ calc, active });
    }
  }
  const promptBox = $("saves-name-prompt");
  renderNamePrompt(promptBox, suggestedTrainerName());
  const liveBox = $("saves-live");
  liveBox.hidden = !liveRows.length;
  setHTML(liveBox, liveRows.map(({ calc, active }) => renderLiveSave(calc, active)).join(""));

  const backups = saveCalculator
    ? snap.backups.filter((b) => b.calculators?.some((c) => c.id === saveCalculator)) : snap.backups;
  if (!backups.length && saveCalculator) {
    setHTML($("saves"), `<div class="box"><p class="lead">No backups recorded for this calculator.</p>
      <p>Back up the calculator to link its current save to this view.</p></div>`);
    return;
  }
  if (!backups.length) {
    setHTML($("saves"), `<div class="box"><p class="lead">No backups yet.</p>
      <p>Plug a calculator into this computer while it shows the home screen. Each game's save
      (such as PokemSAV) is copied here twice and checked, then kept as a .sav that other
      emulators can open.</p></div>`);
    return;
  }
  const groups = new Map();
  for (const b of backups) {
    if (!groups.has(b.saveName)) groups.set(b.saveName, []);
    groups.get(b.saveName).push(b);
  }
  let html = "";
  for (const [name, list] of groups) {
    html += `<div class="game-title">${esc(name)}</div>`;
    for (const b of list) {
      const t = b.trainer;
      const onCalcs = activeByHash.get(b.sha256) ?? [];
      const sources = (b.calculators ?? []).map((source) => {
        const connected = calcs.get(source.id);
        return connected ? calcName(connected.port) : `${source.model} (${source.id.slice(0, 6)})`;
      });
      const facts = [
        onCalcs.length ? `<span class="tag live">ON ${esc(onCalcs.join(", "))}</span>` : "",
        `<span>${when(b.savedAt)}</span>`,
        t ? `<span>Played ${playTime(t)}</span>` : "",
        t ? `<span>Party of ${t.party} · ${t.caught} caught</span>` : "",
        `<span>${sources.length ? `Backed up from ${esc(sources.join(", "))}` : "Source not recorded"}</span>`,
        b.reason !== "backup" ? `<span class="tag">${b.reason === "before restore" ? "KEPT BEFORE A RESTORE" : esc(b.reason.toUpperCase())}</span>` : "",
      ].join("");
      html += `<article class="card save-ticket ${t ? "has-trainer" : ""} ${onCalcs.length ? "is-live" : ""}">${trainerLine(b)}
        <div class="facts">${facts}</div>
        ${b.note ? `<p class="backup-note">${esc(b.note)}</p>` : ""}
        <div class="actions">${saveActionButtons(b.id, homes.length > 0)}</div></article>`;
    }
  }
  setHTML($("saves"), html);
}

function partyName(mon) {
  if (mon.egg) return "Egg";
  return mon.nickname && mon.nickname.toUpperCase() !== mon.speciesName.toUpperCase()
    ? `${mon.nickname} (${mon.speciesName})` : mon.speciesName;
}

const weekdays = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const twoDigits = (n) => String(n).padStart(2, "0");

function trainerPortraitHtml(trainer) {
  return trainer?.female
    ? '<img src="images/trainer-portrait-female.png" alt="" width="51" height="99">'
    : '<img src="images/trainer-portrait.png" alt="" width="56" height="99">';
}

function formatRtcClock(rtc) {
  const cur = rtc.current;
  const g = rtc.inGame;
  const clock = g
    ? `${weekdays[g.weekday] ?? "Day"} ${twoDigits(g.hours)}:${twoDigits(g.minutes)}:${twoDigits(g.seconds)}`
    : `Day ${cur.days} · ${twoDigits(cur.hours)}:${twoDigits(cur.minutes)}:${twoDigits(cur.seconds)}`;
  const flags = [cur.halted ? "Paused" : "", cur.dayCarry ? "Day overflow" : ""].filter(Boolean);
  return `${clock}${flags.length ? ` (${flags.join(", ")})` : ""}`;
}

function renderLiveSave(calc, active) {
  const portLabel = calcName(calc.port);
  const match = snap.backups.find((b) => b.saveName === active.saveName && b.sha256 === active.sha256);
  const syncLabel = active.blank ? "Blank save" : match ? "Backed up" : "Not backed up";
  if (active.blank || !active.trainer) {
    return `<section class="card live-playthrough" aria-label="Current save on ${portLabel}">
      <header class="live-head"><span class="live-pill">ON ${portLabel}</span>
        <strong>${esc(active.saveName)}</strong><small>${active.blank ? "Blank SRAM" : `${kb(active.size)} save`}</small>
        <span class="live-sync">${syncLabel}</span></header>
      <div class="live-simple"><p>${active.blank
        ? "No saved progress on this calculator yet. Start the game and save once first."
        : "Playthrough active on this calculator."}</p>
        ${!active.blank && !match ? `<button class="btn small primary" type="button" data-action="backup" data-port="${esc(calc.port)}" ${calc.job ? "disabled" : ""}>BACK UP</button>` : ""}
      </div></section>`;
  }
  const t = active.trainer;
  const inspectAttr = match
    ? `data-action="inspect-backup" data-id="${esc(match.id)}"`
    : `data-action="inspect-active" data-port="${esc(calc.port)}" data-save="${esc(active.saveName)}"`;
  return `<section class="card live-playthrough has-trainer" aria-label="Current playthrough on ${portLabel}">
    <header class="live-head">
      <span class="live-pill">ON ${portLabel}</span>
      <strong class="live-name">${esc(t.name)}</strong>
      <small>ID No. ${trainerId(t)}</small>
      <span class="live-sync">${syncLabel}</span>
    </header>
    <div class="live-body">
      <div class="live-meta">
        <div class="facts">
          <span>${t.badges}/16 badges</span>
          <span>Party of ${t.party} · ${t.caught} caught</span>
          <span>Played ${playTime(t)}</span>
        </div>
        ${active.rtc ? `<div class="live-clock">In-game clock <b>${esc(formatRtcClock(active.rtc))}</b></div>` : ""}
        <div class="live-actions">
          <button class="btn small primary" type="button" ${inspectAttr}>FULL CARD</button>
          ${!match ? `<button class="btn small" type="button" data-action="backup" data-port="${esc(calc.port)}" ${calc.job ? "disabled" : ""}>BACK UP</button>` : ""}
        </div>
      </div>
      <div class="trainer-portrait mini" aria-hidden="true">${trainerPortraitHtml(t)}</div>
    </div>
  </section>`;
}

function inspectRtc(rtc) {
  if (!rtc) return "";
  const stamp = rtc.timestamp === 0 ? "Calc clock unset"
    : rtc.timestamp < 1451606400 ? `Calc clock ${when(rtc.timestamp)}`
    : `Clock saved ${when(rtc.timestamp)}`;
  return `<div class="inspect-rtc"><span><b>In-game clock</b> ${esc(formatRtcClock(rtc))}</span><small>${esc(stamp)}</small></div>`;
}

function inspectSummary(d) {
  const t = d.trainer;
  const badgeRow = (region, mask) => `<div class="trainer-medals"><span>${region}</span>${badgePips(region, mask)}</div>`;
  return `<section class="trainer-card" aria-label="Trainer card">
    <header><strong>TRAINER CARD</strong><span>ID No. ${trainerId(t)}</span></header>
    <div class="trainer-fields">
      <dl><dt>Name</dt><dd>${esc(t.name)}</dd><dt>Money</dt><dd>¥${num(d.money)}</dd>
        <dt>Pokédex</dt><dd>${t.caught} caught</dd><dt>Time</dt><dd>${playTime(t)}</dd></dl>
      <div class="trainer-portrait" aria-hidden="true">${trainerPortraitHtml(t)}</div>
    </div>
    <footer>${badgeRow("Johto", d.johtoBadgeMask)}${badgeRow("Kanto", d.kantoBadgeMask)}</footer>
  </section>${inspectRtc(d.rtc)}`;
}

// Crystal's transparent front sprites, hosted by PokéAPI. Only the species ID
// and sprite variant appear in the image URL.
const crystalSpriteBase = "https://raw.githubusercontent.com/PokeAPI/sprites/master/sprites/pokemon/versions/generation-ii/crystal/transparent/";

function inspectParty(party) {
  return `<section class="inspect-party"><h3>Party <small>${party.length}/6</small></h3>
    ${party.length ? `<ol>${party.map((mon) => {
      const species = mon.egg ? "Egg" : mon.speciesName;
      const nickname = !mon.egg && mon.nickname && mon.nickname.toUpperCase() !== species.toUpperCase()
        ? mon.nickname : "";
      const hasSprite = !mon.egg && Number.isInteger(mon.speciesId) && mon.speciesId >= 1 && mon.speciesId <= 251;
      const src = hasSprite ? `${mon.shiny ? "shiny/" : ""}${mon.speciesId}.png` : "";
      return `<li><div class="party-member">
        ${hasSprite ? `<span class="party-species" title="${esc(species)}" data-crystal-sprite="${src}" ${nickname ? "" : 'aria-hidden="true"'}></span>` : ""}
        <strong class="party-name">${esc(nickname || species)}</strong>
        ${!mon.egg && mon.shiny ? '<small class="shiny">Shiny</small>' : ""}
      </div>
      ${mon.egg ? "" : `<span>Lv. ${mon.level}</span><span class="held-item">${mon.itemId ? esc(mon.itemName) : "No held item"}</span>`}
    </li>`;
    }).join("")}</ol>` : "<p>The party is empty.</p>"}</section>`;
}

function loadPartySprites(content) {
  for (const species of content.querySelectorAll("[data-crystal-sprite]")) {
    const img = new Image(44, 44);
    img.alt = species.title;
    img.referrerPolicy = "no-referrer";
    img.decoding = "async";
    img.addEventListener("load", () => species.replaceChildren(img), { once: true });
    img.src = crystalSpriteBase + species.dataset.crystalSprite;
  }
}

function inspectDiff(d, before, after) {
  const changes = [];
  const names = (label, list) => list.length && changes.push(`${label} ${esc(list.join(", "))}`);
  names("Registered in the Pokédex:", d.caughtAdded);
  names("No longer registered:", d.caughtRemoved);
  for (const [index, region] of ["Johto", "Kanto"].entries()) {
    if (d.beforeBadges[index] === d.afterBadges[index]) continue;
    changes.push(`${region} badges ${badgePips(region, d.beforeBadges[index])} → ${badgePips(region, d.afterBadges[index])}`);
  }
  const signed = (n) => n > 0 ? `+${num(n)}` : num(n);
  if (d.moneyDelta) changes.push(`Money ${signed(d.moneyDelta)}`);
  if (d.playMinutesDelta) changes.push(`Play time ${signed(d.playMinutesDelta)} min`);
  names("Joined the party:", d.partyAdded.map(partyName));
  names("Left the party:", d.partyRemoved.map(partyName));
  for (const { before: a, after: b, evolution } of d.partyChanged) {
    const facts = [];
    if (evolution) facts.push(`likely evolved from ${esc(a.speciesName)}`);
    if (a.egg && !b.egg) facts.push("hatched");
    if (a.level !== b.level && !b.egg) facts.push(`level ${a.level} → ${b.level}`);
    if (a.itemId !== b.itemId && !b.egg) facts.push(`held item ${esc(a.itemName)} → ${esc(b.itemName)}`);
    if (a.nickname !== b.nickname && !b.egg && !evolution && !a.egg) {
      facts.push(`nickname ${esc(a.nickname || a.speciesName)} → ${esc(b.nickname || b.speciesName)}`);
    }
    if (a.slot !== b.slot) facts.push(`slot ${a.slot} → ${b.slot}`);
    if (facts.length) changes.push(`<strong>${esc(partyName(b))}</strong> · ${facts.join(" · ")}`);
  }
  const label = (b) => `${when(b.savedAt)} · ${b.trainer?.name ?? b.saveName}`;
  return `<p class="compare-dates">${esc(label(before))} → ${esc(label(after))}</p>
    ${changes.length ? `<ul>${changes.map((change) => `<li>${change}</li>`).join("")}</ul>` : "<p>No changes in trainer progress or party.</p>"}`;
}

async function openSaveInspector(target) {
  const isBackup = typeof target === "string";
  const backup = isBackup ? snap.backups.find((b) => b.id === target) : null;
  if ((isBackup && !backup) || $("dialog").open) return;
  const title = isBackup ? "Inspect backup" : `Current save on ${calcName(target.port)}`;
  void dialog(title, `<div id="inspect-content" aria-live="polite"><p>Reading ${isBackup ? "backup" : "calculator save"}…</p></div>`,
    [{ label: "CLOSE", value: true }], "save-inspector");
  const content = $("inspect-content");
  const stillOpen = () => content.isConnected && $("dialog").open;
  let details;
  try {
    details = isBackup
      ? await invoke("inspect_backup", { id: target })
      : await invoke("inspect_active_save", { port: target.port, saveName: target.saveName });
  } catch (error) {
    if (stillOpen()) content.innerHTML = `<p class="error">${esc(error)}</p>`;
    return;
  }
  if (!stillOpen()) return;
  const saveName = isBackup ? backup.saveName : target.saveName;
  const others = snap.backups.filter((b) => !isBackup || b.id !== target);
  const options = (sameName) => others.filter((b) => (b.saveName === saveName) === sameName)
    .map((b) => `<option value="${esc(b.id)}">${esc(when(b.savedAt))} · ${esc(b.trainer?.name ?? b.saveName)}${b.note ? ` · ${esc(b.note.slice(0, 50))}` : ""}</option>`).join("");
  const same = options(true);
  const different = options(false);
  content.innerHTML = `${inspectSummary(details)}${inspectParty(details.party)}
    ${isBackup ? `<div class="inspect-compare">
      <label for="compare-backup">Compare with…</label>
      <select id="compare-backup" ${others.length ? "" : "disabled"}>
        <option value="">${others.length ? "Choose another backup" : "No other backups"}</option>
        ${same ? `<optgroup label="Same save name">${same}</optgroup>` : ""}
        ${different ? `<optgroup label="Other saves">${different}</optgroup>` : ""}
      </select><div id="inspect-diff" aria-live="polite"></div>
    </div>` : ""}`;
  loadPartySprites(content);
  if (!isBackup) return;
  const select = $("compare-backup");
  const result = $("inspect-diff");
  let request = 0;
  select.addEventListener("change", async () => {
    const expected = ++request;
    const other = others.find((b) => b.id === select.value);
    if (!other) return void (result.innerHTML = "");
    const [before, after] = other.savedAt <= backup.savedAt ? [other, backup] : [backup, other];
    result.innerHTML = "<p>Comparing backups…</p>";
    try {
      const diff = await invoke("diff_backups", { aId: before.id, bId: after.id });
      if (stillOpen() && request === expected) result.innerHTML = inspectDiff(diff, before, after);
    } catch (error) {
      if (stillOpen() && request === expected) result.innerHTML = `<p class="error">${esc(error)}</p>`;
    }
  });
}

// ---------- FILES page -----------------------------------------------------------------

let filesPort = null;
let fileSort = "name";
let fileSortDirection = 1;
const fileSelection = new Set();
const fileKey = (file) => file.deleteKey ?? `row:${JSON.stringify([file.index, file.kind, file.name, file.size, file.archived])}`;
const fileLocation = (file) => file.archived ? "Archive" : "RAM";
const matchingFiles = (calc) => {
  const query = $("file-search").value.trim().toLowerCase();
  return calc.files.filter((file) => `${file.name} ${file.kind} ${fileLocation(file)}`.toLowerCase().includes(query));
};

function selectedFiles() {
  const calc = snap.calcs.find((c) => c.port === filesPort);
  if (!calc || calc.job || calc.linkMode || calc.needsDriver) return null;
  return { calc, files: calc.files.filter((file) => fileSelection.has(fileKey(file))) };
}

function meter(label, free, total) {
  if (free == null) {
    return `<div title="Check RAM FREE in TI-OS Memory Management, then refresh">${label} reading unavailable</div>`;
  }
  const amount = free < 1024 ? `${free} B` : kb(free);
  const used = Math.min(total, Math.max(0, total - free));
  return `<div>${label} ${amount} free<meter class="meter" max="${total}" value="${used}" aria-label="${label} used" title="${label} used"></meter></div>`;
}

function installBlock(c) {
  const states = {
    installed: ["TIBOYLNK calculator files are installed.", null],
    different: ["Different TIBOYLNK calculator files are installed. Updating keeps every save.", "UPDATE"],
    missing: ["This calculator does not have the TIBOYLNK files (TIBOYLNK, TIBoyLnk, USBDRVCE) yet.", "INSTALL"],
  };
  const [text, button] = states[c.bundle] ?? ["Checking…", null];
  return `<div class="install"><p>${text}</p>${button ? `<button class="btn primary" data-action="install" data-port="${esc(c.port)}" ${c.job ? "disabled" : ""}>${button}</button>` : ""}</div>`;
}

function progress(job) {
  if (!job) return "";
  const pct = job.total ? Math.round((job.done / job.total) * 100) : null;
  const count = /^(Deleting|Downloading) selected files$/.test(job.label) ? `${job.done}/${job.total} · ` : "";
  return `<p>${esc(job.label)}${pct != null ? ` · ${count}${pct}%` : "…"}</p>
    <div class="progress ${pct == null ? "unknown" : ""}"><i style="width:${pct ?? 30}%"></i></div>`;
}

function renderFiles() {
  const selected = snap.calcs.find((calc) => calc.port === filesPort) ?? snap.calcs[0];
  if (filesPort !== (selected?.port ?? null)) {
    filesPort = selected?.port ?? null;
    fileSelection.clear();
    $("file-search").value = "";
    $("page-files").scrollTop = 0;
  }
  const sidebar = $("file-calculators");
  sidebar.hidden = snap.calcs.length < 2;
  setHTML(sidebar, sidebar.hidden ? "" : snap.calcs.map((calc) => `
    <button class="file-calc-option" type="button" data-action="select-files-calc" data-port="${esc(calc.port)}" aria-pressed="${calc.port === filesPort}">
      <span>${calcName(calc.port)}</span>
      <span>${esc(calc.model ?? (calc.linkMode ? "Link Cable mode" : "TI-84 Plus CE"))}</span>
    </button>`).join(""));
  setHTML($("files-details"), fileDetails(selected));
  $("files-browser").hidden = !selected?.files.length || selected.linkMode || selected.needsDriver;
  renderFileTable();
}

function fileDetails(c) {
  if (!c) {
    return `<p class="lead">No calculator is plugged in.</p>
      <p>Connect a TI-84 Plus CE with its USB cable and leave it at the home screen.
      You can then send programs and AppVars, copy files to this computer, and install the
      TIBOYLNK files. TI Connect CE should stay closed while DMG-84 is open.</p>
      <button class="btn" data-action="setup">Run setup</button>`;
  }
  const title = `<h3>${calcName(c.port)}${c.model ? ` · ${esc(c.model)}` : ""}</h3>`;
  if (c.needsDriver) {
    return `${title}<p>Windows has no USB driver for this calculator yet.
      Install TI Connect CE once (it adds the driver), then quit it and replug the calculator.</p>
      <button class="btn" data-action="setup">Run setup</button>`;
  }
  if (c.linkMode) {
    return `${title}<p class="muted">In Link Cable mode. To send or receive files, quit TI-Boy to the home screen.</p>
      <button class="btn" data-action="setup">Run setup</button>`;
  }
  return `<div class="calc-head"><div>${title}<span class="muted">${c.os ? `OS ${esc(c.os)}` : "Reading…"}</span></div>
        ${c.os ? `<div class="meters">${meter("RAM", c.freeRam, 154000)}${meter("Archive", c.freeArchive, 3000000)}</div>` : ""}
        <div style="margin-left:auto" class="row">
          <button class="btn" data-action="setup" data-port="${esc(c.port)}">Run setup</button>
          <button class="btn" data-action="builds" data-port="${esc(c.port)}" ${c.job || !c.deviceId ? "disabled" : ""}>Builds…</button>
          <button class="btn" data-action="send" data-port="${esc(c.port)}" ${c.job ? "disabled" : ""}>SEND FILES…</button>
          <button class="btn" data-action="refresh" data-port="${esc(c.port)}" ${c.job ? "disabled" : ""}>REFRESH</button>
        </div></div>
      ${progress(c.job)}
      ${c.error ? `<div class="error">${esc(c.error)}</div>` : ""}
      ${c.freeRam != null && c.freeRam < 17500 ? `<p class="notice"><strong>Low RAM.</strong> TIBOYLNK needs about 17 KB to launch. Free RAM or back up anything stored in RAM before a TI-OS RAM reset.</p>` : ""}
      ${c.bundle ? installBlock(c) : ""}
      <div class="drop">Drop .8xp, .8xv or .8xg files anywhere on this window to send them${homeCalcs().length > 1 ? ` (you will be asked which calculator)` : ""}.</div>`;
}

function renderFileTable() {
  if ($("files-browser").hidden) {
    fileSelection.clear();
    return setHTML($("file-rows"), "");
  }
  const c = snap.calcs.find((calc) => calc.port === filesPort);
  const files = matchingFiles(c);
  const filesByKey = new Map(files.map((file) => [fileKey(file), file]));
  for (const key of fileSelection) if (!filesByKey.has(key)) fileSelection.delete(key);
  const all = $("select-all-files");
  all.disabled = !!c.job || !files.length;
  all.checked = !!files.length && fileSelection.size === files.length;
  all.indeterminate = !all.checked && fileSelection.size > 0;
  $("file-selection-count").textContent = fileSelection.size ? `${fileSelection.size} selected` : "";
  $("receive-files").disabled = !!c.job || !fileSelection.size;
  $("delete-files").disabled = !!c.job || ![...fileSelection].some((key) => filesByKey.get(key).deleteKey);
  files.sort((a, b) => {
    const order = fileSort === "size" ? a.size - b.size
      : fileSort === "archived" ? Number(b.archived) - Number(a.archived)
      : a[fileSort].localeCompare(b[fileSort]);
    return fileSortDirection * order || a.name.localeCompare(b.name);
  });
  for (const button of $("files-table").querySelectorAll(".file-sort")) {
    const active = button.dataset.sort === fileSort;
    button.firstElementChild.textContent = active ? (fileSortDirection === 1 ? "↑" : "↓") : "↕";
    if (active) button.parentElement.setAttribute("aria-sort", fileSortDirection === 1 ? "ascending" : "descending");
    else button.parentElement.removeAttribute("aria-sort");
  }
  const rows = files.map((f) => `
    <tr><td class="file-select"><input type="checkbox" data-file-selection="${esc(fileKey(f))}"
      aria-label="Select ${esc(f.name)} (${esc(f.kind)})" ${fileSelection.has(fileKey(f)) ? "checked" : ""} ${c.job ? "disabled" : ""}></td>
    <td>${esc(f.name)}</td><td>${esc(f.kind)}${f.isSave ? " (save)" : ""}</td>
    <td class="num">${kb(f.size)}</td><td>${fileLocation(f)}</td>
    <td class="num"><div class="file-actions">
      ${f.deleteKey ? `<button class="btn icon-button" type="button" aria-label="Delete ${esc(f.name)}" title="Delete from calculator"
        data-action="delete-file" data-port="${esc(c.port)}" data-index="${f.index}" data-key="${esc(f.deleteKey)}"
        data-name="${esc(f.name)}" data-kind="${esc(f.kind)}" ${c.job ? "disabled" : ""}><span class="file-trash-icon" aria-hidden="true"></span></button>` : ""}
      <button class="btn icon-button file-download" type="button" aria-label="Download ${esc(f.name)}" title="Save to computer"
      data-action="receive" data-port="${esc(c.port)}" data-index="${f.index}" data-name="${esc(f.name)}" data-kind="${esc(f.kind)}" ${c.job ? "disabled" : ""}>
      <span class="file-download-icon" aria-hidden="true"></span></button></div></td></tr>`).join("");
  setHTML($("file-rows"), rows || '<tr><td class="file-no-results" colspan="6">No matching files.</td></tr>');
}

async function openBuilds(port) {
  const calc = snap.calcs.find((c) => c.port === port);
  if (!calc?.deviceId || calc.linkMode || calc.job) return toast("Leave the calculator at its TI-OS home screen first.");
  const target = { port, deviceId: calc.deviceId };
  let selectedId = "";
  let clean = false;
  let syncClock = false;
  try {
    for (;;) {
      const builds = await invoke("list_builds");
      const choice = await dialog(`Builds · ${calcName(port)}`, `
        <p>Switch between sets of programs, AppVars, and games on this calculator.</p>
        <label class="field"><span>Switch to</span><select id="build-choice" ${builds.length ? "" : "disabled"}>
          ${builds.length ? builds.map((b) => `<option value="${esc(b.id)}" ${selectedId === b.id ? "selected" : ""}>${esc(b.name)} · ${b.files} files</option>`).join("")
            : "<option>No builds captured yet</option>"}
        </select></label>
        <label class="check"><input id="build-clean" type="checkbox" ${clean ? "checked" : ""}><span>Clean swap. Remove outgoing game saves after backing them up.</span></label>
        <label class="check"><input id="build-clock" type="checkbox" ${syncClock ? "checked" : ""}><span>Sync restored game clocks to this PC when supported.</span></label>
      `, [
        { label: "Close", value: "close" },
        { label: "Open Builds Folder", value: "folder" },
        { label: "Save current as Build…", value: "capture" },
        ...(builds.length ? [{ label: "Preview switch", value: "preview", primary: true }] : []),
      ], "build-manager");
      if (!choice || choice === "close") break;
      if (choice === "folder") {
        await invoke("reveal", { what: "builds" });
        continue;
      }
      if (choice === "capture") {
        await captureBuild(target);
        continue;
      }
      const id = $("build-choice").value;
      selectedId = id;
      clean = $("build-clean").checked;
      syncClock = $("build-clock").checked;
      const options = {
        clean,
        syncClock,
        tzOffsetSecs: -new Date().getTimezoneOffset() * 60,
      };
      const switching = { ...target, id, options };
      let plan;
      try {
        plan = await invoke("preview_build", switching);
      } catch (error) {
        toast(String(error));
        continue;
      }
      const title = builds.find((b) => b.id === id).name;
      if (await confirmBuild(title, plan)) {
        await invoke("apply_build", { ...switching, fingerprint: plan.fingerprint });
        toast(`Switched to ${title}.`);
        break;
      }
    }
  } catch (error) {
    toast(String(error));
  }
}

async function captureBuild(target) {
  const calc = snap.calcs.find((c) => c.port === target.port && c.deviceId === target.deviceId);
  const files = calc?.files.filter((f) => f.buildEligible && f.deleteKey) ?? [];
  if (!files.length) return toast("There are no eligible programs or AppVars to capture.");
  const answer = dialog("Save current calculator as Build", `
    <label class="field"><span>Build name</span><input id="build-name" maxlength="80" placeholder="School Build"></label>
    <p>Choose the files this build should manage. Include the ROM header and all chunks for any game you capture.</p>
    <div class="build-selection">${files.map((f, i) => `<label class="check">
      <input type="checkbox" data-build-index="${i}" checked><span>${esc(f.name)} · ${esc(f.kind)} · ${fileLocation(f)}</span></label>`).join("")}</div>
  `, [{ label: "Back", value: false }, { label: "Save Build", value: true, primary: true }], "build-manager");
  $("build-name").focus();
  if (!await answer) return;
  const name = $("build-name").value.trim();
  const targets = [...$("dialog-body").querySelectorAll("[data-build-index]:checked")]
    .map((input) => files[Number(input.dataset.buildIndex)]).map((f) => [f.index, f.deleteKey]);
  if (!name || !targets.length) return toast("Enter a build name and select at least one file.");
  try {
    const build = await invoke("capture_build", { ...target, name, targets });
    toast(`Saved ${build.name} with ${build.files} files.`);
  } catch (error) {
    toast(String(error));
  }
}

function confirmBuild(name, plan) {
  const group = (label, files, expanded = false) => files.length ?
    `<details class="build-diff" ${expanded ? "open" : ""}><summary>${label} · ${files.length}</summary>
      <ul>${files.map((file) => `<li>${esc(file)}</li>`).join("")}</ul></details>` : "";
  const storage = (label, freed, sent, after) =>
    `<tr><th scope="row">${label}</th><td>${num(freed)} B</td><td>${num(sent)} B</td><td>${after == null ? "—" : `${num(after)} B`}</td></tr>`;
  const changes = plan.remove.length + plan.send.length + plan.restore.length;
  return dialog(`Switch to ${name}`, `
    ${plan.blockers.map((b) => `<p class="error">${esc(b)}</p>`).join("")}
    ${plan.notes.map((n) => `<p class="note">${esc(n)}</p>`).join("")}
    ${!changes && !plan.blockers.length ? "<p>This build is already on the calculator.</p>" : ""}
    <table class="build-space"><thead><tr><th>Storage</th><th>Freed</th><th>To send</th><th>Free after</th></tr></thead><tbody>
      ${storage("Archive", plan.archiveFreed, plan.archiveSend, plan.archiveAfter)}
      ${storage("RAM", plan.ramFreed, plan.ramSend, plan.ramAfter)}
    </tbody></table>
    ${changes ? group("Back up before changes", plan.backup) : ""}
    ${group("Remove", plan.remove, true)}
    ${group("Keep unchanged", plan.keep)}
    ${group("Send", plan.send, true)}
    ${group("Restore from Saves", plan.restore, true)}
    <p class="note">Space is estimated. Leave the calculator connected until the switch finishes.</p>
  `, [{ label: "Back", value: false },
    ...(!plan.blockers.length && changes ? [{ label: "Apply switch", value: true }] : [])], "build-manager");
}

// ---------- LOG page and the frame around everything ---------------------------------

// Each log entry contributes an event and, where available, a protocol error code.
// Raw suffixes can contain paths, filenames, trainer names, and other user data.
function logEvent(line) {
  const fixed = [
    [/^Calculator plugged in \(home screen\)$/, "USB", "Calculator plugged in (home screen)"],
    [/^Calculator plugged in \(Link Cable on\)$/, "USB", "Calculator plugged in (Link Cable on)"],
    [/^Reading calculator failed:/i, "USB", "Reading calculator failed"],
    [/^Opened an online room$/, "Link", "Opened an online room"],
    [/^Joining an online room$/, "Link", "Joining an online room"],
    [/^Left the online room$/, "Link", "Left the online room"],
    [/^Backed up /, "Files", "Backed up a save"],
    [/^Skipped blank save /, "Files", "Skipped a blank save"],
    [/ has not changed since the last backup$/, "Files", "Save matched an earlier backup"],
    [/^Sent .* failed:|^Sending .* failed:/, "Files", "Sending files failed"],
    [/^Receiving .* failed:|^Downloading .* failed:/, "Files", "Downloading files failed"],
    [/^Deleting .* failed:/, "Files", "Deleting files failed"],
    [/^(Reading save|Restoring .*|Backing up .*) failed:/, "Files", "Save operation failed"],
    [/^Deleted .* from the calculator$/, "Files", "Deleted a calculator file"],
    [/^Received /, "Files", "Downloaded a calculator file"],
    [/^Sent /, "Files", "Sent a calculator file"],
    [/ was read back to check it$/, "Files", "Verified a calculator file"],
    [/ installed and verified$|^Installed and verified /i, "Files", "Verified installed files"],
    [/\bUSB\b|unplugged|driver/i, "USB", "USB event"],
    [/\blink\b|relay|online room/i, "Link", "Link event"],
    [/\bfiles?\b|\bsave\b|backup/i, "Files", "File event"],
  ];
  const [, category, event] = fixed.find(([pattern]) => pattern.test(line)) ?? [null, "Other", "App event"];
  return { category, event: event + diagnosticCode(line) };
}

function diagnosticCode(line) {
  const match = line.match(/\((?:code (0x[\da-f]{4})|(?:os )?error (\d{1,10}))\)/i);
  return match ? (match[1] ? ` (code ${match[1]})` : ` (error ${match[2]})`) : "";
}

function diagnostics(snapshot) {
  const metrics = (c) => ({
    exchanged: c.exchanged, averageMs: c.averageMs, lastMs: c.lastMs, worstMs: c.worstMs,
    retries: c.retries, rescued: c.rescued, ready: c.a.alive && c.b.alive,
  });
  const o = snapshot.online;
  const fields = {
    calculators: snapshot.calcs.map((c) => ({
      model: c.model ?? null, os: c.os ?? null, freeRam: c.freeRam ?? null,
      freeArchive: c.freeArchive ?? null, bundle: c.bundle ?? null, needsDriver: !!c.needsDriver,
      linkMode: !!c.linkMode,
    })),
    usbError: snapshot.usbError ? `USB enumeration failed${diagnosticCode(snapshot.usbError)}` : null,
    cables: snapshot.cables.map(metrics),
    online: o ? { phase: o.phase, direct: o.direct, rttMs: o.rttMs, cable: metrics(o.cable) } : null,
  };
  const log = snapshot.log.map((line) => {
    const { category, event } = logEvent(line);
    return `[${category}] ${event}`;
  });
  return `DMG-84 diagnostics\n${JSON.stringify(fields, null, 2)}\n\nRecent log\n${log.join("\n")}`;
}

function renderLog() {
  const el = $("log");
  const atEnd = el.parentElement.scrollTop + el.parentElement.clientHeight >= el.parentElement.scrollHeight - 30;
  const category = $("log-category").value;
  const lines = category === "All" ? snap.log : snap.log.filter((line) => logEvent(line).category === category);
  setHTML(el, lines.map((l) => `<li>${esc(l)}</li>`).join("") || `<li class="muted">No events in this view.</li>`);
  if (atEnd) el.parentElement.scrollTop = el.parentElement.scrollHeight;
}

function renderFrame() {
  const n = snap.calcs.length;
  $("calc-count").textContent = snap.usbError ? "USB problem" : n ? `${n} calculator${n > 1 ? "s" : ""}` : "No calculators";
  const linked = snap.cables.some((c) => c.a.alive && c.b.alive) || (snap.online?.cable.a.alive && snap.online?.cable.b.alive);
  const moving = [...busyUntil.values()].some((t) => t > Date.now());
  $("led").className = `led ${linked ? "on" : ""} ${moving ? "flicker" : ""}`;
}

function formatBytes(n) {
  return n >= 1048576 ? `${(n / 1048576).toFixed(1)} MB` : `${Math.max(1, Math.round(n / 1024))} KB`;
}

function updateDownloadButton(u) {
  const rel = u?.available;
  if (!rel || u.status === "downloading" || u.status === "checking") return "";
  if (u.status === "downloaded") {
    return `<button class="btn primary" type="button" data-action="open-update">RUN INSTALLER</button>`;
  }
  return rel.downloadUrl
    ? `<button class="btn primary" type="button" data-action="download-update">DOWNLOAD v${esc(rel.version)}</button>`
    : `<button class="btn primary" type="button" data-action="open-release">OPEN ON GITHUB</button>`;
}

function updateActionButtons(u, includeNotes = true) {
  const rel = u?.available;
  if (!rel || u.status === "downloading") return "";
  if (u.status === "downloaded") {
    return `${updateDownloadButton(u)}
      <button class="btn" type="button" data-action="reveal" data-what="update">SHOW FILE</button>
      <button class="btn" type="button" data-action="dismiss-update">DISMISS</button>`;
  }
  return `${updateDownloadButton(u)}
    ${includeNotes && rel.notes ? `<button class="btn" type="button" data-action="update-notes">NOTES</button>` : ""}
    <button class="btn" type="button" data-action="dismiss-update">SKIP</button>`;
}

function renderUpdateBanner() {
  const el = $("update-banner");
  const u = snap?.update;
  if (!el) return;
  const visible = u && ["available", "downloading", "downloaded"].includes(u.status) && u.available;
  el.hidden = !visible;
  if (!visible) return setHTML(el, "");
  const rel = u.available;
  let summary = "";
  let extra = "";
  if (u.status === "available") {
    const size = rel.assetSize ? ` (${formatBytes(rel.assetSize)})` : "";
    summary = `<strong>Update available:</strong> DMG-84 v${esc(rel.version)}${size}`;
    if (u.detail) extra = `<p class="error">${esc(u.detail)}</p>`;
  } else if (u.status === "downloading") {
    const total = u.totalBytes ?? rel.assetSize;
    const pct = total ? Math.min(100, Math.round((u.downloadedBytes / total) * 100)) : null;
    const progressText = total
      ? `${pct}% (${formatBytes(u.downloadedBytes)} / ${formatBytes(total)})`
      : formatBytes(u.downloadedBytes);
    summary = `<strong>Downloading update:</strong> ${esc(rel.assetName ?? `v${rel.version}`)} · ${progressText}`;
    extra = `<div class="progress ${pct == null ? "unknown" : ""}"><i style="width:${pct ?? 30}%"></i></div>`;
  } else if (u.status === "downloaded") {
    summary = `<strong>Update ready:</strong> ${esc(rel.assetName ?? `v${rel.version}`)}`;
  }
  setHTML(el, `<div class="update-banner-row"><span>${summary}</span>
    <div class="update-banner-actions">${updateActionButtons(u)}</div></div>${extra}`);
}

function renderUpdateSettings() {
  const box = $("update-settings-box");
  if (!box || !$("dialog")?.open) return;
  const u = snap?.update;
  const cur = esc(u?.currentVersion ?? "0.1.0");
  let status = `Version v${cur}`;
  if (u?.status === "checking") status = "Checking GitHub for updates…";
  else if (u?.status === "upToDate") status = `You're up to date (v${cur}).`;
  else if (u?.status === "downloading") {
    const total = u.totalBytes ?? u.available?.assetSize;
    status = total
      ? `Downloading v${esc(u.available.version)}… ${Math.min(100, Math.round((u.downloadedBytes / total) * 100))}%`
      : `Downloading v${esc(u.available?.version ?? "")}…`;
  } else if (u?.status === "downloaded") {
    status = `Update v${esc(u.available?.version ?? "")} downloaded.`;
  } else if (u?.available) {
    status = `DMG-84 v${esc(u.available.version)} available (current v${cur}).`;
  } else if (u?.status === "error" && u.detail) {
    status = esc(u.detail);
  }
  setHTML(box, `<span>${status}</span><div class="row">
    ${updateDownloadButton(u)}
    <button class="btn" type="button" data-action="check-updates" ${u?.status === "checking" || u?.status === "downloading" ? "disabled" : ""}>CHECK FOR UPDATES</button>
  </div>`);
}

function render() {
  if (!snap) return;
  renderFrame();
  renderUpdateBanner();
  renderUpdateSettings();
  renderLocal();
  renderOnline();
  renderSaves();
  renderFiles();
  renderLog();
  setup.render();
}

// ---------- dialogs ----------------------------------------------------------------------

function dialog(title, bodyHtml, buttons, variant = "") {
  return new Promise((resolve) => {
    const d = $("dialog");
    d.dataset.variant = variant;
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

async function confirmWithClock(title, text, yes, canSync) {
  const clockCheck = canSync
    ? '<label class="check"><input type="checkbox" id="sync-clock"><span>Sync in-game clock to this PC\'s time</span></label>'
    : "";
  const ok = await dialog(title, `<p>${text}</p>${clockCheck}`, [
    { label: "CANCEL", value: false },
    { label: yes, value: true, primary: true },
  ]);
  if (!ok) return null;
  return $("sync-clock")?.checked
    ? { syncClock: true, tzOffsetSecs: -new Date().getTimezoneOffset() * 60 }
    : { syncClock: false };
}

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
  const pending = dialog("SETTINGS", `
    <label class="field"><span>Your name, shown to friends online (up to 10 letters)</span>
      <input id="set-name" maxlength="10" value="${esc(s.name)}"></label>
    <label class="check"><input type="checkbox" id="set-auto" ${s.autoBackup ? "checked" : ""}>
      <span>Back up saves automatically whenever a calculator is plugged in at its home screen</span></label>
    <label class="check"><input type="checkbox" id="set-chime" ${s.soundChime ? "checked" : ""}>
      <span>Play a chime when a friend connects, both calculators are ready, or a ready ping arrives</span></label>
    <div class="update-settings" id="update-settings-box"></div>
    <p class="credits">DMG-84 0.1.0 (Desktop Manager &amp; Gateway for TI-84 Plus CE). Uses TI-Boy CE by calc84maniac, the TIBOYLNK link build, and arTIfiCE by YvanTT.
    Online rooms use iroh's free public servers to find each other; game data is end-to-end encrypted.
    Fonts: Press Start 2P and VT323 (SIL Open Font License).</p>`,
    [{ label: "CANCEL", value: false }, { label: "SAVE", value: true, primary: true }]);
  renderUpdateSettings();
  const result = await pending;
  if (!result) return;
  const soundChime = $("set-chime").checked;
  if (soundChime) unlockChime();
  await run("set_settings", { settings: { ...snap.settings, name: $("set-name").value, autoBackup: $("set-auto").checked, soundChime } }, "Settings saved.");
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
    <h3>SAVES &amp; CLOCK SYNC</h3>
    <p>Saves are copied to your Documents folder (TI-Boy Link / Saves) as .sav files. Open any save's
    Trainer Card to inspect team/badges/RTC time. RESTORE and IMPORT .SAV back up the calculator's current
    save first, can optionally sync the in-game clock to this PC, and read the result back to verify it.</p>
    <h3>SETUP &amp; BUILDS</h3>
    <p>Use Setup from FILES to install the matching arTIfiCE shell for your TI-OS version and pack a Pokémon
    Crystal .gbc ROM for TIBOYLNK. Use Builds to snapshot and swap calculator setups (such as different games
    or heavy math programs) while keeping saves safe.</p>
    <h3>UPDATES</h3>
    <p>DMG-84 checks GitHub Releases on startup and in SETTINGS, downloads the matching installer when a new
    version is published, and lets you run it right from the banner.</p>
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
  "use-recent-room": (el) => run(el.dataset.role === "host" ? "host_code" : "join", { code: el.dataset.code }),
  "remove-recent-room": (el) => run("remove_recent_room", { code: el.dataset.code, role: el.dataset.role }),
  "accept-trainer-name": (el) => {
    const name = el.dataset.name;
    if (!name) return;
    return run("set_settings", { settings: { ...snap.settings, name, namePrompted: true } }, `Online name set to ${name}.`);
  },
  "dismiss-trainer-name": () => run("set_settings", { settings: { ...snap.settings, namePrompted: true } }, "Keeping PLAYER as your online name."),
  "check-updates": () => run("check_for_updates"),
  "download-update": () => run("download_update", {}, "Update downloaded. Click RUN INSTALLER to install it."),
  "open-update": () => run("open_update_installer"),
  "open-release": () => run("open_release_page"),
  "dismiss-update": () => run("dismiss_update"),
  "update-notes": async () => {
    const rel = snap.update?.available;
    if (!rel) return;
    const action = await dialog(`DMG-84 v${rel.version}`,
      `<p>Release tag: <strong>${esc(rel.tag)}</strong></p>
       ${rel.assetName ? `<p class="muted">Installer: ${esc(rel.assetName)}</p>` : ""}
       <div class="update-notes">${esc(rel.notes || "No release notes provided.")}</div>`,
      [
        { label: "CLOSE", value: false },
        ...(rel.downloadUrl
          ? [{ label: `DOWNLOAD v${rel.version}`, value: "download", primary: true }]
          : [{ label: "OPEN ON GITHUB", value: "open", primary: true }]),
      ]);
    if (action === "download") run("download_update", {}, "Update downloaded. Click RUN INSTALLER to install it.");
    if (action === "open") run("open_release_page");
  },
  "lobby-ping": (el) => run("send_online_message", { kind: "ping", text: el.dataset.text }),
  builds: (el) => openBuilds(el.dataset.port),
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
  setup: (el) => setup.open(el.dataset.port),
  reveal: (el) => run("reveal", { what: el.dataset.what }),
  "filter-saves": (el) => {
    if (saveCalculator === el.dataset.id) return;
    saveCalculator = el.dataset.id;
    $("page-saves").scrollTop = 0;
    renderSaves();
    $("save-calculators").querySelector('[aria-pressed="true"]')?.focus({ preventScroll: true });
  },
  "select-files-calc": (el) => {
    if (filesPort === el.dataset.port) return;
    filesPort = el.dataset.port;
    fileSelection.clear();
    $("file-search").value = "";
    $("page-files").scrollTop = 0;
    renderFiles();
    $("file-calculators").querySelector('[aria-pressed="true"]')?.focus({ preventScroll: true });
  },
  "sort-files": (el) => {
    fileSortDirection = fileSort === el.dataset.sort ? -fileSortDirection : 1;
    fileSort = el.dataset.sort;
    renderFileTable();
  },
  refresh: (el) => run("refresh", { port: el.dataset.port }),
  backup: (el) =>
    run("backup", { port: el.dataset.port }, ({ created, blank }) => {
      const status = created ? `Backed up ${created} new save${created === 1 ? "" : "s"}.` : "No new saves to back up.";
      return blank ? `${status} Skipped ${blank} blank save${blank === 1 ? "" : "s"}.` : status;
    }),
  install: async (el) => {
    const port = el.dataset.port;
    const ok = await confirm("INSTALL TIBOYLNK",
      `This sends TIBOYLNK, TIBoyLnk and USBDRVCE to the Archive of ${calcName(port)}. Saves and games are not touched. It needs about 61 KB of Archive space.`,
      "INSTALL");
    if (ok) run("install", { port }, `TIBOYLNK files installed on ${calcName(port)}.`);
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
  "delete-file": async (el) => {
    const { port, index, key, name, kind } = el.dataset;
    const calc = snap.calcs.find((c) => c.port === port);
    if (!calc) return;
    const target = `${calcName(port)}${calc.model ? ` · ${calc.model}` : ""}`;
    const ok = await dialog("DELETE FILE?",
      `<p>Delete <b>${esc(name)}</b> (${esc(kind)}) from ${esc(target)}?</p>`,
      [{ label: "CANCEL", value: false }, { label: "DELETE", value: true }]);
    if (ok) run("delete_file", { port, index: Number(index), key }, `Deleted ${name}.`);
  },
  "receive-files": async () => {
    const selection = selectedFiles();
    if (!selection?.files.length) return;
    try {
      const dir = await T.dialog.open({ directory: true, title: "Download selected files to this folder" });
      if (!dir) return;
      const { calc, files } = selection;
      const live = snap.calcs.find((c) => c.port === calc.port);
      const byKey = new Map(live?.files.map((file) => [fileKey(file), file.index]));
      const indices = files.map((file) => byKey.get(fileKey(file)));
      if (indices.some((index) => index == null)) return toast("The calculator or file list changed. Select the files again.");
      const targets = indices.map((index, i) => [index, files[i].deleteKey ?? null]);
      await run("receive_files", { port: calc.port, dir, targets }, (n) => `Downloaded ${n} files.`);
    } catch (e) {
      toast(String(e));
    }
  },
  "delete-files": async () => {
    const selection = selectedFiles();
    const files = selection?.files.filter((file) => file.deleteKey);
    if (!files?.length) return;
    const { port, model } = selection.calc;
    const target = `${calcName(port)}${model ? ` · ${model}` : ""}`;
    const ok = await dialog("DELETE SELECTED FILES?",
      `<p>Delete ${files.length} selected ${files.length === 1 ? "file" : "files"} from ${esc(target)}?</p>
       ${files.some((file) => file.isSave) ? "<p>Selected saves will be backed up before deletion.</p>" : ""}`,
      [{ label: "CANCEL", value: false }, { label: "DELETE", value: true }]);
    if (!ok) return;
    const targets = files.map((file) => [file.index, file.deleteKey]);
    await run("delete_files", { port, targets }, (n) => `Deleted ${n} files.`);
  },
  "copy-diagnostics": async () => {
    const report = diagnostics(snap);
    try {
      await navigator.clipboard.writeText(report);
      toast("Diagnostics copied.");
    } catch {
      const close = dialog("DIAGNOSTICS", `<textarea id="diagnostic-report" aria-label="Diagnostics" readonly>${esc(report)}</textarea>`,
        [{ label: "CLOSE", value: true }]);
      $("diagnostic-report").select();
      await close;
    }
  },
  "note-backup": async (el) => {
    const b = snap.backups.find((backup) => backup.id === el.dataset.id);
    if (!b) return;
    const result = dialog("BACKUP NOTE", `<label class="field"><span>Note for the ${esc(when(b.savedAt))} backup</span>
      <textarea id="backup-note" maxlength="500" rows="4">${esc(b.note ?? "")}</textarea></label>`,
      [{ label: "CANCEL", value: false }, { label: "SAVE NOTE", value: true, primary: true }]);
    $("backup-note").focus();
    if (await result) run("note_backup", { id: b.id, note: $("backup-note").value.trim() || null }, "Backup note saved.");
  },
  "inspect-backup": (el) => openSaveInspector(el.dataset.id),
  "inspect-active": (el) => openSaveInspector({ port: el.dataset.port, saveName: el.dataset.save }),
  "delete-backup": async (el) => {
    const b = snap.backups.find((backup) => backup.id === el.dataset.id);
    if (!b) return;
    const ok = await dialog("DELETE BACKUP?",
      `<p>Permanently delete the ${esc(b.saveName)} backup from ${esc(when(b.savedAt))} on this computer?</p>`,
      [{ label: "CANCEL", value: false }, { label: "DELETE", value: true }]);
    if (ok) run("delete_backup", { id: b.id }, "Backup deleted.");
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
    const sync = await confirmWithClock(
      "RESTORE THIS SAVE?",
      `This puts ${esc(who)} on ${calcName(port)} as ${esc(b.saveName)}. The save on the calculator now is backed up first, so you can switch back.`,
      "RESTORE",
      b.size > 8192,
    );
    if (sync) run("restore", { port, id: b.id, ...sync }, `Restored. Load the game and choose CONTINUE.`);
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
    const targetFile = saves.find((s) => s.name === target);
    const sync = await confirmWithClock(
      "IMPORT THIS SAVE?",
      `This replaces ${esc(target)} on ${calcName(port)}. The save there now is backed up first.`,
      "IMPORT",
      !targetFile || targetFile.size > 8192,
    );
    if (sync) run("import_sav", { port, path: file, target, ...sync }, "Imported. Load the game and choose CONTINUE.");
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

for (const event of ["pointerdown", "keydown"]) {
  document.addEventListener(event, () => { if (snap?.settings.soundChime) unlockChime(); }, { capture: true });
}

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

$("lobby-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  if (snap.online?.lobby !== "ready") return;
  const input = $("lobby-text");
  const original = input.value;
  const text = original.trim();
  if (text && (await run("send_online_message", { kind: "chat", text })) !== undefined && input.value === original) {
    input.value = "";
  }
});

$("file-search").addEventListener("input", renderFileTable);
$("log-category").addEventListener("change", renderLog);
$("select-all-files").addEventListener("change", (event) => {
  const calc = snap.calcs.find((c) => c.port === filesPort);
  if (!calc || calc.job) return;
  fileSelection.clear();
  if (event.target.checked) for (const file of matchingFiles(calc)) fileSelection.add(fileKey(file));
  renderFileTable();
});
$("file-rows").addEventListener("change", (event) => {
  const key = event.target.dataset.fileSelection;
  if (key == null) return;
  if (event.target.checked) fileSelection.add(key);
  else fileSelection.delete(key);
  renderFileTable();
  [...$("file-rows").querySelectorAll("[data-file-selection]")]
    .find((checkbox) => checkbox.dataset.fileSelection === key)?.focus({ preventScroll: true });
});

// ---------- start --------------------------------------------------------------------------

async function start() {
  snap = await invoke("snapshot");
  render();
  if (snap.settings.setupSeen === false) setup.open();
  await T.event.listen("snapshot", (e) => {
    snap = e.payload;
    render();
  });
  await T.event.listen("confirm-close", async () => {
    const ok = await confirm("QUIT DMG-84?",
      "A link cable or file transfer is running. Quitting now cuts it off, and a game in the middle of a trade or battle will show a link error.",
      "QUIT");
    if (ok) invoke("quit");
  });
  initWindowTitlebar();
  T.webview?.getCurrentWebview().onDragDropEvent((e) => {
    const type = e.payload.type;
    document.body.classList.toggle("dragging", type === "over" || type === "enter");
    if (type === "drop" && !$("setup").open) {
      showTab("files");
      sendPaths(e.payload.paths);
    }
  });
  setInterval(renderFrame, 500);
}

function initWindowTitlebar() {
  if (!T.window?.getCurrentWindow || !/Windows/i.test(navigator.userAgent)) return;
  const appWindow = T.window.getCurrentWindow();
  const template = $("window-titlebar-template");
  for (const mount of document.querySelectorAll("[data-window-titlebar]")) {
    mount.append(template.content.cloneNode(true));
  }
  document.body.classList.add("has-window-titlebar");

  const syncMaximize = async () => {
    const maximized = await appWindow.isMaximized();
    for (const button of document.querySelectorAll('[data-window-action="maximize"]')) {
      button.dataset.maximized = String(maximized);
      const label = maximized ? "Restore window" : "Maximize";
      button.setAttribute("aria-label", label);
      button.title = label;
    }
  };
  const report = (error) => toast(String(error));
  syncMaximize().catch(report);
  appWindow.onResized(() => syncMaximize().catch(report)).catch(report);
  document.addEventListener("click", async (event) => {
    const action = event.target.closest("[data-window-action]")?.dataset.windowAction;
    try {
      if (action === "minimize") await appWindow.minimize();
      if (action === "maximize") { await appWindow.toggleMaximize(); await syncMaximize(); }
      if (action === "close") await appWindow.close();
    } catch (error) { report(error); }
  });
}

start();
