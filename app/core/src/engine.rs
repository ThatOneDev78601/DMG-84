//! The app's brain: watches USB, runs link cables and file jobs, and publishes one
//! [`Snapshot`] that the user interface draws.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, Notify};

use crate::backup::{self, is_save, Backup, BackupCalculator, Library};
use crate::cable::{Cable, CableStatus, Side};
use crate::dusb::{Dusb, Entry};
use crate::online::{self, LobbyKind, OnlineStatus, Phase, Role, RoomCode, Session};
use crate::tifile::{self, Variable};
use crate::update::{self, UpdateStatus, UpdateView};
use crate::usb::{AnyPipe, Found, Mode, Source};
use crate::{save, Error, Result};

mod setup;
mod builds;
pub use builds::{BuildOptions, BuildSummary, SwitchPreview};
pub use setup::{ArtificePlan, ArtificeStatus, ArtificeTarget, SetupPlan};

const SCAN_EVERY: Duration = Duration::from_millis(700);
const LOG_LINES: usize = 200;
const RECENT_ROOM_LIMIT: usize = 5;

/// The three files a calculator needs for link play, built into the app.
const BUNDLE: [(&str, &[u8]); 3] = [
    ("TIBOYLNK", include_bytes!("../../../release/TIBOYLNK.8xp")),
    ("TIBoyLnk", include_bytes!("../../../release/TIBoyLnk.8xv")),
    ("USBDRVCE", include_bytes!("../../../release/usbdrvce.8xv")),
];

const ARTIFICE_V2_1: &[u8] = include_bytes!("../../../release/artifice/arTIfiCE_v2.1.8xp");
const ARTIFICE_V3_PRGM: &[u8] = include_bytes!("../../../release/artifice/v3/arTIfiCE.8xp");
const ARTIFICE_V3_TRIGGER: &[u8] = include_bytes!("../../../release/artifice/v3/INEQUVAR.8xv");

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub name: String,
    pub setup_seen: bool,
    /// Copy saves to the library whenever a calculator is plugged in at the home screen.
    pub auto_backup: bool,
    #[serde(default)]
    pub recent_rooms: Vec<RecentRoom>,
    #[serde(default)]
    pub sound_chime: bool,
    #[serde(default)]
    pub name_prompted: bool,
    #[serde(default)]
    pub skipped_update: Option<String>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            name: "PLAYER".into(), auto_backup: true, setup_seen: false,
            recent_rooms: vec![], sound_chime: false, name_prompted: false,
            skipped_update: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentRoom {
    pub code: String,
    pub role: Role,
    pub friend: Option<String>,
    pub last_used: u64,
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
    pub build_eligible: bool,
    pub delete_key: Option<String>,
}

fn delete_key(session: &str, entry: &Entry) -> String {
    format!("{session}:{:02x}:{:02x?}", entry.kind, entry.name)
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub label: String,
    pub done: usize,
    pub total: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct BackupSummary {
    pub created: usize,
    pub blank: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Bundle {
    Missing,
    /// Some of the three files are there, or they are a different version.
    Different,
    Installed,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveSave {
    pub save_name: String,
    pub sha256: String,
    pub size: usize,
    pub blank: bool,
    pub trainer: Option<save::Trainer>,
    pub rtc: Option<save::RtcInfo>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalcView {
    pub port: String,
    pub device_id: Option<String>,
    pub link_mode: bool,
    pub needs_driver: bool,
    pub model: Option<String>,
    pub os: Option<String>,
    pub free_ram: Option<u64>,
    pub free_archive: Option<u64>,
    pub bundle: Option<Bundle>,
    pub files: Vec<FileView>,
    pub active_saves: Vec<ActiveSave>,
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
    pub update: UpdateView,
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
    update: UpdateView,
}

struct Inner {
    source: Source,
    runtime: tokio::runtime::Handle,
    library: Library,
    settings_path: PathBuf,
    state: Mutex<State>,
    changed: Notify,
    trace: mpsc::UnboundedSender<String>,
    update_lock: tokio::sync::Mutex<()>,
}

#[derive(Clone)]
pub struct Engine(Arc<Inner>);

impl Engine {
    /// Must be called inside a Tokio runtime.
    pub fn start(source: Source, library_dir: &Path, data_dir: &Path) -> Result<Engine> {
        std::fs::create_dir_all(data_dir)?;
        let library = Library::open(library_dir)?;
        let settings_path = data_dir.join("settings.json");
        let mut settings: Settings = std::fs::read(&settings_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        settings.recent_rooms.truncate(RECENT_ROOM_LIMIT);
        let (trace, trace_rx) = mpsc::unbounded_channel();
        tokio::spawn(write_trace(data_dir.join("link-log.txt"), trace_rx));
        let engine = Engine(Arc::new(Inner {
            source,
            runtime: tokio::runtime::Handle::current(),
            state: Mutex::new(State {
                calcs: BTreeMap::new(),
                cables: vec![],
                online: None,
                settings,
                log: VecDeque::new(),
                usb_error: None,
                backups: library.list(),
                update: UpdateView::default(),
            }),
            library,
            settings_path,
            changed: Notify::new(),
            trace,
            update_lock: tokio::sync::Mutex::new(()),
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
            update: s.update.clone(),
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
            if let Some(c) = self.state().calcs.get_mut(&f.port) {
                // Retry with the latest USB path even if Windows reused the address.
                c.view.needs_driver = f.needs_driver;
                c.found = f;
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
                    device_id: None,
                    link_mode: f.mode == Mode::Link,
                    needs_driver: f.needs_driver,
                    model: None,
                    os: None,
                    free_ram: None,
                    free_archive: None,
                    bundle: None,
                    files: vec![],
                    active_saves: vec![],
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

    pub fn host_code(&self, code: &str) -> Result<()> {
        self.open_room(Role::Host, RoomCode::parse(code)?);
        Ok(())
    }

    pub fn join(&self, code: &str) -> Result<()> {
        self.open_room(Role::Guest, RoomCode::parse(code)?);
        Ok(())
    }

    fn open_room(&self, role: Role, code: RoomCode) {
        // Desktop commands can run on the UI thread, outside Tokio.
        let _runtime = self.0.runtime.enter();
        self.leave();
        self.log(match role {
            Role::Host => "Opened an online room",
            Role::Guest => "Joining an online room",
        });
        let code_text = code.to_string();
        let mut status = self.edit(|s| {
            let session = online::start(role, code, s.settings.name.clone());
            let status = session.status.clone();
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
            status
        });
        let engine = self.clone();
        tokio::spawn(async move {
            let mut recorded = 0;
            loop {
                let (connected, id, friend) = {
                    let current = status.borrow_and_update();
                    (current.phase == Phase::Connected, current.connection_id, current.friend.clone())
                };
                if connected && id != recorded {
                    recorded = id;
                    let result = engine.edit(|s| {
                        if !s.online.as_ref().is_some_and(|room| room.session.status.same_channel(&status)) {
                            return Ok(());
                        }
                        let mut settings = s.settings.clone();
                        settings.recent_rooms.retain(|r| r.code != code_text || r.role != role);
                        settings.recent_rooms.insert(0, RecentRoom {
                            code: code_text.clone(), role, friend,
                            last_used: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
                        });
                        settings.recent_rooms.truncate(RECENT_ROOM_LIMIT);
                        engine.persist_settings(s, settings)
                    });
                    if result.is_err() {
                        engine.log("Could not save the recent room");
                    }
                }
                if status.changed().await.is_err() {
                    break;
                }
            }
        });
    }

    pub fn remove_recent_room(&self, code: &str, role: Role) -> Result<()> {
        let code = RoomCode::parse(code)?.to_string();
        self.edit(|s| {
            let mut settings = s.settings.clone();
            settings.recent_rooms.retain(|r| r.code != code || r.role != role);
            self.persist_settings(s, settings)
        })
    }

    pub fn send_online_message(&self, kind: LobbyKind, text: &str) -> Result<()> {
        self.state().online.as_ref()
            .ok_or_else(|| Error::Online("Join a room to send a message.".into()))?
            .session.send_message(kind, text)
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
        let free_ram = read_free_ram(dusb, info.free_ram).await;
        self.apply_details(port, &info, free_ram, &entries);
        Ok(entries)
    }

    fn apply_details(&self, port: &str, info: &crate::dusb::Info, free_ram: Option<u64>, entries: &[Entry]) {
        self.edit_calc(port, |c| {
            c.view.device_id = info.device_id.clone();
            c.view.model =
                Some(if info.python { "TI-84 Plus CE Python" } else { "TI-84 Plus CE" }.into());
            c.view.os = Some(info.os.clone());
            c.view.free_ram = free_ram;
            c.view.free_archive = info.free_archive;
            c.view.bundle = Some(bundle_state(entries));
            c.view.files = entries.iter().enumerate().map(|(index, e)| FileView {
                index,
                name: e.display_name(),
                kind: tifile::type_label(e.kind),
                size: e.size,
                archived: e.archived,
                is_save: is_save(e),
                build_eligible: builds::eligible(e),
                delete_key: (!e.name.is_empty()).then(|| delete_key(&c.found.session, e)),
            }).collect();
            c.view.active_saves.retain(|s| entries.iter().any(|e| is_save(e) && e.display_name() == s.save_name));
            c.entries = entries.to_vec();
        });
    }

    fn set_active_saves(&self, port: &str, active: Vec<ActiveSave>) {
        self.edit_calc(port, |c| c.view.active_saves = active);
    }

    fn upsert_active_save(&self, port: &str, var: &Variable) {
        let Some(active) = summarize_active_save(var) else { return };
        self.edit_calc(port, |c| {
            if let Some(slot) = c.view.active_saves.iter_mut().find(|s| s.save_name == active.save_name) {
                *slot = active;
            } else {
                c.view.active_saves.push(active);
            }
        });
    }

    fn backup_calculator(&self, port: &str) -> Option<BackupCalculator> {
        let state = self.state();
        let view = &state.calcs.get(port)?.view;
        Some(BackupCalculator { id: view.device_id.clone()?, model: view.model.clone()? })
    }

    pub async fn refresh(&self, port: &str) -> Result<()> {
        self.job(port, "Reading calculator", async |dusb, report| {
            let entries = self.read_details(port, dusb).await?;
            let known: Vec<String> = {
                let s = self.state();
                s.calcs.get(port).map(|c| c.view.active_saves.iter().map(|a| a.save_name.clone()).collect()).unwrap_or_default()
            };
            for entry in entries.iter().filter(|e| is_save(e) && !known.contains(&e.display_name())) {
                if let Ok(var) = backup::read_save(dusb, entry, &mut report.progress()).await {
                    self.upsert_active_save(port, &var);
                }
            }
            Ok(())
        })
        .await
    }

    /// Copy initialized TI-Boy saves into the library.
    pub async fn backup(&self, port: &str) -> Result<BackupSummary> {
        self.job(port, "Reading calculator", async |dusb, report| {
            let entries = self.read_details(port, dusb).await?;
            let calculator = self.backup_calculator(port);
            let mut summary = BackupSummary::default();
            let mut active = Vec::new();
            for entry in entries.iter().filter(|e| is_save(e)) {
                report.label(&format!("Backing up {}", entry.display_name()));
                let var = backup::read_save(dusb, entry, &mut report.progress()).await?;
                if let Some(item) = summarize_active_save(&var) {
                    active.push(item);
                }
                let Some((b, is_new)) = self.0.library.add(&var, "backup", calculator.as_ref())? else {
                    summary.blank += 1;
                    self.log(format!("Skipped blank save {}", entry.display_name()));
                    continue;
                };
                summary.created += usize::from(is_new);
                let who = b.trainer.map(|t| format!(" ({})", t.name)).unwrap_or_default();
                self.log(match is_new {
                    true => format!("Backed up {}{who}", b.save_name),
                    false => format!("{}{who} has not changed since the last backup", b.save_name),
                });
            }
            self.set_active_saves(port, active);
            self.reload_backups();
            Ok(summary)
        })
        .await
    }

    fn reload_backups(&self) {
        let list = self.0.library.list();
        self.edit(|s| s.backups = list);
    }

    pub fn note_backup(&self, id: &str, note: Option<String>) -> Result<()> {
        self.0.library.set_note(id, note)?;
        self.reload_backups();
        Ok(())
    }

    pub fn delete_backup(&self, id: &str) -> Result<()> {
        let result = self.0.library.delete(id);
        self.reload_backups();
        result
    }

    pub fn inspect_backup(&self, id: &str) -> Result<save::CrystalDetails> {
        let var = self.0.library.load(id)?;
        inspect_save_var(&var)
    }

    pub async fn inspect_active_save(&self, port: &str, save_name: &str) -> Result<save::CrystalDetails> {
        let var = self.job(port, &format!("Reading {save_name}"), async |dusb, report| {
            let entries = dusb.list().await?;
            let entry = entries.iter().find(|e| is_save(e) && e.display_name() == save_name)
                .ok_or_else(|| Error::Save(format!("{save_name} is not on this calculator")))?;
            let var = backup::read_save(dusb, entry, &mut report.progress()).await?;
            self.upsert_active_save(port, &var);
            Ok(var)
        }).await?;
        inspect_save_var(&var)
    }

    pub fn diff_backups(&self, a_id: &str, b_id: &str) -> Result<save::CrystalDiff> {
        let before = self.inspect_backup(a_id)?;
        let after = self.inspect_backup(b_id)?;
        Ok(save::CrystalDiff::between(&before, &after))
    }

    pub async fn restore(&self, port: &str, backup_id: &str) -> Result<()> {
        self.restore_with(port, backup_id, false, None).await
    }

    pub async fn restore_with(
        &self,
        port: &str,
        backup_id: &str,
        sync_clock: bool,
        tz_offset_secs: Option<i32>,
    ) -> Result<()> {
        let mut var = self.0.library.load(backup_id)?;
        if sync_clock {
            let mut raw = save::unpack(var.body()?)?;
            if self.maybe_sync_clock(&mut raw, true, tz_offset_secs)? {
                let mut updated = Variable::appvar(&var.display_name(), &save::pack(&raw)?, true)?;
                updated.version = var.version;
                var = updated;
            }
        }
        self.write_save(port, var, "Restoring").await
    }

    /// Put an emulator `.sav` file on the calculator as the save called `target`.
    pub async fn import_sav(&self, port: &str, file: &Path, target: &str) -> Result<()> {
        self.import_sav_with(port, file, target, false, None).await
    }

    pub async fn import_sav_with(
        &self,
        port: &str,
        file: &Path,
        target: &str,
        sync_clock: bool,
        tz_offset_secs: Option<i32>,
    ) -> Result<()> {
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
        let mut fitted = save::fit_import(&sav, Some(&save::unpack(current.body()?)?))?;
        self.maybe_sync_clock(&mut fitted, sync_clock, tz_offset_secs)?;
        let mut var = Variable::appvar(target, &save::pack(&fitted)?, true)?;
        var.version = current.version;
        self.write_save_with_record(port, var, "Importing", Some("imported")).await
    }

    fn maybe_sync_clock(
        &self,
        raw: &mut [u8],
        sync_clock: bool,
        tz_offset_secs: Option<i32>,
    ) -> Result<bool> {
        if !sync_clock {
            return Ok(false);
        }
        if !save::has_rtc_footer(raw) {
            self.log("Skipped clock sync because this save has no 48-byte MBC3 clock footer");
            return Ok(false);
        }
        let unix_secs = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO).as_secs();
        save::rtc_patch(raw, unix_secs, tz_offset_secs.unwrap_or(0))?;
        Ok(true)
    }

    async fn write_save(&self, port: &str, var: Variable, verb: &str) -> Result<()> {
        self.write_save_with_record(port, var, verb, None).await
    }

    async fn write_save_with_record(
        &self,
        port: &str,
        var: Variable,
        verb: &str,
        record_reason: Option<&str>,
    ) -> Result<()> {
        let name = var.display_name();
        self.job(port, &format!("{verb} {name}"), async |dusb, report| {
            let calculator = self.backup_calculator(port);
            backup::restore(dusb, &self.0.library, &var, calculator.as_ref(), &mut report.progress()).await?;
            if let Some(reason) = record_reason {
                let _ = self.0.library.add(&var, reason, calculator.as_ref())?;
            }
            self.upsert_active_save(port, &var);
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
            return Ok(std::fs::write(to, tifile::write(&var, "DMG-84")?)?);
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
            let calculator = self.backup_calculator(port);
            let overwritten: Vec<&Entry> = entries
                .iter()
                .filter(|e| is_save(e) && vars.iter().any(|v| v.name == e.name && v.kind == e.kind))
                .collect();
            // Sending a save file replaces someone's game, so keep the old one.
            for e in overwritten {
                let old = backup::read_save(dusb, e, &mut |_, _| {}).await?;
                self.0.library.add(&old, "before restore", calculator.as_ref())?;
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
            std::fs::write(to, tifile::write(&var, "DMG-84")?)?;
            self.log(format!("Received {}", entry.display_name()));
            Ok(())
        })
        .await
    }

    pub async fn delete_file(&self, port: &str, index: usize, key: &str) -> Result<()> {
        self.delete_files(port, vec![(index, key.to_owned())]).await.map(|_| ())
    }

    pub async fn receive_files(
        &self, port: &str, mut targets: Vec<(usize, Option<String>)>, dir: &Path,
    ) -> Result<usize> {
        if !dir.is_dir() {
            return Err(Error::File("choose an existing download folder".into()));
        }
        targets.sort_unstable();
        targets.dedup();
        let (session, entries) = {
            let s = self.state();
            let c = s.calcs.get(port).ok_or_else(files_changed)?;
            let entries = targets.iter().map(|(i, key)| {
                c.entries.get(*i)
                    .filter(|e| key.as_ref().is_none_or(|key| delete_key(&c.found.session, e) == *key))
                    .cloned().ok_or_else(files_changed)
            }).collect::<Result<Vec<_>>>()?;
            (c.found.session.clone(), entries)
        };
        let total = entries.len();
        if total == 0 {
            return Ok(0);
        }
        self.job(port, "Downloading selected files", async |dusb, report| {
            self.check_file_selection(port, &session, &entries, dusb).await?;
            let transfer = async {
                report.progress()(0, total);
                for (i, entry) in entries.iter().enumerate() {
                    let var = dusb.fetch(entry, &mut |_, _| {}).await?;
                    write_download(dir, &var)?;
                    report.progress()(i + 1, total);
                    self.log(format!("Received {}", entry.display_name()));
                }
                Ok::<(), Error>(())
            }.await;
            let refresh = self.read_details(port, dusb).await;
            transfer?;
            refresh?;
            Ok(total)
        }).await
    }

    pub async fn delete_files(&self, port: &str, mut targets: Vec<(usize, String)>) -> Result<usize> {
        targets.sort_unstable();
        targets.dedup();
        let (session, entries) = {
            let s = self.state();
            let c = s.calcs.get(port).ok_or_else(files_changed)?;
            let entries = targets.iter().map(|(index, key)| {
                c.entries.get(*index)
                    .filter(|e| !e.name.is_empty() && delete_key(&c.found.session, e) == *key)
                    .cloned().ok_or_else(files_changed)
            }).collect::<Result<Vec<_>>>()?;
            (c.found.session.clone(), entries)
        };
        let total = entries.len();
        if total == 0 {
            return Ok(0);
        }
        self.job(port, "Deleting selected files", async |dusb, report| {
            self.check_file_selection(port, &session, &entries, dusb).await?;
            let calculator = self.backup_calculator(port);
            for entry in entries.iter().filter(|entry| is_save(entry)) {
                report.label(&format!("Backing up {} before deletion", entry.display_name()));
                let var = backup::read_save(dusb, entry, &mut report.progress()).await?;
                self.0.library.add(&var, "before deletion", calculator.as_ref())?;
                self.reload_backups();
            }
            report.label("Deleting selected files");
            report.progress()(0, total);
            let deletion = async {
                for (i, entry) in entries.iter().enumerate() {
                    dusb.delete(entry).await?;
                    report.progress()(i + 1, total);
                }
                Ok::<(), Error>(())
            }.await;
            let remaining = self.read_details(port, dusb).await;
            deletion?;
            let remaining = remaining?;
            for entry in &entries {
                if remaining.iter().any(|e| e.name == entry.name && e.kind == entry.kind) {
                    return Err(Error::File("the calculator still lists a selected file after deletion".into()));
                }
                self.log(format!("Deleted {} from the calculator", entry.display_name()));
            }
            Ok(total)
        }).await
    }

    async fn check_file_selection(
        &self, port: &str, session: &str, entries: &[Entry], dusb: &mut Dusb<AnyPipe>,
    ) -> Result<()> {
        let same_session = self.state().calcs.get(port).is_some_and(|c| c.found.session == session);
        if !same_session {
            return Err(files_changed());
        }
        let live = dusb.list().await?;
        if !entries.iter().all(|e| live.contains(e)) {
            return Err(files_changed());
        }
        Ok(())
    }

    pub fn set_settings(&self, mut settings: Settings) -> Result<()> {
        settings.name = settings.name.trim().chars().take(10).collect();
        if settings.name.is_empty() {
            settings.name = Settings::default().name;
        }
        if !settings.name.eq_ignore_ascii_case("PLAYER") {
            settings.name_prompted = true;
        }
        self.edit(|s| {
            settings.recent_rooms.clone_from(&s.settings.recent_rooms);
            settings.setup_seen |= s.settings.setup_seen;
            settings.name_prompted |= s.settings.name_prompted;
            settings.skipped_update.clone_from(&s.settings.skipped_update);
            self.persist_settings(s, settings)
        })
    }

    pub async fn check_for_updates(&self, silent: bool) -> Result<UpdateView> {
        let Ok(_guard) = self.0.update_lock.try_lock() else {
            return Ok(self.state().update.clone());
        };
        if !silent {
            self.edit(|s| {
                s.update.status = UpdateStatus::Checking;
                s.update.detail = None;
            });
        }
        let client = update::http_client()?;
        match update::fetch_latest_release(&client, update::CURRENT_VERSION, std::env::consts::OS).await {
            Ok(Some(rel)) => {
                let mut persist = None;
                let view = self.edit(|s| {
                    let already_here = s
                        .update
                        .available
                        .as_ref()
                        .is_some_and(|a| a.tag == rel.tag)
                        && s.update.downloaded_path.as_deref().is_some_and(|p| Path::new(p).is_file());
                    let skipped = s.settings.skipped_update.as_deref() == Some(rel.tag.as_str());
                    if !silent && skipped {
                        let mut next = s.settings.clone();
                        next.skipped_update = None;
                        persist = Some(next);
                    }
                    s.update.available = Some(rel);
                    s.update.detail = None;
                    s.update.status = if already_here {
                        UpdateStatus::Downloaded
                    } else if silent && skipped {
                        UpdateStatus::Idle
                    } else {
                        UpdateStatus::Available
                    };
                    s.update.clone()
                });
                if let Some(next) = persist {
                    let _ = self.edit(|s| self.persist_settings(s, next));
                }
                Ok(view)
            }
            Ok(None) => Ok(self.edit(|s| {
                s.update.available = None;
                s.update.downloaded_path = None;
                s.update.downloaded_bytes = 0;
                s.update.total_bytes = None;
                s.update.detail = None;
                s.update.status = if silent { UpdateStatus::Idle } else { UpdateStatus::UpToDate };
                s.update.clone()
            })),
            Err(err) => {
                if !silent {
                    let msg = err.to_string();
                    self.edit(|s| {
                        s.update.status = UpdateStatus::Error;
                        s.update.detail = Some(msg);
                    });
                }
                Err(err)
            }
        }
    }

    pub async fn download_update(&self, dest_dir: &Path) -> Result<PathBuf> {
        let _guard = self.0.update_lock.lock().await;
        let release = self
            .state()
            .update
            .available
            .clone()
            .ok_or_else(|| Error::Other("No update release selected. Check for updates first.".into()))?;

        if let Some(existing) = self.downloaded_update_path() {
            if self.state().update.available.as_ref().is_some_and(|a| a.tag == release.tag) {
                self.edit(|s| s.update.status = UpdateStatus::Downloaded);
                return Ok(existing);
            }
        }

        self.edit(|s| {
            s.update.status = UpdateStatus::Downloading;
            s.update.downloaded_bytes = 0;
            s.update.total_bytes = release.asset_size;
            s.update.detail = None;
        });

        let mut last_tick = std::time::Instant::now() - Duration::from_secs(1);
        let result = update::download_release_asset(&release, dest_dir, |done, total| {
            if done == 0 || last_tick.elapsed() >= Duration::from_millis(150) {
                last_tick = std::time::Instant::now();
                self.edit(|s| {
                    s.update.downloaded_bytes = done;
                    if total.is_some() {
                        s.update.total_bytes = total;
                    }
                });
            }
        })
        .await;

        match result {
            Ok(path) => {
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                self.edit(|s| {
                    s.update.status = UpdateStatus::Downloaded;
                    s.update.downloaded_path = Some(path.to_string_lossy().into_owned());
                    s.update.downloaded_bytes = size;
                    if s.update.total_bytes.is_none() {
                        s.update.total_bytes = Some(size);
                    }
                    s.update.detail = None;
                });
                self.log(format!("Downloaded update v{} to {}", release.version, path.display()));
                Ok(path)
            }
            Err(err) => {
                let msg = err.to_string();
                self.edit(|s| {
                    s.update.status = UpdateStatus::Available;
                    s.update.downloaded_bytes = 0;
                    s.update.detail = Some(msg);
                });
                Err(err)
            }
        }
    }

    pub fn dismiss_update(&self) -> Result<()> {
        let mut persist = None;
        self.edit(|s| {
            if let Some(rel) = &s.update.available {
                let mut next = s.settings.clone();
                next.skipped_update = Some(rel.tag.clone());
                persist = Some(next);
            }
            s.update.status = UpdateStatus::Idle;
            s.update.detail = None;
        });
        if let Some(next) = persist {
            self.edit(|s| self.persist_settings(s, next))?;
        }
        Ok(())
    }

    pub fn downloaded_update_path(&self) -> Option<PathBuf> {
        self.state()
            .update
            .downloaded_path
            .as_deref()
            .map(PathBuf::from)
            .filter(|p| p.is_file())
    }

    fn persist_settings(&self, state: &mut State, settings: Settings) -> Result<()> {
        let json = serde_json::to_vec_pretty(&settings).map_err(std::io::Error::other)?;
        let temporary = self.0.settings_path.with_extension("tmp");
        std::fs::write(&temporary, json)?;
        std::fs::rename(temporary, &self.0.settings_path)?;
        state.settings = settings;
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

fn files_changed() -> Error {
    Error::File("the calculator or file changed. Refresh the list and try again".into())
}

fn write_download(dir: &Path, var: &Variable) -> Result<()> {
    use std::io::{ErrorKind, Write};

    let ext = match tifile::type_label(var.kind) {
        "Program" => "8xp",
        "Number" => "8xn",
        "List" => "8xl",
        "Matrix" => "8xm",
        "Equation" => "8xy",
        "String" => "8xs",
        "Picture" => "8xi",
        "GDB" => "8xd",
        "Group" => "8xg",
        "Image" => "8ca",
        _ => "8xv",
    };
    let mut stem: String = var.display_name().chars().map(|c| {
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' }
    }).collect();
    let upper = stem.to_ascii_uppercase();
    if stem.is_empty()
        || matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.len() == 4 && upper.as_bytes()[3].is_ascii_digit()
    {
        stem.insert(0, '_');
    }
    let data = tifile::write(var, "DMG-84")?;
    for i in 0.. {
        let name = if i == 0 { format!("{stem}.{ext}") } else { format!("{stem} ({i}).{ext}") };
        let path = dir.join(name);
        let mut file = match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        };
        if let Err(err) = file.write_all(&data) {
            drop(file);
            let _ = std::fs::remove_file(path);
            return Err(err.into());
        }
        return Ok(());
    }
    unreachable!()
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

fn inspect_save_var(var: &Variable) -> Result<save::CrystalDetails> {
    let unsupported = || Error::Save("Unsupported save format".into());
    let body = var.body().map_err(|_| unsupported())?;
    let data = save::unpack(body).map_err(|_| unsupported())?;
    if save::is_blank_sram(&data) {
        return Err(Error::Save("Blank save. This backup has no saved game progress.".into()));
    }
    save::crystal_details(&data).ok_or_else(unsupported)
}

fn summarize_active_save(var: &Variable) -> Option<ActiveSave> {
    let raw = save::unpack(var.body().ok()?).ok()?;
    let blank = save::is_blank_sram(&raw);
    let (trainer, rtc) = if blank {
        (None, None)
    } else {
        (save::crystal_trainer(&raw), save::rtc_decode(&raw))
    };
    Some(ActiveSave {
        save_name: var.display_name(),
        sha256: backup::sha256_hex(&raw),
        size: raw.len(),
        blank,
        trainer,
        rtc,
    })
}

/// TI-OS can report zero over USB even when Memory Management shows free RAM.
async fn read_free_ram(dusb: &mut Dusb<AnyPipe>, initial: u64) -> Option<u64> {
    if initial > 0 {
        Some(initial)
    } else {
        dusb.info().await.ok().map(|info| info.free_ram).filter(|&free| free > 0)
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

