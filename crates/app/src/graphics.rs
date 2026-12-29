//! What draws the window: the processor or one of the computer's graphics cards.
//!
//! The choice is made once, while the window is being created. egui looks up everything that can draw at that moment
//! anyway; the settings page and the check whether the chosen card is still there use that list, so none of this
//! makes the start slower.

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup};
use eframe::wgpu::{Adapter, Backend, Backends, DeviceType};
use serde::{Deserialize, Serialize};

use crate::i18n::t;
use crate::tf;

/// The setting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    /// Draw with a graphics card. Off: with the processor, which is far slower in a large window.
    pub hardware: bool,
    /// `None` until the user picks one: whatever `first` gives. Kept while `hardware` is off, so that turning it on
    /// again brings it back.
    pub card: Option<Card>,
}

impl Default for Choice {
    fn default() -> Self {
        Self { hardware: true, card: None }
    }
}

impl Choice {
    /// The card this means on a computer with `cards`; `None` if the processor draws.
    pub fn used<'a>(&self, cards: &'a [(Card, Kind)]) -> Option<&'a Card> {
        let picked = self.card.as_ref().and_then(|c| cards.iter().map(|(card, _)| card).find(|card| *card == c));
        picked.or(first(cards)).filter(|_| self.hardware)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Card {
    pub name: String,
    pub vendor: u32,
    pub device: u32,
    pub slot: String,
    /// Tells cards of the same model apart: how many of them come before this one.
    pub nth: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Drawing with the processor.
    Software,
    Integrated,
    /// A card of its own, or one whose kind isn't known.
    Dedicated,
}

/// Something that can draw the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drawer {
    pub kind: Kind,
    pub card: Card,
    /// Reached through OpenGL, where a card is listed again that another interface already has.
    pub gl: bool,
}

/// Why the chosen card isn't used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fallback {
    Gone(String),
    Crashed(String),
}

impl Fallback {
    pub fn message(&self) -> String {
        let why = match self {
            Self::Gone(card) => tf!("{card} was not found. The processor draws the window now; you can change this in the settings.", card),
            Self::Crashed(card) => tf!("The app couldn't start with {card}. The processor draws the window now; you can change this in the settings.", card),
        };
        format!("{}\n{why}", t("Hardware acceleration was turned off"))
    }
}

/// How this run draws.
#[derive(Debug, Clone, Default)]
pub struct Running {
    /// The graphics cards to choose from.
    pub cards: Vec<(Card, Kind)>,
    /// The processor can draw too, so there is something to choose. Never on macOS.
    pub software: bool,
    pub choice: Choice,
    pub fallback: Option<Fallback>,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);
static GUARD: Mutex<Option<Guard>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn running() -> Running {
    lock(&RUNNING).clone().unwrap_or_default()
}

#[cfg(test)]
pub fn set_running(running: Option<Running>) {
    *lock(&RUNNING) = running;
}

/// The card used as long as the user hasn't picked one: a built-in one, which needs less power.
fn first(cards: &[(Card, Kind)]) -> Option<&Card> {
    cards.iter().find(|(_, k)| *k == Kind::Integrated).or(cards.first()).map(|(c, _)| c)
}

/// The graphics cards, each once.
fn cards(all: &[Drawer]) -> Vec<(Card, Kind)> {
    let hardware = || all.iter().filter(|d| d.kind != Kind::Software);
    let only_gl = hardware().all(|d| d.gl);
    hardware().filter(|d| only_gl || !d.gl).map(|d| (d.card.clone(), d.kind)).collect()
}

/// Which of `all` draws the window, and what that makes of the setting. `crashed`: the last start with the chosen
/// card didn't get to a window.
fn decide(all: &[Drawer], choice: &Choice, crashed: bool) -> Option<(usize, Running)> {
    let cards = cards(all);
    let software = all.iter().position(|d| d.kind == Kind::Software);
    let index = |card: &Card| all.iter().position(|d| d.kind != Kind::Software && d.card == *card);
    // After a card moved to another slot it is still the same card.
    let same = |a: &Card, b: &Card| (a.vendor, a.device) == (b.vendor, b.device) && (a.vendor != 0 || a.name == b.name);
    let wanted = match &choice.card {
        Some(c) => cards.iter().map(|(card, _)| card).filter(|card| same(card, c)).max_by_key(|card| (card.nth == c.nth, card.slot == c.slot)),
        None => first(&cards),
    };
    let mut running = Running { software: software.is_some(), choice: choice.clone(), fallback: None, cards: cards.clone() };
    let name = || choice.card.as_ref().or(first(&cards)).map_or_else(|| t("The graphics card").to_owned(), |c| c.name.clone());
    let i = match software {
        // Nothing to choose: the processor can't draw here.
        None => wanted.or(first(&cards)).and_then(index)?,
        Some(cpu) if !choice.hardware => cpu,
        // Such as in a virtual machine. Nobody asked for a card, so there is nothing to report.
        Some(cpu) if cards.is_empty() && choice.card.is_none() => {
            running.choice.hardware = false;
            cpu
        }
        Some(cpu) => match wanted.filter(|_| !crashed) {
            Some(card) => {
                running.choice.card = Some(card.clone());
                index(card)?
            }
            None => {
                running.fallback = Some(if crashed { Fallback::Crashed(name()) } else { Fallback::Gone(name()) });
                running.choice.hardware = false;
                cpu
            }
        },
    };
    Some((i, running))
}

fn drawers(adapters: &[&Adapter]) -> Vec<Drawer> {
    let mut all: Vec<Drawer> = Vec::new();
    for info in adapters.iter().map(|a| a.get_info()) {
        let kind = match info.device_type {
            DeviceType::Cpu => Kind::Software,
            DeviceType::IntegratedGpu => Kind::Integrated,
            _ => Kind::Dedicated,
        };
        let gl = info.backend == Backend::Gl;
        let nth = all.iter().filter(|d| d.gl == gl && (d.card.vendor, d.card.device, &d.card.name) == (info.vendor, info.device, &info.name)).count();
        all.push(Drawer { kind, gl, card: Card { name: info.name, vendor: info.vendor, device: info.device, slot: info.device_pci_bus_id, nth } });
    }
    all
}

/// Reads only this setting; the app itself reads the rest once the window is there.
fn saved(config: &Path) -> Choice {
    #[derive(Default, Deserialize)]
    struct File {
        #[serde(default)]
        graphics: Choice,
    }
    std::fs::read_to_string(config).ok().and_then(|text| toml::from_str::<File>(&text).ok()).unwrap_or_default().graphics
}

/// How the window is drawn. `config`: the settings file.
pub fn options(config: Option<&Path>) -> WgpuConfiguration {
    let mut options = WgpuConfiguration::default();
    // A Mac can't draw with the processor, and there is only its own graphics hardware.
    if cfg!(target_os = "macos") {
        return options;
    }
    let choice = config.map(saved).unwrap_or_default();
    let crashed = choice.hardware
        && config.is_some_and(|c| {
            let (guard, crashed) = Guard::start(&c.with_file_name("graphics-start"));
            // The processor draws after a crash, so a failure now has another cause and starting again won't help.
            *lock(&GUARD) = guard.filter(|_| !crashed);
            crashed
        });
    if let WgpuSetup::CreateNew(setup) = &mut options.wgpu_setup {
        // Only DirectX 12 on Windows: it is always there, also for drawing with the processor, while Intel's Vulkan
        // driver (igvk64.dll) can crash the whole app. The environment variable `WGPU_BACKEND` still overrides this.
        if cfg!(windows) && Backends::from_env().is_none() {
            setup.instance_descriptor.backends = Backends::DX12;
        }
        setup.native_adapter_selector = Some(Arc::new(move |adapters, surface| {
            let usable: Vec<&Adapter> = adapters.iter().filter(|a| surface.is_none_or(|s| a.is_surface_supported(s))).collect();
            let (i, running) = decide(&drawers(&usable), &choice, crashed).ok_or("Nothing on this computer can draw the window.")?;
            if !running.choice.hardware {
                *lock(&GUARD) = None;
            }
            *lock(&RUNNING) = Some(running);
            Ok(usable[i].clone())
        }));
    }
    options
}

/// A file that is there only while the app starts with a graphics card. A driver that crashes takes the whole app with
/// it, so the next start finds the file and doesn't try that card again.
struct Guard {
    path: PathBuf,
    /// Locked by this process; the system unlocks it when the process ends, however that happens.
    file: Option<File>,
    /// The window is there, or no card is used.
    done: bool,
}

impl Guard {
    /// The guard for this start, and whether the last start never got to a window.
    fn start(path: &Path) -> (Option<Self>, bool) {
        // On the very first start the folder isn't there yet.
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let left_over = path.exists();
        let Ok(file) = File::options().write(true).create(true).truncate(false).open(path) else { return (None, false) };
        match file.try_lock() {
            Ok(()) => (Some(Self { path: path.to_owned(), file: Some(file), done: true }), left_over),
            // Another window of the app is starting right now.
            Err(TryLockError::WouldBlock) => (None, false),
            Err(TryLockError::Error(_)) => {
                let _ = std::fs::remove_file(path);
                (None, false)
            }
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // Windows doesn't delete a file for good while it is open.
        self.file = None;
        if self.done {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Called in every frame. Once a few have reached the screen, the card works.
pub fn drawn(ctx: &eframe::egui::Context) {
    const ENOUGH: u64 = 3;
    let mut guard = lock(&GUARD);
    if guard.is_some() {
        if ctx.cumulative_frame_nr() >= ENOUGH {
            *guard = None;
        } else {
            ctx.request_repaint();
        }
    }
}

/// The window couldn't be created. Whether it is worth starting again, because the processor will draw then.
pub fn failed() -> bool {
    match lock(&GUARD).take() {
        Some(mut guard) => {
            guard.done = false;
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn drawer(kind: Kind, name: &str, id: u32) -> Drawer {
        Drawer { kind, gl: false, card: Card { name: name.into(), vendor: id, device: id, slot: format!("0000:0{id}:00.0"), nth: 0 } }
    }

    fn laptop() -> Vec<Drawer> {
        vec![drawer(Kind::Dedicated, "NVIDIA", 1), drawer(Kind::Integrated, "Intel", 2), drawer(Kind::Software, "Basic Render", 3)]
    }

    fn on(d: &Drawer) -> Choice {
        Choice { hardware: true, card: Some(d.card.clone()) }
    }

    /// The name of what draws, and how it runs.
    fn run(all: &[Drawer], choice: &Choice, crashed: bool) -> (String, Running) {
        let (i, running) = decide(all, choice, crashed).unwrap();
        (all[i].card.name.clone(), running)
    }

    #[test]
    fn the_built_in_card_draws_unless_something_else_was_chosen() {
        let all = laptop();
        let (name, running) = run(&all, &Choice::default(), false);
        assert_eq!((name.as_str(), running.software, running.cards.len()), ("Intel", true, 2));
        let (name, running) = run(&all, &Choice { hardware: false, card: None }, false);
        assert_eq!((name.as_str(), running.fallback), ("Basic Render", None));
        for d in &all[..2] {
            let (name, running) = run(&all, &on(d), false);
            assert_eq!((name, running.fallback), (d.card.name.clone(), None));
        }
        assert_eq!(run(&[all[0].clone(), all[2].clone()], &Choice::default(), false).0, "NVIDIA");
        // Only the processor, as in a virtual machine: no warning, because nobody asked for a card.
        let (name, running) = run(&all[2..], &Choice::default(), false);
        assert_eq!((name.as_str(), running.choice.hardware, running.fallback), ("Basic Render", false, None));
    }

    #[test]
    fn a_card_that_is_gone_or_crashes_turns_acceleration_off() {
        let all = laptop();
        let (name, running) = run(&all[1..], &on(&all[0]), false);
        assert_eq!((name.as_str(), running.choice.hardware, running.fallback), ("Basic Render", false, Some(Fallback::Gone("NVIDIA".into()))));
        let (name, running) = run(&all, &on(&all[0]), true);
        assert_eq!((name.as_str(), running.choice.hardware, running.fallback), ("Basic Render", false, Some(Fallback::Crashed("NVIDIA".into()))));
        assert_eq!(run(&all[2..], &on(&all[0]), false).1.fallback, Some(Fallback::Gone("NVIDIA".into())));
        assert_eq!(run(&all, &Choice::default(), true).1.fallback, Some(Fallback::Crashed("Intel".into())), "also one the user never picked");
    }

    #[test]
    fn a_card_is_found_again_in_another_slot_and_next_to_its_twin() {
        let mut twins = vec![drawer(Kind::Dedicated, "Twin", 1), drawer(Kind::Dedicated, "Twin", 1), drawer(Kind::Software, "cpu", 3)];
        twins[1].card.nth = 1;
        let chosen = on(&twins[1]);
        assert_eq!(decide(&twins, &chosen, false).unwrap().0, 1);
        twins[1].card.slot = "0000:09:00.0".into();
        let (i, running) = decide(&twins, &chosen, false).unwrap();
        assert_eq!((i, running.choice.card), (1, Some(twins[1].card.clone())));
        assert_eq!(decide(&[twins[0].clone(), twins[2].clone()], &chosen, false).unwrap().0, 0, "one was taken out");
    }

    #[test]
    fn without_software_drawing_there_is_nothing_to_choose() {
        let all = &laptop()[..2];
        let (name, running) = run(all, &Choice::default(), false);
        assert_eq!((name.as_str(), running.software, running.fallback), ("Intel", false, None));
        assert!(decide(&[], &Choice::default(), false).is_none());
    }

    #[test]
    fn a_card_listed_again_through_opengl_counts_once() {
        let mut all = laptop();
        all.push(Drawer { gl: true, ..drawer(Kind::Dedicated, "NVIDIA/PCIe", 0) });
        assert_eq!(cards(&all).len(), 2);
        assert_eq!(cards(&all[3..]).len(), 1, "the only way to it");
    }

    #[test]
    fn a_start_that_never_finished_is_noticed_once() {
        let dir = std::env::temp_dir().join(format!("gc-graphics-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("graphics-start");
        let (guard, crashed) = Guard::start(&path);
        assert!(guard.is_some() && !crashed && path.exists());
        // A second window at the same moment isn't a crash, and doesn't end the first one's guard.
        let (second, crashed) = Guard::start(&path);
        assert!(second.is_none() && !crashed && path.exists());
        drop(guard);
        assert!(!path.exists(), "the window came up");

        // As after a crash: the file is there and nobody holds it.
        std::fs::write(&path, "").unwrap();
        let (guard, crashed) = Guard::start(&path);
        assert!(crashed);
        drop(guard);
        assert!(!Guard::start(&path).1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_setting_is_read_from_a_file_with_everything_else_in_it() {
        let path = std::env::temp_dir().join(format!("gc-graphics-config-{}.toml", std::process::id()));
        assert_eq!(saved(&path), Choice::default());
        let choice = on(&laptop()[0]);
        let config = crate::profile::Config { graphics: choice.clone(), ..Default::default() };
        std::fs::write(&path, toml::to_string_pretty(&config).unwrap()).unwrap();
        assert_eq!(saved(&path), choice);
        std::fs::write(&path, "active = 0\nprofiles = []\n").unwrap();
        assert_eq!(saved(&path), Choice::default(), "from an older version");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn windows_does_not_use_vulkan() {
        if cfg!(windows) && Backends::from_env().is_none() {
            let WgpuSetup::CreateNew(setup) = options(None).wgpu_setup else { unreachable!() };
            assert_eq!(setup.instance_descriptor.backends, Backends::DX12);
        }
    }
}
