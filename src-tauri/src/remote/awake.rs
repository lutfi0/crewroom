//! Keeps the computer from sleeping while phone access is on. The screen may still turn off and lock,
//! and nothing in the person's power settings changes; the request ends with Crewroom.
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;
use std::time::Duration;

const OFF: u8 = 0;
const ALWAYS: u8 = 1;
const ON_POWER: u8 = 2;

static WANTED: AtomicU8 = AtomicU8::new(OFF);
static HOLDING: AtomicBool = AtomicBool::new(false);

/// Whether the request to stay awake is in force right now.
pub fn holding() -> bool {
    HOLDING.load(Ordering::Relaxed)
}

pub fn set(on: bool, only_on_power: bool) {
    let wanted = match (on, only_on_power) {
        (false, _) => OFF,
        (true, false) => ALWAYS,
        (true, true) => ON_POWER,
    };
    WANTED.store(wanted, Ordering::Relaxed);
    // Windows ties the request to the thread that made it, so one thread makes and drops it.
    static WAKE: OnceLock<Sender<()>> = OnceLock::new();
    let tx = WAKE.get_or_init(|| {
        let (tx, rx) = channel::<()>();
        std::thread::spawn(move || loop {
            let hold = match WANTED.load(Ordering::Relaxed) {
                ALWAYS => true,
                ON_POWER => system::plugged_in(),
                _ => false,
            };
            if hold != HOLDING.load(Ordering::Relaxed) {
                HOLDING.store(system::stay_awake(hold) && hold, Ordering::Relaxed);
            }
            // Looks again now and then, to notice the plug being pulled.
            let _ = rx.recv_timeout(Duration::from_secs(20));
        });
        tx
    });
    let _ = tx.send(());
}

#[cfg(windows)]
mod system {
    #[repr(C)]
    struct PowerStatus {
        ac_line: u8,
        battery_flag: u8,
        percent: u8,
        saver: u8,
        life: u32,
        full_life: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn SetThreadExecutionState(flags: u32) -> u32;
        fn GetSystemPowerStatus(status: *mut PowerStatus) -> i32;
    }

    const CONTINUOUS: u32 = 0x8000_0000;
    const SYSTEM_REQUIRED: u32 = 0x0000_0001;

    pub fn stay_awake(on: bool) -> bool {
        // SAFETY: takes a flag word and touches no memory of ours.
        unsafe { SetThreadExecutionState(if on { CONTINUOUS | SYSTEM_REQUIRED } else { CONTINUOUS }) != 0 }
    }

    pub fn plugged_in() -> bool {
        let mut s = PowerStatus { ac_line: 255, battery_flag: 0, percent: 0, saver: 0, life: 0, full_life: 0 };
        // SAFETY: the structure has the layout the call fills in and lives across it.
        let ok = unsafe { GetSystemPowerStatus(&mut s) } != 0;
        !ok || s.ac_line != 0
    }
}

/// Not done yet outside Windows: the computer follows its own settings.
#[cfg(not(windows))]
mod system {
    pub fn stay_awake(_on: bool) -> bool {
        false
    }
    pub fn plugged_in() -> bool {
        true
    }
}
