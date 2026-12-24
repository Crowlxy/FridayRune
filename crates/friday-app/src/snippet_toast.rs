//! Non-activating confirmation for a successful keyword expansion.

use std::sync::OnceLock;
use std::time::Duration;

use rune::{
    Align, App, ContentSizing, Cx, DisplayTarget, El, OverlayHandle, OverlayOptions, OverlaySpec,
    RendererKind, ScreenEdge, TextStyle, el, row, text,
};

use friday_core::settings::{DarkPalette, FridaySettings, LightPalette, ThemeMode};
use friday_ui::tokens::{FridayTheme, dim, fixed};
use friday_ui::{FridayUiState, glyphs, widgets::glyph};

use crate::deadline_timer::DeadlineTimer;

#[derive(Default)]
struct Toast {
    message: String,
    theme: ThemeMode,
    dark_palette: DarkPalette,
    light_palette: LightPalette,
    scale: f32,
    generation: u64,
}

static HANDLE: OnceLock<OverlayHandle<Toast>> = OnceLock::new();
/// The toast's one timer thread (audit M03): every expansion moves its deadline.
static HIDE_TIMER: DeadlineTimer = DeadlineTimer::new("friday-snippet-toast", hide_if_current);

fn hide_if_current(generation: u64) {
    let Some(handle) = HANDLE.get() else {
        return;
    };
    let hide = handle.clone();
    handle.update_if(move |s, _| {
        if s.generation == generation {
            hide.hide();
        }
        false
    });
}

pub fn register(app: &mut App<FridayUiState>) {
    let spec = OverlaySpec::new("Friday スニペット", (0.0, 0.0), view)
        .edge(ScreenEdge::Bottom)
        .margin(80.0)
        .align(Align::Center)
        .interactive(false)
        .options(OverlayOptions {
            display: DisplayTarget::UnderPointer,
            ..Default::default()
        })
        .sizing(ContentSizing::Fit)
        // Flat fill, text and a glyph: drawn by Rune's CPU painter, so an expansion while the
        // palette was never shown creates no D3D12 device (~125 MB of commit).
        .renderer(RendererKind::Cpu)
        .release_gpu_when_hidden();
    let _ = HANDLE.set(app.overlay(spec, Toast::default()));
}

pub fn show(name: &str, settings: &FridaySettings) {
    let Some(handle) = HANDLE.get() else {
        return;
    };
    let message = format!("「{name}」を展開しました");
    let (theme, dark_palette, light_palette) = (
        settings.theme,
        settings.dark_palette,
        settings.light_palette,
    );
    let scale = settings.interface_size.scale();
    let timer = handle.clone();
    handle.update(move |s, _| {
        s.message = message;
        s.theme = theme;
        s.dark_palette = dark_palette;
        s.light_palette = light_palette;
        s.scale = scale;
        s.generation += 1;
        let generation = s.generation;
        // Resolve the cursor's display again even when replacing a visible toast.
        timer.set_display(DisplayTarget::UnderPointer);
        timer.show();
        timer.after_committed(|_, _, _| {
            #[cfg(windows)]
            crate::activation::strip_overlay_appwindow("Friday スニペット");
        });
        HIDE_TIMER.schedule(Duration::from_millis(1500), generation);
    });
}

fn view(s: &Toast, cx: &mut Cx<Toast>) -> El {
    let dark = match s.theme {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => cx.system_dark(),
    };
    let theme = FridayTheme::resolve(dark, s.dark_palette, s.light_palette);
    let scale = s.scale;
    // Match the palette HUD's opaque surface. Rune's Windows Acrylic requires foreground focus.
    el().child(
        row()
            .role("status")
            .label(s.message.as_str())
            .max_w(420.0 * scale)
            .px(14.0 * scale)
            .py(8.0 * scale)
            .gap(8.0 * scale)
            .center_y()
            .radius(dim::RADIUS_HUD * scale)
            .continuous_corners()
            .fill(theme.menu_surface.alpha(1.0))
            .border(1.0, theme.card_stroke)
            .child(
                text(s.message.as_str())
                    .shrink()
                    .min_w(0.0)
                    .truncate()
                    .font(TextStyle::new(14.0 * scale, 500.0).lh(18.0 * scale))
                    .color(theme.text_primary),
            )
            .child(glyph(glyphs::SUCCESS, 16.0 * scale, fixed::SUCCESS)),
    )
}
