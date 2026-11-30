//! Windows Desktop-aware backdrop capture module.
//!
//! Safety & privacy contract:
//! - Window MUST set `WDA_EXCLUDEFROMCAPTURE` so Friday never recursively captures itself.
//! - Captured pixels stay strictly in transient memory / GPU textures; NEVER persisted or transmitted.
//! - Capture stops immediately when the window is hidden (`pause()`).
//! - Handles multi-monitor coordinates, DPI scaling, DRM/protected content gracefully, and GPU device loss.
//!
//! NOTE: Codex (`P1-GLASS-01`) will upgrade this module to full DXGI Desktop Duplication
//! (`IDXGIOutputDuplication` + D3D11 staging/shared texture) with full multi-monitor & device-lost recovery.

use crate::backdrop::{BackdropFrame, ScreenRect};

pub struct DxgiDesktopCapturer {
    output_name: String,
    active: bool,
    revision: u64,
}

impl Default for DxgiDesktopCapturer {
    fn default() -> Self {
        Self::new()
    }
}

impl DxgiDesktopCapturer {
    pub fn new() -> Self {
        Self {
            output_name: String::from("Uninitialized"),
            active: false,
            revision: 0,
        }
    }

    pub fn active_output_name(&self) -> &str {
        &self.output_name
    }

    pub fn pause(&mut self) {
        self.active = false;
    }

    pub fn capture_region(&mut self, _rect: ScreenRect) -> Result<Option<BackdropFrame>, String> {
        let _ = (self.active, self.revision);
        Err("DXGI Desktop Duplication 初期化待機中（P1-GLASS-01 実装予定）".to_owned())
    }
}
