//! The whole engine against a desk full of simulated calculators.
#![cfg(feature = "sim")]

use std::path::PathBuf;
use std::time::Duration;

use tiboy_link_core::demo::World;
use tiboy_link_core::engine::{Bundle, Engine, Settings, Snapshot};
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
async fn settings_are_kept_and_cleaned() {
    let d = desk("settings", 0, &[("RED", 1)]);
    d.engine.set_settings(Settings { name: "  A VERY LONG NAME ".into(), auto_backup: false }).unwrap();
    let again = Engine::start(
        Source::Demo(World::new(0, &[("RED", 1)])),
        &d.dir.join("saves2"),
        &d.dir.join("data"),
    )
    .unwrap();
    let s = until(&again, "reads files", |s| s.calcs.first().is_some_and(|c| c.os.is_some())).await;
    assert_eq!((s.settings.name.as_str(), s.settings.auto_backup), ("A VERY LON", false));
    assert!(s.backups.is_empty(), "automatic backup is off");
}

/// Real network: the engine's online mode from button press to swapped bytes.
#[tokio::test]
#[ignore]
async fn online_room_between_two_engines() {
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
    h.engine.leave();
    until(&g.engine, "guest sees the host leave", |s| !s.online.as_ref().unwrap().cable.ready()).await;
    until(&h.engine, "calculator returns to the local cable", |s| s.cables[0].a.alive).await;
    tokio::time::sleep(Duration::from_millis(10)).await;
}
