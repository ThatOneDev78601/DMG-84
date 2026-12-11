//! The app's brain: watches USB, runs link cables and file jobs, and publishes one
//! [`Snapshot`] that the user interface draws.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, Notify};

use crate::backup::{self, is_save, Backup, Library};
use crate::cable::{Cable, CableStatus, Side};
use crate::dusb::{Dusb, Entry};
use crate::online::{self, OnlineStatus, Phase, Role, RoomCode, Session};
use crate::tifile::{self, Variable};
use crate::usb::{AnyPipe, Found, Mode, Source};
use crate::{save, Error, Result};

const SCAN_EVERY: Duration = Duration::from_millis(700);
const LOG_LINES: usize = 200;

/// The three files a calculator needs for link play, built into the app.
const BUNDLE: [(&str, &[u8]); 3] = [
    ("TIBOYLNK", include_bytes!("../../../release/TIBOYLNK.8xp")),
    ("TIBoyLnk", include_bytes!("../../../release/TIBoyLnk.8xv")),
    ("USBDRVCE", include_bytes!("../../../release/usbdrvce.8xv")),
];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub name: String,
    /// Copy saves to the library whenever a calculator is plugged in at the home screen.
    pub auto_backup: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { name: "PLAYER".into(), auto_backup: true }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileView {
    /// Position in the calculator's list, used to ask for this file again.
    pub index: usize,
    pub name: String,
    pub kind: &'static str,
    pub size: usize,
    pub archived: bool,
    pub is_save: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub label: String,
    pub done: usize,
    pub total: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Bundle {
    Missing,
    /// Some of the three files are there, or they are a different version.
    Different,
    Installed,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalcView {
    pub port: String,
    pub link_mode: bool,
    pub needs_driver: bool,
    pub model: Option<String>,
    pub os: Option<String>,
    pub free_ram: u64,
    pub free_archive: u64,
    pub bundle: Option<Bundle>,
    pub files: Vec<FileView>,
    pub job: Option<Job>,
    pub error: Option<String>,
    /// Where this calculator is plugged in: a local cable end, or the online room.
    pub plugged: Option<Plugged>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Plugged {
    Cable { cable: usize, side: Side },
    Online { side: Side },
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnlineView {
    pub role: Role,
    pub code: String,
    #[serde(flatten)]
    pub status: OnlineStatus,
    pub cable: CableStatus,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub calcs: Vec<CalcView>,
    /// Cables between calculators plugged into this computer.
    pub cables: Vec<CableStatus>,
    pub online: Option<OnlineView>,
    pub backups: Vec<Backup>,
    pub settings: Settings,
    pub log: Vec<String>,
    pub usb_error: Option<String>,
}

#[derive(Clone)]
struct Calc {
    found: Found,
    view: CalcView,
    entries: Vec<Entry>,
    /// Only one file job may talk to a calculator at a time.
    lock: Arc<tokio::sync::Mutex<()>>,
    /// Where this calculator is plugged into a cable, and that cable's number.
    slot: Option<Slot>,
}

#[derive(Clone, Copy, PartialEq)]
enum Slot {
    Local(usize, Side),
    Online,
}

struct OnlineRoom {
    session: Session,
    cable: Cable,
    my_side: Side,
}

struct State {
    calcs: BTreeMap<String, Calc>,
    cables: Vec<Cable>,
    online: Option<OnlineRoom>,
    settings: Settings,
    log: VecDeque<String>,
    usb_error: Option<String>,
    backups: Vec<Backup>,
}

struct Inner {
    source: Source,
    library: Library,
    settings_path: PathBuf,
    state: Mutex<State>,
    changed: Notify,
    trace: mpsc::UnboundedSender<String>,
}

#[derive(Clone)]
pub struct Engine(Arc<Inner>);

impl Engine {
    /// Must be called inside a Tokio runtime.
    pub fn start(source: Source, library_dir: &Path, data_dir: &Path) -> Result<Engine> {
        std::fs::create_dir_all(data_dir)?;
        let library = Library::open(library_dir)?;
        let settings_path = data_dir.join("settings.json");
        let settings = std::fs::read(&settings_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let (trace, trace_rx) = mpsc::unbounded_channel();
        tokio::spawn(write_trace(data_dir.join("link-log.txt"), trace_rx));
        let engine = Engine(Arc::new(Inner {
            source,
            state: Mutex::new(State {
                calcs: BTreeMap::new(),
                cables: vec![],
                online: None,
                settings,
                log: VecDeque::new(),
                usb_error: None,
                backups: library.list(),
            }),
            library,
            settings_path,
            changed: Notify::new(),
            trace,
        }));
        tokio::spawn(engine.clone().watch_usb());
        Ok(engine)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn edit<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let out = f(&mut self.state());
        self.0.changed.notify_waiters();
        out
    }

    fn edit_calc(&self, port: &str, f: impl FnOnce(&mut Calc)) {
        self.edit(|s| {
            if let Some(c) = s.calcs.get_mut(port) {
                f(c)
            }
        });
    }

    pub fn log(&self, text: impl Into<String>) {
        let text = text.into();
        let _ = self.0.trace.send(text.clone());
        self.edit(|s| {
            s.log.push_back(text);
            if s.log.len() > LOG_LINES {
                s.log.pop_front();
            }
        });
    }

    pub fn library_dir(&self) -> &Path {
        self.0.library.root()
    }

    pub fn backup_file(&self, id: &str) -> Result<PathBuf> {
        self.0.library.sav_file(id)
    }

    pub fn snapshot(&self) -> Snapshot {
        let s = self.state();
        Snapshot {
            calcs: s
                .calcs
                .values()
                .map(|c| {
                    let mut v = c.view.clone();
                    v.plugged = match c.slot {
                        Some(Slot::Local(cable, side)) => Some(Plugged::Cable { cable, side }),
                        Some(Slot::Online) => s.online.as_ref().map(|o| Plugged::Online { side: o.my_side }),
                        None => None,
                    };
                    v
                })
                .collect(),
            cables: s.cables.iter().map(|c| c.status.borrow().clone()).collect(),
            online: s.online.as_ref().map(|o| OnlineView {
                role: o.session.role,
                code: o.session.code.to_string(),
                status: o.session.status.borrow().clone(),
                cable: o.cable.status.borrow().clone(),
            }),
            backups: s.backups.clone(),
            settings: s.settings.clone(),
            log: s.log.iter().cloned().collect(),
            usb_error: s.usb_error.clone(),
        }
    }

    /// Wait for something to change. Link traffic counters are polled, so this also wakes
    /// up on its own a few times a second.
    pub async fn changed(&self) {
        let _ = tokio::time::timeout(Duration::from_millis(250), self.0.changed.notified()).await;
    }

    // ----- USB -------------------------------------------------------------------------

    async fn watch_usb(self) {
        loop {
            match self.0.source.scan().await {
                Ok(found) => {
                    if self.state().usb_error.is_some() {
                        self.edit(|s| s.usb_error = None);
                    }
                    self.update_calcs(found);
                    self.plug_into_cables().await;
                    self.plug_in_friend();
                }
                Err(e) => self.edit(|s| s.usb_error = Some(e.to_string())),
            }
            tokio::time::sleep(SCAN_EVERY).await;
        }
    }

    fn update_calcs(&self, found: Vec<Found>) {
        let gone: Vec<String> = {
            let s = self.state();
            let still = |c: &Calc| found.iter().any(|f| f.session == c.found.session);
            s.calcs.iter().filter(|(_, c)| !still(c)).map(|(p, _)| p.clone()).collect()
        };
        for port in gone {
            if let Some(c) = self.edit(|s| s.calcs.remove(&port)) {
                let s = self.state();
                match c.slot {
                    Some(Slot::Local(n, side)) => s.cables[n].detach(side),
                    Some(Slot::Online) => {
                        if let Some(o) = &s.online {
                            o.cable.detach(o.my_side);
                        }
                    }
                    None => {}
                }
            }
        }
        for f in found {
            if self.state().calcs.contains_key(&f.port) {
                continue;
            }
            let port = f.port.clone();
            let files = f.mode == Mode::Files && !f.needs_driver;
            self.log(match f.mode {
                Mode::Files => "Calculator plugged in (home screen)",
                Mode::Link => "Calculator plugged in (Link Cable on)",
            });
            let calc = Calc {
                view: CalcView {
                    port: port.clone(),
                    link_mode: f.mode == Mode::Link,
                    needs_driver: f.needs_driver,
                    model: None,
                    os: None,
                    free_ram: 0,
                    free_archive: 0,
                    bundle: None,
                    files: vec![],
                    job: None,
                    error: None,
                    plugged: None,
                },
                found: f,
                entries: vec![],
                lock: Default::default(),
                slot: None,
            };
            self.edit(|s| s.calcs.insert(port.clone(), calc));
            if files {
                let me = self.clone();
                tokio::spawn(async move {
                    let backup = me.state().settings.auto_backup;
                    if backup {
                        let _ = me.backup(&port).await;
                    } else {
                        let _ = me.refresh(&port).await;
                    }
                });
            }
        }
    }

    // ----- Link cables -----------------------------------------------------------------

    /// Give every waiting calculator a free cable end: the online room first, then pairs.
    async fn plug_into_cables(&self) {
        let waiting: Vec<Found> = {
            let s = self.state();
            let free = |c: &&Calc| c.slot.is_none() && c.found.mode == Mode::Link && !c.found.needs_driver;
            s.calcs.values().filter(free).map(|c| c.found.clone()).collect()
        };
        for found in waiting {
            let (slot, side) = self.edit(|s| {
                let online_taken = s.calcs.values().any(|c| c.slot == Some(Slot::Online));
                if let (Some(o), false) = (&s.online, online_taken) {
                    return (Slot::Online, o.my_side);
                }
                let taken = |n, side| {
                    s.calcs.values().any(|c| c.slot == Some(Slot::Local(n, side)))
                };
                let ends = (0..).flat_map(|n| Side::BOTH.map(|side| (n, side)));
                let (n, side) = ends.into_iter().find(|&(n, side)| !taken(n, side)).unwrap();
                while s.cables.len() <= n {
                    s.cables.push(Cable::new(Some(self.0.trace.clone())));
                }
                (Slot::Local(n, side), side)
            });
            let opened = self.0.source.open_link(&found, side).await;
            self.edit(|s| {
                let State { calcs, cables, online, .. } = s;
                let Some(c) = calcs.get_mut(&found.port) else { return };
                match opened {
                    Ok(port) => {
                        // The room may have been left while the calculator was opening.
                        let cable = match (slot, online) {
                            (Slot::Local(n, _), _) => &cables[n],
                            (Slot::Online, Some(o)) => &o.cable,
                            (Slot::Online, None) => return,
                        };
                        cable.attach(side, port);
                        c.slot = Some(slot);
                        c.view.error = None;
                    }
                    Err(e) => c.view.error = Some(e.to_string()),
                }
            });
        }
        self.release_dropped();
    }

    /// A calculator whose cable end closed by itself (USB glitch) gets plugged back in.
    fn release_dropped(&self) {
        let mut s = self.state();
        let State { calcs, cables, online, .. } = &mut *s;
        for c in calcs.values_mut() {
            let status = match c.slot {
                Some(Slot::Local(n, side)) => cables[n].status.borrow().end(side).clone(),
                Some(Slot::Online) => match online {
                    Some(o) => o.cable.status.borrow().end(o.my_side).clone(),
                    None => continue,
                },
                None => continue,
            };
            // `last_close` is only set after an attached end has closed.
            if !status.attached && status.last_close.is_some() {
                c.slot = None;
            }
        }
    }

    /// Connect the internet side whenever the friend's computer (re)joins.
    fn plug_in_friend(&self) {
        let mut s = self.state();
        if let Some(o) = &mut s.online {
            while let Ok(port) = o.session.ports.try_recv() {
                o.cable.attach(o.my_side.other(), port);
            }
        }
    }

    pub fn host(&self) {
        self.open_room(Role::Host, RoomCode::random());
    }

    pub fn join(&self, code: &str) -> Result<()> {
        self.open_room(Role::Guest, RoomCode::parse(code)?);
        Ok(())
    }

    fn open_room(&self, role: Role, code: RoomCode) {
        self.leave();
        self.log(match role {
            Role::Host => "Opened an online room",
            Role::Guest => "Joining an online room",
        });
        self.edit(|s| {
            let session = online::start(role, code, s.settings.name.clone());
            let cable = Cable::new(Some(self.0.trace.clone()));
            let my_side = if role == Role::Host { Side::A } else { Side::B };
            s.online = Some(OnlineRoom { session, cable, my_side });
            // Calculators that are alone on a local cable move over to the room. The next
            // USB scan plugs them in with the right side of the handshake.
            let pairs: Vec<bool> = s.cables.iter().map(|c| c.status.borrow().ready()).collect();
            for c in s.calcs.values_mut() {
                if let Some(Slot::Local(n, side)) = c.slot {
                    if !pairs[n] {
                        s.cables[n].detach(side);
                        c.slot = None;
                    }
                }
            }
        });
    }

    pub fn leave(&self) {
        let was_open = self.edit(|s| {
            for c in s.calcs.values_mut() {
                if c.slot == Some(Slot::Online) {
                    c.slot = None;
                }
            }
            s.online.take().is_some()
        });
        if was_open {
            self.log("Left the online room");
        }
    }

    // ----- Files and saves --------------------------------------------------------------

    /// Run one file job on a calculator, showing progress and reporting errors on its card.
    async fn job<T>(
        &self,
        port: &str,
        label: &str,
        work: impl AsyncFnOnce(&mut Dusb<AnyPipe>, &Reporter) -> Result<T>,
    ) -> Result<T> {
        let (found, lock) = {
            let s = self.state();
            let c = s
                .calcs
                .get(port)
                .ok_or_else(|| Error::Usb("that calculator is not plugged in any more".into()))?;
            if c.found.mode != Mode::Files {
                return Err(Error::Usb(
                    "this calculator is in Link Cable mode. Quit TI-Boy to the home screen first".into(),
                ));
            }
            (c.found.clone(), c.lock.clone())
        };
        let _turn = lock.lock().await;
        let reporter = Reporter { engine: self.clone(), port: port.to_string() };
        reporter.label(label);
        let result = async {
            let mut dusb = Dusb::open(self.0.source.open_files(&found).await?).await?;
            work(&mut dusb, &reporter).await
        }
        .await;
        self.edit_calc(port, |c| {
            c.view.job = None;
            c.view.error = result.as_ref().err().map(|e| e.to_string());
        });
        if let Err(e) = &result {
            self.log(format!("{label} failed: {e}"));
        }
        result
    }

    /// Re-read the calculator's details and file list.
    async fn read_details(&self, port: &str, dusb: &mut Dusb<AnyPipe>) -> Result<Vec<Entry>> {
        let info = dusb.info().await?;
        let entries = dusb.list().await?;
        let files = entries.iter().enumerate().map(|(index, e)| FileView {
            index,
            name: e.display_name(),
            kind: tifile::type_label(e.kind),
            size: e.size,
            archived: e.archived,
            is_save: is_save(e),
        });
        let files: Vec<_> = files.collect();
        self.edit_calc(port, |c| {
            c.view.model =
                Some(if info.python { "TI-84 Plus CE Python" } else { "TI-84 Plus CE" }.into());
            c.view.os = Some(info.os);
            c.view.free_ram = info.free_ram;
            c.view.free_archive = info.free_archive;
            c.view.bundle = Some(bundle_state(&entries));
            c.view.files = files;
            c.entries = entries.clone();
        });
        Ok(entries)
    }

    pub async fn refresh(&self, port: &str) -> Result<()> {
        self.job(port, "Reading calculator", async |dusb, _| {
            self.read_details(port, dusb).await.map(|_| ())
        })
        .await
    }

    /// Copy every TI-Boy save on the calculator into the library. Returns how many are new.
    pub async fn backup(&self, port: &str) -> Result<usize> {
        self.job(port, "Reading calculator", async |dusb, report| {
            let entries = self.read_details(port, dusb).await?;
            let mut new = 0;
            for entry in entries.iter().filter(|e| is_save(e)) {
                report.label(&format!("Backing up {}", entry.display_name()));
                let var = backup::read_save(dusb, entry, &mut report.progress()).await?;
                let (b, is_new) = self.0.library.add(&var, "backup")?;
                new += usize::from(is_new);
                let who = b.trainer.map(|t| format!(" ({})", t.name)).unwrap_or_default();
                self.log(match is_new {
                    true => format!("Backed up {}{who}", b.save_name),
                    false => format!("{}{who} has not changed since the last backup", b.save_name),
                });
            }
            self.reload_backups();
            Ok(new)
        })
        .await
    }

    fn reload_backups(&self) {
        let list = self.0.library.list();
        self.edit(|s| s.backups = list);
    }

    pub async fn restore(&self, port: &str, backup_id: &str) -> Result<()> {
        let var = self.0.library.load(backup_id)?;
        self.write_save(port, var, "Restoring").await
    }

    /// Put an emulator `.sav` file on the calculator as the save called `target`.
    pub async fn import_sav(&self, port: &str, file: &Path, target: &str) -> Result<()> {
        let sav = std::fs::read(file)?;
        let current = self
            .job(port, "Reading save", async |dusb, report| {
                let entries = dusb.list().await?;
                let entry = entries
                    .iter()
                    .find(|e| is_save(e) && e.display_name() == target)
                    .ok_or_else(|| Error::Save(format!("{target} is not on this calculator")))?;
                backup::read_save(dusb, entry, &mut report.progress()).await
            })
            .await?;
        let fitted = save::fit_import(&sav, Some(&save::unpack(current.body()?)?))?;
        let mut var = Variable::appvar(target, &save::pack(&fitted)?, true)?;
        var.version = current.version;
        self.write_save(port, var, "Importing").await
    }

    async fn write_save(&self, port: &str, var: Variable, verb: &str) -> Result<()> {
        let name = var.display_name();
        self.job(port, &format!("{verb} {name}"), async |dusb, report| {
            backup::restore(dusb, &self.0.library, &var, &mut report.progress()).await?;
            self.reload_backups();
            self.read_details(port, dusb).await?;
            self.log(format!("{name} is on the calculator and was read back to check it"));
            Ok(())
        })
        .await
    }

    /// Write a backup somewhere else, as `.sav` or `.8xv` depending on the extension.
    pub fn export(&self, backup_id: &str, to: &Path) -> Result<()> {
        if to.extension().is_some_and(|e| e.eq_ignore_ascii_case("8xv")) {
            let var = self.0.library.load(backup_id)?;
            return Ok(std::fs::write(to, tifile::write(&var, "TI-Boy Link")?)?);
        }
        self.0.library.export_sav(backup_id, to)
    }

    pub async fn send_files(&self, port: &str, paths: &[PathBuf]) -> Result<usize> {
        let mut vars = Vec::new();
        for path in paths {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let parsed = tifile::parse(&std::fs::read(path)?)
                .map_err(|e| Error::File(format!("{name}: {e}")))?;
            vars.extend(parsed);
        }
        self.send(port, vars).await
    }

    /// Put TIBOYLNK, its emulator and the USB library on the calculator.
    pub async fn install(&self, port: &str) -> Result<usize> {
        let mut vars = Vec::new();
        for (_, raw) in BUNDLE {
            vars.extend(tifile::parse(raw)?);
        }
        // Everything must live in Archive, as the project's guide says.
        vars.iter_mut().for_each(|v| v.archived = true);
        self.send(port, vars).await
    }

    async fn send(&self, port: &str, vars: Vec<Variable>) -> Result<usize> {
        self.job(port, "Sending", async |dusb, report| {
            let entries = self.read_details(port, dusb).await?;
            let overwritten: Vec<&Entry> = entries
                .iter()
                .filter(|e| is_save(e) && vars.iter().any(|v| v.name == e.name && v.kind == e.kind))
                .collect();
            // Sending a save file replaces someone's game, so keep the old one.
            for e in overwritten {
                let old = backup::read_save(dusb, e, &mut |_, _| {}).await?;
                self.0.library.add(&old, "before restore")?;
                self.reload_backups();
            }
            for (i, v) in vars.iter().enumerate() {
                report.label(&format!("Sending {} ({}/{})", v.display_name(), i + 1, vars.len()));
                dusb.store(v, v.archived, &mut report.progress()).await?;
                self.log(format!("Sent {}", v.display_name()));
            }
            self.read_details(port, dusb).await?;
            Ok(vars.len())
        })
        .await
    }

    /// Copy one file from the calculator to the computer.
    pub async fn receive(&self, port: &str, index: usize, to: &Path) -> Result<()> {
        let entry = {
            let s = self.state();
            s.calcs.get(port).and_then(|c| c.entries.get(index)).cloned()
        }
        .ok_or_else(|| Error::File("that file is not on the calculator any more".into()))?;
        self.job(port, &format!("Receiving {}", entry.display_name()), async |dusb, report| {
            let var = dusb.fetch(&entry, &mut report.progress()).await?;
            std::fs::write(to, tifile::write(&var, "TI-Boy Link")?)?;
            self.log(format!("Received {}", entry.display_name()));
            Ok(())
        })
        .await
    }

    pub fn set_settings(&self, mut settings: Settings) -> Result<()> {
        settings.name = settings.name.trim().chars().take(10).collect();
        if settings.name.is_empty() {
            settings.name = Settings::default().name;
        }
        let json = serde_json::to_vec_pretty(&settings).map_err(std::io::Error::other)?;
        std::fs::write(&self.0.settings_path, json)?;
        self.edit(|s| s.settings = settings);
        Ok(())
    }

    /// Is a game or file transfer running that closing the app would cut off?
    pub fn busy(&self) -> bool {
        let s = self.state();
        s.calcs.values().any(|c| c.view.job.is_some())
            || s.cables.iter().any(|c| c.status.borrow().ready())
            || s.online.as_ref().is_some_and(|o| {
                o.session.status.borrow().phase == Phase::Connected && o.cable.status.borrow().ready()
            })
    }
}

fn bundle_state(entries: &[Entry]) -> Bundle {
    let mut present = 0;
    let mut same = 0;
    for (name, raw) in BUNDLE {
        let Ok(vars) = tifile::parse(raw) else { continue };
        if let Some(e) = entries.iter().find(|e| e.display_name() == name) {
            present += 1;
            same += usize::from(e.size == vars[0].data.len());
        }
    }
    match (present, same) {
        (_, 3) => Bundle::Installed,
        (0, _) => Bundle::Missing,
        _ => Bundle::Different,
    }
}

struct Reporter {
    engine: Engine,
    port: String,
}

impl Reporter {
    fn label(&self, label: &str) {
        self.engine.edit_calc(&self.port, |c| {
            c.view.job = Some(Job { label: label.into(), done: 0, total: 0 });
        });
    }

    fn progress(&self) -> impl FnMut(usize, usize) + Send + '_ {
        move |done, total| {
            self.engine.edit_calc(&self.port, |c| {
                if let Some(j) = &mut c.view.job {
                    (j.done, j.total) = (done, total);
                }
            });
        }
    }
}

/// Keep the latest session's frames on disk for debugging, like the old relay's printout.
async fn write_trace(path: PathBuf, mut lines: mpsc::UnboundedReceiver<String>) {
    use tokio::io::AsyncWriteExt;
    const MAX_BYTES: usize = 8 << 20;
    let Ok(file) = tokio::fs::File::create(&path).await else { return };
    let mut out = tokio::io::BufWriter::new(file);
    let mut written = 0;
    while let Some(line) = lines.recv().await {
        if written < MAX_BYTES {
            written += line.len() + 1;
            let _ = out.write_all(format!("{line}\n").as_bytes()).await;
        }
        if lines.is_empty() {
            let _ = out.flush().await;
        }
    }
}

