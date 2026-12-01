//! A minimal HTTPS GET through WinHTTP, which uses the system's TLS and proxy
//! settings. Only the update check uses it, in its own short-lived process.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Networking::WinHttp::*;

use crate::wide;

pub struct Response {
    pub status: u32,
    /// The `Location` header, when redirects are not followed.
    pub location: Option<String>,
    pub body: Vec<u8>,
}

/// Closes a WinHTTP handle when dropped.
struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void, what: &str) -> Result<Self, String> {
        if raw.is_null() {
            Err(failed(what))
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle WinHTTP gave us, closed once.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// "`what` failed", with the thread's last Win32 error.
fn failed(what: &str) -> String {
    // SAFETY: no arguments.
    let error = unsafe { GetLastError() };
    format!("{what} failed (error {error})")
}

fn check(ok: i32, what: &str) -> Result<(), String> {
    if ok != 0 { Ok(()) } else { Err(failed(what)) }
}

/// GETs `https://{host}{path}`. Redirects (also to other hosts, never from
/// HTTPS to HTTP) are followed only when `follow_redirects` is set. A body
/// longer than `limit` bytes is an error.
pub fn get(
    host: &str,
    path: &str,
    follow_redirects: bool,
    limit: usize,
) -> Result<Response, String> {
    // SAFETY: every pointer passed below is valid for its call; the handles
    // are closed by `Handle` in reverse order of creation.
    unsafe {
        let session = Handle::new(
            WinHttpOpen(
                wide("Zirkshot").as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            ),
            "WinHttpOpen",
        )?;
        WinHttpSetTimeouts(session.0, 15_000, 15_000, 15_000, 30_000);
        let connection = Handle::new(
            WinHttpConnect(
                session.0,
                wide(host).as_ptr(),
                INTERNET_DEFAULT_HTTPS_PORT,
                0,
            ),
            "WinHttpConnect",
        )?;
        let request = Handle::new(
            WinHttpOpenRequest(
                connection.0,
                wide("GET").as_ptr(),
                wide(path).as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            ),
            "WinHttpOpenRequest",
        )?;
        if !follow_redirects {
            let policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
            check(
                WinHttpSetOption(
                    request.0,
                    WINHTTP_OPTION_REDIRECT_POLICY,
                    &policy as *const u32 as *const c_void,
                    size_of::<u32>() as u32,
                ),
                "WinHttpSetOption",
            )?;
        }
        check(
            WinHttpSendRequest(request.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0),
            "Sending the request",
        )?;
        check(
            WinHttpReceiveResponse(request.0, std::ptr::null_mut()),
            "Receiving the response",
        )?;

        let mut status: u32 = 0;
        let mut size = size_of::<u32>() as u32;
        check(
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                &mut status as *mut u32 as *mut c_void,
                &mut size,
                std::ptr::null_mut(),
            ),
            "Reading the status",
        )?;

        let location = header(request.0, WINHTTP_QUERY_LOCATION);

        let mut body = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let mut read: u32 = 0;
            check(
                WinHttpReadData(
                    request.0,
                    chunk.as_mut_ptr() as *mut c_void,
                    chunk.len() as u32,
                    &mut read,
                ),
                "Reading the response",
            )?;
            if read == 0 {
                break;
            }
            if body.len() + read as usize > limit {
                return Err(format!("The response is larger than {limit} bytes"));
            }
            body.extend_from_slice(&chunk[..read as usize]);
        }
        Ok(Response {
            status,
            location,
            body,
        })
    }
}

/// One response header as text, or `None` when it is absent.
///
/// # Safety
/// `request` must be a WinHTTP request handle whose response was received.
unsafe fn header(request: *mut c_void, query: u32) -> Option<String> {
    let mut size: u32 = 0;
    // SAFETY: asking for the size only; WinHTTP fails with
    // ERROR_INSUFFICIENT_BUFFER and sets `size` in bytes.
    unsafe {
        WinHttpQueryHeaders(
            request,
            query,
            std::ptr::null(),
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
        );
    }
    if size == 0 {
        return None;
    }
    let mut buffer = vec![0u16; size as usize / 2 + 1];
    // SAFETY: `buffer` holds at least `size` bytes.
    let ok = unsafe {
        WinHttpQueryHeaders(
            request,
            query,
            std::ptr::null(),
            buffer.as_mut_ptr() as *mut c_void,
            &mut size,
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then(|| String::from_utf16_lossy(&buffer[..size as usize / 2]))
}
