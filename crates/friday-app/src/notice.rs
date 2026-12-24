//! Notices (C# `NoticeWindow`, ADR-0034, audit M24): a small brand toast at the bottom right of
//! the work area for startup warnings and updates. It never takes the focus, closes on a click,
//! and stays while the pointer is over it. The overlay has no window or GPU surface until the
//! first notice (`release_gpu_when_hidden`), so it costs nothing while unused.

use std::sync::OnceLock;
use std::time::Duration;

use rune::{
    Align, App, Color, Cx, El, OverlayHandle, OverlayOptions, OverlaySpec, RendererKind,
    ScreenEdge, TextStyle, col, el, row, text,
};

use friday_ui::FridayUiState;

use crate::deadline_timer::DeadlineTimer;

/// C# `NoticeKind`: picks the face.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NoticeKind {
    #[default]
    Info,
    Done,
    Update,
    Warning,
    Error,
}

impl NoticeKind {
    fn face(self) -> &'static str {
        match self {
            Self::Info => ":(",
            Self::Done => ":D",
            Self::Update => ":o",
            Self::Warning => ":!",
            Self::Error => ":x",
        }
    }
}

/// What the bracket button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeAction {
    /// 「再起動して更新」 (C# `RestartToUpdate`).
    RestartToUpdate,
}

#[derive(Default)]
pub struct NoticeState {
    title: String,
    message: String,
    kind: NoticeKind,
    action: Option<(String, NoticeAction)>,
    generation: u64,
    pointer_over: bool,
}

/// C# `NoticeWindow.Duration` / `LongDuration`.
const DURATION: Duration = Duration::from_secs(6);
const LONG_DURATION: Duration = Duration::from_secs(10);
/// C# `BrandNoticeWidth`.
const WIDTH: f32 = 364.0;
const MARGIN: f32 = 12.0;

// Brand toast colours (linear): #202124, ink #FAF9F5, muted ink at 0x8F alpha.
const TOAST: Color = Color {
    r: 0.014_444,
    g: 0.015_209,
    b: 0.017_642,
    a: 1.0,
};
const INK: Color = Color {
    r: 0.955_973,
    g: 0.947_307,
    b: 0.913_099,
    a: 1.0,
};
const MUTED: Color = Color {
    r: 0.955_973,
    g: 0.947_307,
    b: 0.913_099,
    a: 0.56,
};

static HANDLE: OnceLock<OverlayHandle<NoticeState>> = OnceLock::new();

/// Registers the (hidden, windowless) notice overlay on the app. Call once while building it.
pub fn register(app: &mut App<FridayUiState>) {
    let spec = OverlaySpec::new("Friday 通知", (WIDTH, 96.0), view)
        .edge(ScreenEdge::Bottom)
        .margin(MARGIN)
        .align(Align::End)
        .inset(MARGIN)
        .interactive(true)
        .options(OverlayOptions::default())
        .fit_content_height()
        .max_size((WIDTH, 260.0))
        // Flat fills, text and glyphs only: Rune's CPU painter draws it through a layered window,
        // so a notice (often the hotkey warning at startup) never creates a D3D12 device, which
        // alone costs ~125 MB of commit on the resident tray process.
        .renderer(RendererKind::Cpu)
        .release_gpu_when_hidden();
    let handle = app.overlay(spec, NoticeState::default());
    let _ = HANDLE.set(handle);
}

/// C# `NoticeWindow.Show`: replaces any notice on screen and hides itself after 6 s (10 s for a
/// warning, an error or a notice with a button), unless the pointer is over it then.
pub fn show(title: &str, message: &str, kind: NoticeKind, action: Option<(&str, NoticeAction)>) {
    friday_backend::app_log::info(&format!("通知: {title}: {message}"));
    let Some(handle) = HANDLE.get() else {
        return;
    };
    let title = title.to_owned();
    let message = message.to_owned();
    let action = action.map(|(label, action)| (label.to_owned(), action));
    let duration = if matches!(kind, NoticeKind::Warning | NoticeKind::Error) || action.is_some() {
        LONG_DURATION
    } else {
        DURATION
    };
    handle.update(move |s, _| {
        s.title = title;
        s.message = message;
        s.kind = kind;
        s.action = action;
        s.generation += 1;
        s.pointer_over = false;
        schedule_hide(s.generation, duration);
    });
    handle.show();
    handle.after_committed(|_, _, _| {
        #[cfg(windows)]
        crate::activation::strip_overlay_appwindow("Friday 通知");
    });
}

/// The notice's one timer thread (audit M03): every show moves its deadline.
static HIDE_TIMER: DeadlineTimer = DeadlineTimer::new("friday-notice", hide_if_current);

fn schedule_hide(generation: u64, after: Duration) {
    HIDE_TIMER.schedule(after, generation);
}

fn hide_if_current(generation: u64) {
    let Some(handle) = HANDLE.get() else {
        return;
    };
    let hide = handle.clone();
    handle.update(move |s, _| {
        if s.generation != generation {
            return;
        }
        if s.pointer_over {
            // C#: the notice stays while the pointer is over it; look again shortly.
            schedule_hide(generation, Duration::from_secs(2));
        } else {
            hide.hide();
        }
    });
}

fn dismiss(s: &mut NoticeState) {
    s.generation += 1;
    s.pointer_over = false;
    if let Some(handle) = HANDLE.get() {
        handle.hide();
    }
}

fn run(action: NoticeAction) {
    match action {
        NoticeAction::RestartToUpdate => crate::restart_to_update_from_notice(),
    }
}

fn view(s: &NoticeState, _cx: &mut Cx<NoticeState>) -> El {
    let mut texts = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(
            text(s.title.as_str())
                .w_full()
                .wrap()
                .font(TextStyle::new(14.0, 700.0).lh(19.0))
                .color(INK),
        )
        .child(
            // `wrap_anywhere`: a long path breaks inside instead of running past the edge.
            text(s.message.as_str())
                .w_full()
                .wrap_anywhere()
                .max_lines(4)
                .font(TextStyle::new(13.0, 400.0).lh(18.0))
                .color(MUTED),
        );
    if let Some((label, action)) = &s.action {
        let action = *action;
        texts = texts.child(
            el().key("notice-action")
                .role("button")
                .label(label.as_str())
                .mt(8.0)
                .on_press(move |s: &mut NoticeState| {
                    dismiss(s);
                    run(action);
                })
                .child(
                    text(format!("[ {label} ]"))
                        .font(TextStyle::new(13.0, 700.0).lh(18.0))
                        .color(INK),
                ),
        );
    }
    row()
        .key("notice")
        .role("status")
        .label(s.title.as_str())
        .w(WIDTH)
        .px(16.0)
        .py(14.0)
        .gap(14.0)
        .fill(TOAST)
        .radius(8.0)
        .on_hover_change(|s: &mut NoticeState, inside, _| s.pointer_over = inside)
        .on_press(dismiss)
        .child(
            text(s.kind.face())
                .font(TextStyle::new(22.0, 700.0).lh(28.0))
                .color(INK),
        )
        .child(texts)
}
