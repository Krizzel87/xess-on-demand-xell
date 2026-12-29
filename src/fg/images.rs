//! What is known about the game's images: how they were made (vkCreateImage) and the layout the
//! last barrier left depth and motion vectors in.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct ImgInfo {
    pub(super) flags: u32,
    pub(super) format: u32,
    pub(super) w: u32,
    pub(super) h: u32,
    pub(super) mips: u32,
    pub(super) layers: u32,
    pub(super) usage: u32,
}
static IMAGES: Mutex<Option<HashMap<u64, ImgInfo>>> = Mutex::new(None);
/// A render target the game created.
pub(super) fn image_info(img: u64) -> Option<ImgInfo> {
    IMAGES.lock().ok()?.as_ref()?.get(&img).copied()
}
/// images whose layout we follow (depth, motion vectors) and their last barrier layout
static WATCH: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static LAYOUT: [AtomicU32; 2] = [AtomicU32::new(u32::MAX), AtomicU32::new(u32::MAX)];

fn note_barrier_image(image: u64, new_layout: u32) {
    xefg::note_layout(image, new_layout);
    for i in 0..2 {
        if image != 0 && WATCH[i].load(Relaxed) == image {
            LAYOUT[i].store(new_layout, Relaxed);
        }
    }
}

pub(super) unsafe extern "system" fn w_create_image(dev: usize, ci: *const c_void, alloc: *const c_void, out: *mut u64) -> i32 {
    type F = unsafe extern "system" fn(usize, *const c_void, *const c_void, *mut u64) -> i32;
    // SAFETY: Streamline's vkCreateImage, original arguments.
    let r = unsafe { std::mem::transmute::<usize, F>(orig(W_CREATE_IMAGE))(dev, ci, alloc, out) };
    if r == 0 {
        let _ = catch_unwind(|| {
            let mut b = [0u8; 0x40];
            let img = safe_read_u64(out as usize).unwrap_or(0);
            hud::forget_backbuffer(img);
            if img == 0 || !safe_read(ci as usize, &mut b) || u32_at(&b, 0) != 14 {
                return;
            }
            let u = |o: usize| u32_at(&b, o);
            let info = ImgInfo { flags: u(16), format: u(24), w: u(28), h: u(32), mips: u(40), layers: u(44), usage: u(56) };
            // render targets only (colour / depth attachment or storage)
            if info.usage & (0x08 | 0x10 | 0x20) == 0 {
                return;
            }
            if let Ok(mut g) = IMAGES.lock() {
                let m = g.get_or_insert_with(HashMap::new);
                if m.len() < 200_000 {
                    m.insert(img, info);
                }
            }
        });
    }
    r
}

pub(super) unsafe extern "system" fn w_destroy_image(dev: usize, img: u64, alloc: *const c_void) {
    let _ = catch_unwind(|| overlay::on_destroy_image(img));
    forget_texture(img);
    let _ = catch_unwind(|| {
        hud::forget_backbuffer(img);
        if let Ok(mut g) = IMAGES.lock() {
            if let Some(m) = g.as_mut() {
                m.remove(&img);
            }
        }
        for i in 0..2 {
            let _ = WATCH[i].compare_exchange(img, 0, Relaxed, Relaxed);
        }
        xefg::forget_image(img);
    });
    type F = unsafe extern "system" fn(usize, u64, *const c_void);
    // SAFETY: Streamline's vkDestroyImage, original arguments.
    unsafe { std::mem::transmute::<usize, F>(orig(W_DESTROY_IMAGE))(dev, img, alloc) }
}

const LAYOUT_PRESENT: u32 = 1000001002;
/// Where an image barrier has its oldLayout (newLayout follows) and image, and its size.
struct BarrierAt {
    old: usize,
    image: usize,
    size: usize,
}
/// VkImageMemoryBarrier / VkImageMemoryBarrier2
const BARRIER_1: BarrierAt = BarrierAt { old: 0x18, image: 0x28, size: 0x48 };
const BARRIER_2: BarrierAt = BarrierAt { old: 0x30, image: 0x40, size: 0x60 };

/// Does anybody follow image layouts now? Asked before anything of the game's is read.
fn barriers_wanted() -> bool {
    (WATCH[0].load(Relaxed) | WATCH[1].load(Relaxed)) != 0 || overlay::visible() || xefg::tracking()
}
/// The game's `n` image barriers at `p`, just before they are recorded.
fn scan_barriers(cmd: usize, p: usize, n: u32, at: &BarrierAt) {
    if p == 0 {
        return;
    }
    let mut b = [0u8; 0x48];
    let b = &mut b[..at.image + 8];
    for k in 0..n.min(4096) as usize {
        if safe_read(p + k * at.size, b) {
            let (old, new, img) = (u32_at(&b, at.old), u32_at(&b, at.old + 4), u64_at(&b, at.image));
            note_barrier_image(img, new);
            if new == LAYOUT_PRESENT && old != LAYOUT_PRESENT {
                overlay::on_present_barrier(cmd, img, old);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) unsafe extern "system" fn w_barrier(cmd: usize, src: u32, dst: u32, dep: u32, nm: u32, pm: *const c_void, nb: u32, pb: *const c_void, ni: u32, pi: *const u8) {
    if ni > 0 && barriers_wanted() {
        let _ = catch_unwind(|| scan_barriers(cmd, pi as usize, ni, &BARRIER_1));
    }
    type F = unsafe extern "system" fn(usize, u32, u32, u32, u32, *const c_void, u32, *const c_void, u32, *const u8);
    // SAFETY: Streamline's vkCmdPipelineBarrier, original arguments.
    unsafe { std::mem::transmute::<usize, F>(orig(W_BARRIER))(cmd, src, dst, dep, nm, pm, nb, pb, ni, pi) }
}

fn scan_dep_info(cmd: usize, dep: usize) {
    if !barriers_wanted() {
        return;
    }
    let _ = catch_unwind(|| {
        // VkDependencyInfo: imageMemoryBarrierCount @0x30, pImageMemoryBarriers @0x38
        let mut d = [0u8; 0x40];
        if safe_read(dep, &mut d) {
            scan_barriers(cmd, u64_at(&d, 0x38) as usize, u32_at(&d, 0x30), &BARRIER_2);
        }
    });
}
pub(super) unsafe extern "system" fn w_barrier2(cmd: usize, dep: *const c_void) {
    scan_dep_info(cmd, dep as usize);
    // SAFETY: Streamline's vkCmdPipelineBarrier2, original arguments.
    unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(usize, *const c_void)>(orig(W_BARRIER2))(cmd, dep) }
}
pub(super) unsafe extern "system" fn w_barrier2khr(cmd: usize, dep: *const c_void) {
    scan_dep_info(cmd, dep as usize);
    // SAFETY: Streamline's vkCmdPipelineBarrier2KHR, original arguments.
    unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(usize, *const c_void)>(orig(W_BARRIER2KHR))(cmd, dep) }
}

/// Layout of a watched image (depth = slot 0, motion vectors = slot 1) as the game's last
/// barrier left it; SHADER_READ_ONLY_OPTIMAL until a barrier said otherwise.
pub(super) fn tracked_layout(slot: usize, img: u64) -> u32 {
    if WATCH[slot].swap(img, Relaxed) != img {
        LAYOUT[slot].store(u32::MAX, Relaxed);
    }
    match LAYOUT[slot].load(Relaxed) {
        u32::MAX => 5,
        l => l,
    }
}
