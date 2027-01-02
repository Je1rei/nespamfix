//! Session-only program artwork. No shell extensions or executable launches.
//! Only the worker touches resources on disk. Names are for display only.
use super::{Event, Sender};
use gpui::RenderImage;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, mpsc},
};
use windows_sys::Win32::{
    Graphics::Gdi::*,
    Storage::FileSystem::GetDriveTypeW,
    UI::WindowsAndMessaging::{DI_NORMAL, DestroyIcon, DrawIconEx, HICON, PrivateExtractIconsW},
};

const SIZE: i32 = 32;
const MAX: usize = 768;
pub type Batch = Vec<(String, Arc<RenderImage>)>;
type Request = (Vec<String>, bool);
#[derive(Default)]
pub struct Cache {
    worker: Option<mpsc::SyncSender<Request>>,
    paths: HashMap<String, Arc<RenderImage>>,
    names: HashMap<String, Arc<RenderImage>>,
}
impl Cache {
    pub fn request(&mut self, tx: &Sender<Event>, paths: Vec<String>, running: bool) {
        if self.worker.is_none() {
            let tx = tx.clone();
            let (send, recv) = mpsc::sync_channel(8);
            if std::thread::Builder::new()
                .name("app-icons".into())
                .spawn(move || worker(recv, tx))
                .is_err()
            {
                return;
            }
            self.worker = Some(send);
        }
        if let Some(worker) = &self.worker {
            let _ = worker.try_send((paths, running));
        }
    }
    pub fn insert(&mut self, batch: Batch) {
        for (path, art) in batch {
            if let Some(name) = crate::processes::local_image(&path) {
                self.names
                    .entry(name.to_lowercase())
                    .or_insert_with(|| art.clone());
                self.paths.insert(path, art);
            }
        }
    }
    pub fn get(&self, key: &str) -> Option<Arc<RenderImage>> {
        let map = if key.contains('\\') {
            &self.paths
        } else {
            &self.names
        };
        map.get(&key.to_lowercase()).cloned()
    }
}
fn worker(recv: mpsc::Receiver<Request>, tx: Sender<Event>) {
    let mut seen = HashSet::new();
    for (mut paths, running) in recv {
        if running && let Ok(rows) = crate::processes::snapshot() {
            paths.extend(
                rows.iter()
                    .filter(|e| crate::routing::app_name(&e.name))
                    .filter_map(crate::processes::image)
                    .map(|p| p.path),
            );
        }
        let mut batch = Vec::new();
        for path in paths {
            if seen.len() >= MAX {
                break;
            }
            let key = path.to_lowercase();
            if !seen.insert(key.clone()) {
                continue;
            }
            if let Some(icon) = extract(&path) {
                batch.push((key, Arc::new(icon)));
                if batch.len() == 12
                    && tx
                        .send(Event::AppIcons(std::mem::take(&mut batch)))
                        .is_err()
                {
                    return;
                }
            }
        }
        if !batch.is_empty() && tx.send(Event::AppIcons(batch)).is_err() {
            return;
        }
    }
}
fn extract(path: &str) -> Option<RenderImage> {
    crate::processes::local_image(path)?;
    let root = [path.as_bytes()[0] as u16, 58, 92, 0];
    // DRIVE_FIXED or DRIVE_REMOVABLE. Never ask Windows for network resources.
    if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3) {
        return None;
    }
    crate::scenario::program(path).ok()?;
    let wide: Vec<_> = path.encode_utf16().chain([0]).collect();
    let mut icon = std::ptr::null_mut();
    // SAFETY: exactly one HICON is requested and destroyed by this worker.
    unsafe {
        if PrivateExtractIconsW(
            wide.as_ptr(),
            0,
            SIZE,
            SIZE,
            &mut icon,
            std::ptr::null_mut(),
            1,
            0,
        ) != 1
            || icon.is_null()
        {
            return None;
        }
        let result = draw(icon);
        DestroyIcon(icon);
        result
    }
}
fn draw(icon: HICON) -> Option<RenderImage> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: top-down 32-bit DIB with no row padding. GDI is flushed before
    // touching its memory, and the previous bitmap is restored before disposal.
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            return None;
        }
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(
            dc,
            &info,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        let mut result = None;
        if !bitmap.is_null() {
            let old = SelectObject(dc, bitmap);
            if !old.is_null() && !bits.is_null() {
                let render = |bg: u8| -> Option<Vec<u8>> {
                    let n = (SIZE * SIZE * 4) as usize;
                    std::ptr::write_bytes(bits.cast::<u8>(), bg, n);
                    if DrawIconEx(
                        dc,
                        0,
                        0,
                        icon,
                        SIZE,
                        SIZE,
                        0,
                        std::ptr::null_mut(),
                        DI_NORMAL,
                    ) == 0
                        || GdiFlush() == 0
                    {
                        return None;
                    }
                    Some(std::slice::from_raw_parts(bits.cast::<u8>(), n).to_vec())
                };
                if let (Some(mut pixels), Some(white)) = (render(0), render(255)) {
                    // Recover straight BGRA for both modern alpha icons and old AND masks.
                    for (p, w) in pixels.chunks_exact_mut(4).zip(white.chunks_exact(4)) {
                        let alpha = 255 - w[0].saturating_sub(p[0]);
                        p[3] = alpha;
                        if alpha > 0 {
                            for v in &mut p[..3] {
                                *v = ((*v as u32 * 255 + alpha as u32 / 2) / alpha as u32).min(255)
                                    as u8;
                            }
                        }
                    }
                    if pixels.chunks_exact(4).any(|p| p[3] != 0) {
                        result = image::RgbaImage::from_raw(SIZE as u32, SIZE as u32, pixels)
                            .map(|rgba| RenderImage::new([image::Frame::new(rgba)]));
                    }
                }
            }
            if !old.is_null() {
                SelectObject(dc, old);
            }
            DeleteObject(bitmap);
        }
        DeleteDC(dc);
        result
    }
}
