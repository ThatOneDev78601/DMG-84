// Stand-in for the app backend when the page is opened in an ordinary browser, so the
// interface can be previewed and checked without calculators. The real app never uses it.
// Pick a scene with the address: index.html#local, #online, #relay, #files, #saves, #empty.
(() => {
  if (window.__TAURI__) return;
  const scene = (location.hash || "#local").slice(1);
  const tab = new URLSearchParams(location.search).get("tab");
  const now = Math.floor(Date.now() / 1000);
  const end = (alive) => ({ attached: true, alive, revision: 12, lastClose: null });
  const cable = (exchanged, avg = 1.2) => ({ a: end(true), b: end(true), exchanged, retries: 0, rescued: 0, lastMs: avg, averageMs: avg, worstMs: 17 });
  const files = [
    ["PokemSAV", "AppVar", 30411, true, true], ["Pokem", "AppVar", 222, true, false],
    ["TIBOYLNK", "Program", 466, true, false], ["TIBoyLnk", "AppVar", 51143, true, false],
    ["USBDRVCE", "AppVar", 8999, true, false], ["PokemR00", "AppVar", 61002, true, false],
    ["PokemR01", "AppVar", 61002, true, false], ["ARTIFICE", "Program", 1201, false, false],
  ].map(([name, kind, size, archived, isSave], index) => ({ index, name, kind, size, archived, isSave }));
  const homeCalc = (port, extra = {}) => ({
    port, linkMode: false, needsDriver: false, model: "TI-84 Plus CE", os: "5.4.0.0034",
    freeRam: 131072, freeArchive: 1250000, bundle: "installed", files, job: null, error: null, plugged: null, ...extra,
  });
  const linkCalc = (port, plugged) => ({ ...homeCalc(port), linkMode: true, os: null, files: [], bundle: null, plugged });
  const trainer = (name, id, hours, badges) => ({ name, id, hours, minutes: 34, badges, party: 6, caught: 41 });
  const backups = [
    { id: "PokemSAV/20261211-154210-a1b2c3d4", saveName: "PokemSAV", savedAt: now - 300, lastSeen: now - 300, size: 32816, sha256: "a1", trainer: trainer("ROCKY", 54321, 41, 6), reason: "backup" },
    { id: "PokemSAV/20261210-091500-b1b2c3d4", saveName: "PokemSAV", savedAt: now - 90000, lastSeen: now - 90000, size: 32816, sha256: "b1", trainer: trainer("ROCKY", 54321, 39, 5), reason: "before restore" },
    { id: "PokemSAV/20261202-171500-c1b2c3d4", saveName: "PokemSAV", savedAt: now - 800000, lastSeen: now - 800000, size: 32816, sha256: "c1", trainer: trainer("KRIS", 1207, 7, 1), reason: "backup" },
    { id: "TetrisSAV/20261201-101500-d1b2c3d4", saveName: "TetrisSAV", savedAt: now - 900000, lastSeen: now - 900000, size: 8192, sha256: "d1", trainer: null, reason: "imported" },
  ];
  const base = { calcs: [], cables: [], online: null, backups,
    settings: { name: "GOLD", autoBackup: true, setupSeen: true, recentRooms: [], soundChime: false, namePrompted: true, skippedUpdate: null },
    update: { status: "idle", currentVersion: "0.1.0", available: null, downloadedPath: null, downloadedBytes: 0, totalBytes: null, detail: null },
    usbError: null,
    log: ["Calculator plugged in (home screen)", "Backed up PokemSAV (ROCKY)", "Calculator plugged in (Link Cable on)", "Calculator plugged in (Link Cable on)"] };
  const online = (phase, extra = {}) => ({ role: "host", code: "K7QM-2XPR", phase, detail: null, friend: null, rttMs: null, direct: null,
    cable: { a: end(true), b: { attached: false, alive: false, revision: null, lastClose: null }, exchanged: 0, retries: 0, rescued: 0, lastMs: 0, averageMs: 0, worstMs: 0 }, ...extra });
  const scenes = {
    empty: { ...base, backups: [], log: [] },
    local: { ...base, calcs: [linkCalc("1-1", { kind: "cable", cable: 0, side: "a" }), linkCalc("1-2", { kind: "cable", cable: 0, side: "b" }), homeCalc("1-3")], cables: [cable(1189)] },
    waiting: { ...base, calcs: [linkCalc("1-1", { kind: "online", side: "a" })], online: online("waiting") },
    online: { ...base, calcs: [linkCalc("1-1", { kind: "online", side: "a" })], online: online("connected", { friend: "SILVER", rttMs: 46, direct: true, cable: cable(812, 48) }) },
    relay: { ...base, calcs: [linkCalc("1-1", { kind: "online", side: "a" })], online: online("connected", { friend: "SILVER", rttMs: 41, direct: false, cable: cable(300, 50) }) },
    files: { ...base, calcs: [homeCalc("1-1", { job: { label: "Sending TIBoyLnk (2/3)", done: 30000, total: 51200 } }), homeCalc("1-2", { model: "TI-84 Plus CE Python", os: "5.8.1.0012", bundle: "missing", freeArchive: 382000, files: files.slice(0, 2) })] },
    saves: { ...base, calcs: [homeCalc("1-1", { deviceId: "MOCK01", activeSaves: [{ saveName: "PokemSAV", sha256: "a1", size: 32816, blank: false, trainer: trainer("ROCKY", 54321, 41, 6), rtc: null }] })] },
  };
  const snap = scenes[scene] ?? scenes.local;
  for (const calc of snap.calcs) {
    calc.files = calc.files.map((file) => ({ ...file, deleteKey: `${calc.port}:${file.index}` }));
  }
  window.__MOCK_TAURI__ = {
    core: {
      invoke: async (cmd, args) => {
        if (cmd === "snapshot") return snap;
        if (cmd === "preview_artifice") {
          const calc = snap.calcs.find((c) => c.port === args?.port) ?? snap.calcs[0];
          const os = calc?.os ?? "5.4.0.0034";
          const parts = os.split(".").map(Number);
          const v = parts[0] * 10000 + parts[1] * 100 + (parts[2] || 0);
          const target = v < 50500 ? "notNeeded" : v <= 50804 ? "v2_1" : v === 50805 ? "v3" : "unsupportedNewer";
          const status = target === "notNeeded" ? "notNeeded" : target === "unsupportedNewer" ? "unsupported" : "ready";
          return {
            fingerprint: `mock-${os}`, os, model: calc?.model ?? "TI-84 Plus CE", target, status,
            willReplace: [], requiredArchive: target === "v2_1" ? 921 : 0, requiredRam: target === "v3" ? 32790 : 0,
            freeArchive: calc?.freeArchive ?? 500000, freeRam: calc?.freeRam ?? 131072, ramItems: 0,
            hasInequalz: true, hasAsmHook2: false, hasCesium: false,
          };
        }
        if (cmd === "install_artifice") {
          const calc = snap.calcs.find((c) => c.port === args?.port) ?? snap.calcs[0];
          const os = calc?.os ?? "5.8.1.0012";
          const v3 = os.startsWith("5.8.5");
          return {
            fingerprint: `mock-${os}-done`, os, model: calc?.model ?? "TI-84 Plus CE",
            target: v3 ? "v3" : "v2_1", status: v3 ? "staged" : "alreadyInstalled",
            willReplace: [], requiredArchive: 0, requiredRam: v3 ? 309 : 0,
            freeArchive: calc?.freeArchive ?? 500000, freeRam: calc?.freeRam ?? 131072, ramItems: 0,
            hasInequalz: true, hasAsmHook2: false, hasCesium: false,
          };
        }
        return null;
      },
    },
    event: { listen: async () => () => {} },
    dialog: { open: async () => null, save: async () => null },
  };
  if (tab) addEventListener("load", () => setTimeout(() => document.querySelector(`[data-tab="${tab}"]`)?.click(), 50));
})();
