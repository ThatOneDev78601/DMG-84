//! Plan, confirm, and verify arTIfiCE and Pokémon Crystal installation on one identified calculator.

use std::path::Path;

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{
    backup, is_save, read_free_ram, Engine, Reporter, ARTIFICE_V2_1, ARTIFICE_V3_PRGM,
    ARTIFICE_V3_TRIGGER, BUNDLE,
};
use crate::crystal_rom;
use crate::dusb::{Dusb, Entry, Info};
use crate::tifile::{self, Variable, TYPE_APP, TYPE_APPVAR, TYPE_PROGRAM, TYPE_PROTECTED_PROGRAM};
use crate::usb::AnyPipe;
use crate::{Error, Result};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupPlan {
    fingerprint: String,
    free_archive: Option<u64>,
    required: u64,
    add: Vec<String>,
    replace: Vec<String>,
    skip: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtificeTarget {
    NotNeeded,
    #[serde(rename = "v2_1")]
    V2_1,
    V3,
    UnsupportedNewer,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtificeStatus {
    NotNeeded,
    AlreadyInstalled,
    Ready,
    Staged,
    MissingInequalz,
    Unsupported,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtificePlan {
    fingerprint: String,
    os: String,
    model: String,
    target: ArtificeTarget,
    status: ArtificeStatus,
    will_replace: Vec<String>,
    required_archive: u64,
    required_ram: u64,
    free_archive: Option<u64>,
    free_ram: Option<u64>,
    ram_items: usize,
    has_inequalz: bool,
    has_asm_hook2: bool,
    has_cesium: bool,
}

pub fn parse_os_version(os: &str) -> Option<(u32, u32, u32)> {
    let trimmed = os.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for part in trimmed.split('.') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        parts.push(part.parse::<u32>().ok()?);
    }
    if parts.len() < 2 {
        return None;
    }
    Some((parts[0], parts[1], parts.get(2).copied().unwrap_or(0)))
}

pub fn classify_os(os: &str) -> ArtificeTarget {
    match parse_os_version(os) {
        None => ArtificeTarget::Unknown,
        Some(v) if v < (5, 5, 0) => ArtificeTarget::NotNeeded,
        Some(v) if v <= (5, 8, 4) => ArtificeTarget::V2_1,
        Some(v) if v == (5, 8, 5) => ArtificeTarget::V3,
        Some(_) => ArtificeTarget::UnsupportedNewer,
    }
}

impl Engine {
    pub async fn preview_artifice(&self, port: &str, device_id: &str) -> Result<ArtificePlan> {
        self.job(port, "Checking TI-OS and arTIfiCE", async |dusb, report| {
            self.inspect_artifice(port, dusb, report, device_id).await
        })
        .await
    }

    pub async fn install_artifice(
        &self,
        port: &str,
        device_id: &str,
        fingerprint: &str,
    ) -> Result<ArtificePlan> {
        self.job(port, "Checking arTIfiCE", async |dusb, report| {
            let plan = self.inspect_artifice(port, dusb, report, device_id).await?;
            if plan.fingerprint != fingerprint {
                return Err(Error::File(
                    "The calculator changed. Check TI-OS and arTIfiCE status again.".into(),
                ));
            }
            match (plan.target, plan.status) {
                (ArtificeTarget::NotNeeded, _) | (_, ArtificeStatus::AlreadyInstalled) => {
                    return Ok(plan);
                }
                (ArtificeTarget::V2_1, ArtificeStatus::Ready) => {
                    let free = plan.free_archive.ok_or_else(|| {
                        Error::Transfer(
                            "TI-OS did not report free Archive space. Refresh and try again."
                                .into(),
                        )
                    })?;
                    if free < plan.required_archive {
                        return Err(Error::Transfer(format!(
                            "Free at least {} more bytes of Archive space.",
                            plan.required_archive - free
                        )));
                    }
                    let var = parse_single(ARTIFICE_V2_1)?;
                    clear_conflicting_var(dusb, &var, true).await?;
                    report.label("Sending arTIfiCE v2.1 (A)");
                    dusb.store(&var, true, &mut report.progress()).await?;
                    let entries = self.read_details(port, dusb).await?;
                    verify_written(dusb, report, &entries, &[&var], true).await?;
                    self.log(format!("Installed and verified arTIfiCE v2.1 (A) for TI-OS {}", plan.os));
                }
                (ArtificeTarget::V3, ArtificeStatus::Ready | ArtificeStatus::Staged) => {
                    if let Some(free) = plan.free_ram {
                        if free < plan.required_ram {
                            return Err(Error::Transfer(format!(
                                "Free at least {} more bytes of RAM (perform a RAM reset first) and try again.",
                                plan.required_ram - free
                            )));
                        }
                    }
                    let var = parse_single(ARTIFICE_V3_PRGM)?;
                    clear_conflicting_var(dusb, &var, false).await?;
                    report.label("Sending arTIfiCE v3 installer (PPPP) to RAM");
                    dusb.store(&var, false, &mut report.progress()).await?;
                    let entries = self.read_details(port, dusb).await?;
                    verify_written(dusb, report, &entries, &[&var], false).await?;
                    self.log(format!(
                        "Sent and verified arTIfiCE v3 installer (PPPP) to RAM for TI-OS {}",
                        plan.os
                    ));
                }
                (ArtificeTarget::V3, ArtificeStatus::MissingInequalz) => {
                    return Err(Error::File(
                        "Install TI's Inequalz app on this calculator before installing arTIfiCE v3."
                            .into(),
                    ));
                }
                _ => {
                    return Err(Error::File(format!(
                        "No compatible arTIfiCE package is available for TI-OS {}.",
                        if plan.os.is_empty() { "unknown" } else { &plan.os }
                    )));
                }
            }
            self.inspect_artifice(port, dusb, report, device_id).await
        })
        .await
    }

    pub async fn install_artifice_trigger(&self, port: &str, device_id: &str) -> Result<()> {
        self.job(port, "Sending arTIfiCE v3 trigger (INEQUVAR)", async |dusb, report| {
            let info = dusb.info().await?;
            if info.device_id.as_deref() != Some(device_id) {
                return Err(Error::Usb(
                    "The selected calculator has changed. Choose it again in setup.".into(),
                ));
            }
            if classify_os(&info.os) != ArtificeTarget::V3 {
                return Err(Error::File(format!(
                    "arTIfiCE v3 trigger is only for TI-OS 5.8.5 (detected {}).",
                    info.os
                )));
            }
            let entries = dusb.list().await?;
            if has_app(&entries, b"AsmHook2") {
                return Err(Error::File("AsmHook2 is already installed on this calculator.".into()));
            }
            if !has_app(&entries, b"Inequalz") {
                return Err(Error::File(
                    "Inequalz app was not found on this calculator.".into(),
                ));
            }
            let prgm = parse_single(ARTIFICE_V3_PRGM)?;
            if !entries.iter().any(|e| e.name == prgm.name && !e.archived && is_program(e.kind)) {
                return Err(Error::File(
                    "arTIfiCE.8xp (PPPP) is not in RAM. Send step 1 first.".into(),
                ));
            }
            let trigger = parse_single(ARTIFICE_V3_TRIGGER)?;
            if let Some(free) = read_free_ram(dusb, info.free_ram).await {
                let needed = var_space(&trigger);
                if free < needed {
                    return Err(Error::Transfer(format!(
                        "Free at least {} more bytes of RAM and try again.",
                        needed - free
                    )));
                }
            }
            if let Some(old) = entries
                .iter()
                .find(|e| e.name == trigger.name && (e.archived || e.kind != trigger.kind))
            {
                dusb.delete(old).await?;
            }
            report.label("Sending INEQUVAR to RAM");
            // Do not read back afterward: Inequalz triggers the installer and reboots immediately.
            dusb.store(&trigger, false, &mut report.progress()).await?;
            self.log("Sent arTIfiCE v3 trigger (INEQUVAR); waiting for calculator reboot");
            Ok(())
        })
        .await
    }

    pub async fn preview_setup(&self, port: &str, device_id: &str, path: &Path) -> Result<SetupPlan> {
        let vars = setup_files(path)?;
        self.job(port, "Checking setup files", async |dusb, report| {
            Ok(inspect(dusb, report, device_id, &vars).await?.0)
        }).await
    }

    pub async fn install_setup(&self, port: &str, device_id: &str, path: &Path, fingerprint: &str) -> Result<()> {
        let vars = setup_files(path)?;
        self.job(port, "Checking setup files", async |dusb, report| {
            let (plan, pending, info) = inspect(dusb, report, device_id, &vars).await?;
            if plan.fingerprint != fingerprint {
                return Err(Error::File("The install plan changed. Check space and review it again.".into()));
            }
            if pending.is_empty() {
                return Ok(());
            }
            let free = plan.free_archive.ok_or_else(|| Error::Transfer("TI-OS did not report free Archive space. Refresh and try again.".into()))?;
            if free < plan.required {
                return Err(Error::Transfer(format!("Free at least {} more bytes of Archive space.", plan.required - free)));
            }
            if !plan.replace.is_empty() {
                let saved = dusb.list().await?.into_iter().find(|e| is_save(e) && e.name.eq_ignore_ascii_case(b"PokemSAV"));
                if let Some(entry) = saved {
                    report.label("Backing up the existing Crystal save");
                    let save = backup::read_save(dusb, &entry, &mut report.progress()).await?;
                    let calculator = backup::BackupCalculator {
                        id: device_id.to_owned(),
                        model: if info.python { "TI-84 Plus CE Python" } else { "TI-84 Plus CE" }.into(),
                    };
                    self.0.library.add(&save, "before setup", Some(&calculator))?;
                    self.reload_backups();
                }
            }
            for (i, &var) in pending.iter().enumerate() {
                report.label(&format!("Sending {} ({}/{})", var.display_name(), i + 1, pending.len()));
                dusb.store(var, true, &mut report.progress()).await?;
            }
            let entries = self.read_details(port, dusb).await?;
            verify_written(dusb, report, &entries, &pending, true).await?;
            self.log("Pokémon Crystal setup files installed and verified");
            Ok(())
        }).await
    }

    async fn inspect_artifice(
        &self,
        port: &str,
        dusb: &mut Dusb<AnyPipe>,
        report: &Reporter,
        device_id: &str,
    ) -> Result<ArtificePlan> {
        let info = dusb.info().await?;
        if info.device_id.as_deref() != Some(device_id) {
            return Err(Error::Usb(
                "The selected calculator has changed. Choose it again in setup.".into(),
            ));
        }
        let free_ram = read_free_ram(dusb, info.free_ram).await;
        let entries = dusb.list().await?;
        self.apply_details(port, &info, free_ram, &entries);

        let target = classify_os(&info.os);
        let has_inequalz = has_app(&entries, b"Inequalz");
        let has_asm_hook2 = has_app(&entries, b"AsmHook2");
        let has_cesium = entries
            .iter()
            .any(|e| is_program(e.kind) && e.name.eq_ignore_ascii_case(b"CESIUM"));
        let model = if info.python { "TI-84 Plus CE Python" } else { "TI-84 Plus CE" }.to_string();

        let mut digest = Sha256::new();
        digest.update(device_id.as_bytes());
        digest.update(info.os.as_bytes());
        digest.update([target_code(target), u8::from(has_inequalz), u8::from(has_asm_hook2)]);

        let mut will_replace = Vec::new();
        let mut required_archive = 0;
        let mut required_ram = 0;
        let mut ram_items = 0;

        let status = match target {
            ArtificeTarget::NotNeeded => ArtificeStatus::NotNeeded,
            ArtificeTarget::UnsupportedNewer | ArtificeTarget::Unknown => ArtificeStatus::Unsupported,
            ArtificeTarget::V2_1 => {
                let var = parse_single(ARTIFICE_V2_1)?;
                let matches = matching_programs(&entries, &var.name)?;
                if let Some(entry) = matches {
                    report.label("Checking arTIfiCE v2.1 (A)");
                    let stored = dusb.fetch(entry, &mut report.progress()).await?;
                    digest.update([1, u8::from(entry.archived), entry.kind]);
                    digest.update(Sha256::digest(&stored.data));
                    if entry.kind == var.kind && entry.archived && stored.data == var.data {
                        ArtificeStatus::AlreadyInstalled
                    } else {
                        will_replace.push(var.display_name());
                        required_archive = var_space(&var);
                        ArtificeStatus::Ready
                    }
                } else {
                    digest.update([0]);
                    if has_asm_hook2 {
                        ArtificeStatus::AlreadyInstalled
                    } else {
                        required_archive = var_space(&var);
                        ArtificeStatus::Ready
                    }
                }
            }
            ArtificeTarget::V3 => {
                let prgm = parse_single(ARTIFICE_V3_PRGM)?;
                let trigger = parse_single(ARTIFICE_V3_TRIGGER)?;
                ram_items = entries
                    .iter()
                    .filter(|e| {
                        !e.archived
                            && matches!(
                                e.kind,
                                TYPE_PROGRAM | TYPE_PROTECTED_PROGRAM | TYPE_APPVAR
                            )
                            && e.name != prgm.name
                    })
                    .count();
                if has_asm_hook2 {
                    ArtificeStatus::AlreadyInstalled
                } else if !has_inequalz {
                    ArtificeStatus::MissingInequalz
                } else if let Some(entry) = matching_programs(&entries, &prgm.name)? {
                    report.label("Checking arTIfiCE v3 (PPPP)");
                    let stored = dusb.fetch(entry, &mut report.progress()).await?;
                    digest.update([1, u8::from(entry.archived), entry.kind]);
                    digest.update(Sha256::digest(&stored.data));
                    if entry.kind == prgm.kind && !entry.archived && stored.data == prgm.data {
                        required_ram = var_space(&trigger);
                        ArtificeStatus::Staged
                    } else {
                        will_replace.push(prgm.display_name());
                        required_ram = var_space(&prgm);
                        ArtificeStatus::Ready
                    }
                } else {
                    digest.update([0]);
                    required_ram = var_space(&prgm);
                    ArtificeStatus::Ready
                }
            }
        };

        Ok(ArtificePlan {
            fingerprint: format!("{:x}", digest.finalize()),
            os: info.os,
            model,
            target,
            status,
            will_replace,
            required_archive,
            required_ram,
            free_archive: info.free_archive,
            free_ram,
            ram_items,
            has_inequalz,
            has_asm_hook2,
            has_cesium,
        })
    }
}

fn target_code(target: ArtificeTarget) -> u8 {
    match target {
        ArtificeTarget::NotNeeded => 0,
        ArtificeTarget::V2_1 => 1,
        ArtificeTarget::V3 => 2,
        ArtificeTarget::UnsupportedNewer => 3,
        ArtificeTarget::Unknown => 4,
    }
}

fn is_program(kind: u8) -> bool {
    matches!(kind, TYPE_PROGRAM | TYPE_PROTECTED_PROGRAM)
}

fn has_app(entries: &[Entry], name: &[u8]) -> bool {
    entries
        .iter()
        .any(|e| e.kind == TYPE_APP && e.name.eq_ignore_ascii_case(name))
}

fn matching_programs<'a>(entries: &'a [Entry], name: &[u8]) -> Result<Option<&'a Entry>> {
    let mut matching = entries.iter().filter(|e| e.name == name);
    let Some(entry) = matching.next() else {
        return Ok(None);
    };
    if !is_program(entry.kind) || matching.next().is_some() {
        let label = tifile::display_name(name);
        return Err(Error::File(format!(
            "Another file is using the name {label}. Check it in Files before continuing."
        )));
    }
    Ok(Some(entry))
}

fn parse_single(raw: &[u8]) -> Result<Variable> {
    let mut vars = tifile::parse(raw)?;
    if vars.len() != 1 {
        return Err(Error::File("Expected one variable in arTIfiCE asset.".into()));
    }
    Ok(vars.remove(0))
}

fn var_space(var: &Variable) -> u64 {
    (var.data.len() + var.name.len() + 16) as u64
}

async fn clear_conflicting_var(
    dusb: &mut Dusb<AnyPipe>,
    var: &Variable,
    target_archived: bool,
) -> Result<()> {
    let entries = dusb.list().await?;
    if let Some(old) = entries
        .iter()
        .find(|e| e.name == var.name && (e.archived != target_archived || e.kind != var.kind))
    {
        dusb.delete(old).await?;
    }
    Ok(())
}

async fn verify_written(
    dusb: &mut Dusb<AnyPipe>,
    report: &Reporter,
    entries: &[Entry],
    pending: &[&Variable],
    archived: bool,
) -> Result<()> {
    for (i, &var) in pending.iter().enumerate() {
        report.label(&format!(
            "Verifying {} ({}/{})",
            var.display_name(),
            i + 1,
            pending.len()
        ));
        let entry = entries.iter().find(|e| {
            e.name == var.name
                && e.kind == var.kind
                && e.archived == archived
                && e.size == var.data.len()
        });
        let entry = entry.ok_or_else(|| {
            Error::Transfer(format!(
                "{} is missing or incomplete. Review setup and retry.",
                var.display_name()
            ))
        })?;
        if dusb.fetch(entry, &mut report.progress()).await?.data != var.data {
            return Err(Error::Transfer(format!(
                "{} did not match on readback. Review setup and retry.",
                var.display_name()
            )));
        }
    }
    Ok(())
}

fn setup_files(path: &Path) -> Result<Vec<Variable>> {
    let mut vars = crystal_rom::read(path)?;
    // Put the launcher on last so the executable is installed after its dependencies.
    for (_, raw) in BUNDLE.into_iter().rev() {
        vars.extend(tifile::parse(raw)?);
    }
    Ok(vars)
}

async fn inspect<'a>(dusb: &mut Dusb<AnyPipe>, report: &Reporter, device_id: &str, vars: &'a [Variable]) -> Result<(SetupPlan, Vec<&'a Variable>, Info)> {
    let info = dusb.info().await?;
    if info.device_id.as_deref() != Some(device_id) {
        return Err(Error::Usb("The selected calculator has changed. Choose it again in setup.".into()));
    }
    let entries = dusb.list().await?;
    let mut digest = Sha256::new();
    digest.update(device_id.as_bytes());
    let mut plan = SetupPlan {
        fingerprint: String::new(), free_archive: info.free_archive, required: 0,
        add: Vec::new(), replace: Vec::new(), skip: 0,
    };
    let mut pending = Vec::new();
    for var in vars {
        let name = var.display_name();
        digest.update([var.kind]);
        digest.update(&var.name);
        digest.update(Sha256::digest(&var.data));
        let mut matching = entries.iter().filter(|e| e.name == var.name);
        if let Some(entry) = matching.next() {
            if entry.kind != var.kind || matching.next().is_some() {
                return Err(Error::File(format!("Another file is using the name {name}. Check it in Files before continuing.")));
            }
            report.label(&format!("Checking {name}"));
            let stored = dusb.fetch(entry, &mut report.progress()).await?;
            digest.update([1, u8::from(entry.archived)]);
            digest.update(Sha256::digest(&stored.data));
            if entry.archived && stored.data == var.data {
                plan.skip += 1;
                continue;
            }
            plan.replace.push(name);
        } else {
            digest.update([0]);
            plan.add.push(name);
        }
        // Reserve space for the new archive entry even when an older copy exists.
        plan.required += var_space(var);
        pending.push(var);
    }
    plan.fingerprint = format!("{:x}", digest.finalize());
    Ok((plan, pending, info))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_versions_map_to_matching_artifice_target() {
        assert_eq!(classify_os("5.3.6.0017"), ArtificeTarget::NotNeeded);
        assert_eq!(classify_os("5.4.0.0034"), ArtificeTarget::NotNeeded);
        assert_eq!(classify_os("5.5.0.0020"), ArtificeTarget::V2_1);
        assert_eq!(classify_os("5.5.1.0039"), ArtificeTarget::V2_1);
        assert_eq!(classify_os("5.6.0"), ArtificeTarget::V2_1);
        assert_eq!(classify_os("5.8.1.0012"), ArtificeTarget::V2_1);
        assert_eq!(classify_os("5.8.3.0012"), ArtificeTarget::V2_1);
        assert_eq!(classify_os("5.8.4.0000"), ArtificeTarget::V2_1);
        assert_eq!(classify_os("5.8.5.0014"), ArtificeTarget::V3);
        assert_eq!(classify_os("5.8.5"), ArtificeTarget::V3);
        assert_eq!(classify_os("5.8.6.0001"), ArtificeTarget::UnsupportedNewer);
        assert_eq!(classify_os("5.9.0.0000"), ArtificeTarget::UnsupportedNewer);
        assert_eq!(classify_os(""), ArtificeTarget::Unknown);
        assert_eq!(classify_os("unknown"), ArtificeTarget::Unknown);
        assert_eq!(classify_os("5"), ArtificeTarget::Unknown);
    }
}
