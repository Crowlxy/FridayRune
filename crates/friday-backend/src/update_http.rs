//! Synchronous WinHTTP transport for the updater's background thread.

use std::ffi::c_void;
use std::io::{self, Read};
use std::ptr::{null, null_mut};

use url::{Host, Position, Url};
use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY,
    WINHTTP_DISABLE_AUTHENTICATION, WINHTTP_DISABLE_COOKIES, WINHTTP_DISABLE_REDIRECTS,
    WINHTTP_FLAG_ESCAPE_DISABLE, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_DISABLE_FEATURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts,
};

const USER_AGENT: &str = concat!("Friday-Updater/", env!("CARGO_PKG_VERSION"));
pub(super) const JSON: &str = "application/vnd.github+json";
pub(super) const BINARY: &str = "application/octet-stream";

pub(super) fn loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

pub(super) fn validate_url(url: &Url) -> Result<(), String> {
    if url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || !(url.scheme() == "https" || cfg!(test) && url.scheme() == "http" && loopback(url))
    {
        return Err("更新の URL には HTTPS が必要です".to_owned());
    }
    Ok(())
}

struct Handle(*mut c_void);

impl Handle {
    fn new(handle: *mut c_void) -> Result<Self, String> {
        if handle.is_null() {
            Err(network_error())
        } else {
            Ok(Self(handle))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: Each Handle owns exactly one live WinHTTP handle.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

pub(super) struct Http(Handle);

impl Http {
    pub(super) fn new(base: &Url) -> Result<Self, String> {
        validate_url(base)?;
        let agent = wide(USER_AGENT);
        let access = if cfg!(test) && loopback(base) {
            WINHTTP_ACCESS_TYPE_NO_PROXY
        } else {
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
        };
        // SAFETY: The agent is NUL-terminated and this uses the synchronous session API.
        let session =
            Handle::new(unsafe { WinHttpOpen(agent.as_ptr(), access, null(), null(), 0) })?;
        // SAFETY: session owns the live WinHTTP session handle.
        check(unsafe { WinHttpSetTimeouts(session.0, 10_000, 15_000, 30_000, 30_000) })?;
        Ok(Self(session))
    }

    pub(super) fn get(
        &self,
        start: &Url,
        accept: &str,
        mut token: Option<&str>,
    ) -> Result<Response<'_>, String> {
        let mut url = start.clone();
        for _ in 0..=5 {
            validate_url(&url)?;
            let response = self.request(&url, accept, token)?;
            if !matches!(response.status, 301 | 302 | 303 | 307 | 308) {
                return Ok(response);
            }
            let target = url
                .join(&response.location()?)
                .map_err(|_| "更新のリダイレクト先を読めません".to_owned())?;
            validate_url(&target)?;
            if target.origin() != url.origin() {
                token = None;
            }
            url = target;
        }
        Err("更新のリダイレクトが多すぎます".to_owned())
    }

    fn request(
        &self,
        url: &Url,
        accept: &str,
        token: Option<&str>,
    ) -> Result<Response<'_>, String> {
        let server = wide(url.host_str().unwrap_or_default());
        let port = url.port_or_known_default().unwrap_or(443);
        let resource = wide(&url[Position::BeforePath..Position::AfterQuery]);
        let verb = wide("GET");
        let secure = if url.scheme() == "https" {
            WINHTTP_FLAG_SECURE
        } else {
            0
        };
        // SAFETY: The session is live and server is a NUL-terminated host string.
        let connection =
            Handle::new(unsafe { WinHttpConnect(self.0.0, server.as_ptr(), port, 0) })?;
        // SAFETY: The connection is live, both strings are NUL-terminated, and only
        // optional parameters are null. The resource was already encoded by Url.
        let request = Handle::new(unsafe {
            WinHttpOpenRequest(
                connection.0,
                verb.as_ptr(),
                resource.as_ptr(),
                null(),
                null(),
                null(),
                secure | WINHTTP_FLAG_ESCAPE_DISABLE,
            )
        })?;
        let disabled =
            WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION;
        // SAFETY: The live request has not been sent. The buffer contains one DWORD.
        check(unsafe {
            WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_DISABLE_FEATURE,
                (&raw const disabled).cast(),
                size_of::<u32>() as u32,
            )
        })?;
        let mut headers = format!("Accept: {accept}\r\nX-GitHub-Api-Version: 2022-11-28\r\n");
        if let Some(token) = token {
            headers.push_str("Authorization: Bearer ");
            headers.push_str(token);
            headers.push_str("\r\n");
        }
        let headers = wide(&headers);
        // SAFETY: headers are NUL-terminated, the request is live, and GET has an empty body.
        check(unsafe {
            WinHttpSendRequest(request.0, headers.as_ptr(), u32::MAX, null(), 0, 0, 0)
        })?;
        // SAFETY: WinHttpSendRequest succeeded and the reserved pointer is null.
        check(unsafe { WinHttpReceiveResponse(request.0, null_mut()) })?;

        let mut status = 0u32;
        let mut length = size_of::<u32>() as u32;
        // SAFETY: A numeric query writes exactly one DWORD to status.
        check(unsafe {
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&raw mut status).cast(),
                &mut length,
                null_mut(),
            )
        })?;
        Ok(Response {
            request,
            _connection: connection,
            _session: self,
            status,
        })
    }
}

pub(super) struct Response<'a> {
    request: Handle,
    _connection: Handle,
    _session: &'a Http,
    pub(super) status: u32,
}

impl Response<'_> {
    fn location(&self) -> Result<String, String> {
        let mut buffer = vec![0u16; 16 * 1024];
        let mut bytes = (buffer.len() * size_of::<u16>()) as u32;
        // SAFETY: buffer is writable for bytes bytes and request has received its headers.
        check(unsafe {
            WinHttpQueryHeaders(
                self.request.0,
                WINHTTP_QUERY_LOCATION,
                null(),
                buffer.as_mut_ptr().cast(),
                &mut bytes,
                null_mut(),
            )
        })?;
        buffer.truncate(bytes as usize / size_of::<u16>());
        String::from_utf16(&buffer).map_err(|_| "更新のリダイレクト先を読めません".to_owned())
    }
}

impl Read for Response<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let mut read = 0u32;
        let len = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        // SAFETY: The request is live and both output buffers are writable for their stated sizes.
        let ok =
            unsafe { WinHttpReadData(self.request.0, buffer.as_mut_ptr().cast(), len, &mut read) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(read as usize)
    }
}

fn check(ok: i32) -> Result<(), String> {
    if ok == 0 {
        Err(network_error())
    } else {
        Ok(())
    }
}

fn network_error() -> String {
    let code = io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or_default();
    format!("更新サーバーとの通信に失敗しました（エラー {code}）")
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
