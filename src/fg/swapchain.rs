//! The game's swap-chain: made by Streamline, FidelityFX (FSR FG) or the XeSS FG bridge, whichever the
//! selected frame generation needs, and handed over from one to the other without a restart.
use super::*;

/// VkSwapchainCreateInfoKHR
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SwapchainInfo {
    ty: u32,
    pub next: u64,
    pub flags: u32,
    pub surface: u64,
    pub min_images: u32,
    pub format: u32,
    pub colour_space: u32,
    pub w: u32,
    pub h: u32,
    pub layers: u32,
    pub usage: u32,
    pub sharing: u32,
    families: u32,
    family_list: u64,
    transform: u32,
    alpha: u32,
    pub present_mode: u32,
    clipped: u32,
    pub old: u64,
}
const _: () = assert!(size_of::<SwapchainInfo>() == 0x68 && std::mem::offset_of!(SwapchainInfo, surface) == 0x18 && std::mem::offset_of!(SwapchainInfo, usage) == 0x38 && std::mem::offset_of!(SwapchainInfo, present_mode) == 0x58);
impl SwapchainInfo {
    /// A copy of the caller's struct; None if it cannot be read or is something else.
    pub fn read(ci: *const c_void) -> Option<SwapchainInfo> {
        let mut info = SwapchainInfo::default();
        // SAFETY: plain integers without a forbidden value; safe_read checks the source.
        let bytes = unsafe { std::slice::from_raw_parts_mut(&mut info as *mut SwapchainInfo as *mut u8, size_of::<SwapchainInfo>()) };
        (safe_read(ci as usize, bytes) && info.ty == 1000001000).then_some(info)
    }
    pub fn as_ptr(&self) -> *const c_void {
        self as *const SwapchainInfo as *const c_void
    }
}
/// VK_IMAGE_USAGE_TRANSFER_DST_BIT
const USAGE_TRANSFER_DST: u32 = 0x2;

/// The game's current swap-chain, whoever makes it (Streamline, FidelityFX or the XeSS FG bridge).
pub(super) struct SwapChain {
    /// VkFormat; 0 = the game has had none yet
    fmt: AtomicU32,
    w: AtomicU32,
    h: AtomicU32,
    /// its images can be copied into (FPS overlay)
    pub(super) has_dst: AtomicBool,
}
pub(super) static SWAP: SwapChain = SwapChain { fmt: AtomicU32::new(0), w: AtomicU32::new(0), h: AtomicU32::new(0), has_dst: AtomicBool::new(false) };
impl SwapChain {
    pub(super) fn format(&self) -> u32 {
        self.fmt.load(Relaxed)
    }
    pub(super) fn size(&self) -> (u32, u32) {
        (self.w.load(Relaxed), self.h.load(Relaxed))
    }
    pub(super) fn set_format(&self, fmt: u32, colour_space: u32) {
        self.fmt.store(fmt, Relaxed);
        hud::note_swapchain(fmt, colour_space);
    }
    pub(super) fn set_size(&self, w: u32, h: u32) {
        self.w.store(w, Relaxed);
        self.h.store(h, Relaxed);
    }
}

/// The window is about to change (the driver said the swap-chain no longer fits it): DLSS-G
/// goes off now, before the game re-creates the swap-chain (DLSS-G guide: off before any resize,
/// minimise or fullscreen change), and stays off until the new swap-chain is settled.
fn pause_for_window(why: &str, suboptimal: bool) {
    // SUBOPTIMAL alone does not force a re-create: a game that keeps presenting through it would
    // otherwise never get frame generation back. Paused at most once per 300 frames for it.
    static LAST_SUBOPTIMAL: AtomicU64 = AtomicU64::new(0);
    let _ = catch_unwind(|| {
        with_frame(|fr, _| {
            if suboptimal {
                let last = LAST_SUBOPTIMAL.load(Relaxed);
                if last != 0 && fr.n < last + 300 {
                    return;
                }
                LAST_SUBOPTIMAL.store(fr.n.max(1), Relaxed);
            }
            if fr.cur_frames > 0 || fr.kept {
                log(&format!("FG: {why} -> frame generation off until the swap-chain is re-created"));
                set_mode_raw(fr, 0, false);
            }
            fr.resume_wait = fr.resume_wait.max(30);
        })
    });
}

/// The game re-creates its swap-chain: DLSS-G goes off, and stays off until the new one is settled.
pub(super) fn off_for_new_swapchain(fr: &mut Frame) {
    if fr.cur_frames > 0 || fr.kept {
        log("FG: swap-chain re-created -> FG off for a moment");
        set_mode_raw(fr, 0, false);
    }
    fr.resume_wait = 30;
    fr.status_wait = None;
}

/// swap-chains we destroyed ourselves while switching backends; the game still destroys them
/// later, which must then do nothing
pub(super) static DEAD: Mutex<Vec<u64>> = Mutex::new(Vec::new());
pub(super) fn dead_take(sc: u64) -> bool {
    let Ok(mut g) = DEAD.lock() else { return false };
    match g.iter().position(|d| *d == sc) {
        Some(i) => {
            g.remove(i);
            true
        }
        None => false,
    }
}
/// `sc` is a swap-chain we destroyed for the game (it must never reach Streamline / the driver).
pub(super) fn is_dead(sc: u64) -> bool {
    sc != 0 && DEAD.lock().map(|g| g.contains(&sc)).unwrap_or(false)
}
pub(super) fn dead_add(sc: u64) {
    if let Ok(mut g) = DEAD.lock() {
        if sc != 0 && !g.contains(&sc) {
            g.push(sc);
        }
    }
}
/// Handle values the game will destroy once more for an OLD swap-chain although a new one has the
/// same value by now. The game creates the new swap-chain (naming the old one) and then destroys
/// the old one: that destroy must not hit the new one (crash on a window resize with FSR FG).
pub(super) static OWED: Mutex<Vec<u64>> = Mutex::new(Vec::new());
pub(super) fn owed_take(sc: u64) -> bool {
    let Ok(mut g) = OWED.lock() else { return false };
    g.iter().position(|d| *d == sc).map(|i| g.remove(i)).is_some()
}
/// A new swap-chain got the handle value `h` (values are reused): it is alive, whatever DEAD says
/// about an earlier one. `named_old` = the one the game's create replaces and destroys next.
pub(super) fn dead_reused(h: u64, named_old: u64) {
    if !dead_take(h) {
        return;
    }
    let owed = h == named_old;
    if let (true, Ok(mut g)) = (owed, OWED.lock()) {
        if !g.contains(&h) {
            g.push(h);
        }
    }
    log(&format!(
        "FG: new swap-chain {h:#x} reuses the handle value of one we destroyed earlier{}",
        if owed { ": the game's destroy of the old one, due next, will be ignored" } else { "" }
    ));
}
/// The game used a swap-chain we already destroyed: answered without reaching the driver.
pub(super) fn note_dead_use(what: &str, sc: u64) {
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Relaxed);
    if n < 10 || n % 1000 == 0 {
        log(&format!("FG: the game called {what} on swap-chain {sc:#x}, which was already destroyed -> VK_ERROR_OUT_OF_DATE_KHR (call #{})", n + 1));
    }
}

/// Streamline's vkDestroySwapchainKHR. Skipped (false) if it is not known yet, or if the real
/// swap-chain under `h` is already gone (a second destroy would reach the driver).
fn sl_destroy_sc(dev: usize, h: u64, alloc: *const c_void) -> bool {
    let f = orig(W_DESTROY_SWAPCHAIN);
    if f == 0 || h == 0 {
        return false;
    }
    if realsc::real_destroyed(h) {
        log(&format!("FG: swap-chain {h:#x}: its real swap-chain is already destroyed -> not destroyed again"));
        return false;
    }
    type FD = unsafe extern "system" fn(usize, u64, *const c_void);
    // SAFETY: Streamline's vkDestroySwapchainKHR (non-zero) on a swap-chain created on `dev`
    // whose real swap-chain has not been destroyed yet; callers ensure nobody presents to it.
    unsafe { std::mem::transmute::<usize, FD>(f)(dev, h, alloc) };
    true
}

/// acquires to wait before asking the game for another swap-chain re-creation
static SWITCH_COOLDOWN: AtomicU32 = AtomicU32::new(0);

/// Who shows the game's frames in its window.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Output {
    Streamline,
    FidelityFX,
    /// Direct3D 12 with Intel's swap-chain (ensxefg_bridge.dll)
    XeFG,
}
fn output() -> Output {
    if xefg::owns_output() {
        Output::XeFG
    } else if fsr::active() {
        Output::FidelityFX
    } else {
        Output::Streamline
    }
}
/// The one the selected frame generation needs. Off keeps whatever there is.
pub(super) fn wanted_output() -> Output {
    match effective_backend() {
        // one switch when MFG-Unlocker is loaded, instead of one now and one then
        Backend::Xess if crate::xess_unlock::loading() => output(),
        Backend::Xess => Output::XeFG,
        Backend::Off if xefg::owns_output() => Output::XeFG,
        b if fsr::want_chain(b) => Output::FidelityFX,
        _ => Output::Streamline,
    }
}

/// Does the current swap-chain belong to the wrong backend? Then the game is asked (once) to
/// re-create it, and vkCreateSwapchainKHR makes it with the right one.
pub(super) fn switch_wanted() -> bool {
    let cd = SWITCH_COOLDOWN.load(Relaxed);
    if cd > 0 {
        SWITCH_COOLDOWN.store(cd - 1, Relaxed);
        return false;
    }
    let (cur, want) = (output(), wanted_output());
    if cur != want {
        SWITCH_COOLDOWN.store(120, Relaxed);
        log(&format!("FG: swap-chain backend {cur:?} -> {want:?}: asking the game to re-create its swap-chain"));
        return true;
    }
    false
}

pub(super) unsafe extern "system" fn w_acquire(dev: usize, sc: u64, timeout: u64, sem: u64, fence: u64, idx: *mut u32) -> i32 {
    if is_dead(sc) {
        note_dead_use("vkAcquireNextImageKHR", sc);
        return VK_ERROR_OUT_OF_DATE_KHR;
    }
    let r = if fsr::owns(sc) {
        catch_unwind(|| fsr::acquire(dev, sc, timeout, sem, fence, idx)).ok().flatten().unwrap_or(VK_ERROR_OUT_OF_DATE_KHR)
    } else {
        type F = unsafe extern "system" fn(usize, u64, u64, u64, u64, *mut u32) -> i32;
        // SAFETY: Streamline's vkAcquireNextImageKHR, original arguments.
        unsafe { std::mem::transmute::<usize, F>(orig(W_ACQUIRE))(dev, sc, timeout, sem, fence, idx) }
    };
    // VK_SUBOPTIMAL_KHR is a success code (the image IS acquired): the game renders and presents
    // this frame normally, then re-creates its swap-chain (0x140fae035)
    if r == 0 && catch_unwind(switch_wanted).unwrap_or(false) {
        pause_for_window("swap-chain re-creation requested for a backend switch", false);
        return VK_SUBOPTIMAL_KHR;
    }
    note_window_change("vkAcquireNextImageKHR", r);
    r
}

/// Acquire / present said the swap-chain no longer fits the window (resize, minimise,
/// fullscreen change): DLSS-G off before the game re-creates it.
pub(super) fn note_window_change(what: &str, r: i32) {
    if r == VK_ERROR_OUT_OF_DATE_KHR {
        pause_for_window(&format!("{what}: out of date"), false);
    } else if r == VK_SUBOPTIMAL_KHR {
        pause_for_window(&format!("{what}: suboptimal"), true);
    }
}

pub(super) unsafe extern "system" fn w_get_images(dev: usize, sc: u64, count: *mut u32, images: *mut u64) -> i32 {
    if is_dead(sc) {
        note_dead_use("vkGetSwapchainImagesKHR", sc);
        return VK_ERROR_OUT_OF_DATE_KHR;
    }
    let r = if fsr::owns(sc) {
        catch_unwind(|| fsr::get_images(dev, sc, count, images)).ok().flatten().unwrap_or(VK_ERROR_OUT_OF_DATE_KHR)
    } else {
        type F = unsafe extern "system" fn(usize, u64, *mut u32, *mut u64) -> i32;
        // SAFETY: Streamline's vkGetSwapchainImagesKHR, original arguments.
        unsafe { std::mem::transmute::<usize, F>(orig(W_GET_IMAGES))(dev, sc, count, images) }
    };
    // the images the game renders its frames into (SDR HUD separation finds its passes by them)
    if (r == 0 || r == 5) && !images.is_null() && dev == crate::DEVICE.load(SeqCst) {
        let _ = catch_unwind(|| {
            let n = safe_read_u64(count as usize).map(|v| v as u32).unwrap_or(0).min(16) as usize;
            let imgs: Vec<u64> = (0..n).filter_map(|k| safe_read_u64(images as usize + k * 8)).collect();
            hud::note_backbuffers(&imgs);
            uikeep::note_backbuffers(&imgs);
        });
    }
    r
}

/// Streamline swap-chains the game created and has not destroyed yet (a retired one the game
/// leaves alive keeps the window "in use": a new swap-chain without oldSwapchain then fails).
pub(super) static LIVE_SC: Mutex<Vec<u64>> = Mutex::new(Vec::new());

pub(super) fn swapchain_alive(sc: u64) -> bool {
    LIVE_SC.lock().map(|g| g.contains(&sc)).unwrap_or(false)
}

pub(super) fn live_remove(sc: u64) {
    if let Ok(mut g) = LIVE_SC.lock() {
        g.retain(|&x| x != sc);
    }
}

/// Destroys every Streamline swap-chain still alive (switch / recovery: the window must be free
/// for a swap-chain created without oldSwapchain). The game's own later destroy of them is a
/// no-op (DEAD).
fn destroy_leftovers(dev: usize, alloc: *const c_void, why: &str) {
    let left = LIVE_SC.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default();
    for h in left {
        // a swap-chain the game created and no longer presents to (it is re-creating its
        // swap-chain; GPU idle). Streamline's own state only refers to the current swap-chain.
        let done = sl_destroy_sc(dev, h, alloc);
        dead_add(h);
        if done {
            log(&format!("FG: destroyed the leftover swap-chain {h:#x} ({why})"));
        }
    }
}

/// The real swap-chain an old FidelityFX swap-chain left holding the window (see
/// fsr::teardown), if it belongs to `dev`; one of another device is destroyed.
fn take_real_old(dev: usize) -> Option<(usize, u64)> {
    let (d, sc) = fsr::take_retired()?;
    if d == dev {
        return Some((d, sc));
    }
    fsr::destroy_real(d, sc, "it belongs to another device");
    None
}

/// One log line with everything that decides whether a new swap-chain can take the window:
/// backend wanted / active, the FidelityFX swap-chain, the game's Streamline swap-chains still
/// alive, the one held back for oldSwapchain, the ones we destroyed for the game, and every real
/// (driver) swap-chain with where it came from. Logged at each backend switch, when FidelityFX
/// fails, and at the start of a streak of refused creates, so a frozen switch can be read from
/// the log instead of guessed.
pub(crate) fn log_swapchain_state(why: &str) {
    let _ = catch_unwind(|| {
        // try_lock: never wait here (called from inside swap-chain calls)
        let game = LIVE_SC.try_lock().map(|g| format!("{:x?}", *g)).unwrap_or_else(|_| "(busy)".into());
        let dead = DEAD.try_lock().map(|g| format!("{:x?}", *g)).unwrap_or_else(|_| "(busy)".into());
        let held = match DEFERRED.try_lock() {
            Ok(g) => g.as_ref().map(|d| format!("{:#x}", d.sc)).unwrap_or_else(|| "none".into()),
            Err(_) => "(busy)".into(),
        };
        let backend = effective_backend().name();
        let ffx = fsr::chain_handle();
        log(&format!(
            "SWAPCHAIN STATE ({why}): selected {backend}, swap-chain backend wanted {:?} / active {:?}, FidelityFX swap-chain {ffx:#x}{}, \
             game's Streamline swap-chains alive {game}, held back for oldSwapchain {held} (old FidelityFX real one: {}), destroyed by us (game's destroy ignored) {dead}, \
             real swap-chains: {}",
            wanted_output(),
            output(),
            if fsr::failed() { " (FSR switched off for this session)" } else { "" },
            fsr::retired_handle(),
            realsc::describe()
        ));
    });
}

// Under Streamline, destroying the swap-chain and then creating a new one WITHOUT oldSwapchain
// can leave the window unusable: the driver refuses every new swap-chain (the game build of
// 2026-12 does exactly this for its SDR -> HDR switch at start-up and could not start; the
// same pattern froze some FG backend switches). Creating the new swap-chain WITH the old one as
// oldSwapchain (what the earlier game build did) always worked. So the game's destroy of a
// Streamline swap-chain is held back until its next vkCreateSwapchainKHR, which then retires it
// through oldSwapchain and destroys it right after. Anything else that needs it gone first
// (backend switch, vkDestroyDevice, vkDestroySurfaceKHR) destroys it at that point.
pub(super) struct Deferred {
    pub(super) sc: u64,
    pub(super) dev: usize,
    pub(super) alloc: usize,
}
static DEFERRED: Mutex<Option<Deferred>> = Mutex::new(None);

// A panic elsewhere does not matter to these two: the slot is always whole, and a swap-chain
// forgotten in it would keep the window for good.
fn take_deferred() -> Option<Deferred> {
    DEFERRED.lock().unwrap_or_else(|e| e.into_inner()).take()
}
/// Holds `d` back for the game's next create; an older held-back one goes now.
pub(super) fn hold_back(d: Deferred) {
    let prev = DEFERRED.lock().unwrap_or_else(|e| e.into_inner()).replace(d);
    if let Some(p) = prev {
        destroy_now(&p, "a newer swap-chain is held back");
    }
}

fn destroy_now(d: &Deferred, why: &str) {
    // the swap-chain the game itself asked to destroy (it no longer uses it), on the device and
    // with the allocator the game passed then
    if sl_destroy_sc(d.dev, d.sc, d.alloc as *const c_void) {
        log(&format!("FG: swap-chain {:#x} destroyed now ({why})", d.sc));
    }
}

/// Destroys a held-back swap-chain, if any.
pub(super) fn flush_deferred(why: &str) {
    if let Some(d) = take_deferred() {
        destroy_now(&d, why);
    }
}

pub(super) unsafe extern "system" fn w_destroy_surface(instance: usize, surface: u64, alloc: *const c_void) {
    // the game is quitting: the last moment at which everything DLSS-G needs still exists
    if realsc::is_game_surface(surface) {
        if fsr::stopping() && !fsr::teardown(0, "", fsr::PATIENCE_END) {
            log("FSR: its last images never got to the screen: the window surface is not destroyed");
            return;
        }
        let _ = catch_unwind(|| release_dlssg("the game destroys the window surface"));
    }
    // a swap-chain must be destroyed before its surface
    let _ = catch_unwind(|| flush_deferred("the game destroys the window surface"));
    let _ = catch_unwind(|| fsr::flush_retired("the game destroys the window surface"));
    type F = unsafe extern "system" fn(usize, u64, *const c_void);
    // SAFETY: Streamline's vkDestroySurfaceKHR, original arguments.
    unsafe { std::mem::transmute::<usize, F>(orig(W_DESTROY_SURFACE))(instance, surface, alloc) }
}

pub(super) unsafe extern "system" fn w_destroy_swapchain(dev: usize, sc: u64, alloc: *const c_void) {
    if sc != 0 && catch_unwind(|| owed_take(sc)).unwrap_or(false) {
        log(&format!("FG: the game destroys the old swap-chain {sc:#x}, already gone; the new one with the same handle value stays"));
        return;
    }
    if sc != 0 {
        let known = LIVE_SC.lock().map(|g| g.contains(&sc)).unwrap_or(false);
        if known {
            live_remove(sc);
            log(&format!("FG: the game destroys swap-chain {sc:#x}"));
        }
    }
    // ours first: a DEAD entry with the same (reused) handle value must not swallow it
    if fsr::owns(sc) {
        let _ = catch_unwind(|| dead_take(sc));
        // its real swap-chain keeps the window until the game's next swap-chain takes it over
        fsr::teardown(dev, "the game destroyed its swap-chain", fsr::PATIENCE);
        return;
    }
    if sc != 0 && catch_unwind(|| dead_take(sc)).unwrap_or(false) {
        log(&format!("FG: swap-chain {sc:#x} was already destroyed when switching backends"));
        return;
    }
    if sc != 0 && orig(W_CREATE_SWAPCHAIN) != 0 {
        // hold it back for the next create (see above); an older held-back one goes now
        hold_back(Deferred { sc, dev, alloc: alloc as usize });
        log(&format!("FG: the game destroys swap-chain {sc:#x}: held back until its next swap-chain, which replaces it"));
        return;
    }
    type F = unsafe extern "system" fn(usize, u64, *const c_void);
    // SAFETY: Streamline's vkDestroySwapchainKHR, original arguments.
    unsafe { std::mem::transmute::<usize, F>(orig(W_DESTROY_SWAPCHAIN))(dev, sc, alloc) }
}

pub(super) unsafe extern "system" fn w_get_queue(dev: usize, family: u32, index: u32, out: *mut usize) {
    type F = unsafe extern "system" fn(usize, u32, u32, *mut usize);
    // SAFETY: Streamline's vkGetDeviceQueue, original arguments.
    unsafe { std::mem::transmute::<usize, F>(orig(W_GET_QUEUE))(dev, family, index, out) };
    let _ = catch_unwind(|| fsr::note_queue(safe_read_u64(out as usize).unwrap_or(0) as usize, family));
}

pub(super) unsafe extern "system" fn w_get_queue2(dev: usize, info: *const c_void, out: *mut usize) {
    type F = unsafe extern "system" fn(usize, *const c_void, *mut usize);
    // SAFETY: Streamline's vkGetDeviceQueue2, original arguments.
    unsafe { std::mem::transmute::<usize, F>(orig(W_GET_QUEUE2))(dev, info, out) };
    // VkDeviceQueueInfo2: queueFamilyIndex @0x14
    let _ = catch_unwind(|| {
        let mut b = [0u8; 4];
        if safe_read(info as usize + 0x14, &mut b) {
            fsr::note_queue(safe_read_u64(out as usize).unwrap_or(0) as usize, u32::from_le_bytes(b));
        }
    });
}

/// Present-wait: the FidelityFX swap-chain paces its own presents (and has no present ids).
pub(super) unsafe extern "system" fn w_wait_present2(dev: usize, sc: u64, info: *const c_void) -> i32 {
    if is_dead(sc) {
        return VK_ERROR_OUT_OF_DATE_KHR;
    }
    if fsr::owns(sc) {
        return 0;
    }
    type F = unsafe extern "system" fn(usize, u64, *const c_void) -> i32;
    // SAFETY: Streamline's vkWaitForPresent2KHR, original arguments.
    unsafe { std::mem::transmute::<usize, F>(orig(W_WAIT_PRESENT2))(dev, sc, info) }
}
pub(super) unsafe extern "system" fn w_wait_present(dev: usize, sc: u64, id: u64, timeout: u64) -> i32 {
    if is_dead(sc) {
        return VK_ERROR_OUT_OF_DATE_KHR;
    }
    if fsr::owns(sc) {
        return 0;
    }
    type F = unsafe extern "system" fn(usize, u64, u64, u64) -> i32;
    // SAFETY: Streamline's vkWaitForPresentKHR, original arguments.
    unsafe { std::mem::transmute::<usize, F>(orig(W_WAIT_PRESENT))(dev, sc, id, timeout) }
}

pub(super) unsafe extern "system" fn w_set_hdr(dev: usize, n: u32, scs: *const u64, metas: *const u8) {
    type F = unsafe extern "system" fn(usize, u32, *const u64, *const u8);
    // one swap-chain at a time, so ours goes to FidelityFX and any other to Streamline
    for i in 0..n.min(16) as usize {
        let sc = safe_read_u64(scs as usize + i * 8).unwrap_or(0);
        // VkHdrMetadataEXT is 0x40 bytes
        let meta = (metas as usize + i * 0x40) as *const u8;
        let _ = catch_unwind(|| fsr::remember_hdr(meta as *const c_void));
        if catch_unwind(|| fsr::set_hdr(dev, sc, meta as *const c_void)).unwrap_or(false) || is_dead(sc) {
            continue;
        }
        // SAFETY: Streamline's vkSetHdrMetadataEXT with one of the game's own entries.
        unsafe { std::mem::transmute::<usize, F>(orig(W_SET_HDR))(dev, 1, (scs as usize + i * 8) as *const u64, meta) };
    }
}

pub(super) unsafe extern "system" fn w_create_swapchain(dev: usize, ci: *const c_void, alloc: *const c_void, out: *mut u64) -> i32 {
    let game_info = SwapchainInfo::read(ci);
    let known = game_info.is_some();
    // what is passed on: the game's description, with our changes once there are any
    let mut info = game_info.unwrap_or_default();
    let mut changed = false;
    // DLSS FG's last images may be stuck for as long as this call lasts (see fsr::PATIENCE): the game
    // destroys the old swap-chain after a refusal and asks for a new one at its next frame
    let refuse = |why: &str| {
        static N: AtomicU32 = AtomicU32::new(0);
        if N.fetch_add(1, Relaxed) % 100 == 0 {
            log(&format!("FG: no new swap-chain yet, {why}: the game has to ask again"));
        }
        if !out.is_null() && crate::writable(out as usize, 8) {
            // SAFETY: the game's output pointer for the new handle, checked writable.
            unsafe { out.write_unaligned(0) };
        }
        -3 // VK_ERROR_INITIALIZATION_FAILED
    };
    if !realsc::presents_done(fsr::PATIENCE) {
        return refuse("DLSS FG's last images are not on the screen");
    }
    // the game's window surface: the real swap-chain book-keeping only looks at swap-chains on it
    let _ = catch_unwind(|| realsc::note_game_surface(info.surface));
    // DLSS-G guide: frame generation must be off while the swap-chain is re-created
    let _ = catch_unwind(|| {
        with_frame(|fr, _| off_for_new_swapchain(fr))
    });
    let _ = catch_unwind(diag::new_swapchain);
    type F = unsafe extern "system" fn(usize, *const c_void, *const c_void, *mut u64) -> i32;
    if known {
        let _ = catch_unwind(|| {
            SWAP.set_format(info.format, info.colour_space);
            SWAP.set_size(info.w, info.h);
        });
    }
    // Vulkan DLSS-FG has no VSync: while frame generation is selected the swap-chain always
    // presents IMMEDIATE (the menu also shows VSync locked Off).
    // The FPS overlay's SDR path copies into swap-chain images: ask for TRANSFER_DST too.
    // If the driver refuses the changed swap-chain, it is made with the game's usage flags.
    let mut added_dst = false;
    // the swap-chain the game replaces (it destroys it right after this create)
    let mut named_old = 0u64;
    if known {
        if info.usage & USAGE_TRANSFER_DST == 0 {
            info.usage |= USAGE_TRANSFER_DST;
            added_dst = true;
            changed = true;
        }
        // an oldSwapchain we already destroyed for the game must not reach Streamline / the driver
        named_old = info.old;
        if is_dead(named_old) {
            info.old = 0;
            changed = true;
            log(&format!("FG: the game names {named_old:#x} as oldSwapchain, which was already destroyed -> left out"));
        }
        if catch_unwind(fg_selected).unwrap_or(false) {
            let pm = info.present_mode;
            if pm != 0 {
                info.present_mode = 0;
                changed = true;
                log(&format!("FG: swap-chain present mode {pm} -> IMMEDIATE (frame generation on, no VSync with Vulkan FG)"));
            }
        }
    }
    // a lost device: the game gets to know it from us; making a swap-chain on it crashes in the driver
    let give_up = || {
        if !out.is_null() && crate::writable(out as usize, 8) {
            // SAFETY: the game's output pointer for the new handle, checked writable.
            unsafe { out.write_unaligned(0) };
        }
        log("FG: no new swap-chain: the graphics device is lost -> VK_ERROR_DEVICE_LOST to the game");
        gpu::DEVICE_LOST
    };
    if gpu::lost() {
        return give_up();
    }
    let mut switching = false;
    // the real swap-chain of a FidelityFX swap-chain the game dropped (fsr::teardown):
    // the new swap-chain takes the window over from it, then it is destroyed
    let mut real_old: Option<(usize, u64)> = None;
    // FSR FG: FidelityFX makes the swap-chain (or a switch away from FidelityFX is due). A window
    // has only one swap-chain. Towards FidelityFX, the Streamline swap-chain holding the window
    // is NOT destroyed first: the driver then sometimes never frees the window (every later
    // create fails: frozen picture). It is handed over as oldSwapchain of FidelityFX's real
    // swap-chain and destroyed right after. Everything else is destroyed first (GPU idle). The
    // game's own later destroy of an old one does nothing (DEAD).
    if known {
        let old = info.old;
        let want_ffx = catch_unwind(|| wanted_output() == Output::FidelityFX).unwrap_or(false);
        let old_ffx = fsr::owns(old);
        if want_ffx || old_ffx || fsr::stopping() {
            switching = true;
            // not at each of the game's attempts while the old one is still on its way out
            if !fsr::stopping() {
                log_swapchain_state(&format!(
                    "backend switch towards {}: before; game's create names oldSwapchain {old:#x}, pNext sTypes {:?}",
                    if want_ffx { "FidelityFX" } else { "Streamline" },
                    realsc::pnext_types(info.next)
                ));
            }
            // FidelityFX's own threads still submit and present until it is torn down: stop them
            // before waiting for the device (vkDeviceWaitIdle needs every queue left alone)
            if (old_ffx || fsr::stopping()) && !fsr::teardown(dev, "the game re-creates its swap-chain", fsr::PATIENCE) {
                // the game's own destroy of the old one does nothing then
                if old_ffx {
                    dead_add(old);
                    live_remove(old);
                }
                if gpu::check_lost() {
                    return give_up();
                }
                return refuse("FSR FG's last images are not on the screen");
            }
            if gpu::wait_idle() == Some(gpu::DEVICE_LOST) {
                // the old FidelityFX one is gone, the game's own destroy of it does nothing then
                if old_ffx {
                    dead_add(old);
                    live_remove(old);
                }
                return give_up();
            }
            // no present reaches Streamline while FidelityFX has the window: DLSS-G would stay
            // loaded all that time
            if want_ffx {
                let _ = catch_unwind(|| release_dlssg("switch to FSR FG"));
            }
            // the Streamline swap-chain that holds the window: the one the game names, else the
            // one it destroyed just before (held back, see "deferred destroy")
            let mut holder: Option<Deferred> = None;
            if old != 0 {
                if !old_ffx {
                    holder = Some(Deferred { sc: old, dev, alloc: alloc as usize });
                }
                dead_add(old);
                live_remove(old);
            }
            if let Some(d) = take_deferred() {
                if holder.is_none() && d.dev == dev {
                    holder = Some(d);
                } else {
                    destroy_now(&d, "backend switch");
                }
            }
            // handed over only towards FidelityFX, and only if it is a real swap-chain of this
            // surface; otherwise destroyed now
            if holder.as_ref().is_some_and(|h| !want_ffx || !realsc::is_live(h.sc, info.surface)) {
                if let Some(h) = holder.take() {
                    destroy_now(&h, "backend switch: the window must be free");
                }
            }
            // a FidelityFX real swap-chain kept alive (now or at the game's earlier destroy) holds
            // the window: it is the one handed over; a Streamline holder besides it goes now
            real_old = take_real_old(dev);
            if real_old.is_some() {
                if let Some(h) = holder.take() {
                    destroy_now(&h, "the old FidelityFX swap-chain hands the window over instead");
                }
            }
            let keep: Vec<u64> = holder.iter().map(|h| h.sc).chain(real_old.map(|r| r.1)).collect();
            // older swap-chains the game retired but never destroyed would keep the window busy
            destroy_leftovers(dev, alloc, "backend switch: the window must be free");
            // and any real swap-chain below them that nobody destroyed (fg/realsc.rs)
            let n = catch_unwind(|| realsc::destroy_orphans(&keep, "backend switch")).unwrap_or(0);
            log(&format!("FG: backend switch: {n} orphaned real swap-chain(s) destroyed, to be handed over: {keep:x?}, recorded: {:x?}", realsc::live_list()));
            info.old = 0;
            changed = true;
            if want_ffx {
                fsr::hand_over(keep.first().copied().unwrap_or(0));
                let made = fsr::create_chain(dev, &info);
                // a swap-chain passed as oldSwapchain is retired even if that create failed: it
                // can then not be handed over a second time
                let used = fsr::hand_over_used();
                if let Some((d, sc)) = real_old {
                    if made.is_some() || used {
                        real_old = None;
                        fsr::destroy_real(d, sc, if made.is_some() { "retired by the new FidelityFX swap-chain" } else { "retired by the failed FidelityFX create" });
                    } else {
                        log(&format!("FG: real swap-chain {sc:#x} kept for the Streamline fallback (passed as its oldSwapchain)"));
                    }
                }
                if let Some(h) = holder.take() {
                    if made.is_some() || used {
                        // retired by FidelityFX's real create (or its failed attempt)
                        destroy_now(&h, if made.is_some() { "replaced by the FidelityFX swap-chain" } else { "retired by the failed FidelityFX create" });
                    } else {
                        // FidelityFX failed: the window is still held by it. Destroying it before
                        // the Streamline fallback can leave the window busy for good (every later
                        // create: NATIVE_WINDOW_IN_USE, frozen game), so the fallback below
                        // retires it through oldSwapchain like any other re-creation.
                        log(&format!("FG: swap-chain {:#x} kept for the Streamline fallback (passed as its oldSwapchain)", h.sc));
                        hold_back(h);
                    }
                }
                if let Some(h) = made {
                    dead_reused(h, named_old);
                    if !out.is_null() {
                        // SAFETY: the game's output pointer for the new swap-chain handle.
                        unsafe { out.write_unaligned(h) };
                    }
                    // FidelityFX keeps our TRANSFER_DST in the image usage (FPS overlay)
                    SWAP.has_dst.store(info.usage & USAGE_TRANSFER_DST != 0, SeqCst);
                    log(&format!("FG: vkCreateSwapchainKHR -> FidelityFX swap-chain {h:#x}"));
                    return 0;
                }
                log("FG: FidelityFX swap-chain failed -> Streamline swap-chain");
                log_swapchain_state("FidelityFX swap-chain failed, before the Streamline fallback");
            }
        }
    }
    let f = unsafe { std::mem::transmute::<usize, F>(orig(W_CREATE_SWAPCHAIN)) };
    // a FidelityFX real swap-chain still holding the window (FidelityFX -> Streamline, or the
    // fallback after a failed FidelityFX create) is retired through oldSwapchain, then destroyed
    if real_old.is_none() {
        real_old = take_real_old(dev);
    }
    if let Some((d, sc)) = real_old {
        if known && info.old == 0 {
            info.old = sc;
            changed = true;
            log(&format!("FG: new Streamline swap-chain takes the window over from the old FidelityFX real swap-chain {sc:#x} (passed as oldSwapchain)"));
        } else {
            real_old = None;
            fsr::destroy_real(d, sc, "the new swap-chain names its own oldSwapchain");
        }
    }
    // the swap-chain the game destroyed just before is retired through oldSwapchain (see
    // "deferred destroy"), then destroyed
    let mut retire: Option<Deferred> = None;
    if let Some(d) = take_deferred() {
        // oldSwapchain must belong to the same window (a new surface: the old one goes first)
        if known && info.old == 0 && d.dev == dev && !realsc::on_other_surface(d.sc, info.surface) {
            info.old = d.sc;
            changed = true;
            log(&format!("FG: new swap-chain replaces {:#x} (passed as oldSwapchain)", d.sc));
            retire = Some(d);
        } else {
            destroy_now(&d, "the new swap-chain names its own oldSwapchain");
        }
    }
    // the swap-chain this create replaces (the game's or ours): never "discarded" below
    let first_old = info.old;
    // Streamline may leave the output untouched when it fails: a stale value there (often the
    // game's current swap-chain) must never be taken for a new one
    let clear_out = || {
        if !out.is_null() && crate::writable(out as usize, 8) {
            // SAFETY: the game's output pointer for the new handle, checked writable.
            unsafe { out.write_unaligned(0) };
        }
    };
    clear_out();
    // the window comes from another frame generation: the device may have been lost since, or in the
    // failed attempt to make a FidelityFX swap-chain
    if (switching || xefg::take_had_window()) && gpu::wait_idle() == Some(gpu::DEVICE_LOST) {
        if let Some((d, sc)) = real_old {
            fsr::put_retired(d, sc);
        }
        if let Some(d) = retire {
            hold_back(d);
        }
        return give_up();
    }
    // SAFETY: Streamline's vkCreateSwapchainKHR, with the game's struct or our full copy of it.
    let create = |info: &SwapchainInfo, changed: bool| unsafe { f(dev, if changed { info.as_ptr() } else { ci }, alloc, out) };
    let mut before = realsc::create_counts();
    let mut r = create(&info, changed);
    if let Some((d, sc)) = real_old.take() {
        // retired (or the create failed): destroyed either way, later attempts go without it
        fsr::destroy_real(d, sc, if r == 0 { "retired by the new Streamline swap-chain" } else { "the new Streamline swap-chain failed" });
        info.old = 0;
    }
    if let Some(d) = retire.take() {
        // retired (or the create failed): destroy it either way, later attempts go without it
        destroy_now(&d, if r == 0 { "retired by the new swap-chain" } else { "the new swap-chain failed" });
        info.old = 0;
    }
    let mut has_dst = r == 0;
    if r != 0 && r != gpu::DEVICE_LOST && !gpu::lost() && added_dst {
        log(&format!("FG: vkCreateSwapchainKHR with TRANSFER_DST -> {r}; retrying with the game's usage flags"));
        info.usage &= !USAGE_TRANSFER_DST;
        // the failed create retired its oldSwapchain: it must not be named a second time
        info.old = 0;
        clear_out();
        before = realsc::create_counts();
        r = create(&info, changed);
        has_dst = false;
    }
    // Streamline builds its buffers from the real swap-chain's images and crashes on a real
    // swap-chain without images (seen once right after a failed FidelityFX attempt). Check the new
    // swap-chain with the real loader first; re-create it a few times, then report a failure
    // rather than handing it to Streamline.
    if r == 0 && !out.is_null() {
        // Streamline's vkDestroySwapchainKHR on the handle it just returned, before the game ever
        // saw it. Never on 0, on the swap-chain this create replaces, or on a handle that is a
        // live real swap-chain of someone else (the output may hold a stale value).
        let destroy = |h: u64, before: (u64, u64)| {
            if h == 0 || h == first_old || (realsc::masked_failure(before) && realsc::is_live_any(h)) {
                log(&format!("FG: unusable swap-chain handle {h:#x} is not a new one -> not destroyed"));
                return;
            }
            let _ = sl_destroy_sc(dev, h, alloc);
        };
        // Streamline can report success although the real create below it failed (seen with
        // -3 on a fullscreen resolution change and with NATIVE_WINDOW_IN_USE). Such a handle is
        // never handed to the game: its first vkGetSwapchainImagesKHR crashed in the Steam
        // overlay's layer. Checked by the real create counters first (exact), image count second.
        let bad = |h: u64, before: (u64, u64)| {
            if realsc::masked_failure(before) {
                return Some("the real create failed during Streamline's call".to_string());
            }
            match fsr::native_image_count(dev, h) {
                Some((rc, n)) if rc < 0 || n == 0 => Some(format!("no images: real vkGetSwapchainImagesKHR -> {rc}, count {n}")),
                _ => None,
            }
        };
        let mut attempt = 0u32;
        loop {
            // SAFETY: the output pointer Streamline just wrote.
            let h = unsafe { out.read_unaligned() };
            let Some(why) = bad(h, before) else { break };
            attempt += 1;
            let streak = realsc::fail_streak();
            if realsc::log_failure(streak.max(1)) {
                log(&format!(
                    "FG: Streamline returned swap-chain {h:#x} as created, but it is unusable ({why}; real create failed {streak} time(s) in a row), attempt {attempt}: discarded before the game sees it"
                ));
            }
            destroy(h, before);
            destroy_leftovers(dev, alloc, "unusable new swap-chain: the window may be held by it");
            let _ = catch_unwind(|| realsc::destroy_orphans(&[], "the new swap-chain was unusable"));
            // the game's oldSwapchain is retired by the failed create (and may just have been
            // destroyed above): the retries go without it
            if known {
                info.old = 0;
                changed = true;
            }
            if attempt > 3 {
                // SAFETY: the game's output pointer.
                unsafe { out.write_unaligned(0) };
                r = -3; // VK_ERROR_INITIALIZATION_FAILED
                if realsc::log_failure(realsc::fail_streak()) {
                    log("FG: no usable swap-chain could be created -> VK_ERROR_INITIALIZATION_FAILED to the game");
                }
                break;
            }
            if gpu::wait_idle() == Some(gpu::DEVICE_LOST) {
                return give_up();
            }
            std::thread::sleep(std::time::Duration::from_millis(100 * attempt as u64));
            clear_out();
            before = realsc::create_counts();
            r = create(&info, changed);
            if r != 0 {
                break;
            }
        }
    }
    if r == 0 && !out.is_null() {
        // SAFETY: the output pointer Streamline just wrote.
        let h = unsafe { out.read_unaligned() };
        let old = info.old;
        dead_reused(h, named_old);
        reflex::new_swapchain();
        if let Ok(mut g) = LIVE_SC.lock() {
            if h != 0 && !g.contains(&h) {
                g.push(h);
            }
            log(&format!("FG: swap-chain {h:#x} created (oldSwapchain {old:#x}); alive: {:x?}", *g));
        }
    }
    SWAP.has_dst.store(has_dst, SeqCst);
    let streak = realsc::fail_streak();
    if r == 0 || realsc::log_failure(streak) {
        log(&format!("FG: vkCreateSwapchainKHR -> {r} ({})", realsc::vk_result_name(r)));
    }
    if switching {
        log_swapchain_state(&format!("backend switch: after, result {r}"));
    }
    r
}
pub fn swap_size() -> Option<(u32, u32)> {
    let (w, h) = SWAP.size();
    (w > 0 && h > 0).then_some((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reused_handle_value() {
        // the game's create names 0x51 and gets 0x51 again: one destroy is for the old one
        dead_add(0x51);
        dead_add(0x51);
        dead_reused(0x51, 0x51);
        assert!(!is_dead(0x51));
        assert!(owed_take(0x51));
        assert!(!owed_take(0x51));
        assert!(!dead_take(0x51));
        // an older one the game does not destroy any more: nothing is ignored
        dead_add(0x52);
        dead_reused(0x52, 0x53);
        assert!(!is_dead(0x52) && !owed_take(0x52));
        dead_reused(0x54, 0x54);
        assert!(!owed_take(0x54));
    }
}
