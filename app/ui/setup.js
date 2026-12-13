export function createSetupWizard({ getSnapshot, invoke, openFile, calcName, calcSvg, pcSvg, wire, progress, setHTML, esc, showTab }) {
  const dialog = document.getElementById("setup");
  const body = document.getElementById("setup-body");
  const skip = dialog.querySelector(".setup-skip");
  const stages = dialog.querySelectorAll("[data-stage]");
  const amount = (bytes) => bytes == null ? "Unavailable" : `${bytes.toLocaleString()} bytes`;
  const button = (action, label, { primary = false, disabled = false, small = false, data = "" } = {}) =>
    `<button type="button" class="btn${primary ? " primary" : ""}${small ? " small" : ""}" data-setup="${action}" ${data} ${disabled ? "disabled" : ""}>${label}</button>`;
  let deviceId = null;
  let step = "artifice";
  let artificePlan = null;
  let artificeRequestId = 0;
  let v3WaitingReboot = false;
  let v3SawDisconnect = false;
  let installedPort = null;
  let path = null;
  let plan = null;
  let pendingDelete = null;
  let error = "";
  let busy = false;
  let transferringGame = false;
  let connectionChoice = null;

  const selected = () => deviceId && getSnapshot().calcs.find((c) => c.deviceId === deviceId && !c.linkMode && !c.needsDriver);
  const identity = (c) => `${calcName(c.port)} · ${c.model}`;
  const isArtificeVar = (f) =>
    (f.name === "A" && f.kind === "Program" && f.size === 904)
    || (f.name === "PPPP" && f.kind === "Program")
    || (f.name === "INEQUVAR" && f.kind === "AppVar");
  const candidates = (c) => c.files.filter((f) => f.archived && f.deleteKey && !f.isSave
    && ["Program", "AppVar"].includes(f.kind)
    && !isArtificeVar(f)
    && !/^(?:Pokem|TI-?Boy|USBDRV|Cesium|arTIfiCE)/i.test(f.name)
    && !/(?:SAV|Sv[0-9]|Bk[0-9]|R[0-9]{2,3})$/i.test(f.name))
    .sort((a, b) => b.size - a.size);

  function resetTarget() {
    step = "artifice";
    artificePlan = null;
    artificeRequestId++;
    v3WaitingReboot = false;
    v3SawDisconnect = false;
    path = null;
    plan = null;
    pendingDelete = null;
  }

  function hasAsmHook2(c) {
    return Boolean(c?.files?.some((f) => f.kind === "App" && /^AsmHook2$/i.test(f.name)));
  }

  function launchStepOne(targetCalc) {
    if (artificePlan?.hasAsmHook2 || artificePlan?.target === "v3" || hasAsmHook2(targetCalc)) {
      return "If you reset RAM since enabling it, press <b>apps</b> and launch <b>AsmHook2</b> once; then launch <b>TIBOYLNK</b> from <b>prgm</b> and load Pokémon Crystal.";
    }
    if (artificePlan?.target === "v2_1") {
      return "Press <b>prgm</b> → <b>TI-Basic</b> (if asked) → <b>A</b> → <b>Enter</b> to open arTIfiCE, then launch <b>TIBOYLNK</b> and load Pokémon Crystal.";
    }
    if (artificePlan?.target === "notNeeded") {
      return "Run <b>Asm(prgmTIBOYLNK)</b> from the home screen (or launch <b>TIBOYLNK</b> in your shell) and load Pokémon Crystal.";
    }
    return "Launch <b>TIBOYLNK</b> on the calculator and load Pokémon Crystal.";
  }

  function renderArtifice(c, locked) {
    const osText = artificePlan?.os || c.os;
    const header = `<h3>${esc(identity(c))}</h3><p class="muted">Step 1 of 2 · TI-OS ${esc(osText || "reading…")} · TI-OS home screen</p>`;
    if (!artificePlan) {
      const waitJob = c.job ?? (busy ? { label: "Checking TI-OS and arTIfiCE", done: 0, total: 0 } : null);
      return `${header}
        <div class="setup-panel"><p>Detecting TI-OS version and checking arTIfiCE status…</p></div>
        ${progress(waitJob)}
        <div class="dialog-buttons setup-buttons">
          ${button("skip", "Close", { disabled: locked })}
          ${button("change", "Switch calc", { disabled: locked })}
          ${button("check-artifice", "Check again", { disabled: locked })}
        </div>`;
    }

    const { target, status } = artificePlan;
    let bodyHtml = "";
    let buttons = "";

    if (target === "notNeeded") {
      bodyHtml = `<div class="setup-panel">
        <p><b>TI-OS ${esc(artificePlan.os)} supports native assembly programs.</b></p>
        <p>arTIfiCE is not needed on TI-OS 5.4 or earlier.</p>
      </div>`;
      buttons = `
        ${button("skip", "Close", { disabled: locked })}
        ${button("change", "Switch calc", { disabled: locked })}
        ${button("check-artifice", "Recheck", { disabled: locked })}
        ${button("continue-crystal", "Continue", { primary: true, disabled: locked })}`;
    } else if (target === "v2_1" && status === "alreadyInstalled") {
      bodyHtml = `<div class="setup-panel">
        ${artificePlan.hasAsmHook2
          ? `<p><b>AsmHook2 is already installed</b> on TI-OS ${esc(artificePlan.os)}.</p>`
          : `<p><b>arTIfiCE v2.1 (program A) is installed</b> for TI-OS ${esc(artificePlan.os)}.</p>
             <p class="muted">To launch TI-Boy later: press <b>prgm</b> → <b>TI-Basic</b> (if prompted) → <b>A</b> → <b>Enter</b> (press <b>mode</b> to quit).</p>`}
      </div>`;
      buttons = `
        ${button("skip", "Close", { disabled: locked })}
        ${button("change", "Switch calc", { disabled: locked })}
        ${button("check-artifice", "Recheck", { disabled: locked })}
        ${button("continue-crystal", "Continue", { primary: true, disabled: locked })}`;
    } else if (target === "v2_1" && status === "ready") {
      const free = artificePlan.freeArchive;
      const short = free != null ? Math.max(0, artificePlan.requiredArchive - free) : 0;
      const canInstall = free != null && short === 0;
      bodyHtml = `<div class="setup-panel">
        <p><b>Detected TI-OS ${esc(artificePlan.os)}</b> — needs <b>arTIfiCE v2.1</b> (program <b>A</b> in Archive).</p>
        <div class="setup-storage">
          <span>Archive free <b>${amount(free)}</b></span>
          <span>Needed <b>${amount(artificePlan.requiredArchive)}</b></span>
          ${short ? `<span class="setup-deficit">Free at least ${amount(short)} more</span>` : ""}
        </div>
        ${artificePlan.willReplace.length ? `<p>This replaces the existing program <b>${esc(artificePlan.willReplace.join(", "))}</b> on this calculator.</p>` : ""}
      </div>`;
      buttons = `
        ${button("skip", "Close", { disabled: locked })}
        ${button("change", "Switch calc", { disabled: locked })}
        ${button("continue-crystal", "Skip", { disabled: locked })}
        ${button("install-artifice", artificePlan.willReplace.length ? "Update arTIfiCE v2.1" : "Install arTIfiCE v2.1", {
          primary: true, disabled: locked || !canInstall,
        })}`;
    } else if (target === "v3" && status === "alreadyInstalled") {
      bodyHtml = `<div class="setup-panel">
        <p><b>AsmHook2 (arTIfiCE v3) is installed</b> for TI-OS ${esc(artificePlan.os)}.</p>
        <p class="muted">If TIBOYLNK won't launch after a RAM reset, open <b>apps</b> → launch <b>AsmHook2</b> once (no PC needed).</p>
      </div>`;
      buttons = `
        ${button("skip", "Close", { disabled: locked })}
        ${button("change", "Switch calc", { disabled: locked })}
        ${button("check-artifice", "Recheck", { disabled: locked })}
        ${button("continue-crystal", "Continue", { primary: true, disabled: locked })}`;
    } else if (target === "v3" && status === "missingInequalz") {
      bodyHtml = `<div class="setup-panel">
        <p><b>Detected TI-OS ${esc(artificePlan.os)}</b> — needs <b>arTIfiCE v3</b>, which requires TI's <b>Inequalz</b> app.</p>
        <p><b>Inequalz was not found on this calculator.</b> Install the Inequalz app with TI Connect CE, quit TI Connect CE, and click <b>Check again</b>.</p>
      </div>`;
      buttons = `
        ${button("skip", "Close", { disabled: locked })}
        ${button("change", "Switch calc", { disabled: locked })}
        ${button("continue-crystal", "Skip", { disabled: locked })}
        ${button("check-artifice", "Check again", { primary: true, disabled: locked })}`;
    } else if (target === "v3" && status === "ready") {
      const free = artificePlan.freeRam;
      const short = free != null ? Math.max(0, artificePlan.requiredRam - free) : 0;
      bodyHtml = `<div class="setup-panel">
        <p><b>Detected TI-OS ${esc(artificePlan.os)}</b> — needs <b>arTIfiCE v3</b> (two-step RAM install for AsmHook2).</p>
        <div class="setup-storage">
          <span>RAM free <b>${amount(free)}</b></span>
          <span>Needed <b>${amount(artificePlan.requiredRam)}</b></span>
          ${short ? `<span class="setup-deficit">Reset RAM to free space</span>` : ""}
          ${button("check-artifice", "Recheck", { small: true, disabled: locked })}
        </div>
        <ol class="help-list">
          <li>Archive or back up anything important, then perform a <b>RAM reset</b> (2nd + + → 7 → 1, or hold <b>RESET</b> on back 3–4 s).${artificePlan.ramItems ? ` <b>(${artificePlan.ramItems} unarchived item${artificePlan.ramItems === 1 ? "" : "s"} currently in RAM.)</b>` : ""}</li>
          <li>Leave the calculator at the home screen and click <b>Send v3 (1/2)</b> to send arTIfiCE.8xp (PPPP) to RAM.</li>
        </ol>
        ${artificePlan.willReplace.length ? `<p>Replaces existing <b>${esc(artificePlan.willReplace.join(", "))}</b> in RAM.</p>` : ""}
      </div>`;
      buttons = `
        ${button("skip", "Close", { disabled: locked })}
        ${button("change", "Switch calc", { disabled: locked })}
        ${button("continue-crystal", "Skip", { disabled: locked })}
        ${button("install-artifice", "Send v3 (1/2)", { primary: true, disabled: locked || short > 0 })}`;
    } else if (target === "v3" && status === "staged") {
      bodyHtml = `<div class="setup-panel">
        <p><b>Detected TI-OS ${esc(artificePlan.os)}</b> — step 1 complete (<b>PPPP</b> is in RAM).</p>
        <ol class="help-list">
          <li>On the calculator, press <b>apps</b> (or 2nd + apps on TI-83 Premium CE) and open <b>Inequalz</b>.</li>
          <li>Press any key to dismiss the splash screen, and <b>stay on the Functions (Y=) screen</b>.</li>
          <li>Click <b>Send trigger (2/2)</b> below. The calculator will install <b>AsmHook2</b> and reboot automatically.</li>
        </ol>
      </div>`;
      buttons = `
        ${button("skip", "Close", { disabled: locked })}
        ${button("install-artifice", "Resend step 1", { disabled: locked })}
        ${button("continue-crystal", "Skip", { disabled: locked })}
        ${button("install-artifice-trigger", "Send trigger (2/2)", { primary: true, disabled: locked })}`;
    } else {
      bodyHtml = `<div class="setup-panel">
        ${target === "unsupportedNewer"
          ? `<p><b>Detected TI-OS ${esc(artificePlan.os)}</b> — newer than arTIfiCE v3 (supports up to 5.8.5).</p>
             <p>No compatible arTIfiCE version is available for this OS. You can still transfer the game files if you have another way to launch TIBOYLNK.</p>`
          : `<p><b>Could not determine TI-OS version</b> (${esc(artificePlan.os || "unavailable")}).</p>
             <p>Reconnect at the TI-OS home screen and recheck, or continue if you already have a launcher.</p>`}
      </div>`;
      buttons = `
        ${button("skip", "Close", { disabled: locked })}
        ${button("change", "Switch calc", { disabled: locked })}
        ${button("check-artifice", "Recheck", { disabled: locked })}
        ${button("continue-crystal", "Continue", { primary: true, disabled: locked })}`;
    }

    return `${header}${bodyHtml}${progress(c.job)}<div class="dialog-buttons setup-buttons">${buttons}</div>`;
  }

  function renderV3Reboot(c, locked) {
    if (!c) v3SawDisconnect = true;
    if (c && hasAsmHook2(c)) {
      return `<h3>${esc(identity(c))}</h3><p class="muted">Step 1 of 2 · TI-OS ${esc(c.os)} · AsmHook2 detected</p>
        <div class="setup-panel">
          <p><b>AsmHook2 (arTIfiCE v3) is installed.</b></p>
          <ol class="help-list">
            <li>On the calculator, press <b>apps</b> and launch <b>AsmHook2</b> once to enable assembly programs.</li>
            <li>AsmHook2 stays installed across reboots and RAM resets (just launch it again after a RAM reset).</li>
          </ol>
        </div>
        <div class="dialog-buttons setup-buttons">
          ${button("skip", "Close", { disabled: locked })}
          ${button("continue-crystal", "Continue", { primary: true, disabled: locked })}
        </div>`;
    }
    if (v3SawDisconnect && c && c.os && !c.job) {
      return `<h3>${esc(identity(c))}</h3><p class="muted">Step 1 of 2 · TI-OS ${esc(c.os)}</p>
        <div class="setup-panel">
          <p><b>AsmHook2 did not appear after reconnecting.</b></p>
          <p>Make sure <b>Inequalz</b> is open on the Functions (<b>Y=</b>) screen when sending the trigger. Perform a RAM reset (2nd + + → 7 → 1) and try again.</p>
        </div>
        <div class="dialog-buttons setup-buttons">
          ${button("skip", "Close", { disabled: locked })}
          ${button("continue-crystal", "Skip", { disabled: locked })}
          ${button("retry-v3", "Try arTIfiCE v3 again", { primary: true, disabled: locked })}
        </div>`;
    }
    return `<h3>Waiting for calculator to reboot</h3>
      <p class="muted">Step 1 of 2 · arTIfiCE v3</p>
      <div class="progress unknown"><i style="width:30%"></i></div>
      <p>The calculator should install <b>AsmHook2</b> and reboot back to the TI-OS home screen.</p>
      <p class="muted">Wait a few seconds for it to reconnect. If nothing happened, verify Inequalz was open on Y= and try again.</p>
      <div class="dialog-buttons setup-buttons">
        ${button("skip", "Close", { disabled: busy })}
        ${button("retry-v3", "Try again", { disabled: locked })}
        ${c ? button("check-artifice", "Check calculator", { disabled: locked }) : ""}
      </div>`;
  }

  function render() {
    if (!dialog.open) return;
    const snap = getSnapshot();
    const c = selected();
    let scene = "prepare";
    let stepArt = "";
    let usbState = "idle";
    let content;
    if (installedPort !== null) {
      const target = snap.calcs.find((calc) => calc.port === installedPort);
      let myEnd = null;
      if (target?.plugged?.kind === "cable") {
        const cable = snap.cables[target.plugged.cable];
        myEnd = target.plugged.side === "a" ? cable?.a : cable?.b;
      } else if (target?.plugged?.kind === "online" && snap.online) {
        const cable = snap.online.cable;
        myEnd = target.plugged.side === "a" ? cable?.a : cable?.b;
      }
      const linking = Boolean(target?.linkMode);
      const alive = Boolean(linking && myEnd?.alive);
      const heading = alive ? "Connected to PC!" : linking ? "Connecting to PC…" : "Launch check pending";
      const calcState = alive ? "Link ready" : linking ? "Starting…" : target ? "At home screen" : "Reconnecting…";
      const pcState = alive ? "Connected" : linking ? "Listening" : "Waiting";
      const diagram = `<div class="setup-panel">
        <div class="cable setup-link">
          <div class="calc">${calcSvg(linking)}${`<span class="who">${esc(calcName(installedPort))}</span>`}${calcState}</div>
          ${wire("setup", alive, alive)}
          <div class="calc pc">${pcSvg(alive)}<span class="who">THIS PC</span>${pcState}</div>
        </div>
      </div>`;
      const details = alive
        ? `<p><b>TIBOYLNK is connected to this PC over USB</b>${myEnd?.revision != null ? ` (link rev ${myEnd.revision})` : ""}. Click Done to link with a second calculator or an online room.</p>`
        : linking
          ? `<p>${target?.error ? esc(target.error) : "Calculator detected in Link Cable mode. Waiting for TIBOYLNK handshake…"}</p>`
          : `${!artificePlan || (artificePlan.status !== "alreadyInstalled" && artificePlan.status !== "notNeeded" && !hasAsmHook2(target))
              ? "<p>Verify that TIBOYLNK can launch and connect to this PC:</p>" : ""}
            <ol class="help-list">
              <li>${launchStepOne(target)}</li>
              <li>Press <b>CLEAR</b>, open <b>Link Cable</b>, and select <b>Connect Link Cable</b> to test the PC link.</li>
            </ol>
            <p class="muted">If TI-OS reports insufficient memory at launch, check RAM FREE in TI-OS Memory Management.</p>`;
      scene = "finish";
      stepArt = "complete";
      content = `<h3 class="setup-verified"><span aria-hidden="true"></span>Files installed</h3>
        ${diagram}
        <h3>${heading}</h3>
        ${details}
        <div class="dialog-buttons">${button("finish", "Done", { primary: true })}</div>`;
    } else if (deviceId && v3WaitingReboot) {
      stepArt = c && hasAsmHook2(c) ? "artifice-v3-launch"
        : v3SawDisconnect && c && c.os && !c.job ? "artifice-v3-staged" : "artifice-v3-reboot";
      content = renderV3Reboot(c, busy || Boolean(c?.job));
    } else if (!c) {
      const available = snap.calcs.filter((calc) => !calc.linkMode && !calc.needsDriver && calc.deviceId);
      const reading = snap.calcs.some((calc) => !calc.linkMode && !calc.needsDriver && !calc.deviceId);
      scene = "connect";
      usbState = reading ? "reading" : available.length ? "connected" : "waiting";
      const choice = available.find((calc) => calc.deviceId === connectionChoice) ?? available[0];
      const hint = deviceId ? "Reconnect the same calculator at its TI-OS home screen to continue."
        : "Plug in a TI-84 Plus CE or CE Python and leave it at the TI-OS home screen.";
      content = `<h3 id="setup-connect-heading">Choose a calculator</h3>${available.length ? "" : `<p>${hint}</p>`}
        ${reading || !available.length ? `<p class="setup-usb-status" role="status">${reading ? "Reading calculator over USB…" : "Waiting for USB connection…"}</p>` : ""}
        ${snap.calcs.some((calc) => calc.needsDriver) ? '<p>Install the USB driver with TI Connect CE, then close TI Connect CE and reconnect.</p>' : ""}
        ${snap.calcs.some((calc) => calc.linkMode) ? '<p>Exit TIBOYLNK to the TI-OS home screen for file transfer.</p>' : ""}
        ${snap.calcs.some((calc) => calc.error) ? '<p>Close other calculator apps that may be using USB, then reconnect or refresh from Files.</p>' : ""}
        <div class="setup-calculators" role="radiogroup" aria-labelledby="setup-connect-heading">${available.map((calc) => `
          <label class="setup-calculator-option">
            <input type="radio" name="setup-calculator" value="${esc(calc.deviceId)}" ${calc === choice ? "checked" : ""} ${busy ? "disabled" : ""}>
            <span class="setup-option-check" aria-hidden="true"></span>
            <span><b>${esc(calc.model)}</b><small>${available.length > 1 ? `${esc(calcName(calc.port))} · ` : ""}OS ${esc(calc.os)} · Connected</small></span>
          </label>`).join("")}</div>
        ${choice ? `<div class="setup-connect-action">${button("select", "Continue", { primary: true, disabled: busy, data: `data-id="${esc(choice.deviceId)}"` })}</div>` : ""}`;
    } else if (step === "artifice") {
      if (c.job) stepArt = "transferring";
      else if (!artificePlan) usbState = "reading";
      else if (artificePlan.target === "v2_1") stepArt = "artifice-v2";
      else if (artificePlan.target === "v3" && artificePlan.status === "staged") stepArt = "artifice-v3-staged";
      else if (artificePlan.target === "v3" && artificePlan.status === "alreadyInstalled") stepArt = "artifice-v3-launch";
      else if (artificePlan.target === "v3") stepArt = "artifice-v3";
      else if (artificePlan.target === "notNeeded") stepArt = "crystal";
      content = renderArtifice(c, busy || Boolean(c.job));
    } else {
      if (transferringGame || c.job) {
        scene = "install";
        stepArt = "transferring";
      } else {
        stepArt = "crystal";
      }
      const cleanup = candidates(c);
      const free = !plan ? c.freeArchive : plan.freeArchive;
      const short = plan?.required && free != null ? Math.max(0, plan.required - free) : 0;
      const installable = plan && (plan.required === 0 || (free != null && !short));
      const locked = busy || Boolean(c.job);
      const name = path?.split(/[/\\]/).pop();
      const outgoing = plan ? `<div class="setup-storage">
        <span>Needed to transfer <b>${amount(plan.required)}</b></span>
        ${short ? `<span class="setup-deficit">Free at least ${amount(short)} more</span>` : ""}
        </div><p>${plan.add.length} new · ${plan.replace.length} to replace · ${plan.skip} already installed</p>
        ${plan.replace.length ? `<p>Replace ${esc(plan.replace.join(", "))}. The installer backs up the current Crystal save first.</p>` : ""}` : "";
      const readyToLaunch = artificePlan?.status === "notNeeded" || artificePlan?.status === "alreadyInstalled" || hasAsmHook2(c);
      content = `<h3>${esc(identity(c))}</h3><p class="muted">Step 2 of 2 · TI-OS ${esc(c.os)} · TI-OS home screen</p>
        <p>${readyToLaunch
          ? "Setup transfers Pokémon Crystal and the TIBOYLNK files to Archive."
          : "Setup transfers the game and TIBOYLNK files. Playing requires a way to launch TIBOYLNK on this calculator."}</p>
        <div class="setup-storage"><span>Archive free <b>${amount(free)}</b></span>
          <span>RAM free <b>${amount(c.freeRam)}</b></span></div>
        <div class="setup-row">${button("rom", name ? "Change ROM…" : "Choose Crystal ROM…", { disabled: locked, primary: !name })}
          ${name ? `<span class="setup-filename">${esc(name)}</span>` : "<span>Choose a Pokémon Crystal .gbc file from your PC.</span>"}</div>
        ${outgoing}
        ${pendingDelete ? `<div class="setup-confirm" role="group" aria-label="Confirm deletion">
          <p>Delete <b>${esc(pendingDelete.name)}</b> from ${esc(identity(c))}?</p>
          <div class="setup-row">${button("cancel-delete", "Cancel")}${button("delete", "Delete", { disabled: locked })}</div></div>` : ""}
        ${!pendingDelete && cleanup.length ? `<details class="setup-cleanup"${short ? " open" : ""}>
          <summary>Optional files you can delete to make room</summary>
          <ul>${cleanup.map((file) => `<li><span>${esc(file.name)} · ${esc(file.kind)} · ${amount(file.size)}</span>
            ${button("review-delete", "Remove…", { disabled: locked, data: `data-index="${file.index}"` })}</li>`).join("")}</ul>
        </details>` : ""}
        ${short && !cleanup.length ? '<p>Use Files or TI-OS Memory Management to review other items, then run setup again.</p>' : ""}
        ${transferringGame ? `<div class="setup-transfer" role="status"><p>${esc(c.job?.label ?? "Checking install files…")}</p>
          <progress aria-label="Current file progress"${c.job?.total ? ` value="${c.job.done}" max="${c.job.total}"` : ""}></progress></div>` : progress(c.job)}
        <div class="dialog-buttons setup-buttons">
          ${button("back-artifice", "← Back", { disabled: locked })}
          ${button("skip", "Close", { disabled: locked })}
          ${button("refresh", "Check space", { disabled: locked })}
          ${button("install", plan?.required === 0 ? "Finish" : "Install files", { primary: true, disabled: locked || !installable || Boolean(pendingDelete) })}
        </div>`;
    }
    dialog.dataset.scene = scene;
    dialog.dataset.usb = usbState;
    if (stepArt) dialog.dataset.stepArt = stepArt;
    else delete dialog.dataset.stepArt;
    const currentStage = scene === "connect" ? "connect" : scene === "finish" || transferringGame ? "install" : "prepare";
    for (const stage of stages) {
      if (stage.dataset.stage === currentStage) stage.setAttribute("aria-current", "step");
      else stage.removeAttribute("aria-current");
    }
    skip.hidden = scene !== "connect";
    skip.disabled = busy;
    setHTML(body, `${error ? `<p class="error" role="alert">${esc(error)}</p>` : ""}${content}`);
  }

  async function inspectArtifice(c) {
    const req = ++artificeRequestId;
    artificePlan = null;
    const result = await invoke("preview_artifice", { port: c.port, deviceId });
    if (req === artificeRequestId) {
      artificePlan = result;
    }
  }

  async function preview(c) {
    plan = null;
    if (path) plan = await invoke("preview_setup", { port: c.port, deviceId, path });
    else await invoke("refresh", { port: c.port });
  }

  async function close(goToLink = false) {
    await invoke("dismiss_setup");
    dialog.close();
    if (goToLink) showTab("link");
  }

  async function act(action, data) {
    if (busy) return;
    const c = selected();
    error = "";
    busy = true;
    render();
    try {
      switch (action) {
        case "skip": await close(); break;
        case "finish": await close(true); break;
        case "select":
          if (deviceId !== data.id) {
            deviceId = data.id;
            resetTarget();
          }
          render();
          {
            const chosen = selected();
            if (chosen) await inspectArtifice(chosen);
          }
          break;
        case "change":
          deviceId = null;
          resetTarget();
          break;
        case "check-artifice":
          v3WaitingReboot = false;
          v3SawDisconnect = false;
          if (c) await inspectArtifice(c);
          break;
        case "install-artifice":
          if (c && artificePlan) {
            artificePlan = await invoke("install_artifice", {
              port: c.port,
              deviceId,
              fingerprint: artificePlan.fingerprint,
            });
          }
          break;
        case "install-artifice-trigger":
          if (c) {
            await invoke("install_artifice_trigger", { port: c.port, deviceId });
            v3WaitingReboot = true;
            v3SawDisconnect = false;
          }
          break;
        case "retry-v3":
          v3WaitingReboot = false;
          v3SawDisconnect = false;
          if (c) await inspectArtifice(c);
          break;
        case "continue-crystal":
          if (v3WaitingReboot && c && hasAsmHook2(c) && artificePlan) {
            artificePlan = { ...artificePlan, hasAsmHook2: true, status: "alreadyInstalled" };
          }
          v3WaitingReboot = false;
          v3SawDisconnect = false;
          step = "crystal";
          break;
        case "back-artifice":
          step = "artifice";
          pendingDelete = null;
          if (c && !artificePlan) await inspectArtifice(c);
          break;
        case "rom": {
          if (!c) break;
          const chosen = await openFile({ title: "Choose Pokémon Crystal", filters: [{name: "Game Boy Color ROM", extensions: ["gbc"]}] });
          if (chosen) { path = chosen; await preview(c); }
          break;
        }
        case "refresh": if (c) await preview(c); break;
        case "review-delete":
          pendingDelete = c && candidates(c).find((f) => f.index === Number(data.index));
          break;
        case "cancel-delete": pendingDelete = null; break;
        case "delete":
          if (c && pendingDelete) {
            const file = pendingDelete;
            pendingDelete = null;
            plan = null;
            await invoke("delete_file", { port: c.port, index: file.index, key: file.deleteKey });
            if (path) await preview(c);
          }
          break;
        case "install":
          if (c && plan) {
            const { fingerprint } = plan;
            plan = null;
            transferringGame = true;
            render();
            await invoke("install_setup", { port: c.port, deviceId, path, fingerprint });
            installedPort = c.port;
          }
          break;
      }
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
      transferringGame = false;
      render();
    }
  }

  dialog.addEventListener("click", (event) => {
    const control = event.target.closest("button[data-setup]");
    if (control && !control.disabled) act(control.dataset.setup, control.dataset);
  });
  dialog.addEventListener("change", (event) => {
    if (!event.target.matches('input[name="setup-calculator"]')) return;
    connectionChoice = event.target.value;
    const next = dialog.querySelector('[data-setup="select"]');
    if (next) next.dataset.id = connectionChoice;
  });
  dialog.addEventListener("cancel", (event) => {
    event.preventDefault();
    act("skip", {});
  });

  return {
    render,
    open(port) {
      if (dialog.open) return;
      if (installedPort !== null) {
        deviceId = null; installedPort = null; resetTarget();
      }
      const preselected = port
        ? getSnapshot().calcs.find((c) => c.port === port && c.deviceId && !c.linkMode && !c.needsDriver)
        : null;
      if (preselected && preselected.deviceId !== deviceId) {
        deviceId = preselected.deviceId;
        resetTarget();
      }
      error = "";
      dialog.showModal();
      const current = selected();
      if (current && step === "artifice" && !artificePlan && !v3WaitingReboot && !busy) {
        act("check-artifice", {});
      } else {
        render();
      }
    },
  };
}
