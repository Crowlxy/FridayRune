//! GitHub Releases updater. Network requests and staging run on one background worker.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use chrono::Local;
use friday_core::models::UpdateStatus;
use semver::Version;
use url::Url;

use crate::Wake;
use crate::update_feed::{Asset, Feed, Release, read_text};
use crate::update_http::validate_url;
use crate::update_install::{CURRENT_VERSION, launch_version, normalized_release, stage};
use crate::update_manifest::{AppVersion, EXE_NAME, MANIFEST_NAME, ReleaseManifest};

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;

const FIRST_DELAY: Duration = Duration::from_secs(30);
const CHECK_INTERVAL: Duration = Duration::from_secs(4 * 60 * 60);
const CHECKING: &str = "確認しています…";

struct State {
    status: UpdateStatus,
    ready: Option<PathBuf>,
    changed: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Option<Wake>,
}

impl Shared {
    fn begin(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.status.busy || state.ready.is_some() {
            return false;
        }
        state.status.busy = true;
        state.status.status_text = CHECKING.to_owned();
        state.changed = true;
        drop(state);
        self.wake();
        true
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state.lock().unwrap();
        change(&mut state);
        state.changed = true;
        drop(state);
        self.wake();
    }

    fn wake(&self) {
        if let Some(wake) = &self.wake {
            wake();
        }
    }
}

enum Request {
    Schedule(bool),
    Check { user_initiated: bool },
}

pub(super) struct UpdateService {
    shared: Arc<Shared>,
    commands: Option<Sender<Request>>,
    automatic: bool,
}

impl UpdateService {
    pub(super) fn new(automatic: bool, wake: Option<Wake>) -> Self {
        let mut service = Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    status: UpdateStatus {
                        current_version: CURRENT_VERSION.to_owned(),
                        status_text: if cfg!(debug_assertions) {
                            "開発版のため更新しません"
                        } else {
                            "まだ確認していません"
                        }
                        .to_owned(),
                        enabled: !cfg!(debug_assertions),
                        ..UpdateStatus::default()
                    },
                    ready: None,
                    changed: false,
                }),
                wake,
            }),
            commands: None,
            automatic: false,
        };
        service.set_automatic(automatic);
        service
    }

    pub(super) fn status(&self) -> UpdateStatus {
        self.shared.state.lock().unwrap().status.clone()
    }

    pub(super) fn poll(&self) -> bool {
        std::mem::take(&mut self.shared.state.lock().unwrap().changed)
    }

    pub(super) fn set_automatic(&mut self, enabled: bool) {
        let enabled = enabled && !cfg!(debug_assertions);
        if self.automatic != enabled {
            self.automatic = enabled;
            self.send(Request::Schedule(enabled));
        }
    }

    pub(super) fn check(&mut self, user_initiated: bool) {
        if (cfg!(test) || !cfg!(debug_assertions))
            && (user_initiated || self.automatic)
            && self.shared.begin()
        {
            self.send(Request::Check { user_initiated });
        }
    }

    pub(super) fn restart(&self) -> Result<(), String> {
        let ready = self.shared.state.lock().unwrap().ready.clone();
        launch_version(&ready.ok_or("用意できた更新はありません")?, &[])
    }

    fn send(&mut self, request: Request) {
        if let Err(error) = self.commands().and_then(|commands| {
            commands
                .send(request)
                .map_err(|_| std::io::Error::other("更新処理が終了しました"))
        }) {
            self.commands = None;
            self.shared.update(|state| {
                state.status.busy = false;
                state.status.status_text = format!("確認できません: {error}");
            });
        }
    }

    fn commands(&mut self) -> std::io::Result<&Sender<Request>> {
        if self.commands.is_none() {
            let (commands, requests) = mpsc::channel();
            let shared = Arc::clone(&self.shared);
            thread::Builder::new()
                .name("friday-update".to_owned())
                .spawn(move || worker(&requests, &shared))?;
            self.commands = Some(commands);
        }
        self.commands
            .as_ref()
            .ok_or_else(|| std::io::Error::other("更新処理を開始できません"))
    }
}

fn worker(requests: &Receiver<Request>, shared: &Shared) {
    let mut next_check: Option<Instant> = None;
    loop {
        let request = if let Some(next) = next_check {
            requests.recv_timeout(next.saturating_duration_since(Instant::now()))
        } else {
            requests.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match request {
            Ok(Request::Schedule(enabled)) => {
                next_check = enabled.then(|| Instant::now() + FIRST_DELAY);
            }
            Ok(Request::Check { user_initiated }) => perform_check(shared, user_initiated),
            Err(RecvTimeoutError::Timeout) => {
                next_check = Some(Instant::now() + CHECK_INTERVAL);
                if shared.begin() {
                    perform_check(shared, false);
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if shared.state.lock().unwrap().ready.is_some() {
            next_check = None;
        }
    }
}

struct Available {
    feed: Feed,
    version: AppVersion,
    manifest: ReleaseManifest,
    exe: Option<Asset>,
}

fn perform_check(shared: &Shared, user_initiated: bool) {
    let status = match check_release(shared) {
        Ok(None) => format!("最新です（{} に確認）", check_time()),
        Err(error) if user_initiated => format!("確認できません: {error}"),
        Err(_) => format!(
            "確認できませんでした（{}）。あとでまた試します",
            check_time()
        ),
        Ok(Some(available)) => {
            let display = available.manifest.display_version();
            shared
                .update(|state| state.status.status_text = format!("{display} を取得しています…"));
            let staged = available
                .exe
                .as_ref()
                .ok_or_else(|| "friday.exe が配布されていません".to_owned())
                .and_then(|exe| {
                    stage(
                        available.version,
                        &available.manifest,
                        &available.feed,
                        exe,
                        |percent| {
                            shared.update(|state| {
                                state.status.status_text =
                                    format!("{display} を取得しています… {percent}%");
                            });
                        },
                    )
                });
            match staged {
                Ok(directory) => {
                    shared.update(|state| {
                        state.ready = Some(directory);
                        state.status.ready_version = Some(available.version.to_string());
                        state.status.status_text =
                            format!("{display} を用意しました。再起動すると切り替わります");
                        state.status.busy = false;
                    });
                    return;
                }
                Err(error) => format!("{display} を用意できません: {error}"),
            }
        }
    };

    shared.update(|state| {
        state.status.status_text = status;
        state.status.busy = false;
    });
}

fn check_release(shared: &Shared) -> Result<Option<Available>, String> {
    let current = Version::parse(CURRENT_VERSION).map_err(|_| "現在の版番号を読めません")?;
    let mut feed = Feed::new()?;
    let Release {
        tag_name,
        html_url,
        body,
        assets,
    } = feed.latest()?;
    let (latest, version) = normalized_release(&tag_name)
        .ok_or_else(|| "GitHub のリリースの版番号を読めません".to_owned())?;
    shared.update(|state| {
        state.status.release_url =
            html_url.filter(|url| Url::parse(url).is_ok_and(|url| validate_url(&url).is_ok()));
        state.status.release_notes = body;
    });
    if latest.cmp_precedence(&current).is_le() {
        return Ok(None);
    }
    let manifest_asset = assets
        .iter()
        .find(|asset| asset.name == MANIFEST_NAME)
        .ok_or_else(|| format!("{version} の release.json を読めません"))?;
    let manifest = ReleaseManifest::parse(&read_text(feed.asset(manifest_asset)?)?)
        .filter(|manifest| AppVersion::parse(&manifest.version) == Some(version))
        .ok_or_else(|| format!("{version} の release.json を読めません"))?;
    let exe = assets.into_iter().find(|asset| asset.name == EXE_NAME);
    Ok(Some(Available {
        feed,
        version,
        manifest,
        exe,
    }))
}

fn check_time() -> String {
    Local::now().format("%-m/%-d %-H:%M").to_string()
}
