//! The whole engine against a desk full of simulated calculators.
#![cfg(feature = "sim")]

use std::path::PathBuf;
use std::time::Duration;

use tiboy_link_core::demo::World;
use tiboy_link_core::engine::{ArtificeStatus, ArtificeTarget, Bundle, Engine, Settings, Snapshot};
use tiboy_link_core::usb::Source;
use tiboy_link_core::{save, tifile};

struct Desk {
    engine: Engine,
    world: std::sync::Arc<World>,
    dir: PathBuf,
}

fn desk(name: &str, link: usize, files: &[(&str, u16)]) -> Desk {
    let dir = std::env::temp_dir().join(format!("tiboy-engine-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let world = World::new(link, files);
    let engine =
        Engine::start(Source::Demo(world.clone()), &dir.join("saves"), &dir.join("data")).unwrap();
    Desk { engine, world, dir }
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn until(e: &Engine, what: &str, f: impl Fn(&Snapshot) -> bool) -> Snapshot {
    for _ in 0..2000 {
        let s = e.snapshot();
        if f(&s) {
            return s;
        }
        e.changed().await;
    }
    panic!("never happened: {what}\n{:#?}", e.snapshot());
}

#[tokio::test(start_paused = true)]
async fn four_calculators_form_two_independent_cables() {
    let d = desk("four", 4, &[]);
    let s = until(&d.engine, "both cables carry data", |s| {
        s.cables.len() == 2 && s.cables.iter().all(|c| c.ready() && c.exchanged > 400)
    })
    .await;
    assert_eq!(s.cables[0].retries + s.cables[1].retries, 0);
    assert!(d.engine.busy());

    // Unplugging one player only affects their own cable, and they can come back.
    d.world.set_plugged(0, false);
    until(&d.engine, "cable 1 reports the unplug", |s| {
        !s.cables[0].a.attached && s.cables[0].b.attached && s.cables[1].ready()
    })
    .await;
    let before = d.engine.snapshot().cables[0].exchanged;
    d.world.set_plugged(0, true);
    until(&d.engine, "cable 1 works again", |s| {
        s.cables[0].ready() && s.cables[0].exchanged > before + 400
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn plugging_in_backs_up_and_files_can_be_sent() {
    let d = desk("files", 0, &[("GOLD", 12)]);
    let s = until(&d.engine, "automatic backup", |s| !s.backups.is_empty()).await;
    assert_eq!(s.backups[0].trainer.as_ref().unwrap().name, "GOLD");
    let s = until(&d.engine, "job finishes", |s| s.calcs[0].job.is_none()).await;
    let c = &s.calcs[0];
    assert_eq!(c.error, None);
    assert_eq!(c.bundle, Some(Bundle::Missing));
    assert_eq!(c.files.iter().filter(|f| f.is_save).count(), 1);

    assert_eq!(d.engine.install("demo-0").await.unwrap(), 3);
    assert_eq!(d.engine.snapshot().calcs[0].bundle, Some(Bundle::Installed));
    assert!(d.world.files(0).lock().unwrap().iter().all(|v| v.archived));

    // Import a .sav from another emulator, then go back to the automatic backup.
    let first = d.engine.snapshot().backups[0].clone();
    let mut other = std::fs::read(d.dir.join(format!("saves/{}.sav", first.id))).unwrap();
    other[0x7000] ^= 0xFF;
    // An imported trainer name may contain lowercase letters and numbers.
    other[0x200B..0x2016].fill(0x50);
    other[0x200B..0x2012].copy_from_slice(&[0x88, 0xAD, 0xA3, 0xA8, 0xA6, 0xAE, 0xFF]);
    let sum = other[0x2009..=0x2B82].iter().fold(0u16, |sum, &b| sum.wrapping_add(u16::from(b)));
    other[0x2D0D..=0x2D0E].copy_from_slice(&sum.to_le_bytes());
    let file = d.dir.join("other.sav");
    std::fs::write(&file, &other[..32768]).unwrap();
    let on_calc = || {
        let files = d.world.files(0);
        let files = files.lock().unwrap();
        let v = files.iter().find(|v| v.name == b"PokemSAV").unwrap();
        save::unpack(v.body().unwrap()).unwrap()
    };
    d.engine.import_sav("demo-0", &file, "PokemSAV").await.unwrap();
    assert_eq!(on_calc(), other);
    d.engine.restore("demo-0", &first.id).await.unwrap();
    assert_ne!(on_calc(), other);
    assert_eq!(d.engine.snapshot().backups.len(), 2, "the replaced save was kept");
    assert!(d.engine.snapshot().backups.iter().any(|b| {
        b.trainer.as_ref().is_some_and(|trainer| trainer.name == "Indigo9")
    }));

    // Receive a file and export a backup.
    let i = d.engine.snapshot().calcs[0].files.iter().position(|f| f.name == "TIBOYLNK").unwrap();
    let out = d.dir.join("copy.8xp");
    d.engine.receive("demo-0", i, &out).await.unwrap();
    assert_eq!(tifile::parse(&std::fs::read(&out).unwrap()).unwrap()[0].name, b"TIBOYLNK");
    d.engine.export(&first.id, &d.dir.join("out.sav")).unwrap();
    assert_eq!(std::fs::read(d.dir.join("out.sav")).unwrap().len(), 32816);

    let e = d.engine.send_files("demo-0", &[file]).await.unwrap_err().to_string();
    assert!(e.contains("other.sav"), "{e}");
    assert!(d.engine.backup("demo-9").await.is_err());
    assert!(!d.engine.busy());
}

#[tokio::test(start_paused = true)]
async fn sync_clock_updates_rtc_on_import_and_restore_and_round_trips() {
    let d = desk("rtc-sync", 0, &[("GOLD", 12)]);
    let snap = until(&d.engine, "automatic backup", |s| !s.backups.is_empty()).await;
    let first = snap.backups[0].clone();
    assert_eq!(snap.calcs[0].active_saves.len(), 1);
    assert_eq!(snap.calcs[0].active_saves[0].sha256, first.sha256);

    // Import an un-footered 32KB .sav with clock sync enabled.
    let mut emu = std::fs::read(d.dir.join(format!("saves/{}.sav", first.id))).unwrap();
    emu[0x7000] ^= 0x55;
    let raw_file = d.dir.join("emu.sav");
    std::fs::write(&raw_file, &emu[..32768]).unwrap();
    d.engine.import_sav_with("demo-0", &raw_file, "PokemSAV", true, Some(-5 * 3600)).await.unwrap();

    // Imported save becomes the active save on CALC 1 and is recorded in backups with "imported".
    let after_import = d.engine.snapshot();
    assert_eq!(after_import.calcs[0].active_saves.len(), 1);
    let active_rtc = after_import.calcs[0].active_saves[0].rtc.as_ref().expect("active save RTC");
    assert!(active_rtc.timestamp > 1_700_000_000);
    let imported = after_import.backups.iter().find(|b| b.id != first.id).expect("imported backup recorded");
    assert_eq!(imported.reason, "imported");
    assert_eq!(after_import.calcs[0].active_saves[0].sha256, imported.sha256);

    // Inspecting the live calculator save directly matches the backup inspection.
    let live_details = d.engine.inspect_active_save("demo-0", "PokemSAV").await.unwrap();
    assert!(live_details.rtc.as_ref().is_some_and(|r| r.in_game.is_some()));

    // Restore the original backup with sync_clock enabled (differs from original un-synced footer).
    d.engine.restore_with("demo-0", &first.id, true, Some(0)).await.unwrap();
    let on_calc = {
        let files = d.world.files(0);
        let files = files.lock().unwrap();
        let v = files.iter().find(|v| v.name == b"PokemSAV").unwrap();
        save::unpack(v.body().unwrap()).unwrap()
    };
    let restored_rtc = save::rtc_decode(&on_calc).unwrap();
    assert!(restored_rtc.timestamp > 1_700_000_000);
    assert!(save::crystal_trainer(&on_calc).is_some());
    assert_eq!(d.engine.snapshot().calcs[0].active_saves[0].rtc.as_ref().unwrap().timestamp, restored_rtc.timestamp);
}

#[tokio::test(start_paused = true)]
async fn deleting_a_save_checks_its_identity_and_backs_it_up() {
    let d = desk("delete", 0, &[("GOLD", 12)]);
    until(&d.engine, "automatic backup", |s| !s.backups.is_empty()).await;
    {
        let files = d.world.files(0);
        let mut files = files.lock().unwrap();
        let save = files.iter_mut().find(|v| v.name == b"PokemSAV").unwrap();
        let mut raw = save::unpack(save.body().unwrap()).unwrap();
        raw[0x7000] ^= 0xFF;
        *save = tifile::Variable::appvar("PokemSAV", &save::pack(&raw).unwrap(), true).unwrap();
    }
    d.engine.refresh("demo-0").await.unwrap();
    let snapshot = d.engine.snapshot();
    let file = snapshot.calcs[0].files.iter().find(|f| f.is_save).unwrap();
    assert!(d.engine.delete_file("demo-0", file.index, "stale key").await.is_err());
    assert!(d.world.files(0).lock().unwrap().iter().any(|f| f.name == b"PokemSAV"));
    d.engine.delete_file("demo-0", file.index, file.delete_key.as_deref().unwrap()).await.unwrap();
    let snapshot = d.engine.snapshot();
    assert!(!snapshot.calcs[0].files.iter().any(|f| f.is_save));
    assert_eq!(snapshot.backups.len(), 2);
    assert!(snapshot.backups.iter().any(|b| b.reason == "before deletion"));
}

#[tokio::test(start_paused = true)]
async fn backup_skips_blank_sram_even_when_clock_data_changes() {
    let d = desk("blank-sram", 0, &[("GOLD", 12)]);
    let snap = until(&d.engine, "automatic backup", |s| !s.backups.is_empty()).await;
    let good = &snap.backups[0].id;
    let files = d.world.files(0);
    let mut blank = vec![0; 0x8000 + save::RTC_FOOTER];
    blank[0x0c60] = 0x80;
    let var = |name, data: &[u8]| {
        tifile::Variable::appvar(name, &save::pack(data).unwrap(), true).unwrap()
    };
    let mut other_game = vec![0; 8192];
    other_game[3] = 1;
    files.lock().unwrap().push(var("OtherSAV", &other_game));
    for clock in [3, 4] {
        blank[0x8000] = clock;
        *files.lock().unwrap().iter_mut().find(|v| v.name == b"PokemSAV").unwrap() = var("PokemSAV", &blank);
        let summary = d.engine.backup("demo-0").await.unwrap();
        assert_eq!((summary.created, summary.blank), (usize::from(clock == 3), 1));
        assert_eq!(d.engine.snapshot().backups.len(), 2);
    }
    d.engine.restore("demo-0", good).await.unwrap();
    assert_eq!(d.engine.snapshot().backups.len(), 2, "restoring over blank SRAM creates no extra backup");
    let restored = files.lock().unwrap().iter().find(|v| v.name == b"PokemSAV").cloned().unwrap();
    assert!(save::crystal_trainer(&save::unpack(restored.body().unwrap()).unwrap()).is_some());
}

#[tokio::test(start_paused = true)]
async fn builds_preview_swap_and_restore_distinct_saves() {
    use tiboy_link_core::engine::BuildOptions;

    let d = desk("builds", 0, &[("GOLD", 12)]);
    let initial = until(&d.engine, "auto backup ready", |s| {
        !s.backups.is_empty() && s.calcs[0].job.is_none()
    }).await;
    let calc = &initial.calcs[0];
    let port = &calc.port;
    let id = calc.device_id.as_deref().unwrap();
    let files = d.world.files(0);
    let appvar = |name, bytes: &[u8]| tifile::Variable::appvar(name, bytes, true).unwrap();
    let chunk = |data| appvar("PokemR00", &[0, 1, 0, data]);
    let school = appvar("SCHOOL", &[0x77; 400]);
    let common = appvar("COMMON", b"shared");
    {
        let mut shelf = files.lock().unwrap();
        shelf.retain(|v| v.name == b"PokemSAV");
        shelf.extend([
            appvar("Pokem", b"TIBOYCE\0\x01\x04Demo"),
            chunk(0x11), school.clone(), common.clone(),
            appvar("GRAPHX", b"protected dependency"),
            appvar("PokemSv0", b"emulator save state"),
            appvar("OTHER", b"unmanaged AppVar"),
        ]);
        let mut list = appvar("L1", b"class list");
        list.kind = 0x01;
        shelf.push(list);
        let mut app = appvar("Inequalz", b"Flash app");
        app.kind = 0x24;
        shelf.push(app);
    }
    let targets = |names: &[&str]| {
        d.engine.snapshot().calcs[0].files.iter().filter(|f| names.contains(&f.name.as_str()))
            .map(|f| (f.index, f.delete_key.clone().unwrap())).collect()
    };
    d.engine.refresh(port).await.unwrap();
    assert!(d.engine.capture_build(port, id, "Incomplete", targets(&["Pokem"])).await.is_err());
    assert!(d.engine.capture_build(port, id, "Unsafe", targets(&["GRAPHX"])).await.is_err());
    let game = d.engine.capture_build(port, id, "Crystal", targets(&["Pokem", "PokemR00", "COMMON"])).await.unwrap();
    let math = d.engine.capture_build(port, id, "Math & C", targets(&["SCHOOL", "COMMON"])).await.unwrap();
    assert_eq!(d.engine.list_builds().unwrap().len(), 2);
    assert!(d.engine.builds_dir().join("Math & C/build.json").is_file());
    files.lock().unwrap().retain(|v| v.name != b"SCHOOL");
    let has = |name: &[u8]| files.lock().unwrap().iter().any(|v| v.name == name);
    let save_on_calc = || files.lock().unwrap().iter().find(|v| v.name == b"PokemSAV").unwrap().clone();
    let original = save_on_calc();
    let keep = BuildOptions::default();
    let clean = BuildOptions { clean: true, ..keep.clone() };

    d.world.set_free(0, 130_000, 0);
    let small = d.engine.preview_build(port, id, &math.id, keep.clone()).await.unwrap();
    assert!(!small.blockers.is_empty());
    assert!(d.engine.apply_build(port, id, &math.id, keep.clone(), &small.fingerprint).await.is_err());
    assert!(has(b"PokemR00"));
    assert!(!has(b"SCHOOL"));
    d.world.set_free(0, 130_000, 2_000_000);
    assert!(d.engine.apply_build(port, id, &math.id, keep.clone(), &small.fingerprint).await.is_err());
    assert!(has(b"PokemR00"));

    let preview = d.engine.preview_build(port, id, &math.id, keep.clone()).await.unwrap();
    assert_eq!(preview.remove, ["Pokem", "PokemR00"]);
    assert_eq!(preview.backup, ["PokemSAV"]);
    assert!(preview.keep.contains(&"COMMON".to_string()));
    assert_eq!(preview.send, ["SCHOOL"]);
    d.engine.apply_build(port, id, &math.id, keep.clone(), &preview.fingerprint).await.unwrap();
    assert_eq!(save_on_calc(), original);
    for name in [b"COMMON".as_slice(), b"GRAPHX", b"PokemSv0", b"OTHER", b"L1", b"Inequalz", b"SCHOOL"] {
        assert!(has(name), "preserved {}", String::from_utf8_lossy(name));
    }
    assert!(!has(b"PokemR00"));

    let preview = d.engine.preview_build(port, id, &math.id, clean.clone()).await.unwrap();
    assert_eq!(preview.remove, ["PokemSAV"]);
    d.engine.apply_build(port, id, &math.id, clean.clone(), &preview.fingerprint).await.unwrap();
    assert!(!has(b"PokemSAV"));
    let plan = d.engine.preview_build(port, id, &game.id, keep.clone()).await.unwrap();
    assert_eq!(plan.restore, ["PokemSAV"]);
    d.engine.apply_build(port, id, &game.id, keep.clone(), &plan.fingerprint).await.unwrap();
    assert_eq!(save_on_calc(), original);

    // Capture a second ROM version using the same TI-Boy save variable.
    let mut other_data = save::unpack(original.body().unwrap()).unwrap();
    other_data[0x7000] ^= 0xff;
    let variant_save = appvar("PokemSAV", &save::pack(&other_data).unwrap());
    {
        let mut shelf = files.lock().unwrap();
        *shelf.iter_mut().find(|v| v.name == b"PokemR00").unwrap() = chunk(0x22);
        *shelf.iter_mut().find(|v| v.name == b"PokemSAV").unwrap() = variant_save.clone();
    }
    d.engine.refresh(port).await.unwrap();
    let variant = d.engine.capture_build(port, id, "Crystal Variant", targets(&["Pokem", "PokemR00", "COMMON"])).await.unwrap();
    let plan = d.engine.preview_build(port, id, &game.id, keep).await.unwrap();
    assert!(plan.blockers.iter().any(|b| b.contains("Enable Clean swap")));
    for (build, wanted) in [(&game, &original), (&variant, &variant_save)] {
        let plan = d.engine.preview_build(port, id, &build.id, clean.clone()).await.unwrap();
        assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
        assert_eq!(plan.restore, ["PokemSAV"]);
        d.engine.apply_build(port, id, &build.id, clean.clone(), &plan.fingerprint).await.unwrap();
        assert_eq!(&save_on_calc(), wanted);
    }
    let plan = d.engine.preview_build(port, id, &math.id, clean.clone()).await.unwrap();
    d.engine.apply_build(port, id, &math.id, clean.clone(), &plan.fingerprint).await.unwrap();
    let synced = BuildOptions { sync_clock: true, tz_offset_secs: Some(0), ..clean };
    let plan = d.engine.preview_build(port, id, &variant.id, synced.clone()).await.unwrap();
    d.engine.apply_build(port, id, &variant.id, synced, &plan.fingerprint).await.unwrap();
    let actual = save::unpack(save_on_calc().body().unwrap()).unwrap();
    assert_eq!(&actual[..0x8000], &other_data[..0x8000]);
    assert!(save::rtc_decode(&actual).unwrap().timestamp > 0);
}

#[tokio::test(start_paused = true)]
async fn batch_files_keep_existing_downloads_and_back_up_before_deletion() {
    let d = desk("batch-files", 0, &[("GOLD", 12)]);
    d.world.files(0).lock().unwrap().retain(|v| v.name == b"PokemSAV");
    until(&d.engine, "automatic backup", |s| !s.backups.is_empty()).await;
    d.engine.install("demo-0").await.unwrap();
    {
        let files = d.world.files(0);
        let mut files = files.lock().unwrap();
        files.push(tifile::Variable::appvar("TEST", b"test data", true).unwrap());
        let save = files.iter_mut().find(|v| v.name == b"PokemSAV").unwrap();
        let mut raw = save::unpack(save.body().unwrap()).unwrap();
        raw[0x7000] ^= 0xFF;
        *save = tifile::Variable::appvar("PokemSAV", &save::pack(&raw).unwrap(), true).unwrap();
    }
    d.engine.refresh("demo-0").await.unwrap();
    let snapshot = d.engine.snapshot();
    let files = &snapshot.calcs[0].files;
    let selected = ["TIBOYLNK", "TIBoyLnk", "TEST"].map(|name| {
        files.iter().find(|f| f.name == name).unwrap().index
    });
    std::fs::write(d.dir.join("TEST.8xv"), b"existing file").unwrap();
    let downloads = selected.map(|i| (i, files[i].delete_key.clone()));
    assert_eq!(d.engine.receive_files("demo-0", downloads.to_vec(), &d.dir).await.unwrap(), 3);
    assert_eq!(std::fs::read(d.dir.join("TEST.8xv")).unwrap(), b"existing file");
    for (file, name) in [("TIBOYLNK.8xp", "TIBOYLNK"), ("TIBoyLnk.8xv", "TIBoyLnk"), ("TEST (1).8xv", "TEST")] {
        let vars = tifile::parse(&std::fs::read(d.dir.join(file)).unwrap()).unwrap();
        assert_eq!(vars[0].display_name(), name);
    }

    let targets: Vec<_> = files.iter().map(|f| (f.index, f.delete_key.clone().unwrap())).collect();
    let mut stale = targets.clone();
    stale[4].1 = "stale key".to_owned();
    assert!(d.engine.delete_files("demo-0", stale).await.is_err());
    assert_eq!(d.world.files(0).lock().unwrap().len(), 5);
    assert_eq!(d.engine.delete_files("demo-0", targets).await.unwrap(), 5);
    let snapshot = d.engine.snapshot();
    assert!(snapshot.calcs[0].files.is_empty());
    assert!(snapshot.calcs[0].job.is_none());
    assert!(snapshot.backups.iter().any(|b| b.reason == "before deletion"));
}

#[tokio::test(start_paused = true)]
async fn old_backup_metadata_accepts_notes_and_recovers_all_badges() {
    use tiboy_link_core::backup::Library;

    let d = desk("backup-metadata", 0, &[("GOLD", 12)]);
    let snap = until(&d.engine, "automatic backup", |s| !s.backups.is_empty()).await;
    let id = &snap.backups[0].id;
    let lib = Library::open(d.dir.join("saves")).unwrap();
    let json_path = lib.path(id, "json");
    let sav_path = lib.path(id, "sav");
    let mut raw = std::fs::read(&sav_path).unwrap();
    raw[0x23E5..=0x23E6].fill(0xff);
    let sum = raw[0x2009..=0x2B82].iter().fold(0u16, |sum, &byte| sum.wrapping_add(u16::from(byte)));
    raw[0x2D0D..=0x2D0E].copy_from_slice(&sum.to_le_bytes());
    std::fs::write(&sav_path, raw).unwrap();
    let mut metadata: serde_json::Value = serde_json::from_slice(&std::fs::read(&json_path).unwrap()).unwrap();
    metadata.as_object_mut().unwrap().remove("note");
    let trainer = metadata["trainer"].as_object_mut().unwrap();
    trainer.remove("johtoBadges");
    trainer.remove("kantoBadges");
    trainer.insert("badges".into(), 16.into());
    std::fs::write(&json_path, serde_json::to_vec(&metadata).unwrap()).unwrap();
    let old = lib.list().pop().unwrap();
    assert_eq!(old.note, None);
    let trainer = old.trainer.unwrap();
    assert_eq!((trainer.johto_badges, trainer.kanto_badges, trainer.badges), (8, 8, 16));

    d.engine.note_backup(id, Some("  Before the league  ".to_owned())).unwrap();
    let reopened = Library::open(d.dir.join("saves")).unwrap();
    assert_eq!(reopened.list()[0].note.as_deref(), Some("Before the league"));
    d.engine.note_backup(id, None).unwrap();
    assert!(reopened.list()[0].note.is_none());
    d.engine.delete_backup(id).unwrap();
    assert!(d.engine.snapshot().backups.is_empty());
    for ext in ["8xv", "sav", "json"] {
        assert!(!lib.path(id, ext).exists());
    }
}

#[tokio::test(start_paused = true)]
async fn inspect_and_compare_crystal_backups() {
    use tiboy_link_core::backup::Library;

    let d = desk("inspect-crystal", 0, &[("GOLD", 12)]);
    let snap = until(&d.engine, "automatic backup", |s| !s.backups.is_empty()).await;
    let old = &snap.backups[0].id;
    let lib = Library::open(d.dir.join("saves")).unwrap();
    let original = lib.load(old).unwrap();
    let mut raw = save::unpack(original.body().unwrap()).unwrap();
    let store = |raw: &[u8]| {
        let var = tifile::Variable::appvar("PokemSAV", &save::pack(raw).unwrap(), true).unwrap();
        lib.add(&var, "backup", None).unwrap().unwrap().0.id
    };
    let checksum = |raw: &mut [u8]| {
        let sum = raw[0x2009..=0x2B82].iter().fold(0u16, |sum, &byte| sum.wrapping_add(u16::from(byte)));
        raw[0x2D0D..=0x2D0E].copy_from_slice(&sum.to_le_bytes());
    };
    raw[0x23DC..0x23DF].copy_from_slice(&[1, 0x02, 0x03]);
    raw[0x23E5..=0x23E6].fill(0xFF);
    raw[0x2866] = 153; // Chikorita evolved to Bayleef.
    raw[0x286D] = 153;
    raw[0x286E] = 0xAD; // Berry
    raw[0x286D + 31] = 16;
    raw[0x29CF..0x29D3].copy_from_slice(&[0x91, 0x8E, 0x98, 0x50]); // ROY
    let traded = 0x286D + 48;
    raw[0x2867] = 0xFC;
    raw[traded] = 0xFC;
    raw[traded + 1] = 0xFE;
    raw[traded + 6] ^= 0xFF;
    raw[traded + 21..traded + 23].copy_from_slice(&[0x2A, 0xAA]);
    raw[0x2A27 + 19] |= 1; // Bayleef is Pokédex entry 153.
    checksum(&mut raw);
    let new = store(&raw);
    let details = d.engine.inspect_backup(&new).unwrap();
    assert_eq!(details.money, 0x010203);
    assert_eq!((details.johto_badge_mask, details.kanto_badge_mask), (255, 255));
    assert_eq!((details.party[0].nickname.as_str(), details.party[0].species_name.as_str()), ("ROY", "BAYLEEF"));
    assert_eq!(details.party[0].item_name, "BERRY");
    assert_eq!(details.party[1].species_name, "#FC");
    assert_eq!(details.party[1].item_name, "#FE");
    assert!(details.party[1].shiny);

    let diff = d.engine.diff_backups(old, &new).unwrap();
    assert_eq!(diff.caught_added, ["BAYLEEF"]);
    assert_eq!(diff.after_badges, [255, 255]);
    assert_eq!(diff.party_added[0].species_id, 0xFC);
    assert_eq!(diff.party_removed[0].species_name, "SENTRET");
    assert_eq!(diff.party_changed.len(), 1);
    assert!(diff.party_changed[0].evolution);
    assert_eq!((diff.party_changed[0].before.level, diff.party_changed[0].after.level), (8, 16));

    raw[0x2D0D] ^= 1;
    let broken = store(&raw);
    assert_eq!(d.engine.inspect_backup(&broken).unwrap_err().to_string(), "Unsupported save format");
}

#[tokio::test(start_paused = true)]
async fn settings_are_kept_and_cleaned() {
    let d = desk("settings", 0, &[("RED", 1)]);
    let previous: Settings = serde_json::from_str(r#"{"name":"PLAYER","setupSeen":true,"autoBackup":false}"#).unwrap();
    assert!(!previous.sound_chime && !previous.name_prompted && previous.recent_rooms.is_empty());
    d.engine.set_settings(Settings { auto_backup: false, ..previous.clone() }).unwrap();
    assert!(!d.engine.snapshot().settings.name_prompted, "keeping PLAYER leaves name_prompted false");
    d.engine.set_settings(Settings {
        name: "  A VERY LONG NAME ".into(), sound_chime: true, ..previous
    }).unwrap();
    let again = Engine::start(
        Source::Demo(World::new(0, &[("RED", 1)])),
        &d.dir.join("saves2"),
        &d.dir.join("data"),
    )
    .unwrap();
    let s = until(&again, "reads files", |s| s.calcs.first().is_some_and(|c| c.os.is_some())).await;
    assert_eq!((s.settings.name.as_str(), s.settings.auto_backup), ("A VERY LON", false));
    assert!(s.settings.setup_seen);
    assert!(s.settings.sound_chime);
    assert!(s.settings.name_prompted);
    assert!(s.backups.is_empty(), "automatic backup is off");
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a locally supplied English Crystal ROM in TIBOY_TEST_CRYSTAL_ROM"]
async fn crystal_setup_installs_and_resumes_on_a_simulated_calculator() {
    let rom = std::path::PathBuf::from(std::env::var_os("TIBOY_TEST_CRYSTAL_ROM").unwrap());
    let d = desk("crystal-setup", 0, &[("GOLD", 12), ("KRIS", 1)]);
    {
        let files = d.world.files(0);
        files.lock().unwrap().retain(|v| v.name == b"PokemSAV");
    }
    let s = until(&d.engine, "ready for setup", |s| {
        s.calcs.len() == 2 && s.calcs.iter().all(|c| c.device_id.is_some() && c.job.is_none())
    }).await;
    let port = &s.calcs[0].port;
    let device_id = s.calcs[0].device_id.as_deref().unwrap();
    let other_before = d.world.files(1).lock().unwrap().clone();
    let save_before = d.world.files(0).lock().unwrap()[0].clone();
    let preview = serde_json::to_value(d.engine.preview_setup(port, device_id, &rom).await.unwrap()).unwrap();
    assert!(preview["required"].as_u64().unwrap() > 1_000_000);
    assert!(preview["replace"].as_array().unwrap().is_empty());
    let fingerprint = preview["fingerprint"].as_str().unwrap();
    assert!(d.engine.install_setup(port, s.calcs[1].device_id.as_deref().unwrap(), &rom, fingerprint).await.is_err());
    assert!(d.engine.install_setup(port, device_id, &rom, "stale preview").await.is_err());
    assert_eq!(d.world.files(0).lock().unwrap().len(), 1);
    d.engine.install_setup(port, device_id, &rom, fingerprint).await.unwrap();
    let installed = d.world.files(0).lock().unwrap().clone();
    assert!(installed.contains(&save_before));
    assert_eq!(*d.world.files(1).lock().unwrap(), other_before);
    assert_eq!(d.engine.snapshot().calcs[0].bundle, Some(Bundle::Installed));

    if let Some(dir) = std::env::var_os("TIBOY_TEST_REFERENCE_APPVARS") {
        let dir = std::path::PathBuf::from(dir);
        for var in installed.iter().filter(|v| v.name.starts_with(b"PokemR")) {
            let reference = std::fs::read(dir.join(format!("{}.8xv", var.display_name()))).unwrap();
            assert_eq!(tifile::parse(&reference).unwrap()[0].data, var.data, "{}", var.display_name());
        }
    }

    d.world.files(0).lock().unwrap().retain(|v| v.name != b"PokemR05");
    let repair = serde_json::to_value(d.engine.preview_setup(port, device_id, &rom).await.unwrap()).unwrap();
    assert_eq!(repair["add"], serde_json::json!(["PokemR05"]));
    assert!(repair["replace"].as_array().unwrap().is_empty());
    d.engine.install_setup(port, device_id, &rom, repair["fingerprint"].as_str().unwrap()).await.unwrap();
    assert_eq!(d.world.files(0).lock().unwrap().len(), installed.len());
}

#[tokio::test(start_paused = true)]
async fn artifice_install_matches_detected_os_version() {
    let d = desk(
        "artifice",
        0,
        &[("GOLD", 1), ("SILVER", 2), ("KRIS", 3), ("RED", 4)],
    );
    d.world.set_os(1, "5.8.1.0012", true);
    d.world.set_os(2, "5.8.5.0014", true);
    d.world.set_os(3, "5.8.6.0000", false);

    let s = until(&d.engine, "all four calculators read", |s| {
        s.calcs.len() == 4 && s.calcs.iter().all(|c| c.device_id.is_some() && c.job.is_none())
    })
    .await;

    let id = |i: usize| s.calcs[i].device_id.as_deref().unwrap();
    let port = |i: usize| s.calcs[i].port.as_str();

    // 1) OS <= 5.4 does not need arTIfiCE.
    let p0 = serde_json::to_value(d.engine.preview_artifice(port(0), id(0)).await.unwrap()).unwrap();
    assert_eq!(p0["target"], "notNeeded");
    assert_eq!(p0["status"], "notNeeded");

    // 2) OS 5.8.1 gets arTIfiCE v2.1 (program A in Archive).
    let p1 = serde_json::to_value(d.engine.preview_artifice(port(1), id(1)).await.unwrap()).unwrap();
    assert_eq!(p1["target"], "v2_1");
    assert_eq!(p1["status"], "ready");
    assert!(d.engine.install_artifice(port(1), id(0), p1["fingerprint"].as_str().unwrap()).await.is_err());
    assert!(d.engine.install_artifice(port(1), id(1), "stale").await.is_err());
    let after1 = serde_json::to_value(
        d.engine.install_artifice(port(1), id(1), p1["fingerprint"].as_str().unwrap()).await.unwrap(),
    )
    .unwrap();
    assert_eq!(after1["status"], "alreadyInstalled");
    let v2_expected = tifile::parse(include_bytes!("../../../release/artifice/arTIfiCE_v2.1.8xp")).unwrap();
    assert!(d.world.files(1).lock().unwrap().iter().any(|v| v == &v2_expected[0]));

    // Replacing a different program named A warns and updates cleanly.
    {
        let files = d.world.files(1);
        let mut files = files.lock().unwrap();
        let a = files.iter_mut().find(|v| v.name == b"A").unwrap();
        a.data = vec![2, 0, 0x3F, 0x00];
        a.archived = false;
    }
    let replace1 = d.engine.preview_artifice(port(1), id(1)).await.unwrap();
    let replace1_json = serde_json::to_value(&replace1).unwrap();
    assert_eq!(replace1_json["status"], "ready");
    assert_eq!(replace1_json["willReplace"], serde_json::json!(["A"]));
    let repaired = d.engine
        .install_artifice(port(1), id(1), replace1_json["fingerprint"].as_str().unwrap())
        .await
        .unwrap();
    assert_eq!(serde_json::to_value(&repaired).unwrap()["status"], "alreadyInstalled");

    // 3) OS 5.8.5 requires Inequalz, then installs arTIfiCE v3 in two RAM transfers.
    let p2_missing = d.engine.preview_artifice(port(2), id(2)).await.unwrap();
    let p2_missing_json = serde_json::to_value(&p2_missing).unwrap();
    assert_eq!(p2_missing_json["target"], "v3");
    assert_eq!(p2_missing_json["status"], "missingInequalz");
    assert!(d.engine
        .install_artifice(port(2), id(2), p2_missing_json["fingerprint"].as_str().unwrap())
        .await
        .is_err());

    d.world.files(2).lock().unwrap().push(tifile::Variable {
        name: b"Inequalz".to_vec(),
        kind: tifile::TYPE_APP,
        version: 0,
        archived: true,
        data: vec![0; 16],
    });
    let p2_ready = serde_json::to_value(d.engine.preview_artifice(port(2), id(2)).await.unwrap()).unwrap();
    assert_eq!(p2_ready["status"], "ready");
    let staged = serde_json::to_value(
        d.engine.install_artifice(port(2), id(2), p2_ready["fingerprint"].as_str().unwrap()).await.unwrap(),
    )
    .unwrap();
    assert_eq!(staged["status"], "staged");
    let v3_prgm = tifile::parse(include_bytes!("../../../release/artifice/v3/arTIfiCE.8xp")).unwrap();
    assert!(d.world.files(2).lock().unwrap().iter().any(|v| v == &v3_prgm[0] && !v.archived));

    d.engine.install_artifice_trigger(port(2), id(2)).await.unwrap();
    let v3_trig = tifile::parse(include_bytes!("../../../release/artifice/v3/INEQUVAR.8xv")).unwrap();
    assert!(d.world.files(2).lock().unwrap().iter().any(|v| v == &v3_trig[0] && !v.archived));

    // After reboot, AsmHook2 appears and RAM temp files are gone.
    {
        let files = d.world.files(2);
        let mut files = files.lock().unwrap();
        files.retain(|v| v.name != b"PPPP" && v.name != b"INEQUVAR");
        files.push(tifile::Variable {
            name: b"AsmHook2".to_vec(),
            kind: tifile::TYPE_APP,
            version: 0,
            archived: true,
            data: vec![0; 16],
        });
    }
    let p2_done = serde_json::to_value(d.engine.preview_artifice(port(2), id(2)).await.unwrap()).unwrap();
    assert_eq!(p2_done["status"], "alreadyInstalled");

    // 4) Newer unsupported OS refuses incompatible jailbreaks.
    let p3 = d.engine.preview_artifice(port(3), id(3)).await.unwrap();
    let p3_json = serde_json::to_value(&p3).unwrap();
    assert_eq!(p3_json["target"], "unsupportedNewer");
    assert_eq!(p3_json["status"], "unsupported");
    assert!(d.engine
        .install_artifice(port(3), id(3), p3_json["fingerprint"].as_str().unwrap())
        .await
        .is_err());
    let _ = (ArtificeStatus::Ready, ArtificeTarget::V2_1);
}

#[tokio::test]
async fn room_commands_work_from_a_thread_without_tokio() {
    use tiboy_link_core::online::Role;

    let d = desk("room-ui-thread", 0, &[]);
    let engine = d.engine.clone();
    std::thread::spawn(move || {
        assert!(tokio::runtime::Handle::try_current().is_err());
        engine.host();
        let first = engine.snapshot().online.unwrap();
        assert_eq!(first.role, Role::Host);
        engine.leave();
        engine.host_code(&first.code).unwrap();
        assert_eq!(engine.snapshot().online.unwrap().code, first.code);
        engine.leave();
        engine.join(&first.code).unwrap();
        let joined = engine.snapshot().online.unwrap();
        assert_eq!((joined.code, joined.role), (first.code, Role::Guest));
        engine.leave();
    }).join().unwrap();
}

/// Real network: the engine's online mode from button press to swapped bytes.
#[tokio::test]
#[ignore]
async fn online_room_between_two_engines() {
    tokio::time::timeout(Duration::from_secs(45), online_room_test())
        .await.expect("online room and recent room operations completed");
}

async fn online_room_test() {
    use tiboy_link_core::online::{Phase, Role};

    let (h, g) = (desk("host", 1, &[]), desk("guest", 1, &[]));
    until(&h.engine, "calculator waits alone", |s| s.cables.len() == 1 && s.cables[0].a.alive).await;
    h.engine.host();
    let code = h.engine.snapshot().online.unwrap().code;
    assert!(g.engine.join("nope").is_err());
    g.engine.join(&code.to_lowercase()).unwrap();
    for e in [&h.engine, &g.engine] {
        let s = until(e, "bytes are swapped online", |s| {
            s.online.as_ref().is_some_and(|o| o.cable.ready() && o.cable.exchanged > 500)
        })
        .await;
        println!("{:?}", s.online);
    }
    for (desk, role) in [(&h, Role::Host), (&g, Role::Guest)] {
        let s = until(&desk.engine, "recent room recorded", |s| !s.settings.recent_rooms.is_empty()).await;
        assert_eq!((s.settings.recent_rooms[0].code.as_str(), s.settings.recent_rooms[0].role), (code.as_str(), role));
        let disk: Settings = serde_json::from_slice(&std::fs::read(desk.dir.join("data/settings.json")).unwrap()).unwrap();
        assert_eq!(disk.recent_rooms[0].code, code);
        assert!(disk.recent_rooms[0].friend.is_some());
    }
    h.engine.leave();
    until(&g.engine, "guest sees the host leave", |s| !s.online.as_ref().unwrap().cable.ready()).await;
    until(&h.engine, "calculator returns to the local cable", |s| s.cables[0].a.alive).await;
    g.engine.leave();
    h.engine.host_code(&code).unwrap();
    g.engine.join(&code).unwrap();
    until(&g.engine, "guest can rejoin the reopened code", |s| {
        s.online.as_ref().is_some_and(|o| o.code == code && o.status.phase == Phase::Connected)
    }).await;
    assert_eq!(h.engine.snapshot().settings.recent_rooms.len(), 1);
    g.engine.remove_recent_room(&code, Role::Guest).unwrap();
    assert!(g.engine.snapshot().settings.recent_rooms.is_empty());
}
