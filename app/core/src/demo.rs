//! A pretend desk with calculators on it, for trying the app without hardware.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::cable::{LinkPort, Side};
use crate::save;
use crate::sim::{Crystal, FileCalc};
use crate::tifile::Variable;
use crate::usb::Mode;

type Files = Arc<Mutex<Vec<Variable>>>;

struct DemoCalc {
    plugged: bool,
    mode: Mode,
    files: Files,
    os: String,
    python: bool,
    free_ram: u32,
    free_archive: u32,
}

pub struct World {
    calcs: Mutex<Vec<DemoCalc>>,
}

impl World {
    /// `link` calculators sit in TIBOYLNK, `files` calculators at the home screen.
    pub fn new(link: usize, files: &[(&str, u16)]) -> Arc<World> {
        let mut calcs: Vec<_> = (0..link)
            .map(|_| DemoCalc {
                plugged: true,
                mode: Mode::Link,
                files: Files::default(),
                os: "5.4.0.0034".into(),
                python: false,
                free_ram: 151_552,
                free_archive: 2_000_000,
            })
            .collect();
        for (trainer, hours) in files {
            calcs.push(DemoCalc {
                plugged: true,
                mode: Mode::Files,
                files: Arc::new(Mutex::new(shelf(trainer, *hours))),
                os: "5.4.0.0034".into(),
                python: false,
                free_ram: 151_552,
                free_archive: 2_000_000,
            });
        }
        Arc::new(World { calcs: Mutex::new(calcs) })
    }

    pub fn set_plugged(&self, n: usize, plugged: bool) {
        self.calcs.lock().unwrap()[n].plugged = plugged;
    }

    pub fn set_os(&self, n: usize, os: &str, python: bool) {
        let mut calcs = self.calcs.lock().unwrap();
        calcs[n].os = os.to_string();
        calcs[n].python = python;
    }

    pub fn set_free(&self, n: usize, free_ram: u32, free_archive: u32) {
        let mut calcs = self.calcs.lock().unwrap();
        calcs[n].free_ram = free_ram;
        calcs[n].free_archive = free_archive;
    }

    pub fn files(&self, n: usize) -> Files {
        self.calcs.lock().unwrap()[n].files.clone()
    }

    pub(crate) fn plugged_in(&self) -> Vec<(usize, Mode)> {
        let calcs = self.calcs.lock().unwrap();
        calcs.iter().enumerate().filter(|(_, c)| c.plugged).map(|(n, c)| (n, c.mode)).collect()
    }

    pub(crate) fn open_files(&self, n: usize) -> FileCalc {
        let calcs = self.calcs.lock().unwrap();
        let c = &calcs[n];
        let mut calc = FileCalc::new(vec![]);
        calc.device_id = (n as u64 + 1).to_be_bytes();
        calc.vars = c.files.clone();
        calc.os = c.os.clone();
        calc.python = c.python;
        calc.free_ram = c.free_ram;
        calc.free_archive = c.free_archive;
        calc
    }

    /// A calculator whose player keeps entering the Cable Club and swapping parties.
    pub(crate) fn open_link(&self, _n: usize, side: Side) -> LinkPort {
        let (port, device) = LinkPort::pair();
        tokio::spawn(async move {
            let mut game = Crystal::new(device, side);
            let party: Vec<u8> = (0..444u32).map(|i| (i * 13 % 250) as u8 | 1).collect();
            while game.plugged_in() {
                game.idle(Duration::from_secs(2)).await;
                if game.find_partner(Duration::from_secs(20)).await.is_ok() {
                    let _ = game.exchange_block(&party).await;
                }
                game.idle(Duration::from_secs(1)).await;
                game.leave_room();
            }
        });
        port
    }
}

fn shelf(trainer: &str, hours: u16) -> Vec<Variable> {
    let var = |name: &str, body: &[u8]| Variable::appvar(name, body, true).expect("small enough");
    let packed = save::pack(&save::demo_save(trainer, hours)).expect("small enough");
    let mut v = vec![var("Pokem", &[0; 220]), var("PokemSAV", &packed)];
    v.extend((0..27).map(|i| var(&format!("PokemR{i:02}"), &vec![i as u8; 61_000])));
    v
}
