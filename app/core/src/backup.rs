//! The save library: every save the app has read from a calculator, kept as ordinary files.
//!
//! Each backup is a folder-level trio with the same base name:
//! `.8xv` (the exact calculator file), `.sav` (for other emulators) and `.json` (details).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::dusb::{Dusb, Entry, Pipe};
use crate::save::{self, Trainer};
use crate::tifile::{self, Variable, TYPE_APPVAR};
use crate::{Error, Result};

pub type Progress<'a> = &'a mut (dyn FnMut(usize, usize) + Send);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Backup {
    /// Path of the backup inside the library, without extension.
    pub id: String,
    /// The calculator's name for the save, such as `PokemSAV`.
    pub save_name: String,
    /// Seconds since 1970 when this exact save was first and last seen.
    pub saved_at: u64,
    pub last_seen: u64,
    pub size: usize,
    pub sha256: String,
    pub trainer: Option<Trainer>,
    /// Why the app made it: "backup", "before restore" or "imported".
    pub reason: String,
    /// Calculators from which this exact save has been read and checked.
    #[serde(default)]
    pub calculators: Vec<BackupCalculator>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rom_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupCalculator {
    pub id: String,
    pub model: String,
}

pub struct Library {
    root: PathBuf,
    write_lock: Mutex<()>,
}

/// Is this the battery save of a TI-Boy CE game?
pub fn is_save(e: &Entry) -> bool {
    e.kind == TYPE_APPVAR && e.name.len() > 3 && e.name.ends_with(b"SAV")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO).as_secs()
}

/// Read a save twice and insist both reads match, so a glitch never becomes a backup.
pub async fn read_save<P: Pipe>(
    dusb: &mut Dusb<P>,
    entry: &Entry,
    progress: Progress<'_>,
) -> Result<Variable> {
    let first = dusb.fetch(entry, progress).await?;
    let second = dusb.fetch(entry, &mut |_, _| {}).await?;
    if first != second {
        return Err(Error::Save("two reads of the save did not match. Replug and try again".into()));
    }
    save::unpack(first.body()?)?;
    Ok(first)
}

/// Put a save on the calculator. Backs up what is there first and reads the result back.
pub async fn restore<P: Pipe>(
    dusb: &mut Dusb<P>,
    library: &Library,
    var: &Variable,
    calculator: Option<&BackupCalculator>,
    progress: Progress<'_>,
) -> Result<()> {
    save::unpack(var.body()?)?;
    let current = dusb.list().await?.into_iter().find(|e| is_save(e) && e.name == var.name);
    if let Some(entry) = current {
        let old = read_save(dusb, &entry, &mut |_, _| {}).await?;
        if old.data == var.data {
            return Ok(());
        }
        library.add(&old, "before restore", calculator)?;
    }
    dusb.store(var, true, progress).await?;
    let entry = dusb.list().await?.into_iter().find(|e| is_save(e) && e.name == var.name);
    let written = match entry {
        Some(e) => dusb.fetch(&e, &mut |_, _| {}).await?.data,
        None => vec![],
    };
    if written != var.data {
        return Err(Error::Save(
            "the calculator did not store the save correctly. Your earlier save is in the backup list".into(),
        ));
    }
    Ok(())
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

impl Library {
    pub fn open(root: impl Into<PathBuf>) -> Result<Library> {
        let root = root.into();
        std::fs::create_dir_all(&root)?;
        Ok(Library { root, write_lock: Mutex::new(()) })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Store initialized SRAM. Identical saves share one backup.
    pub fn add(&self, var: &Variable, reason: &str, calculator: Option<&BackupCalculator>) -> Result<Option<(Backup, bool)>> {
        self.add_for_rom(var, reason, calculator, None)
    }

    pub(crate) fn add_for_rom(
        &self, var: &Variable, reason: &str, calculator: Option<&BackupCalculator>, rom_id: Option<&str>,
    ) -> Result<Option<(Backup, bool)>> {
        let sav = save::unpack(var.body()?)?;
        if save::is_blank_sram(&sav) {
            return Ok(None);
        }
        let save_name = var.display_name();
        let trainer = save::crystal_trainer(&sav);
        let sha256 = sha256_hex(&sav);
        let time = now();
        let _write = self.write_lock.lock().map_err(|e| std::io::Error::other(e.to_string()))?;
        if let Some(mut same) =
            self.list().into_iter().find(|b| b.sha256 == sha256 && b.save_name == save_name)
        {
            same.last_seen = time;
            if let Some(calc) = calculator.filter(|calc| !same.calculators.iter().any(|c| c.id == calc.id)) {
                same.calculators.push(calc.clone());
            }
            if let Some(rom) = rom_id.filter(|rom| !same.rom_ids.iter().any(|id| id == *rom)) {
                same.rom_ids.push(rom.to_owned());
            }
            self.write_details(&same)?;
            return Ok(Some((same, false)));
        }
        let game: String =
            save_name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        let id = format!("{game}/{}-{}", file_time(time), &sha256[..8]);
        let backup = Backup {
            id: id.clone(),
            save_name,
            saved_at: time,
            last_seen: time,
            size: sav.len(),
            sha256,
            trainer,
            reason: reason.to_string(),
            calculators: calculator.into_iter().cloned().collect(),
            note: None,
            rom_ids: rom_id.into_iter().map(str::to_owned).collect(),
        };
        std::fs::create_dir_all(self.root.join(game))?;
        write_file(&self.path(&id, "8xv"), &tifile::write(var, "DMG-84 backup")?)?;
        write_file(&self.path(&id, "sav"), &sav)?;
        self.write_details(&backup)?;
        Ok(Some((backup, true)))
    }

    /// Newest first. Damaged or foreign files are skipped.
    pub fn list(&self) -> Vec<Backup> {
        let dirs = std::fs::read_dir(&self.root).into_iter().flatten().flatten();
        let mut out: Vec<Backup> = dirs
            .filter_map(|d| std::fs::read_dir(d.path()).ok())
            .flat_map(|files| files.flatten())
            .filter(|f| f.path().extension().is_some_and(|e| e == "json"))
            .filter_map(|f| serde_json::from_slice::<Backup>(&std::fs::read(f.path()).ok()?).ok())
            .filter(|b| valid_id(&b.id) && self.path(&b.id, "8xv").is_file())
            .map(|mut b| {
                if b.trainer.as_ref().is_some_and(|t| {
                    t.badges != u32::from(t.johto_badges) + u32::from(t.kanto_badges)
                }) {
                    if let Some(trainer) = std::fs::read(self.path(&b.id, "sav"))
                        .ok().and_then(|data| save::crystal_trainer(&data))
                    {
                        b.trainer = Some(trainer);
                    }
                }
                b
            })
            .collect();
        out.sort_by(|a, b| b.last_seen.cmp(&a.last_seen).then(b.id.cmp(&a.id)));
        out
    }

    pub fn load(&self, id: &str) -> Result<Variable> {
        if !valid_id(id) {
            return Err(Error::Save("that backup does not exist".into()));
        }
        let mut vars = tifile::parse(&std::fs::read(self.path(id, "8xv"))?)?;
        Ok(vars.remove(0))
    }

    /// The `.sav` file of a backup, for showing it in Finder or Explorer.
    pub fn sav_file(&self, id: &str) -> Result<PathBuf> {
        if !valid_id(id) || !self.path(id, "8xv").is_file() {
            return Err(Error::Save("that backup does not exist".into()));
        }
        Ok(self.path(id, "sav"))
    }

    pub fn export_sav(&self, id: &str, to: &Path) -> Result<()> {
        let sav = save::unpack(self.load(id)?.body()?)?;
        Ok(std::fs::write(to, sav)?)
    }

    pub fn set_note(&self, id: &str, note: Option<String>) -> Result<()> {
        let _write = self.write_lock.lock().map_err(|e| std::io::Error::other(e.to_string()))?;
        let mut backup = self.details(id)?;
        backup.note = note.map(|s| s.trim().chars().take(500).collect::<String>())
            .filter(|s| !s.is_empty());
        self.write_details(&backup)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let _write = self.write_lock.lock().map_err(|e| std::io::Error::other(e.to_string()))?;
        self.details(id)?;
        // Stage the entire backup before deleting any file. Keep metadata until last.
        let staging = self.path(id, "deleting");
        std::fs::create_dir(&staging)?;
        let mut moved = Vec::new();
        for ext in ["8xv", "sav", "json"] {
            let from = self.path(id, ext);
            let to = staging.join(ext);
            match std::fs::rename(&from, &to) {
                Ok(()) => moved.push((from, to)),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound && ext != "json" => {}
                Err(err) => {
                    for (from, to) in moved.into_iter().rev() {
                        std::fs::rename(to, from)?;
                    }
                    std::fs::remove_dir(staging)?;
                    return Err(err.into());
                }
            }
        }
        let mut cleanup = Ok(());
        for (_, file) in moved {
            if let Err(err) = std::fs::remove_file(file) {
                cleanup = Err(err);
            }
        }
        cleanup?;
        Ok(std::fs::remove_dir(staging)?)
    }

    fn details(&self, id: &str) -> Result<Backup> {
        let missing = || Error::Save("that backup does not exist".into());
        if !valid_id(id) {
            return Err(missing());
        }
        let backup: Backup = serde_json::from_slice(&std::fs::read(self.path(id, "json"))?)
            .map_err(std::io::Error::other)?;
        if backup.id != id {
            return Err(missing());
        }
        Ok(backup)
    }

    pub fn path(&self, id: &str, ext: &str) -> PathBuf {
        self.root.join(format!("{id}.{ext}"))
    }

    fn write_details(&self, b: &Backup) -> Result<()> {
        let json = serde_json::to_vec_pretty(b).map_err(std::io::Error::other)?;
        write_file(&self.path(&b.id, "json"), &json)
    }
}

/// Ids come back from the user interface, so never let one point outside the library.
fn valid_id(id: &str) -> bool {
    let ok = |s: &str| {
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    matches!(id.split('/').collect::<Vec<_>>()[..], [a, b] if ok(a) && ok(b))
}

/// Write through a temporary file so a crash cannot leave half a backup.
fn write_file(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    Ok(std::fs::rename(tmp, path)?)
}

/// `20261211-154210` in UTC, for file names that sort by time.
fn file_time(secs: u64) -> String {
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Days to civil date, from Howard Hinnant's "chrono-Compatible Low-Level Date Algorithms".
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", rest / 3600, rest / 60 % 60, rest % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save::demo_save;
    use crate::sim::FileCalc;

    fn temp(name: &str) -> Library {
        let dir = std::env::temp_dir().join(format!("tiboy-link-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Library::open(dir).unwrap()
    }
    fn save_var(name: &str, hours: u16) -> Variable {
        Variable::appvar("PokemSAV", &save::pack(&demo_save(name, hours)).unwrap(), true).unwrap()
    }
    fn quiet() -> impl FnMut(usize, usize) + Send {
        |_, _| {}
    }

    #[test]
    fn dates() {
        assert_eq!(file_time(0), "19700101-000000");
        assert_eq!(file_time(951_827_696), "20000229-123456");
        assert_eq!(file_time(1_797_003_730), "20261211-154210");
    }

    #[tokio::test(start_paused = true)]
    async fn files_survive_the_trip_to_and_from_a_calculator() {
        for (eot, size) in [(true, 33_000), (false, 33_000), (true, 53), (false, 1), (true, 0)] {
            let mut calc = FileCalc::new(vec![]);
            calc.sends_eot = eot;
            let shelf = calc.vars.clone();
            let mut d = Dusb::open(calc).await.unwrap();
            let info = d.info().await.unwrap();
            assert_eq!((info.os.as_str(), info.free_archive, info.python), ("5.4.0.0034", Some(2_000_000), false));

            // Sizes around 64-byte packets are where a missing empty USB packet would show.
            for extra in 0..70 {
                let body: Vec<u8> = (0..size + extra).map(|i| (i * 31) as u8).collect();
                let var = Variable::appvar("TEST", &body, true).unwrap();
                let mut last = (0, 1);
                d.store(&var, true, &mut |a, b| last = (a, b)).await.unwrap();
                assert_eq!(last.0, last.1);
                assert_eq!(shelf.lock().unwrap()[0], var);
                let list = d.list().await.unwrap();
                assert_eq!((list.len(), list[0].size, list[0].archived), (1, body.len() + 2, true));
                assert_eq!(d.fetch(&list[0], &mut quiet()).await.unwrap(), var);
                if size > 1000 && extra > 2 {
                    break;
                }
            }
        }
    }

    #[tokio::test]
    async fn a_full_calculator_gives_a_readable_error_and_stays_usable() {
        let mut calc = FileCalc::new(vec![]);
        calc.free_archive = 10;
        let mut d = Dusb::open(calc).await.unwrap();
        let var = Variable::appvar("BIG", &[0; 500], true).unwrap();
        let e = d.store(&var, true, &mut quiet()).await.unwrap_err().to_string();
        assert!(e.contains("not enough room"), "{e}");
        assert_eq!(d.list().await.unwrap(), vec![]);
    }

    #[tokio::test]
    async fn backup_then_play_then_restore() {
        let lib = temp("restore");
        let calc = FileCalc::new(vec![
            Variable::appvar("PokemR00", &[0; 9000], true).unwrap(),
            save_var("GOLD", 10),
            Variable::appvar("PokemBk0", &[0; 9], true).unwrap(),
        ]);
        let shelf = calc.vars.clone();
        let mut d = Dusb::open(calc).await.unwrap();
        let on_calc = |shelf: &std::sync::Mutex<Vec<Variable>>| {
            shelf.lock().unwrap().iter().find(|v| v.name == b"PokemSAV").unwrap().clone()
        };

        let saves: Vec<_> = d.list().await.unwrap().into_iter().filter(is_save).collect();
        assert_eq!(saves.len(), 1);
        let var = read_save(&mut d, &saves[0], &mut quiet()).await.unwrap();
        let (first, new) = lib.add(&var, "backup", None).unwrap().unwrap();
        assert!(new);
        assert_eq!(first.trainer.as_ref().unwrap().name, "GOLD");
        assert!(!lib.add(&var, "backup", None).unwrap().unwrap().1, "the same save is stored once");

        // Play on: the save changes. Restoring must keep the newer one too.
        let newer = save_var("GOLD", 11);
        shelf.lock().unwrap().retain(|v| v.name != b"PokemSAV");
        shelf.lock().unwrap().push(newer.clone());
        restore(&mut d, &lib, &lib.load(&first.id).unwrap(), None, &mut quiet()).await.unwrap();
        assert_eq!(on_calc(&shelf), var);
        let list = lib.list();
        assert_eq!(list.len(), 2);
        let kept = list.iter().find(|b| b.reason == "before restore").unwrap();
        assert_eq!(lib.load(&kept.id).unwrap(), newer);

        // The .sav next to it is the plain battery RAM.
        assert_eq!(std::fs::read(lib.path(&kept.id, "sav")).unwrap(), demo_save("GOLD", 11));
        std::fs::remove_dir_all(lib.root()).unwrap();
    }

    #[test]
    fn library_ignores_junk_and_unsafe_ids() {
        let lib = temp("junk");
        std::fs::create_dir_all(lib.root().join("x")).unwrap();
        std::fs::write(lib.root().join("x/bad.json"), b"{").unwrap();
        assert_eq!(lib.list(), vec![]);
        for id in ["../../etc/passwd", "a/../b", "x/../../y", "a", "/a/b", "a/b/c", "a\\b/c", "", "a/."] {
            assert!(lib.load(id).is_err(), "{id}");
            assert!(lib.sav_file(id).is_err(), "{id}");
        }
        std::fs::remove_dir_all(lib.root()).unwrap();
    }
}
