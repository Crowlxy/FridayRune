use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};

use friday_core::services::FridayBackend;
use serde_json::json;
use sha2::{Digest, Sha256};

use super::*;
use crate::RealBackend;
use crate::paths::FridayPaths;

const CHILD_ENV: &str = "FRIDAY_UPDATE_TEST_CHILD";
const PAYLOAD: &[u8] = b"mock distribution executable";
const RELEASE: &str = "1234.5.6";
const LATEST: &str = "/mock/repos/Crowlxy/FridayRune/releases/latest";
const MANIFEST_ASSET: &str = "/mock/repos/Crowlxy/FridayRune/releases/assets/100";
const EXE_ASSET: &str = "/mock/repos/Crowlxy/FridayRune/releases/assets/101";

#[test]
fn stages_private_release_with_cross_host_redirect() {
    if std::env::var_os(CHILD_ENV).is_some() {
        run_client();
        return;
    }
    let root = crate::tests::temp_root("github-update");
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let port = server.local_addr().unwrap().port();
    let mut process = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "update::tests::stages_private_release_with_cross_host_redirect",
            "--nocapture",
        ])
        .env(CHILD_ENV, "1")
        .env("FRIDAY_INSTALL_ROOT", &root)
        .env(
            "FRIDAY_UPDATE_API_BASE",
            format!("http://127.0.0.1:{port}/mock"),
        )
        .env("FRIDAY_GITHUB_TOKEN", "mock-rejected-token")
        .env("GH_TOKEN", "mock-github-token")
        .env_remove("GITHUB_TOKEN")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let release = json!({
        "tag_name": format!("v{RELEASE}"),
        "html_url": "https://github.com/Crowlxy/FridayRune/releases/tag/test",
        "body": "変更点の本文",
        "assets": [{"id":101,"name":EXE_NAME}, {"id":100,"name":MANIFEST_NAME}]
    })
    .to_string();
    let manifest = json!({
        "version": RELEASE,
        "channel": "stable",
        "files": [{"path":EXE_NAME,"size":PAYLOAD.len(),"sha256":format!("{:x}", Sha256::digest(PAYLOAD))}]
    }).to_string();
    let steps: [MockStep<'_>; 7] = [
        (
            LATEST,
            None,
            "application/vnd.github+json",
            "404 Not Found",
            b"",
        ),
        (
            LATEST,
            Some("mock-rejected-token"),
            "application/vnd.github+json",
            "401 Unauthorized",
            b"",
        ),
        (
            LATEST,
            Some("mock-github-token"),
            "application/vnd.github+json",
            "200 OK",
            release.as_bytes(),
        ),
        (
            MANIFEST_ASSET,
            Some("mock-github-token"),
            "application/octet-stream",
            "302 Found",
            b"",
        ),
        (
            "/cdn/release.json",
            None,
            "application/octet-stream",
            "200 OK",
            manifest.as_bytes(),
        ),
        (
            EXE_ASSET,
            Some("mock-github-token"),
            "application/octet-stream",
            "302 Found",
            b"",
        ),
        (
            "/cdn/friday.exe?opaque=a%2Fb",
            None,
            "application/octet-stream",
            "200 OK",
            PAYLOAD,
        ),
    ];
    let served = serve(&server, port, &steps);
    if served.is_err() {
        let _ = process.kill();
    }
    let result = process.wait_with_output().unwrap();
    assert!(
        served.is_ok() && result.status.success(),
        "{served:?}\n{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    fs::remove_dir_all(root).unwrap();
}

fn run_client() {
    let root = PathBuf::from(std::env::var_os("FRIDAY_INSTALL_ROOT").unwrap());
    let mut backend =
        RealBackend::start_in(FridayPaths::from_root(root.join("test-profile")), false);
    if cfg!(debug_assertions) {
        assert_eq!(
            backend.update_status().status_text,
            "開発版のため更新しません"
        );
    }
    backend.check_for_updates(true);
    assert!(backend.poll_update());
    let deadline = Instant::now() + Duration::from_secs(10);
    while backend.update_status().busy && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(backend.poll_update());
    assert!(!backend.poll_update());
    let status = backend.update_status();
    assert!(!status.busy);
    assert_eq!(
        status.status_text,
        format!("{RELEASE} を用意しました。再起動すると切り替わります")
    );
    assert_eq!(status.ready_version.as_deref(), Some(RELEASE));
    assert_eq!(status.release_notes.as_deref(), Some("変更点の本文"));
    assert_eq!(
        status.release_url.as_deref(),
        Some("https://github.com/Crowlxy/FridayRune/releases/tag/test")
    );
    let target = root.join(format!("app-{RELEASE}"));
    assert_eq!(fs::read(target.join(EXE_NAME)).unwrap(), PAYLOAD);
    assert!(
        ReleaseManifest::parse(&fs::read_to_string(target.join(MANIFEST_NAME)).unwrap()).is_some()
    );
    assert!(!root.join(format!("app-{RELEASE}.partial")).exists());
}

#[test]
fn anonymous_release_resumes_partial_and_repairs_an_incomplete_target() {
    if std::env::var_os(CHILD_ENV).is_some() {
        run_client();
        return;
    }
    let root = crate::tests::temp_root("github-public-update");
    let partial = root.join(format!("app-{RELEASE}.partial"));
    let target = root.join(format!("app-{RELEASE}"));
    fs::create_dir(&partial).unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(partial.join(EXE_NAME), PAYLOAD).unwrap();
    fs::write(partial.join(MANIFEST_NAME), "old marker").unwrap();
    fs::write(partial.join("friday.exe.download"), "interrupted download").unwrap();
    fs::write(target.join(EXE_NAME), "bad payload").unwrap();
    fs::write(target.join(MANIFEST_NAME), "bad marker").unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let port = server.local_addr().unwrap().port();
    let mut process = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "update::tests::anonymous_release_resumes_partial_and_repairs_an_incomplete_target",
        ])
        .env(CHILD_ENV, "1")
        .env("FRIDAY_INSTALL_ROOT", &root)
        .env(
            "FRIDAY_UPDATE_API_BASE",
            format!("http://127.0.0.1:{port}/mock"),
        )
        .env_remove("FRIDAY_GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let release = json!({
        "tag_name": format!("v{RELEASE}"),
        "html_url": "https://github.com/Crowlxy/FridayRune/releases/tag/test",
        "body": "変更点の本文",
        "assets": [{"id":101,"name":EXE_NAME}, {"id":100,"name":MANIFEST_NAME}]
    })
    .to_string();
    let generated = make_manifest_fixture(&root);
    let steps = [
        (
            LATEST,
            None,
            "application/vnd.github+json",
            "200 OK",
            release.as_bytes(),
        ),
        (
            MANIFEST_ASSET,
            None,
            "application/octet-stream",
            "200 OK",
            generated.as_slice(),
        ),
    ];
    let served = serve(&server, port, &steps);
    if served.is_err() {
        let _ = process.kill();
    }
    let result = process.wait_with_output().unwrap();
    assert!(
        served.is_ok() && result.status.success(),
        "{served:?}\n{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(!target.join("friday.exe.download").exists());
    assert!(!root.join(".update.lock").exists());
    fs::remove_dir_all(root).unwrap();
}

fn make_manifest_fixture(root: &std::path::Path) -> Vec<u8> {
    let exe = root.join(EXE_NAME);
    fs::write(&exe, PAYLOAD).unwrap();
    let manifest = crate::make_release_manifest(&exe, RELEASE).unwrap();
    let bytes = fs::read(manifest).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["files"][0]["size"], PAYLOAD.len());
    assert_eq!(
        json["files"][0]["sha256"],
        format!("{:x}", Sha256::digest(PAYLOAD))
    );
    bytes
}

type MockStep<'a> = (&'a str, Option<&'a str>, &'a str, &'a str, &'a [u8]);

fn serve(server: &TcpListener, port: u16, steps: &[MockStep<'_>]) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(20);
    for (path, token, accept, status, body) in steps {
        let mut stream =
            accept_until(server, deadline).map_err(|error| format!("{path}: {error}"))?;
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .map_err(|error| error.to_string())?;
        let (request, headers) = read_request(&stream).map_err(|error| error.to_string())?;
        let expected = format!("GET {path} HTTP/1.1");
        if request != expected {
            return Err(format!("expected {expected}, got {request}"));
        }
        if headers.get("authorization").map(String::as_str)
            != token.map(|token| format!("Bearer {token}")).as_deref()
            || headers.get("accept").map(String::as_str) != Some(*accept)
            || headers.get("user-agent").map(String::as_str)
                != Some(concat!("Friday-Updater/", env!("CARGO_PKG_VERSION")))
            || headers.get("x-github-api-version").map(String::as_str) != Some("2022-11-28")
        {
            return Err(format!("unexpected headers for {path}"));
        }
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        )
        .map_err(|error| error.to_string())?;
        if *status == "302 Found" {
            let target = if *path == MANIFEST_ASSET {
                "/cdn/release.json"
            } else {
                "/cdn/friday.exe?opaque=a%2Fb"
            };
            write!(stream, "Location: http://localhost:{port}{target}\r\n")
                .map_err(|error| error.to_string())?;
        }
        stream
            .write_all(b"\r\n")
            .and_then(|()| stream.write_all(body))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn accept_until(server: &TcpListener, deadline: Instant) -> std::io::Result<TcpStream> {
    loop {
        match server.accept() {
            Ok((stream, _)) => return Ok(stream),
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error),
        }
    }
}

fn read_request(
    stream: &TcpStream,
) -> std::io::Result<(String, std::collections::HashMap<String, String>)> {
    let mut input = BufReader::new(stream);
    let mut request = String::new();
    input.read_line(&mut request)?;
    let mut headers = std::collections::HashMap::new();
    let mut line = String::new();
    while input.read_line(&mut line)? > 0 && !line.trim().is_empty() {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
        }
        line.clear();
    }
    Ok((request.trim_end().to_owned(), headers))
}
