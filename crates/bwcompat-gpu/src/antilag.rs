//! AMD Radeon Anti-Lag 2: the driver holds each game tick until the card is
//! ready to take the frame that tick makes. The SDK is called once per game
//! tick, just before the tick reads input ([`tick_start`]).
//!
//! The option is on by default (`BWCOMPAT_ANTILAG2=0` or the menu turns it
//! off). Nothing is loaded or called while it is off. On a card whose driver
//! has no Anti-Lag 2 interface it is a no-op, logged once.
//!
//! Anti-Lag 2 pauses while a conflicting frame generator runs: DLSS-G or
//! XeSS frame generation both pace the queue on their own. FSR frame
//! generation does not conflict.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};

use windows::core::{GUID, HRESULT, Interface};

/// `IAmdExtAntiLagApi` (`44085fbe-e839-40c5-bf38-0ebc5ab4d0a6`).
const IID_ANTI_LAG_API: GUID = GUID::from_u128(0x44085fbe_e839_40c5_bf38_0ebc5ab4d0a6);
const MODE_ON: u32 = 1;
const MODE_OFF: u32 = 2;
const NONE: u32 = u32::MAX;

/// SDK `APIData_v1`.
#[repr(C)]
struct ApiDataV1 {
    size: u32,
    version: u32,
    mode: u32,
    control: *const u8,
    control_len: u32,
    max_fps: u32,
}
const _: () = assert!(std::mem::size_of::<ApiDataV1>() == 32);

impl ApiDataV1 {
    fn mode(mode: u32) -> Self {
        Self {
            size: 32,
            version: 1,
            mode,
            control: std::ptr::null(),
            control_len: 0,
            max_fps: 0,
        }
    }
}

#[repr(C)]
struct Vtbl {
    query: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    update: unsafe extern "system" fn(*mut c_void, *mut ApiDataV1) -> HRESULT,
}

struct Api(*mut c_void);
// SAFETY: calls are made one at a time under `LOCK`.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

impl Api {
    fn update(&self, mode: u32) -> HRESULT {
        let mut data = ApiDataV1::mode(mode);
        // SAFETY: live interface from the driver; its vtable is valid and
        // the data lives for the call.
        unsafe {
            let vtbl = *self.0.cast::<*const Vtbl>();
            ((*vtbl).update)(self.0, &mut data)
        }
    }
}

impl Drop for Api {
    fn drop(&mut self) {
        // SAFETY: the interface is ours, released once.
        unsafe {
            let vtbl = *self.0.cast::<*const Vtbl>();
            ((*vtbl).release)(self.0);
        }
    }
}

/// The player's choice. Off until the settings give one; their default is on.
static WANTED: AtomicBool = AtomicBool::new(false);
/// The player chose it on explicitly (for the status line).
static CHOSEN: AtomicBool = AtomicBool::new(false);
/// The last mode given to the driver; [`NONE`] before the first tick.
static GIVEN: AtomicU32 = AtomicU32::new(NONE);
/// What the layer asked for at that call, to tell a setting change from a
/// frame-generation pause in the log.
static ASKED: AtomicBool = AtomicBool::new(false);
/// Ticks the driver paced with Anti-Lag 2 on.
static PACED: AtomicU64 = AtomicU64::new(0);
/// Serializes driver calls; the tick path and the menu never overlap.
static LOCK: Mutex<()> = Mutex::new(());
/// The driver's interface, looked for at the first tick that wants it.
static API: OnceLock<Result<Api, String>> = OnceLock::new();

/// The setting `antilag2`: `None` is on (the default).
pub fn ask(value: Option<bool>) {
    CHOSEN.store(value == Some(true), Relaxed);
    WANTED.store(value.unwrap_or(true), Relaxed);
}

pub(crate) fn wanted() -> bool {
    WANTED.load(Relaxed)
}

/// Whether a conflicting frame generator is active: DLSS-G or XeSS frame
/// generation. FSR frame generation does not conflict.
pub(crate) fn conflicting_framegen() -> bool {
    use crate::dlssfg::Generator;
    crate::xefg::presents()
        || crate::xefg::on()
        || matches!(crate::dlssfg::running(), Some(Generator::Dlss))
        || (crate::dlssfg::generated_each() != 0
            && crate::dlssfg::running() != Some(Generator::Fsr))
        || crate::dlssfg::dlss_asked()
}

pub(crate) fn should_run(wanted: bool, conflicting: bool) -> bool {
    wanted && !conflicting
}

/// How Anti-Lag 2 stands now, for the settings menu. Empty while it runs.
pub fn status() -> String {
    if !wanted() {
        return String::new();
    }
    if let Some(Err(why)) = API.get() {
        return if CHOSEN.load(Relaxed) {
            format!("Unavailable: {why}.")
        } else {
            String::new()
        };
    }
    if conflicting_framegen() {
        return "Paused while DLSS or XeSS frame generation runs.".to_owned();
    }
    match API.get() {
        Some(Ok(_)) if GIVEN.load(Relaxed) == MODE_ON => String::new(),
        _ => "Active at the next game tick.".to_owned(),
    }
}

/// What the F9 panel may show: the frames paced, or `None` while off.
pub fn panel_status() -> Option<(bool, u64)> {
    (wanted() && !conflicting_framegen()).then(|| (GIVEN.load(Relaxed) == MODE_ON, PACED.load(Relaxed)))
}

fn interface(make: bool) -> Option<&'static Api> {
    let loaded = if make {
        API.get_or_init(|| {
            let made = crate::host::host()
                .map(|h| h.device.clone())
                .ok_or_else(|| "no host device".to_owned())
                .and_then(|device| create(&device));
            match &made {
                Ok(_) => tracing::info!("Anti-Lag 2: the AMD driver interface is ready"),
                Err(why) => tracing::info!("Anti-Lag 2 requested but unavailable: {why}"),
            }
            made
        })
    } else {
        API.get()?
    };
    loaded.as_ref().ok()
}

fn create(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device) -> Result<Api, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};

    type CreateInterface = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;

    // SAFETY: only looks at an already loaded driver module.
    let module = unsafe { GetModuleHandleA(c"amdxc64.dll".as_ptr().cast()) };
    if module.is_null() {
        return Err("amdxc64.dll is not loaded".to_owned());
    }
    // SAFETY: the module is loaded; the name is terminated.
    let proc = unsafe { GetProcAddress(module, c"AmdExtD3DCreateInterface".as_ptr().cast()) }
        .ok_or_else(|| "amdxc64.dll does not export AmdExtD3DCreateInterface".to_owned())?;
    // SAFETY: the export has the documented factory signature.
    let create: CreateInterface = unsafe { std::mem::transmute(proc) };
    let mut out = std::ptr::null_mut();
    // SAFETY: `device` is a live D3D12 device; `out` is stack storage.
    let hr = unsafe { create(device.as_raw(), &IID_ANTI_LAG_API, &mut out) };
    if hr.is_err() || out.is_null() {
        return Err(format!("the AMD driver has no Anti-Lag 2 interface ({hr:?})"));
    }
    let api = Api(out);
    let hr = api.update(MODE_ON);
    if hr.is_err() {
        return Err(format!("the AMD driver refused Anti-Lag 2 setup ({hr:?})"));
    }
    Ok(api)
}

/// One game tick's start, on the title's update thread, before the tick reads
/// the pad. The mode is given to the driver at each tick, as the SDK asks.
pub fn tick_start() {
    let wanted = wanted();
    if !wanted && GIVEN.load(Relaxed) != MODE_ON {
        return;
    }
    let run = should_run(wanted, conflicting_framegen());
    let mode = if run { MODE_ON } else { MODE_OFF };
    let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let given = GIVEN.load(Relaxed);
    if !run && given != MODE_ON {
        return;
    }
    let fresh = run && API.get().is_none();
    let Some(api) = interface(run) else {
        return;
    };
    // `create` already gave MODE_ON as this tick's update.
    let hr = if fresh { HRESULT(0) } else { api.update(mode) };
    if hr.is_err() {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!(?hr, run, "Anti-Lag 2: the driver refused a tick's update (said once)"));
    } else if given != NONE && run != (given == MODE_ON) {
        if wanted != ASKED.load(Relaxed) {
            tracing::info!(on = run, "Anti-Lag 2 {}", if run { "on" } else { "off" });
        } else {
            tracing::info!(
                on = run,
                "Anti-Lag 2: frame generation {}",
                if run { "stopped, on again" } else { "started, paused" }
            );
        }
    }
    if hr.is_ok() && run {
        PACED.fetch_add(1, Relaxed);
    }
    ASKED.store(wanted, Relaxed);
    GIVEN.store(mode, Relaxed);
}

#[cfg(test)]
mod tests {
    use super::{ask, should_run, wanted};

    #[test]
    fn antilag2_defaults_on_and_yields_only_to_a_conflicting_generator() {
        assert!(!wanted());
        ask(None);
        assert!(wanted());
        ask(Some(false));
        assert!(!wanted());
        ask(Some(true));
        assert!(wanted());
        ask(Some(false));

        assert!(!should_run(false, false));
        assert!(!should_run(false, true));
        assert!(should_run(true, false));
        assert!(!should_run(true, true));
    }
}
