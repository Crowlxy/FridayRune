use std::env;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;
use url::Url;

use crate::update_http::{BINARY, Http, JSON, Response, loopback, validate_url};

const DEFAULT_API_BASE: &str = "https://api.github.com";
const REPO_PATH: &str = "repos/Crowlxy/FridayRune";
const MAX_TEXT_BYTES: usize = 8 * 1024 * 1024;
const MAX_CREDENTIAL_BYTES: usize = 8 * 1024;

#[derive(Deserialize)]
pub(super) struct Release {
    pub(super) tag_name: String,
    pub(super) html_url: Option<String>,
    pub(super) body: Option<String>,
    pub(super) assets: Vec<Asset>,
}

#[derive(Deserialize)]
pub(super) struct Asset {
    id: u64,
    pub(super) name: String,
    browser_download_url: Option<String>,
}

pub(super) struct Feed {
    base: Url,
    http: Http,
    token: Option<String>,
}

impl Feed {
    pub(super) fn new() -> Result<Self, String> {
        let value = env::var("FRIDAY_UPDATE_API_BASE").unwrap_or_else(|_| DEFAULT_API_BASE.into());
        let mut base =
            Url::parse(&value).map_err(|_| "更新サーバーの URL を読めません".to_owned())?;
        validate_url(&base)?;
        if base.query().is_some() || base.fragment().is_some() {
            return Err("更新サーバーの URL を読めません".to_owned());
        }
        if !base.path().ends_with('/') {
            base.path_segments_mut()
                .map_err(|_| "更新サーバーの URL を読めません".to_owned())?
                .push("");
        }
        let http = Http::new(&base)?;
        Ok(Self {
            base,
            http,
            token: None,
        })
    }

    fn endpoint(&self, path: &str) -> Result<Url, String> {
        self.base
            .join(&format!("{REPO_PATH}/{path}"))
            .map_err(|_| "更新サーバーの URL を読めません".to_owned())
    }

    pub(super) fn latest(&mut self) -> Result<Release, String> {
        let url = self.endpoint("releases/latest")?;
        let response = self.http.get(&url, JSON, None)?;
        let can_authenticate = self.base.origin()
            == Url::parse(DEFAULT_API_BASE)
                .map_err(|_| "更新サーバーの URL を読めません")?
                .origin()
            || cfg!(test) && loopback(&self.base);
        if !can_authenticate || !auth_failure(response.status) {
            return parse_release(response);
        }
        let mut status = response.status;
        drop(response);
        let candidates = ["FRIDAY_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"]
            .into_iter()
            .filter_map(|key| env::var(key).ok().and_then(clean_token))
            .chain(
                std::iter::once_with(|| {
                    if cfg!(test) && loopback(&self.base) {
                        None
                    } else {
                        git_credential()
                    }
                })
                .flatten(),
            );
        for candidate in candidates {
            let response = self.http.get(&url, JSON, Some(&candidate))?;
            status = response.status;
            if !auth_failure(status) {
                let release = parse_release(response)?;
                self.token = Some(candidate);
                return Ok(release);
            }
        }
        Err(format!(
            "GitHub のリリースを取得できません（HTTP {status}）。FRIDAY_GITHUB_TOKEN または GitHub の資格情報を確認してください"
        ))
    }

    pub(super) fn asset(&self, asset: &Asset) -> Result<Response<'_>, String> {
        let path = self.endpoint(&format!("releases/assets/{}", asset.id))?;
        let url = if self.token.is_none() {
            asset
                .browser_download_url
                .as_deref()
                .and_then(|url| {
                    let url = Url::parse(url).ok()?;
                    let trusted = (self.base.host_str() == Some("api.github.com")
                        && url.host_str() == Some("github.com"))
                        || (cfg!(test) && url.origin() == self.base.origin());
                    (trusted && validate_url(&url).is_ok()).then_some(url)
                })
                .unwrap_or(path)
        } else {
            path
        };
        let response = self.http.get(&url, BINARY, self.token.as_deref())?;
        require_success(response, &asset.name)
    }
}

fn auth_failure(status: u32) -> bool {
    matches!(status, 401 | 403 | 404)
}

fn require_success<'a>(response: Response<'a>, name: &str) -> Result<Response<'a>, String> {
    if (200..300).contains(&response.status) {
        Ok(response)
    } else {
        Err(format!(
            "{name} を取得できません（HTTP {}）",
            response.status
        ))
    }
}

fn parse_release(response: Response<'_>) -> Result<Release, String> {
    let text = read_text(require_success(response, "GitHub のリリース")?)?;
    serde_json::from_str(&text).map_err(|_| "GitHub のリリース情報を読めません".to_owned())
}

pub(super) fn read_text(input: impl Read) -> Result<String, String> {
    let mut data = Vec::new();
    input
        .take(MAX_TEXT_BYTES as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| "更新の定義を読み込めません".to_owned())?;
    if data.len() > MAX_TEXT_BYTES {
        return Err("更新の定義が大きすぎます".to_owned());
    }
    let data = String::from_utf8(data).map_err(|_| "更新の定義を読めません".to_owned())?;
    if let Some(text) = data.strip_prefix('\u{feff}') {
        Ok(text.to_owned())
    } else {
        Ok(data)
    }
}

fn clean_token(token: String) -> Option<String> {
    let trimmed = token.trim();
    (!trimmed.is_empty()
        && trimmed.len() <= MAX_CREDENTIAL_BYTES
        && trimmed.bytes().all(|byte| byte.is_ascii_graphic()))
    .then(|| trimmed.to_owned())
}

fn git_credential() -> Option<String> {
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut child = Command::new("git")
        .args([
            "-c",
            "core.askPass=",
            "-c",
            "credential.interactive=false",
            "credential",
            "fill",
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "0")
        .env("GCM_TRACE", "0")
        .env("GCM_TRACE_SECRETS", "0")
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let output = (|| {
        child
            .stdin
            .take()?
            .write_all(b"protocol=https\nhost=github.com\n\n")
            .ok()?;
        let stdout = child.stdout.take()?;
        let (tx, rx) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("friday-credential-output".into())
            .spawn(move || {
                let mut output = String::new();
                let read = stdout
                    .take(MAX_CREDENTIAL_BYTES as u64 + 1)
                    .read_to_string(&mut output);
                let _ = tx.send(
                    read.ok()
                        .filter(|&size| size <= MAX_CREDENTIAL_BYTES)
                        .map(|_| output),
                );
            })
            .ok()?;
        let output = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok()??;
        loop {
            if let Some(status) = child.try_wait().ok()? {
                return status.success().then_some(output);
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(20));
        }
    })();
    if output.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    output?
        .lines()
        .find_map(|line| line.strip_prefix("password="))
        .and_then(|token| clean_token(token.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_capped_at_eight_mib() {
        let data = std::io::repeat(b'a').take(MAX_TEXT_BYTES as u64);
        assert_eq!(read_text(data).unwrap().len(), MAX_TEXT_BYTES);
        let data = std::io::repeat(b'a').take(MAX_TEXT_BYTES as u64 + 1);
        assert_eq!(read_text(data), Err("更新の定義が大きすぎます".into()));
    }
}
