//! Windows: a ConPTY through `portable-pty` (MIT, from WezTerm), whose reader blocks.
//!
//! portable-pty makes the console with PSEUDOCONSOLE_INHERIT_CURSOR: ConPTY first asks where
//! the cursor is (`ESC[6n`) and holds the program until it hears back. A session started with
//! no app watching would wait forever, so the host answers that question itself (a fresh
//! screen's cursor is at 1;1) and takes it out of the output, so no app answers it again.
//!
//! Each program runs in a Job Object that ends everything in it when the job closes, so ending
//! a session ends the programs it started (node, MCP servers), as closing a Unix terminal does.

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{Child, ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

use crate::{GridSize, SpawnSpec};

type Master = Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>;

pub struct Pty {
    master: Master,
    writer: Input,
    child: Option<Box<dyn Child + Send + Sync>>,
    process: Process,
    pid: u32,
}

fn pty_size(size: GridSize) -> PtySize {
    PtySize {
        rows: size.rows.max(1),
        cols: size.cols.max(1),
        pixel_width: size.cols.max(1).saturating_mul(size.cell_width),
        pixel_height: size.rows.max(1).saturating_mul(size.cell_height),
    }
}

fn other(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Pty {
    pub fn spawn(spec: &SpawnSpec, size: GridSize) -> io::Result<Self> {
        let pair = native_pty_system().openpty(pty_size(size)).map_err(other)?;
        let mut command = CommandBuilder::new(&spec.program);
        command.args(&spec.args);
        command.cwd(&spec.cwd);
        for (key, value) in &spec.env {
            command.env(key, value);
        }
        let child = pair.slave.spawn_command(command).map_err(other)?;
        // The program holds the console now; our copy of its end would keep output open.
        drop(pair.slave);
        let pid = child.process_id().unwrap_or(0);
        // A program it started before this line escapes the job; one started later can't.
        let job = Job::holding(pid).map(Arc::new);
        let process = Process {
            killer: Arc::new(Mutex::new(child.clone_killer())),
            job,
            ended_by_us: Arc::new(AtomicBool::new(false)),
            master: Arc::new(Mutex::new(None)),
        };
        let writer = Input { writer: Arc::new(Mutex::new(pair.master.take_writer().map_err(other)?)) };
        *lock(&process.master) = Some(pair.master);
        Ok(Self { master: process.master.clone(), writer, child: Some(child), process, pid })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn output(&self) -> io::Result<Box<dyn super::PtyOutput>> {
        let guard = lock(&self.master);
        let master = guard.as_ref().ok_or_else(|| other("the console is closed"))?;
        let inner = master.try_clone_reader().map_err(other)?;
        Ok(Box::new(Output::new(inner, self.writer.try_clone()?)))
    }

    pub fn input(&self) -> io::Result<Input> {
        self.writer.try_clone()
    }

    pub fn resize(&mut self, size: GridSize) {
        if let Some(master) = lock(&self.master).as_ref() {
            let _ = master.resize(pty_size(size));
        }
    }

    pub fn process(&self) -> Process {
        self.process.clone()
    }

    pub fn take_exit(&mut self) -> Option<Exit> {
        self.child.take().map(|child| Exit { child, ended_by_us: self.process.ended_by_us.clone() })
    }

    /// ConPTY redraws on a resize; there is no signal to send.
    pub fn redraw(&self) {}
}

/// A Job Object that ends every process in it once the last handle to it closes.
struct Job(HANDLE);

// SAFETY: a job handle may be used and closed from any thread.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    /// A new job holding process `pid`; None if Windows won't make or fill one (the program
    /// still runs, only its children aren't ended with it).
    fn holding(pid: u32) -> Option<Self> {
        // SAFETY: a fresh unnamed job; the handle is owned by the Job made below.
        let job = Job(unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) });
        if job.0.is_null() {
            return None;
        }
        // SAFETY: zeroed is a valid JOBOBJECT_EXTENDED_LIMIT_INFORMATION; two flags are set.
        // BREAKAWAY_OK lets a child explicitly started with CREATE_BREAKAWAY_FROM_JOB (a Stop
        // cleanup request) finish after the session ends; ordinary children still die with the job.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        // SAFETY: `limits` is the structure this information class takes, `size` bytes long.
        let limited = unsafe {
            SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size)
        } != 0;
        // SAFETY: a handle opened only to put the process in the job; closed below.
        let process = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
        if !limited || process.is_null() {
            return None;
        }
        // SAFETY: both handles are open.
        let assigned = unsafe { AssignProcessToJobObject(job.0, process) } != 0;
        // SAFETY: opened above.
        unsafe { CloseHandle(process) };
        assigned.then_some(job)
    }

    fn terminate(&self) {
        // SAFETY: the job handle is open until drop.
        unsafe { TerminateJobObject(self.0, 1) };
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: owned since `holding`; KILL_ON_JOB_CLOSE ends what is still in it.
        unsafe { CloseHandle(self.0) };
    }
}

/// ConPTY's cursor question, asked once as the console starts.
const ASK_CURSOR: &[u8] = b"\x1b[6n";
const CURSOR_AT_START: &[u8] = b"\x1b[1;1R";
/// How long after the console starts the question is looked for.
const ASK_WINDOW: Duration = Duration::from_secs(5);

/// The program's output, with ConPTY's opening cursor question answered and removed: looked
/// for in every read until it is seen or [`ASK_WINDOW`] passes, also when it is split between
/// reads (a read's last bytes that may start it are held back for the next).
struct Output {
    inner: Box<dyn Read + Send>,
    input: Input,
    looking_until: Option<Instant>,
    /// Bytes read but not yet handed out.
    ready: Vec<u8>,
    /// Bytes that may be the start of the question, held for the next read.
    held: Vec<u8>,
}

impl Output {
    fn new(inner: Box<dyn Read + Send>, input: Input) -> Self {
        Self { inner, input, looking_until: Some(Instant::now() + ASK_WINDOW), ready: Vec::new(), held: Vec::new() }
    }

    /// Takes the question out of `data` (answering it) or holds back a possible start of it.
    fn sift(&mut self, mut data: Vec<u8>, at_end: bool) -> io::Result<Vec<u8>> {
        let Some(until) = self.looking_until else { return Ok(data) };
        if let Some(at) = data.windows(ASK_CURSOR.len()).position(|window| window == ASK_CURSOR) {
            self.input.write_all(CURSOR_AT_START)?;
            data.drain(at..at + ASK_CURSOR.len());
            self.looking_until = None;
            return Ok(data);
        }
        if at_end || Instant::now() >= until {
            self.looking_until = None;
            return Ok(data);
        }
        let keep = (1..ASK_CURSOR.len()).rev().find(|&len| data.ends_with(&ASK_CURSOR[..len])).unwrap_or(0);
        self.held = data.split_off(data.len() - keep);
        Ok(data)
    }
}

impl super::PtyOutput for Output {}

impl Read for Output {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        while self.ready.is_empty() {
            if self.looking_until.is_none() && self.held.is_empty() {
                return self.inner.read(buffer);
            }
            let mut chunk = vec![0u8; buffer.len().max(64)];
            let n = self.inner.read(&mut chunk)?;
            chunk.truncate(n);
            let mut data = std::mem::take(&mut self.held);
            data.extend_from_slice(&chunk);
            self.ready = self.sift(data, n == 0)?;
            if n == 0 && self.ready.is_empty() {
                return Ok(0);
            }
        }
        let n = self.ready.len().min(buffer.len());
        buffer[..n].copy_from_slice(&self.ready[..n]);
        self.ready.drain(..n);
        Ok(n)
    }
}

/// ConPTY's input pipe can be taken only once: writers share it.
pub struct Input {
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
}

impl Input {
    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(Self { writer: self.writer.clone() })
    }
}

impl Write for Input {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        lock(&self.writer).write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        lock(&self.writer).flush()
    }
}

#[derive(Clone)]
pub struct Process {
    killer: Arc<Mutex<Box<dyn ChildKiller + Send + Sync>>>,
    job: Option<Arc<Job>>,
    /// Set once this side ends the program: its exit is then reported as killed (None).
    ended_by_us: Arc<AtomicBool>,
    master: Master,
}

impl Process {
    /// Closes the console, as closing a terminal window does: its programs get CTRL_CLOSE_EVENT
    /// and a moment to save before Windows ends them. [`Self::kill`] follows if they linger.
    pub fn hang_up(&self) {
        self.ended_by_us.store(true, Ordering::SeqCst);
        drop(lock(&self.master).take());
    }

    /// Ends the program and everything it started.
    pub fn kill(&self) {
        self.ended_by_us.store(true, Ordering::SeqCst);
        if let Some(job) = &self.job {
            job.terminate();
        }
        let _ = lock(&self.killer).kill();
    }
}

pub struct Exit {
    child: Box<dyn Child + Send + Sync>,
    ended_by_us: Arc<AtomicBool>,
}

impl Exit {
    /// The exit code; None when this side ended the program or it crashed (an NTSTATUS error
    /// such as 0xC0000005), as Unix reports a program ended by a signal.
    pub fn wait(mut self) -> Option<i32> {
        let code = self.child.wait().ok()?.exit_code();
        exit_code(code, self.ended_by_us.load(Ordering::SeqCst))
    }
}

fn exit_code(code: u32, ended_by_us: bool) -> Option<i32> {
    const NTSTATUS_ERROR: u32 = 0xC000_0000;
    if ended_by_us || code >= NTSTATUS_ERROR { None } else { Some(code as i32) }
}

#[cfg(test)]
mod tests {
    use super::{ASK_CURSOR, Input, Output, exit_code};
    use std::sync::{Arc, Mutex};

    /// A reader handing out `parts` one per read, and the bytes written back.
    fn output(parts: &[&[u8]]) -> (Output, Arc<Mutex<Vec<u8>>>) {
        struct Parts(Vec<Vec<u8>>);
        impl Read for Parts {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                if self.0.is_empty() {
                    return Ok(0);
                }
                let part = self.0.remove(0);
                buffer[..part.len()].copy_from_slice(&part);
                Ok(part.len())
            }
        }
        struct Shared(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Shared {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let written = Arc::new(Mutex::new(Vec::new()));
        let input = Input { writer: Arc::new(Mutex::new(Box::new(Shared(written.clone())))) };
        (Output::new(Box::new(Parts(parts.iter().map(|part| part.to_vec()).collect())), input), written)
    }

    fn read_all(output: &mut Output) -> Vec<u8> {
        let mut all = Vec::new();
        output.read_to_end(&mut all).unwrap();
        all
    }

    #[test]
    fn the_cursor_question_is_answered_and_removed_wherever_it_falls() {
        // Alone, split across reads, or after other output.
        let cases: [&[&[u8]]; 3] = [&[b"\x1b[6n", b"hello"], &[b"ab\x1b[", b"6", b"ncd"], &[b"\x1b[?25l", b"x\x1b[6ny"]];
        for parts in cases {
            let (mut out, written) = output(parts);
            let text = parts.concat();
            let at = text.windows(ASK_CURSOR.len()).position(|w| w == ASK_CURSOR).unwrap();
            let expected = [&text[..at], &text[at + ASK_CURSOR.len()..]].concat();
            assert_eq!(read_all(&mut out), expected, "{parts:?}");
            assert_eq!(written.lock().unwrap().as_slice(), b"\x1b[1;1R", "{parts:?}");
        }
        // Not asked: everything passes, a trailing ESC included, and nothing is answered.
        let (mut out, written) = output(&[b"plain", b"\x1b"]);
        assert_eq!(read_all(&mut out), b"plain\x1b");
        assert!(written.lock().unwrap().is_empty());
    }

    /// Killing a session ends what its program started too (the Job Object), not only the
    /// program itself.
    #[test]
    fn killing_a_session_ends_the_programs_it_started() {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
        let marker = std::env::temp_dir().join(format!("loomfox-job-test-{}.pid", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let powershell = loomfox_core_free_system_program(r"WindowsPowerShell\v1.0\powershell.exe");
        // The program starts a child of its own and says which.
        let script = format!(
            "$p = Start-Process ping -ArgumentList '-n','120','127.0.0.1' -WindowStyle Hidden -PassThru; \
             $p.Id | Out-File -Encoding ascii '{}'; Start-Sleep 120",
            marker.display()
        );
        let spec = SpawnSpec {
            program: powershell.to_string_lossy().into_owned(),
            args: vec!["-NoProfile".into(), "-Command".into(), script],
            cwd: std::env::temp_dir(),
            ..Default::default()
        };
        let pty = HostPty::spawn(&spec, GridSize::default()).unwrap();
        let mut output = pty.output().unwrap();
        std::thread::spawn(move || std::io::copy(&mut output, &mut std::io::sink()));
        let deadline = Instant::now() + Duration::from_secs(30);
        let child = loop {
            if let Some(pid) = std::fs::read_to_string(&marker).ok().and_then(|text| text.trim().parse::<u32>().ok()) {
                break pid;
            }
            assert!(Instant::now() < deadline, "the grandchild never started");
            std::thread::sleep(Duration::from_millis(100));
        };
        // SAFETY: a handle opened only to wait on the process; closed below.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, child) };
        assert!(!handle.is_null());
        pty.process().kill();
        // SAFETY: `handle` is open.
        let ended = unsafe { WaitForSingleObject(handle, 10_000) } == WAIT_OBJECT_0;
        unsafe { CloseHandle(handle) };
        let _ = std::fs::remove_file(&marker);
        assert!(ended, "the program's child outlived the session");
    }

    /// Helper for [`a_detached_child_outlives_a_killed_session`]: starts a child with
    /// `CREATE_BREAKAWAY_FROM_JOB`, writes its PID to `BREAKAWAY_MARKER`, then waits to
    /// be killed with the session. (Not `LOOMFOX_…`: a test binary clears those as it starts.)
    #[test]
    #[ignore]
    fn breakaway_helper() {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};
        let Some(marker) = std::env::var_os("BREAKAWAY_MARKER") else { return };
        let mut child = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB)
            .spawn()
            .expect("CREATE_BREAKAWAY_FROM_JOB should be allowed by the terminal job");
        std::fs::write(&marker, child.id().to_string()).unwrap();
        let _ = child.wait();
    }

    /// A child explicitly started with `CREATE_BREAKAWAY_FROM_JOB` (such as a Stop archive
    /// request) survives both `Process::kill` and `Job::drop`.
    #[test]
    fn a_detached_child_outlives_a_killed_session() {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
        };
        let marker = std::env::temp_dir().join(format!("loomfox-breakaway-test-{}.pid", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let exe = std::env::current_exe().unwrap();
        let spec = SpawnSpec {
            program: exe.to_string_lossy().into_owned(),
            args: vec![
                "--exact".into(),
                "host_pty::windows::tests::breakaway_helper".into(),
                "--ignored".into(),
                "--nocapture".into(),
            ],
            cwd: std::env::temp_dir(),
            env: [("BREAKAWAY_MARKER".into(), marker.to_string_lossy().into_owned())].into_iter().collect(),
            ..Default::default()
        };
        let mut pty = HostPty::spawn(&spec, GridSize::default()).unwrap();
        let mut output = pty.output().unwrap();
        std::thread::spawn(move || std::io::copy(&mut output, &mut std::io::sink()));
        let exit = pty.take_exit().unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        let child = loop {
            if let Some(pid) = std::fs::read_to_string(&marker).ok().and_then(|text| text.trim().parse::<u32>().ok()) {
                break pid;
            }
            assert!(Instant::now() < deadline, "the detached grandchild never started");
            std::thread::sleep(Duration::from_millis(50));
        };
        // SAFETY: a handle opened to check and then clean up the detached grandchild; closed below.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, child) };
        assert!(!handle.is_null());
        pty.process().kill();
        drop(pty);
        let _ = exit.wait();
        // SAFETY: `handle` is open.
        let still_running = unsafe { WaitForSingleObject(handle, 500) } == WAIT_TIMEOUT;
        // SAFETY: clean up the ping process we spawned.
        unsafe {
            TerminateProcess(handle, 0);
            CloseHandle(handle);
        }
        let _ = std::fs::remove_file(&marker);
        assert!(still_running, "the detached child was killed with the session");
    }

    /// `%SystemRoot%\System32\name` (loomfox-term doesn't depend on loomfox-core).
    fn loomfox_core_free_system_program(name: &str) -> std::path::PathBuf {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        std::path::PathBuf::from(root).join("System32").join(name)
    }

    #[test]
    fn a_program_ended_by_us_or_crashed_has_no_exit_code() {
        assert_eq!(exit_code(0, false), Some(0));
        assert_eq!(exit_code(3, false), Some(3));
        assert_eq!(exit_code(1, true), None);
        assert_eq!(exit_code(0xC000_0005, false), None);
        assert_eq!(exit_code(0xC000_013A, false), None);
    }

    use std::io::Read;
    use std::time::{Duration, Instant};

    use crate::{GridSize, HostPty, SpawnSpec};

    /// Nobody watches this console, as when `loomfox agent launch` starts a session with no
    /// app open: the program still runs, prints and exits.
    #[test]
    fn a_program_runs_with_no_terminal_answering_for_it() {
        let spec = SpawnSpec {
            program: "cmd.exe".into(),
            args: vec!["/c".into(), "echo loomfox-alone".into()],
            cwd: std::env::temp_dir(),
            ..Default::default()
        };
        let mut pty = HostPty::spawn(&spec, GridSize::default()).unwrap();
        let mut output = pty.output().unwrap();
        let exit = pty.take_exit().unwrap();
        let (send, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || send.send(exit.wait()));
        let reader = std::thread::spawn(move || {
            let mut seen = Vec::new();
            let mut chunk = [0u8; 4096];
            let deadline = Instant::now() + Duration::from_secs(20);
            while Instant::now() < deadline && !String::from_utf8_lossy(&seen).contains("loomfox-alone") {
                match output.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => seen.extend_from_slice(&chunk[..n]),
                }
            }
            seen
        });
        let code = done.recv_timeout(Duration::from_secs(20)).expect("the program never exited");
        assert_eq!(code, Some(0));
        drop(pty);
        let seen = String::from_utf8_lossy(&reader.join().unwrap()).into_owned();
        assert!(seen.contains("loomfox-alone"), "{seen:?}");
        assert!(!seen.contains("\x1b[6n"), "the cursor question reached the screen: {seen:?}");
    }
}
