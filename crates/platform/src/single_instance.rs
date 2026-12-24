//! Single-instance desktop coordinator with local IPC deep-link handoff and window focusing.
//!
//! On Windows, acquires a named local mutex (`Local\EcclesiaTube.SingleInstance.<id>`) and serves
//! a local-only named pipe (`\\.\pipe\EcclesiaTube.Ipc.<id>`). When a second instance starts (for
//! example via an `ecclesiatube://` protocol launch), it forwards its launch arguments to the
//! running primary instance and exits cleanly.

use std::sync::mpsc::Receiver;

use serde::{Deserialize, Serialize};

use crate::PlatformError;
use crate::app_icon_sync::APP_USER_MODEL_ID;

/// Maximum serialized IPC payload accepted from a secondary instance (`64 KiB`).
const MAX_IPC_MESSAGE_BYTES: usize = 64 * 1024;

/// Configuration identifying a single-instance desktop coordination group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SingleInstanceConfig {
    /// Stable application instance identifier (defaults to `com.ecclesiasoft.ecclesiatube`).
    pub instance_id: String,
}

impl Default for SingleInstanceConfig {
    fn default() -> Self {
        Self {
            instance_id: APP_USER_MODEL_ID.to_owned(),
        }
    }
}

/// Message forwarded from a secondary launch into the primary running desktop process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomingInstanceMessage {
    /// Whether the running window should be restored and focused.
    pub focus: bool,
    /// Raw command-line arguments or deep-link URLs supplied to the secondary launch.
    pub args: Vec<String>,
}

/// Outcome of attempting to acquire the single-instance lock.
#[derive(Debug)]
pub enum SingleInstanceRole {
    /// This process is the primary instance and owns the IPC listener guard.
    Primary(SingleInstanceGuard),
    /// Another primary instance was already running and received the forwarded message.
    SecondaryForwarded,
}

/// Active primary single-instance lock and incoming IPC message receiver.
///
/// Dropping this guard stops the IPC listener cleanly and releases the OS single-instance mutex.
pub struct SingleInstanceGuard {
    receiver: Receiver<IncomingInstanceMessage>,
    #[cfg(target_os = "windows")]
    inner: win_ipc::PrimaryHandle,
    #[cfg(not(target_os = "windows"))]
    inner: unix_ipc::PrimaryHandle,
}

impl std::fmt::Debug for SingleInstanceGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SingleInstanceGuard")
            .finish_non_exhaustive()
    }
}

impl SingleInstanceGuard {
    /// Returns a reference to the channel receiving forwarded launches from secondary instances.
    #[must_use]
    pub fn incoming(&self) -> &Receiver<IncomingInstanceMessage> {
        &self.receiver
    }

    /// Non-blocking drain of any pending incoming launch messages.
    #[must_use]
    pub fn poll_messages(&self) -> Vec<IncomingInstanceMessage> {
        let mut out = Vec::new();
        while let Ok(msg) = self.receiver.try_recv() {
            out.push(msg);
        }
        out
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        self.inner.shutdown();
    }
}

/// Attempts to acquire the single-instance lock for `config`.
///
/// If another instance already holds the lock, forwards `forward_args` (with `focus = true`) to it
/// and returns [`SingleInstanceRole::SecondaryForwarded`]. Otherwise starts the background IPC
/// listener and returns [`SingleInstanceRole::Primary`].
///
/// # Errors
/// Returns [`PlatformError::SingleInstance`] if mutex creation or IPC handoff fails.
pub fn acquire_or_forward(
    config: &SingleInstanceConfig,
    forward_args: &[String],
) -> Result<SingleInstanceRole, PlatformError> {
    let sanitized = sanitize_instance_id(&config.instance_id);
    if sanitized.is_empty() {
        return Err(PlatformError::SingleInstance(
            "single-instance identifier must not be empty".to_owned(),
        ));
    }

    let message = IncomingInstanceMessage {
        focus: true,
        args: forward_args.to_vec(),
    };

    #[cfg(target_os = "windows")]
    {
        win_ipc::acquire_or_forward(&sanitized, &message)
    }

    #[cfg(not(target_os = "windows"))]
    {
        unix_ipc::acquire_or_forward(&sanitized, &message)
    }
}

/// Restores and brings visible top-level windows of the current process to the foreground.
pub fn focus_current_process_windows() {
    #[cfg(target_os = "windows")]
    win_ipc::focus_own_windows();
}

fn sanitize_instance_id(raw: &str) -> String {
    raw.chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
        .take(96)
        .collect()
}

#[cfg(target_os = "windows")]
mod win_ipc {
    use std::ffi::{OsStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use std::thread::JoinHandle;

    use super::{
        IncomingInstanceMessage, MAX_IPC_MESSAGE_BYTES, SingleInstanceGuard, SingleInstanceRole,
    };
    use crate::PlatformError;

    type Handle = *mut c_void;
    type Hwnd = *mut c_void;
    type Bool = i32;

    const ERROR_ALREADY_EXISTS: u32 = 183;
    const ERROR_PIPE_CONNECTED: u32 = 535;
    const PIPE_ACCESS_INBOUND: u32 = 0x0000_0001;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;
    const PIPE_UNLIMITED_INSTANCES: u32 = 255;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x0000_0080;
    const SW_RESTORE: i32 = 9;
    const ASFW_ANY: u32 = u32::MAX;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMutexW(attributes: *const c_void, initial_owner: Bool, name: *const u16)
        -> Handle;
        fn GetLastError() -> u32;
        fn GetCurrentProcessId() -> u32;
        fn CloseHandle(handle: Handle) -> Bool;
        fn CreateNamedPipeW(
            name: *const u16,
            open_mode: u32,
            pipe_mode: u32,
            max_instances: u32,
            out_buffer_size: u32,
            in_buffer_size: u32,
            default_timeout: u32,
            security_attributes: *const c_void,
        ) -> Handle;
        fn ConnectNamedPipe(named_pipe: Handle, overlapped: *mut c_void) -> Bool;
        fn DisconnectNamedPipe(named_pipe: Handle) -> Bool;
        fn WaitNamedPipeW(name: *const u16, timeout_ms: u32) -> Bool;
        fn CreateFileW(
            file_name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security_attributes: *const c_void,
            creation_disposition: u32,
            flags_and_attributes: u32,
            template_file: Handle,
        ) -> Handle;
        fn ReadFile(
            file: Handle,
            buffer: *mut u8,
            bytes_to_read: u32,
            bytes_read: *mut u32,
            overlapped: *mut c_void,
        ) -> Bool;
        fn WriteFile(
            file: Handle,
            buffer: *const u8,
            bytes_to_write: u32,
            bytes_written: *mut u32,
            overlapped: *mut c_void,
        ) -> Bool;
        fn FlushFileBuffers(file: Handle) -> Bool;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(
            cb: Option<unsafe extern "system" fn(Hwnd, isize) -> Bool>,
            lparam: isize,
        ) -> Bool;
        fn GetWindowThreadProcessId(hwnd: Hwnd, process_id: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: Hwnd) -> Bool;
        fn IsIconic(hwnd: Hwnd) -> Bool;
        fn ShowWindow(hwnd: Hwnd, cmd_show: i32) -> Bool;
        fn SetForegroundWindow(hwnd: Hwnd) -> Bool;
        fn AllowSetForegroundWindow(process_id: u32) -> Bool;
    }

    fn invalid_handle() -> Handle {
        std::ptr::without_provenance_mut(usize::MAX)
    }

    fn wide_nul(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub(super) struct PrimaryHandle {
        mutex_handle: usize,
        pipe_name: String,
        stop: Arc<AtomicBool>,
        worker: Option<JoinHandle<()>>,
    }

    impl PrimaryHandle {
        pub(super) fn shutdown(&mut self) {
            self.stop.store(true, Ordering::Release);
            // Connect briefly to wake any blocked `ConnectNamedPipe` call cleanly.
            let pipe_w = wide_nul(&self.pipe_name);
            // SAFETY: Non-destructive client open to unblock the local pipe server on shutdown.
            let wake = unsafe {
                CreateFileW(
                    pipe_w.as_ptr(),
                    GENERIC_WRITE,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    std::ptr::null_mut(),
                )
            };
            if wake != invalid_handle() && !wake.is_null() {
                // SAFETY: `wake` is a valid opened pipe handle.
                unsafe {
                    let _ = CloseHandle(wake);
                }
            }

            if let Some(handle) = self.worker.take() {
                let _ = handle.join();
            }

            if self.mutex_handle != 0 {
                let raw = std::ptr::without_provenance_mut(self.mutex_handle);
                self.mutex_handle = 0;
                // SAFETY: `raw` is the owned mutex handle returned by `CreateMutexW`.
                unsafe {
                    let _ = CloseHandle(raw);
                }
            }
        }
    }

    pub(super) fn acquire_or_forward(
        sanitized_id: &str,
        message: &IncomingInstanceMessage,
    ) -> Result<SingleInstanceRole, PlatformError> {
        let mutex_name = format!(r"Local\EcclesiaTube.SingleInstance.{sanitized_id}");
        let pipe_name = format!(r"\\.\pipe\EcclesiaTube.Ipc.{sanitized_id}");
        let mutex_w = wide_nul(&mutex_name);

        // SAFETY: `mutex_w` is NUL-terminated UTF-16; `CreateMutexW` returns a handle or null.
        let mutex = unsafe { CreateMutexW(std::ptr::null(), 1, mutex_w.as_ptr()) };
        if mutex.is_null() {
            // SAFETY: `GetLastError` reads the calling thread's Win32 error code.
            let err = unsafe { GetLastError() };
            return Err(PlatformError::SingleInstance(format!(
                "CreateMutexW failed with Win32 error {err}"
            )));
        }
        // SAFETY: Immediately inspect `GetLastError` after `CreateMutexW`.
        let last_err = unsafe { GetLastError() };
        if last_err == ERROR_ALREADY_EXISTS {
            // SAFETY: Close the duplicate handle; another instance owns the lock.
            unsafe {
                let _ = CloseHandle(mutex);
                let _ = AllowSetForegroundWindow(ASFW_ANY);
            }
            send_to_pipe(&pipe_name, message)?;
            return Ok(SingleInstanceRole::SecondaryForwarded);
        }

        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let pipe_bg = pipe_name.clone();

        // Create the first pipe instance synchronously before returning so an immediate second
        // process never races against server thread startup.
        let initial_pipe = create_pipe_instance(&pipe_name)?;
        let initial_pipe_raw = initial_pipe as usize;

        let worker = std::thread::Builder::new()
            .name("ecclesiatube-ipc-listener".to_owned())
            .spawn(move || {
                run_pipe_server(pipe_bg, initial_pipe_raw, stop_bg, tx);
            })
            .map_err(|err| {
                // SAFETY: Close initial pipe and mutex on thread spawn failure.
                unsafe {
                    let _ = CloseHandle(initial_pipe);
                    let _ = CloseHandle(mutex);
                }
                PlatformError::SingleInstance(err.to_string())
            })?;

        Ok(SingleInstanceRole::Primary(SingleInstanceGuard {
            receiver: rx,
            inner: PrimaryHandle {
                mutex_handle: mutex as usize,
                pipe_name,
                stop,
                worker: Some(worker),
            },
        }))
    }

    fn create_pipe_instance(pipe_name: &str) -> Result<Handle, PlatformError> {
        let pipe_w = wide_nul(pipe_name);
        // SAFETY: Local-only inbound byte pipe rejecting remote SMB clients.
        let pipe = unsafe {
            CreateNamedPipeW(
                pipe_w.as_ptr(),
                PIPE_ACCESS_INBOUND,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                0,
                u32::try_from(MAX_IPC_MESSAGE_BYTES).unwrap_or(65_536),
                2_000,
                std::ptr::null(),
            )
        };
        if pipe == invalid_handle() || pipe.is_null() {
            // SAFETY: Read calling thread Win32 error code.
            let err = unsafe { GetLastError() };
            return Err(PlatformError::SingleInstance(format!(
                "CreateNamedPipeW failed with Win32 error {err}"
            )));
        }
        Ok(pipe)
    }

    fn run_pipe_server(
        pipe_name: String,
        mut current_pipe_raw: usize,
        stop: Arc<AtomicBool>,
        tx: mpsc::Sender<IncomingInstanceMessage>,
    ) {
        while !stop.load(Ordering::Acquire) {
            let pipe = if current_pipe_raw != 0 {
                let p = std::ptr::without_provenance_mut(current_pipe_raw);
                current_pipe_raw = 0;
                p
            } else {
                match create_pipe_instance(&pipe_name) {
                    Ok(p) => p,
                    Err(_) => break,
                }
            };

            // SAFETY: `pipe` is a valid named pipe server handle.
            let connected = unsafe { ConnectNamedPipe(pipe, std::ptr::null_mut()) };
            // SAFETY: Inspect `GetLastError` immediately when `ConnectNamedPipe` returns 0.
            let ok = connected != 0 || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;

            if ok && !stop.load(Ordering::Acquire) {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                while buf.len() < MAX_IPC_MESSAGE_BYTES {
                    let remaining = (MAX_IPC_MESSAGE_BYTES - buf.len()).min(chunk.len());
                    let mut read: u32 = 0;
                    // SAFETY: `chunk` has at least `remaining` writable bytes.
                    let res = unsafe {
                        ReadFile(
                            pipe,
                            chunk.as_mut_ptr(),
                            u32::try_from(remaining).unwrap_or(4096),
                            &raw mut read,
                            std::ptr::null_mut(),
                        )
                    };
                    if res == 0 || read == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..(read as usize)]);
                }

                if !buf.is_empty()
                    && let Ok(msg) = serde_json::from_slice::<IncomingInstanceMessage>(&buf)
                    && tx.send(msg).is_err()
                {
                    // SAFETY: Disconnect and close before exiting.
                    unsafe {
                        let _ = DisconnectNamedPipe(pipe);
                        let _ = CloseHandle(pipe);
                    }
                    break;
                }
            }

            // SAFETY: Clean up the completed pipe instance before accepting the next client.
            unsafe {
                let _ = DisconnectNamedPipe(pipe);
                let _ = CloseHandle(pipe);
            }
        }

        if current_pipe_raw != 0 {
            let pipe = std::ptr::without_provenance_mut(current_pipe_raw);
            // SAFETY: Close unused pipe handle.
            unsafe {
                let _ = CloseHandle(pipe);
            }
        }
    }

    fn send_to_pipe(
        pipe_name: &str,
        message: &IncomingInstanceMessage,
    ) -> Result<(), PlatformError> {
        let payload = serde_json::to_vec(message)
            .map_err(|err| PlatformError::SingleInstance(err.to_string()))?;
        let pipe_w = wide_nul(pipe_name);

        let mut handle = invalid_handle();
        for _ in 0..8 {
            // SAFETY: Opens existing local named pipe for write-only handoff.
            handle = unsafe {
                CreateFileW(
                    pipe_w.as_ptr(),
                    GENERIC_WRITE,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    std::ptr::null_mut(),
                )
            };
            if handle != invalid_handle() && !handle.is_null() {
                break;
            }
            // SAFETY: Wait briefly for the primary instance pipe server to accept.
            let _ = unsafe { WaitNamedPipeW(pipe_w.as_ptr(), 250) };
        }

        if handle == invalid_handle() || handle.is_null() {
            // SAFETY: Read calling thread Win32 error code.
            let err = unsafe { GetLastError() };
            return Err(PlatformError::SingleInstance(format!(
                "failed to connect to primary instance pipe (Win32 error {err})"
            )));
        }

        let mut written_total = 0usize;
        while written_total < payload.len() {
            let slice = &payload[written_total..];
            let mut written: u32 = 0;
            // SAFETY: `slice` is valid readable memory of `slice.len()` bytes.
            let ok = unsafe {
                WriteFile(
                    handle,
                    slice.as_ptr(),
                    u32::try_from(slice.len()).unwrap_or(u32::MAX),
                    &raw mut written,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                // SAFETY: Close pipe handle on write failure.
                let err = unsafe {
                    let e = GetLastError();
                    let _ = CloseHandle(handle);
                    e
                };
                return Err(PlatformError::SingleInstance(format!(
                    "WriteFile to primary instance pipe failed (Win32 error {err})"
                )));
            }
            written_total += written as usize;
        }

        // SAFETY: Flush buffered bytes and close the client pipe handle.
        unsafe {
            let _ = FlushFileBuffers(handle);
            let _ = CloseHandle(handle);
        }
        Ok(())
    }

    pub(super) fn focus_own_windows() {
        // SAFETY: `GetCurrentProcessId` is always safe.
        let pid = unsafe { GetCurrentProcessId() };
        // SAFETY: `pid` is passed by value in `lparam` to the synchronous `EnumWindows` callback.
        unsafe {
            let _ = EnumWindows(Some(focus_enum_proc), pid as isize);
        }
    }

    unsafe extern "system" fn focus_enum_proc(hwnd: Hwnd, lparam: isize) -> Bool {
        let target_pid = u32::try_from(lparam).unwrap_or(0);
        let mut win_pid: u32 = 0;
        // SAFETY: `hwnd` is supplied by Win32 `EnumWindows`.
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, &raw mut win_pid);
            if win_pid == target_pid && IsWindowVisible(hwnd) != 0 {
                if IsIconic(hwnd) != 0 {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
                return 0;
            }
        }
        1
    }
}

#[cfg(not(target_os = "windows"))]
mod unix_ipc {
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use std::thread::JoinHandle;

    use super::{
        IncomingInstanceMessage, MAX_IPC_MESSAGE_BYTES, SingleInstanceGuard, SingleInstanceRole,
    };
    use crate::PlatformError;

    pub(super) struct PrimaryHandle {
        socket_path: PathBuf,
        stop: Arc<AtomicBool>,
        worker: Option<JoinHandle<()>>,
    }

    impl PrimaryHandle {
        pub(super) fn shutdown(&mut self) {
            self.stop.store(true, Ordering::Release);
            let _ = UnixStream::connect(&self.socket_path);
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
            let _ = std::fs::remove_file(&self.socket_path);
        }
    }

    fn socket_path_for(sanitized_id: &str) -> PathBuf {
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join(format!("ecclesiatube-{sanitized_id}.sock"))
    }

    pub(super) fn acquire_or_forward(
        sanitized_id: &str,
        message: &IncomingInstanceMessage,
    ) -> Result<SingleInstanceRole, PlatformError> {
        let path = socket_path_for(sanitized_id);
        if let Ok(mut stream) = UnixStream::connect(&path) {
            let payload = serde_json::to_vec(message)
                .map_err(|err| PlatformError::SingleInstance(err.to_string()))?;
            stream
                .write_all(&payload)
                .map_err(|err| PlatformError::SingleInstance(err.to_string()))?;
            return Ok(SingleInstanceRole::SecondaryForwarded);
        }

        if path.exists() {
            let _ = std::fs::remove_file(&path);
        }
        let listener = UnixListener::bind(&path)
            .map_err(|err| PlatformError::SingleInstance(err.to_string()))?;

        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let worker = std::thread::Builder::new()
            .name("ecclesiatube-ipc-listener".to_owned())
            .spawn(move || {
                for conn in listener.incoming() {
                    if stop_bg.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(stream) = conn else {
                        continue;
                    };
                    let mut buf = Vec::new();
                    if stream
                        .take(MAX_IPC_MESSAGE_BYTES as u64)
                        .read_to_end(&mut buf)
                        .is_ok()
                        && !buf.is_empty()
                        && let Ok(msg) = serde_json::from_slice::<IncomingInstanceMessage>(&buf)
                        && tx.send(msg).is_err()
                    {
                        break;
                    }
                }
            })
            .map_err(|err| PlatformError::SingleInstance(err.to_string()))?;

        Ok(SingleInstanceRole::Primary(SingleInstanceGuard {
            receiver: rx,
            inner: PrimaryHandle {
                socket_path: path,
                stop,
                worker: Some(worker),
            },
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::*;

    #[test]
    fn primary_receives_forwarded_deep_link_from_secondary_instance() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let cfg = SingleInstanceConfig {
            instance_id: format!("test.{}.{nanos}", std::process::id()),
        };

        let primary = match acquire_or_forward(&cfg, &[]).expect("acquire primary") {
            SingleInstanceRole::Primary(guard) => guard,
            SingleInstanceRole::SecondaryForwarded => {
                panic!("expected primary role for unique test instance id");
            }
        };

        let forwarded = vec!["ecclesiatube://watch/dQw4w9WgXcQ?t=30".to_owned()];
        let secondary = acquire_or_forward(&cfg, &forwarded).expect("forward from secondary");
        assert!(matches!(secondary, SingleInstanceRole::SecondaryForwarded));

        let received = primary
            .incoming()
            .recv_timeout(Duration::from_secs(3))
            .expect("receive forwarded deep link");
        assert!(received.focus);
        assert_eq!(received.args, forwarded);

        drop(primary);
    }
}
