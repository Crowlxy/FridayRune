//! Desktop-aware backdrop abstraction, safe lifecycle management, and procedural fallback
//! (used in Headless PNG verification or when OS screen capture is unavailable/paused).

use std::sync::{Arc, Mutex};

/// Physical desktop rectangle of the Friday window in virtual screen coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Diagnostic status reported to Settings / GATE 1 verification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackdropStatus {
    /// Capturing live desktop pixels behind the window via DXGI Desktop Duplication
    /// with `WDA_EXCLUDEFROMCAPTURE` active.
    LiveDesktopCapture { monitor_name: String },
    /// Capture paused cleanly because window is hidden or desktop refraction disabled.
    Paused,
    /// Headless mode or capture unavailable; rendering procedural studio backdrop.
    ProceduralFallback { reason: String },
}

/// One RGBA8 cropped desktop backdrop frame sized to the window (+ bevel margin).
/// Never persisted to disk and never transmitted over any network.
#[derive(Clone)]
pub struct BackdropFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub revision: u64,
}

/// Thread-safe coordinator between the UI window (visibility & screen rect) and the
/// platform backdrop capture backend.
pub struct DesktopBackdropManager {
    inner: Arc<Mutex<ManagerState>>,
}

struct ManagerState {
    rect: ScreenRect,
    visible: bool,
    capture_enabled: bool,
    headless: bool,
    status: BackdropStatus,
    latest: Option<BackdropFrame>,
    latest_rect: Option<ScreenRect>,
    #[cfg(target_os = "windows")]
    win32: Option<crate::desktop_win32::DxgiDesktopCapturer>,
}

impl Default for DesktopBackdropManager {
    fn default() -> Self {
        Self::new(false)
    }
}

impl DesktopBackdropManager {
    pub fn new(headless: bool) -> Self {
        let status = if headless {
            BackdropStatus::ProceduralFallback {
                reason: "Headless モード（仮想デスクトップ背景で検証）".to_owned(),
            }
        } else {
            BackdropStatus::Paused
        };
        Self {
            inner: Arc::new(Mutex::new(ManagerState {
                rect: ScreenRect::default(),
                visible: false,
                capture_enabled: true,
                headless,
                status,
                latest: None,
                latest_rect: None,
                #[cfg(target_os = "windows")]
                win32: None,
            })),
        }
    }

    pub fn clone_handle(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }

    /// Updates the window's screen rectangle and visibility. Immediately stops/releases
    /// capture resources when `visible == false` or `capture_enabled == false`.
    pub fn sync_window(&self, rect: ScreenRect, visible: bool, capture_enabled: bool) {
        let Ok(mut st) = self.inner.lock() else {
            return;
        };
        st.rect = rect;
        st.visible = visible;
        st.capture_enabled = capture_enabled;
        if st.headless {
            return;
        }
        if !visible || !capture_enabled {
            #[cfg(target_os = "windows")]
            if let Some(cap) = st.win32.as_mut() {
                cap.pause();
            }
            st.status = BackdropStatus::Paused;
            st.latest = None;
            st.latest_rect = None;
        }
    }

    /// Polls for the latest cropped desktop backdrop frame (if live capture is active).
    /// Returns `None` when headless, paused, or capture failed (caller uses safe procedural fallback).
    pub fn poll_frame(&self) -> Option<BackdropFrame> {
        let Ok(mut st) = self.inner.lock() else {
            return None;
        };
        if st.headless
            || !st.visible
            || !st.capture_enabled
            || st.rect.width == 0
            || st.rect.height == 0
        {
            return None;
        }
        #[cfg(target_os = "windows")]
        {
            let rect = st.rect;
            let capturer = st
                .win32
                .get_or_insert_with(crate::desktop_win32::DxgiDesktopCapturer::new);
            match capturer.capture_region(rect) {
                Ok(Some(frame)) => {
                    st.status = BackdropStatus::LiveDesktopCapture {
                        monitor_name: capturer.active_output_name().to_owned(),
                    };
                    st.latest = Some(frame.clone());
                    st.latest_rect = Some(rect);
                    Some(frame)
                }
                Ok(None) => {
                    // Reuse the cached frame only when the window did not move/resize onto
                    // a different region (avoids showing stale pixels across monitor switches).
                    if st.latest_rect == Some(rect)
                        && let Some(prev) = &st.latest
                    {
                        return Some(prev.clone());
                    }
                    None
                }
                Err(reason) => {
                    st.status = BackdropStatus::ProceduralFallback { reason };
                    st.latest = None;
                    st.latest_rect = None;
                    None
                }
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }

    /// Lightweight live poll for `AppSpec::poll`: advances desktop capture if a new frame
    /// arrived and returns `true` only when `revision` changed, avoiding unnecessary redraws
    /// on a static desktop.
    pub fn poll_if_changed(&self, last_revision: &mut u64) -> bool {
        if let Some(frame) = self.poll_frame()
            && frame.revision != *last_revision
        {
            *last_revision = frame.revision;
            return true;
        }
        false
    }

    pub fn status(&self) -> BackdropStatus {
        self.inner
            .lock()
            .map(|st| st.status.clone())
            .unwrap_or(BackdropStatus::Paused)
    }
}

/// Generates a rich high-contrast Friday-style ambient desktop backdrop (warm amber/deep indigo
/// orbital arcs matching Friday's official guide wallpaper, or luminous pastel sky for Light theme)
/// so optical refraction, edge bending, dispersion, and luminance adaptation are clearly visible
/// in Headless PNG verification and safe fallback mode.
pub fn generate_procedural_backdrop(width: u32, height: u32, dark: bool) -> Vec<u8> {
    let w = width.max(1) as usize;
    let h = height.max(1) as usize;
    let mut out = vec![0u8; w * h * 4];
    let fw = w as f32;
    let fh = h as f32;

    for y in 0..h {
        let v = y as f32 / fh;
        for x in 0..w {
            let u = x as f32 / fw;
            let (mut r, mut g, mut b) = if dark {
                // Deep Friday Night studio gradient + warm amber bottom-left glow + cool cobalt top-right glow
                let base_r = 0.045 + 0.03 * u;
                let base_g = 0.052 + 0.04 * (1.0 - v);
                let base_b = 0.095 + 0.09 * u * (1.0 - v * 0.5);

                let d_amber = ((u - 0.14).powi(2) * 1.4 + (v - 0.88).powi(2)).sqrt();
                let amber = (-d_amber * d_amber * 4.2).exp();

                let d_cobalt = ((u - 0.86).powi(2) * 1.3 + (v - 0.18).powi(2)).sqrt();
                let cobalt = (-d_cobalt * d_cobalt * 3.8).exp();

                let d_teal = ((u - 0.52).powi(2) * 2.2 + (v - 0.52).powi(2) * 2.0).sqrt();
                let teal = (-d_teal * d_teal * 5.0).exp();

                // Crisp concentric studio rings so edge refraction & chromatic dispersion are unmistakable
                let ring_d = ((u - 0.12).powi(2) * 1.6 + (v - 0.92).powi(2)).sqrt();
                let ring = ((ring_d * 26.0).sin().abs().powf(24.0)) * 0.16;

                let r = base_r + amber * 0.58 + cobalt * 0.12 + teal * 0.06 + ring * 0.85;
                let g = base_g + amber * 0.28 + cobalt * 0.22 + teal * 0.20 + ring * 0.65;
                let b = base_b + amber * 0.08 + cobalt * 0.56 + teal * 0.28 + ring * 0.55;
                (r, g, b)
            } else {
                // Luminous airy studio wallpaper for Light theme Liquid Glass validation
                let base_r = 0.78 + 0.12 * (1.0 - u);
                let base_g = 0.84 + 0.09 * (1.0 - v);
                let base_b = 0.94 + 0.05 * u;

                let d_sky = ((u - 0.22).powi(2) + (v - 0.20).powi(2)).sqrt();
                let sky = (-d_sky * d_sky * 3.6).exp();
                let d_peach = ((u - 0.82).powi(2) + (v - 0.78).powi(2)).sqrt();
                let peach = (-d_peach * d_peach * 3.6).exp();
                let wave = (((u * 6.0 + v * 3.5).sin()) * 0.5 + 0.5).powf(4.0) * 0.10;

                let r = base_r - sky * 0.18 + peach * 0.16 + wave;
                let g = base_g - sky * 0.04 + peach * 0.04 + wave * 0.8;
                let b = base_b + sky * 0.06 - peach * 0.06 + wave * 0.6;
                (r, g, b)
            };

            r = r.clamp(0.0, 1.0);
            g = g.clamp(0.0, 1.0);
            b = b.clamp(0.0, 1.0);
            let idx = (y * w + x) * 4;
            out[idx] = (r * 255.0 + 0.5) as u8;
            out[idx + 1] = (g * 255.0 + 0.5) as u8;
            out[idx + 2] = (b * 255.0 + 0.5) as u8;
            out[idx + 3] = 255;
        }
    }
    out
}
