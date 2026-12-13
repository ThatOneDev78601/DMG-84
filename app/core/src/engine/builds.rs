//! A build owns only the exact calculator variables captured into it.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    AnyPipe, Dusb, Engine, Entry, Error, PathBuf, Reporter, Result, Variable, backup, delete_key,
    files_changed, is_save, read_free_ram,
};
use crate::backup::BackupCalculator;
use crate::tifile::{self, TYPE_APPVAR, TYPE_PROGRAM, TYPE_PROTECTED_PROGRAM};

type Key = (u8, Vec<u8>);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildSummary {
    pub id: String,
    pub name: String,
    pub files: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BuildOptions {
    pub clean: bool,
    pub sync_clock: bool,
    pub tz_offset_secs: Option<i32>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchPreview {
    pub fingerprint: String,
    pub backup: Vec<String>,
    pub remove: Vec<String>,
    pub keep: Vec<String>,
    pub send: Vec<String>,
    pub restore: Vec<String>,
    pub notes: Vec<String>,
    pub blockers: Vec<String>,
    pub archive_freed: u64,
    pub archive_send: u64,
    pub archive_after: Option<u64>,
    pub ram_freed: u64,
    pub ram_send: u64,
    pub ram_after: Option<u64>,
}

#[derive(Clone, Debug)]
struct Game {
    save: Vec<u8>,
    id: String,
    contents: Vec<(Key, [u8; 32])>,
}

struct Switch {
    preview: SwitchPreview,
    saves: Vec<Entry>,
    roms_by_save: BTreeMap<Vec<u8>, String>,
    remove: Vec<Entry>,
    send: Vec<Variable>,
    restore: Vec<Variable>,
    calculator: BackupCalculator,
}

fn program(kind: u8) -> bool {
    matches!(kind, TYPE_PROGRAM | TYPE_PROTECTED_PROGRAM)
}

fn protected(name: &[u8]) -> bool {
    [
        "A",
        "ARTIFICE",
        "PPPP",
        "ASMHOOK2",
        "INEQUALZ",
        "FINANCE",
        "CESIUM",
        "TIBOYLNK",
        "TIBOYLNKD",
        "TIBOYCE",
        "TIBOYDAT",
        "USBDRVCE",
        "LIBLOAD",
        "GRAPHX",
        "FILEIOC",
        "KEYPADC",
        "FONTLIBC",
        "SRLDRVCE",
        "USBMSDDRV",
        "CEFS",
        "CEUSB",
        "FATDRVCE",
        "MSDDRVCE",
    ]
    .iter()
    .any(|n| name.eq_ignore_ascii_case(n.as_bytes()))
}

fn eligible_var(kind: u8, name: &[u8]) -> bool {
    !name.is_empty()
        && (program(kind) || kind == TYPE_APPVAR)
        && !protected(name)
        && !(kind == TYPE_APPVAR && is_save_aux(name))
}

fn is_save_aux(name: &[u8]) -> bool {
    name.ends_with(b"SAV")
        || name
            .get(name.len().saturating_sub(3)..)
            .is_some_and(|suffix| {
                matches!(
                    suffix,
                    [b'B', b'k', b'0'..=b'9'] | [b'S', b'v', b'0'..=b'9']
                )
            })
}

pub(super) fn eligible(e: &Entry) -> bool {
    eligible_var(e.kind, &e.name)
}

fn key(kind: u8, name: &[u8]) -> Key {
    (
        if program(kind) { TYPE_PROGRAM } else { kind },
        name.to_vec(),
    )
}

fn checksum(var: &Variable) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update([var.kind, var.version]);
    hash.update(&var.data);
    hash.finalize().into()
}

fn chunk_of(name: &[u8], prefix: &[u8]) -> bool {
    name.strip_prefix(prefix).is_some_and(|tail| {
        tail.len() == 3 && tail[0] == b'R' && tail[1..].iter().all(u8::is_ascii_digit)
    })
}

fn game_groups(vars: &BTreeMap<Key, Variable>) -> Result<Vec<Game>> {
    let mut games = Vec::new();
    for (k, var) in vars {
        if var.kind != TYPE_APPVAR {
            continue;
        }
        let Ok(body) = var.body() else { continue };
        let Some(&count) = body
            .strip_prefix(b"TIBOYCE\0")
            .and_then(|meta| meta.first())
        else {
            continue;
        };
        let mut contents = vec![(k.clone(), checksum(var))];
        let mut banks = BTreeSet::new();
        for (chunk_key, chunk) in vars
            .iter()
            .filter(|(_, v)| v.kind == TYPE_APPVAR && chunk_of(&v.name, &var.name))
        {
            let mut bytes = chunk.body()?;
            while let Some(record) = bytes.get(..3) {
                let bytes_in_bank = usize::from(u16::from_le_bytes([record[1], record[2]]));
                if !banks.insert(record[0]) || bytes_in_bank > 0x4000 {
                    break;
                }
                let Some(next) = bytes.get(3 + bytes_in_bank..) else {
                    break;
                };
                bytes = next;
            }
            if !bytes.is_empty() {
                return Err(Error::File(format!(
                    "{} contains an invalid ROM chunk.",
                    var.display_name()
                )));
            }
            contents.push((chunk_key.clone(), checksum(chunk)));
        }
        let expected = if count == 0 { 256 } else { usize::from(count) };
        if banks.len() != expected || !banks.iter().copied().eq((0..expected).map(|i| i as u8)) {
            return Err(Error::File(format!(
                "{} needs its ROM header and all ROM chunks in the same build.",
                var.display_name()
            )));
        }
        let mut hash = Sha256::new();
        for (_, digest) in &contents {
            hash.update(digest);
        }
        let save = [var.name.as_slice(), b"SAV"].concat();
        games.push(Game {
            save,
            id: format!("{:x}", hash.finalize()),
            contents,
        });
    }
    Ok(games)
}

fn file_name(index: usize, kind: u8) -> String {
    format!("{index:03}.{}", if program(kind) { "8xp" } else { "8xv" })
}

fn valid_folder(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && !id.ends_with([' ', '.'])
        && id != "."
        && id != ".."
        && !id.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
        && !id.chars().any(char::is_control)
}

fn read_build(root: &std::path::Path, id: &str) -> Result<BTreeMap<Key, Variable>> {
    if !valid_folder(id) {
        return Err(Error::File("Invalid build name.".into()));
    }
    let dir = root.join(id);
    if !fs::symlink_metadata(&dir)?.file_type().is_dir() {
        return Err(Error::File("The build must be a folder in Builds.".into()));
    }
    let manifest = dir.join("build.json");
    if !fs::symlink_metadata(&manifest)?.file_type().is_file() {
        return Err(Error::File("Invalid build manifest.".into()));
    }
    let summary: BuildSummary =
        serde_json::from_slice(&fs::read(manifest)?).map_err(std::io::Error::other)?;
    if summary.id != id || summary.files == 0 || summary.files > 999 {
        return Err(Error::File("Invalid build manifest.".into()));
    }
    let mut vars = BTreeMap::new();
    for i in 0..summary.files {
        let paths = [
            dir.join(file_name(i, TYPE_PROGRAM)),
            dir.join(file_name(i, TYPE_APPVAR)),
        ];
        let Some(path) = paths
            .iter()
            .find(|p| fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file()))
        else {
            return Err(Error::File(format!(
                "{} has a missing build file.",
                summary.name
            )));
        };
        let mut file = tifile::parse(&fs::read(path)?)?;
        if file.len() != 1 {
            return Err(Error::File(
                "Each build file must contain one variable.".into(),
            ));
        }
        let var = file.remove(0);
        if !eligible_var(var.kind, &var.name)
            || vars.insert(key(var.kind, &var.name), var).is_some()
        {
            return Err(Error::File(
                "The build contains a protected or duplicate variable.".into(),
            ));
        }
    }
    Ok(vars)
}

fn entry_space(e: &Entry) -> u64 {
    e.size as u64
}
fn send_space(v: &Variable) -> u64 {
    (v.data.len() + v.name.len() + 16) as u64
}

fn space(
    free: Option<u64>,
    freed: u64,
    needed: u64,
    kind: &str,
    blockers: &mut Vec<String>,
) -> Option<u64> {
    let available = free.map(|n| n.saturating_add(freed));
    if needed > 0 {
        match available {
            None => blockers.push(format!("TI-OS did not report free {kind} space.")),
            Some(n) if n < needed => {
                blockers.push(format!("Free {} more bytes of {kind} space.", needed - n))
            }
            _ => {}
        }
    }
    available.and_then(|n| n.checked_sub(needed))
}

impl Engine {
    pub fn builds_dir(&self) -> PathBuf {
        self.library_dir()
            .parent()
            .unwrap_or_else(|| self.library_dir())
            .join("Builds")
    }

    pub fn list_builds(&self) -> Result<Vec<BuildSummary>> {
        let root = self.builds_dir();
        fs::create_dir_all(&root)?;
        let mut builds = Vec::new();
        for dir in fs::read_dir(root)?.flatten() {
            let Ok(id) = dir.file_name().into_string() else {
                continue;
            };
            if !valid_folder(&id) || !dir.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let Ok(data) = fs::read(dir.path().join("build.json")) else {
                continue;
            };
            let Ok(summary) = serde_json::from_slice::<BuildSummary>(&data) else {
                continue;
            };
            if summary.id == id {
                builds.push(summary);
            }
        }
        builds.sort_by_key(|b| b.name.to_lowercase());
        Ok(builds)
    }

    pub async fn capture_build(
        &self,
        port: &str,
        device_id: &str,
        name: &str,
        targets: Vec<(usize, String)>,
    ) -> Result<BuildSummary> {
        let name = name.trim();
        let id: String = name
            .chars()
            .map(|c| {
                if matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*') {
                    '-'
                } else {
                    c
                }
            })
            .collect();
        if !valid_folder(&id) || targets.is_empty() || targets.len() > 999 {
            return Err(Error::File(
                "Enter a build name and select the files to capture.".into(),
            ));
        }
        let root = self.builds_dir();
        fs::create_dir_all(&root)?;
        if root.join(&id).exists() {
            return Err(Error::File("A build with that name already exists.".into()));
        }
        let entries = {
            let state = self.state();
            let calc = state.calcs.get(port).ok_or_else(files_changed)?;
            let mut seen = BTreeSet::new();
            targets
                .iter()
                .map(|(index, token)| {
                    calc.entries
                        .get(*index)
                        .filter(|e| {
                            eligible(e)
                                && delete_key(&calc.found.session, e) == *token
                                && seen.insert(key(e.kind, &e.name))
                        })
                        .cloned()
                        .ok_or_else(files_changed)
                })
                .collect::<Result<Vec<_>>>()?
        };
        let summary = BuildSummary {
            id,
            name: name.into(),
            files: entries.len(),
        };
        self.job(port, "Capturing build", async |dusb, report| {
            if dusb.info().await?.device_id.as_deref() != Some(device_id) {
                return Err(files_changed());
            }
            let live = dusb.list().await?;
            if !entries.iter().all(|e| live.contains(e)) {
                return Err(files_changed());
            }
            let mut vars = BTreeMap::new();
            for (i, entry) in entries.iter().enumerate() {
                report.label(&format!(
                    "Capturing {} ({}/{})",
                    entry.display_name(),
                    i + 1,
                    entries.len()
                ));
                let var = dusb.fetch(entry, &mut report.progress()).await?;
                vars.insert(key(var.kind, &var.name), var);
            }
            game_groups(&vars)?;
            // Publish the folder only after all of its files have been written.
            let dir = root.join(&summary.id);
            let staging = root.join(format!(".capture-{:016x}", rand::random::<u64>()));
            fs::create_dir(&staging)?;
            let write = (|| -> Result<()> {
                for (i, var) in vars.values().enumerate() {
                    fs::write(
                        staging.join(file_name(i, var.kind)),
                        tifile::write(var, "TI-Boy Link build")?,
                    )?;
                }
                let manifest =
                    serde_json::to_vec_pretty(&summary).map_err(std::io::Error::other)?;
                fs::write(staging.join("build.json"), manifest)?;
                fs::rename(&staging, &dir)?;
                Ok(())
            })();
            if write.is_err() {
                for (i, var) in vars.values().enumerate() {
                    let _ = fs::remove_file(staging.join(file_name(i, var.kind)));
                }
                let _ = fs::remove_file(staging.join("build.json"));
                let _ = fs::remove_dir(&staging);
            }
            write?;
            Ok(summary)
        })
        .await
    }

    pub async fn preview_build(
        &self,
        port: &str,
        device_id: &str,
        id: &str,
        options: BuildOptions,
    ) -> Result<SwitchPreview> {
        self.job(port, "Previewing build switch", async |dusb, report| {
            Ok(self
                .inspect_build(dusb, report, device_id, id, &options)
                .await?
                .preview)
        })
        .await
    }

    pub async fn apply_build(
        &self,
        port: &str,
        device_id: &str,
        id: &str,
        options: BuildOptions,
        fingerprint: &str,
    ) -> Result<()> {
        self.job(port, "Switching builds", async |dusb, report| {
            let plan = self
                .inspect_build(dusb, report, device_id, id, &options)
                .await?;
            if plan.preview.fingerprint != fingerprint {
                return Err(Error::File(
                    "The calculator or build changed. Review a fresh preview.".into(),
                ));
            }
            if !plan.preview.blockers.is_empty() {
                return Err(Error::File(plan.preview.blockers.join(" ")));
            }
            if plan.remove.is_empty() && plan.send.is_empty() && plan.restore.is_empty() {
                return Ok(());
            }
            for entry in &plan.saves {
                report.label(&format!("Backing up {}", entry.display_name()));
                let var = backup::read_save(dusb, entry, &mut report.progress()).await?;
                self.0.library.add_for_rom(
                    &var,
                    "before build switch",
                    Some(&plan.calculator),
                    plan.roms_by_save.get(&entry.name).map(String::as_str),
                )?;
            }
            self.reload_backups();

            let applied = async {
                // Remove outgoing saves before their ROM so their backup still has a known owner.
                for entry in &plan.remove {
                    report.label(&format!("Removing {}", entry.display_name()));
                    dusb.delete(entry).await?;
                }
                let remaining = dusb.list().await?;
                if plan
                    .remove
                    .iter()
                    .any(|e| contains_key(&remaining, &key(e.kind, &e.name)))
                    || plan
                        .send
                        .iter()
                        .chain(&plan.restore)
                        .any(|v| contains_key(&remaining, &key(v.kind, &v.name)))
                {
                    return Err(Error::File(
                        "A file is still present on the calculator. Review a fresh preview.".into(),
                    ));
                }
                for var in &plan.send {
                    report.label(&format!("Sending {}", var.display_name()));
                    dusb.store(var, var.archived, &mut report.progress())
                        .await?;
                }
                let written = dusb.list().await?;
                for var in &plan.send {
                    let entry = written
                        .iter()
                        .find(|e| key(e.kind, &e.name) == key(var.kind, &var.name))
                        .ok_or_else(|| {
                            Error::Transfer(format!(
                                "{} is missing after transfer.",
                                var.display_name()
                            ))
                        })?;
                    verify_transfer(dusb, entry, var).await?;
                }
                for var in &plan.restore {
                    let mut var = var.clone();
                    if options.sync_clock {
                        let mut raw = super::save::unpack(var.body()?)?;
                        if self.maybe_sync_clock(&mut raw, true, options.tz_offset_secs)? {
                            let mut synced = Variable::appvar(
                                &var.display_name(),
                                &super::save::pack(&raw)?,
                                true,
                            )?;
                            synced.version = var.version;
                            var = synced;
                        }
                    }
                    report.label(&format!("Restoring {}", var.display_name()));
                    dusb.store(&var, true, &mut report.progress()).await?;
                    let entry = dusb_entry(dusb, &var).await?;
                    verify_transfer(dusb, &entry, &var).await?;
                }
                Ok::<(), Error>(())
            }
            .await;
            let refreshed = self.read_details(port, dusb).await;
            if let Err(e) = applied {
                return Err(Error::Transfer(format!(
                    "Build switch interrupted: {e}. Review a fresh preview to continue."
                )));
            }
            refreshed?;
            self.log("Switched calculator build");
            Ok(())
        })
        .await
    }

    async fn inspect_build(
        &self,
        dusb: &mut Dusb<AnyPipe>,
        report: &Reporter,
        device_id: &str,
        id: &str,
        options: &BuildOptions,
    ) -> Result<Switch> {
        let info = dusb.info().await?;
        if info.device_id.as_deref() != Some(device_id) {
            return Err(files_changed());
        }
        let root = self.builds_dir();
        let target = read_build(&root, id)?;
        let target_games = game_groups(&target)?;
        let mut games: Vec<_> = target_games.clone();
        let mut managed = BTreeMap::<Key, BTreeSet<[u8; 32]>>::new();
        for (k, var) in &target {
            managed.entry(k.clone()).or_default().insert(checksum(var));
        }
        for summary in self.list_builds()?.into_iter().filter(|b| b.id != id) {
            let Ok(build) = read_build(&root, &summary.id) else {
                continue;
            };
            let Ok(groups) = game_groups(&build) else {
                continue;
            };
            games.extend(groups);
            for (k, var) in &build {
                managed.entry(k.clone()).or_default().insert(checksum(var));
            }
        }
        let mut entries = dusb.list().await?;
        entries.sort_by(|a, b| a.name.cmp(&b.name).then(a.kind.cmp(&b.kind)));
        let mut preview = SwitchPreview::default();
        let mut actual = BTreeMap::new();
        let mut remove = Vec::new();
        let mut send = target.clone();
        for e in &entries {
            let k = key(e.kind, &e.name);
            let Some(known) = managed.get(&k).filter(|_| eligible(e)) else {
                if protected(&e.name) {
                    preview.keep.push(e.display_name());
                }
                continue;
            };
            if actual.contains_key(&k) {
                preview
                    .blockers
                    .push(format!("Multiple files use the name {}.", e.display_name()));
                continue;
            }
            report.label(&format!("Comparing {}", e.display_name()));
            let current = checksum(&dusb.fetch(e, &mut report.progress()).await?);
            actual.insert(k.clone(), current);
            if send.get(&k).is_some_and(|want| checksum(want) == current) {
                preview.keep.push(e.display_name());
                send.remove(&k);
            } else if known.contains(&current) {
                remove.push(e.clone());
            } else if send.contains_key(&k) {
                preview.blockers.push(format!(
                    "{} differs from its captured copies. Capture the current file in a build before replacing it.",
                    e.display_name()
                ));
            } else {
                preview.keep.push(e.display_name());
            }
        }

        let prefixes: BTreeSet<_> = games.iter().map(|g| &g.save[..g.save.len() - 3]).collect();
        for prefix in prefixes {
            let in_game = |name: &[u8]| name == prefix || chunk_of(name, prefix);
            let live: Vec<_> = entries
                .iter()
                .filter(|e| e.kind == TYPE_APPVAR && in_game(&e.name))
                .collect();
            let matches_capture = games
                .iter()
                .filter(|g| g.save.strip_suffix(b"SAV") == Some(prefix))
                .any(|g| {
                    live.iter().all(|e| {
                        let k = key(e.kind, &e.name);
                        g.contents
                            .iter()
                            .any(|(member, digest)| *member == k && actual.get(&k) == Some(digest))
                    })
                });
            if matches_capture {
                continue;
            }
            if send
                .values()
                .any(|v| v.kind == TYPE_APPVAR && in_game(&v.name))
            {
                preview.blockers.push(format!(
                    "The ROM files for {} have changed. Capture the complete current ROM before replacing it.",
                    tifile::display_name(prefix)
                ));
            }
            remove.retain(|e| {
                if e.kind != TYPE_APPVAR || !in_game(&e.name) {
                    return true;
                }
                preview.keep.push(e.display_name());
                false
            });
        }

        let mut ids_by_save = BTreeMap::<Vec<u8>, BTreeSet<String>>::new();
        let mut roms_by_save = BTreeMap::new();
        for game in &games {
            ids_by_save
                .entry(game.save.clone())
                .or_default()
                .insert(game.id.clone());
            if game
                .contents
                .iter()
                .all(|(key, digest)| actual.get(key) == Some(digest))
            {
                roms_by_save.insert(game.save.clone(), game.id.clone());
            }
        }
        // A retained save can remain after its ROM was unloaded. Use its name
        // only when every captured build agrees on that game's identity.
        for (name, ids) in &ids_by_save {
            let prefix = &name[..name.len() - 3];
            let has_rom_files = entries
                .iter()
                .any(|e| e.kind == TYPE_APPVAR && (e.name == prefix || chunk_of(&e.name, prefix)));
            if ids.len() == 1 && !has_rom_files {
                roms_by_save
                    .entry(name.clone())
                    .or_insert_with(|| ids.first().unwrap().clone());
            }
        }

        let saves: Vec<_> = entries.iter().filter(|e| is_save(e)).cloned().collect();
        let saves_by_name: BTreeMap<_, _> = saves.iter().map(|e| (e.name.as_slice(), e)).collect();
        let incoming: BTreeMap<_, _> = target_games
            .iter()
            .map(|game| (game.save.as_slice(), game.id.as_str()))
            .collect();
        let backups = self.0.library.list();
        for e in saves
            .iter()
            .filter(|e| ids_by_save.get(&e.name).is_some_and(|ids| ids.len() > 1))
        {
            if roms_by_save.contains_key(&e.name) {
                continue;
            }
            let var = backup::read_save(dusb, e, &mut report.progress()).await?;
            let raw = super::save::unpack(var.body()?)?;
            let digest = format!("{:x}", Sha256::digest(&raw));
            let known = &ids_by_save[&e.name];
            let matches: BTreeSet<_> = backups
                .iter()
                .filter(|b| b.sha256 == digest && b.save_name.as_bytes() == e.name)
                .flat_map(|b| b.rom_ids.iter().filter(|id| known.contains(*id)).cloned())
                .collect();
            if matches.len() == 1 {
                roms_by_save.insert(e.name.clone(), matches.into_iter().next().unwrap());
            }
        }
        let mut save_removals = Vec::new();
        for e in &saves {
            let current = roms_by_save.get(&e.name).map(String::as_str);
            let target = incoming.get(e.name.as_slice()).copied();
            if let Some(target) = target {
                if current != Some(target) {
                    if current.is_none() {
                        preview.blockers.push(format!("The app cannot identify which ROM owns {}. Review that save before switching.", e.display_name()));
                    } else if !options.clean {
                        preview.blockers.push(format!(
                            "Two ROMs use {}. Enable Clean swap to keep their progress separate.",
                            e.display_name()
                        ));
                    }
                }
            }
            if options.clean && current.is_some() && current != target {
                save_removals.push(e.clone());
            } else {
                preview.keep.push(e.display_name());
            }
        }
        let mut restore = Vec::new();
        for (name, rom) in incoming {
            if saves_by_name.contains_key(name) && !save_removals.iter().any(|e| e.name == name) {
                continue;
            }
            let only_game = ids_by_save.get(name).is_some_and(|ids| ids.len() == 1);
            let matching = backups.iter().filter(|b| b.save_name.as_bytes() == name);
            if let Some(backup) = matching.clone().find(|b| {
                b.rom_ids.iter().any(|id| id == rom) || (only_game && b.rom_ids.is_empty())
            }) {
                let mut var = self.0.library.load(&backup.id)?;
                if var.kind != TYPE_APPVAR || var.name != name {
                    return Err(Error::Save(
                        "A matching backup does not contain the expected save variable.".into(),
                    ));
                }
                let raw = super::save::unpack(var.body()?)?;
                if format!("{:x}", Sha256::digest(&raw)) != backup.sha256 {
                    return Err(Error::Save(
                        "The matching save backup failed its integrity check.".into(),
                    ));
                }
                var.archived = true;
                restore.push(var);
            } else if !only_game && matching.clone().any(|b| b.rom_ids.is_empty()) {
                preview.notes.push(format!(
                    "{} has older backups with no ROM match. They remain available in Saves.",
                    tifile::display_name(name)
                ));
            }
        }
        save_removals.extend(remove);
        let remove = save_removals;
        let send: Vec<_> = send.into_values().collect();
        preview.backup = saves.iter().map(Entry::display_name).collect();
        preview.remove = remove.iter().map(Entry::display_name).collect();
        preview.send = send.iter().map(Variable::display_name).collect();
        preview.restore = restore.iter().map(Variable::display_name).collect();
        preview.archive_freed = remove.iter().filter(|e| e.archived).map(entry_space).sum();
        preview.ram_freed = remove.iter().filter(|e| !e.archived).map(entry_space).sum();
        preview.archive_send = send.iter().filter(|v| v.archived).map(send_space).sum();
        for v in &restore {
            preview.archive_send += if options.sync_clock {
                let raw = super::save::unpack(v.body()?)?;
                send_space(v).max((raw.len() + v.name.len() + 19) as u64)
            } else {
                send_space(v)
            };
        }
        preview.ram_send = send.iter().filter(|v| !v.archived).map(send_space).sum();
        preview.archive_after = space(
            info.free_archive,
            preview.archive_freed,
            preview.archive_send,
            "Archive",
            &mut preview.blockers,
        );
        let free_ram = read_free_ram(dusb, info.free_ram).await;
        preview.ram_after = space(
            free_ram,
            preview.ram_freed,
            preview.ram_send,
            "RAM",
            &mut preview.blockers,
        );
        let mut hash = Sha256::new();
        hash.update(device_id);
        hash.update(id);
        hash.update(serde_json::to_vec(&options).map_err(std::io::Error::other)?);
        hash.update(serde_json::to_vec(&preview).map_err(std::io::Error::other)?);
        hash.update(format!("{entries:?}"));
        for v in target.values().chain(&restore) {
            hash.update(&v.name);
            hash.update(checksum(v));
            hash.update([v.archived as u8]);
        }
        for (k, digest) in actual {
            hash.update([k.0]);
            hash.update(k.1);
            hash.update(digest);
        }
        preview.fingerprint = format!("{:x}", hash.finalize());
        Ok(Switch {
            preview,
            saves,
            roms_by_save,
            remove,
            send,
            restore,
            calculator: BackupCalculator {
                id: device_id.into(),
                model: if info.python {
                    "TI-84 Plus CE Python"
                } else {
                    "TI-84 Plus CE"
                }
                .into(),
            },
        })
    }
}

fn contains_key(entries: &[Entry], find: &Key) -> bool {
    entries.iter().any(|e| key(e.kind, &e.name) == *find)
}

async fn dusb_entry(dusb: &mut Dusb<AnyPipe>, var: &Variable) -> Result<Entry> {
    dusb.list()
        .await?
        .into_iter()
        .find(|e| key(e.kind, &e.name) == key(var.kind, &var.name))
        .ok_or_else(|| {
            Error::Transfer(format!("{} is missing after transfer.", var.display_name()))
        })
}

async fn verify_transfer(dusb: &mut Dusb<AnyPipe>, entry: &Entry, var: &Variable) -> Result<()> {
    let saved = dusb.fetch(entry, &mut |_, _| {}).await?;
    if saved.kind != var.kind || saved.archived != var.archived || saved.data != var.data {
        return Err(Error::Transfer(format!(
            "{} failed read-back verification.",
            var.display_name()
        )));
    }
    Ok(())
}
