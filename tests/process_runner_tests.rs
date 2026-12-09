// =============================================================================
//    Copyright (c) 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================

use std::io;
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;
use std::time::Instant;

use crate::support::process_runner::PollObservation;
use crate::support::process_runner::poll_observation;
use crate::support::process_runner::run_with_timeout;

const HELPER: &str = "process_runner_tests::test_process_runner_helper";
const MODE: &str = "QUBIT_PROCESS_RUNNER_MODE";
const HEARTBEAT: &str = "QUBIT_PROCESS_RUNNER_HEARTBEAT";
#[cfg(target_os = "linux")]
const EXIT_TOKEN: &str = "QUBIT_PROCESS_RUNNER_EXIT_TOKEN";
#[cfg(target_os = "linux")]
const ALIVE_LOCK: &str = "QUBIT_PROCESS_RUNNER_ALIVE_LOCK";
#[cfg(target_os = "linux")]
const READY_MARKER: &str = "QUBIT_PROCESS_RUNNER_READY_MARKER";

#[test]
fn test_process_runner_observation_respects_deadline_and_remaining_wait() {
    let start = Instant::now();
    let deadline = start + Duration::from_millis(100);
    assert!(matches!(
        poll_observation(
            Ok(Some(7)),
            start + Duration::from_millis(99),
            deadline,
            Duration::from_millis(10)
        ),
        PollObservation::Exited(7)
    ));
    assert!(matches!(
        poll_observation(Ok(Option::<u8>::None), deadline, deadline, Duration::from_millis(10)),
        PollObservation::TimedOut
    ));
    assert!(matches!(
        poll_observation(
            Ok(Some(7)),
            deadline + Duration::from_nanos(1),
            deadline,
            Duration::from_millis(10)
        ),
        PollObservation::TimedOut
    ));
    let PollObservation::Running(wait) = poll_observation(
        Ok(Option::<u8>::None),
        start + Duration::from_millis(95),
        deadline,
        Duration::from_millis(10),
    ) else {
        panic!("a poll before the deadline must continue");
    };
    assert_eq!(wait, Duration::from_millis(5));
}

fn helper(mode: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().expect("current test executable"));
    command.args(["--exact", HELPER, "--nocapture"]);
    command.env(MODE, mode);
    command
}

fn wait_for_heartbeat(path: &std::path::Path) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !path.exists() && Instant::now() < deadline {
        sleep(Duration::from_millis(10));
    }
    assert!(path.exists(), "heartbeat child started");
}

fn assert_heartbeat_stopped(path: &std::path::Path) {
    let first = std::fs::read(path).expect("handshake heartbeat");
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut observations = 0;
    while Instant::now() < deadline && observations < 5 {
        sleep(Duration::from_millis(40));
        let current = std::fs::read(path).expect("heartbeat contents");
        assert_eq!(first, current, "heartbeat stopped after process runner returned");
        observations += 1;
    }
    assert_eq!(observations, 5, "heartbeat remained stable for bounded observation");
}

#[cfg(target_os = "linux")]
struct DescendantCleanup {
    exit_token: std::path::PathBuf,
    alive_lock: std::path::PathBuf,
    ready_marker: std::path::PathBuf,
}

#[cfg(target_os = "linux")]
impl DescendantCleanup {
    fn new(directory: &std::path::Path) -> Self {
        let cleanup = Self {
            exit_token: directory.join("exit-token"),
            alive_lock: directory.join("alive-lock"),
            ready_marker: directory.join("ready-marker"),
        };
        std::fs::write(&cleanup.exit_token, b"continue").expect("create descendant exit token");
        cleanup
    }

    fn configure(&self, command: &mut Command) {
        command
            .env(EXIT_TOKEN, &self.exit_token)
            .env(ALIVE_LOCK, &self.alive_lock)
            .env(READY_MARKER, &self.ready_marker);
    }

    fn wait_until_ready(&self, heartbeat: &std::path::Path) -> io::Result<()> {
        wait_for_ready_marker(&self.ready_marker)?;
        std::fs::read_to_string(heartbeat)?
            .parse::<u64>()
            .map(|_| ())
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    fn assert_lock_released(&self) {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.alive_lock)
            .expect("open descendant alive lock");
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            // SAFETY: flock only changes the lock associated with this open file handle.
            if unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&file), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                // SAFETY: release the lock acquired above on this same handle.
                let _ = unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&file), libc::LOCK_UN) };
                return;
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::WouldBlock || Instant::now() >= deadline {
                panic!("descendant alive lock was not released: {error}");
            }
            sleep(Duration::from_millis(10));
        }
    }
}

fn publish_heartbeat(path: &std::path::Path, sequence: u64) -> io::Result<()> {
    use std::io::Write;

    let directory = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "heartbeat path has no parent directory"))?;
    let mut record = tempfile::NamedTempFile::new_in(directory).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("create heartbeat record in {}: {error}", directory.display()),
        )
    })?;
    write!(record, "{sequence}").map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("write heartbeat record for {}: {error}", path.display()),
        )
    })?;
    record.persist(path).map(|_| ()).map_err(|error| {
        io::Error::new(
            error.error.kind(),
            format!("publish heartbeat {}: {}", path.display(), error.error),
        )
    })
}

#[cfg(target_os = "linux")]
fn wait_for_ready_marker(path: &std::path::Path) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if path.exists() {
            return Ok(());
        }
        sleep(Duration::from_millis(10));
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "descendant ready handshake missing",
    ))
}

#[cfg(target_os = "linux")]
impl Drop for DescendantCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.exit_token);
    }
}

#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;

fn assert_descendant_writes_match_capture(output: &std::process::Output, path: &std::path::Path) {
    let captured = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.strip_prefix("descendant write "))
        .filter_map(|count| count.parse::<u64>().ok())
        .max()
        .expect("captured descendant write");
    let final_heartbeat = std::fs::read_to_string(path)
        .expect("final descendant heartbeat")
        .parse::<u64>()
        .expect("heartbeat sequence");
    assert!(
        final_heartbeat <= captured,
        "captured write {captured}, heartbeat {final_heartbeat}"
    );
    assert!(
        captured <= final_heartbeat + 1,
        "captured write {captured}, heartbeat {final_heartbeat}"
    );
    eprintln!("descendant write ordering: captured={captured}, final heartbeat={final_heartbeat}");
}

#[test]
fn test_process_runner_heartbeat_publication_error_identifies_path() {
    let directory = tempfile::tempdir().expect("temp directory");
    let heartbeat = directory.path().join("heartbeat-directory");
    std::fs::create_dir(&heartbeat).expect("create conflicting heartbeat directory");

    let error = publish_heartbeat(&heartbeat, 1).expect_err("publishing over a directory fails");
    let message = error.to_string();
    assert!(message.contains("publish heartbeat"), "{message}");
    assert!(message.contains(&heartbeat.display().to_string()), "{message}");
    assert!(heartbeat.is_dir(), "failed publication left destination unchanged");
}

#[cfg(target_os = "linux")]
#[test]
fn test_process_runner_descendant_exit_token_stops_ready_child() {
    let directory = tempfile::tempdir().expect("temp directory");
    let heartbeat = directory.path().join("heartbeat");
    let cleanup = DescendantCleanup::new(directory.path());
    let mut command = helper("heartbeat");
    command.env(HEARTBEAT, &heartbeat);
    cleanup.configure(&mut command);
    let mut child = command.spawn().expect("spawn controlled descendant");
    if let Err(error) = cleanup.wait_until_ready(&heartbeat) {
        let _ = child.kill();
        let reap = child.wait();
        panic!("descendant ready handshake failed: {error}; child reap: {reap:?}");
    }

    drop(cleanup);
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => {
                assert!(status.success(), "descendant exited unsuccessfully: {status}");
                return;
            }
            Ok(None) => sleep(Duration::from_millis(10)),
            Err(poll_error) => {
                let kill_outcome = child.kill();
                let reap_deadline = Instant::now() + Duration::from_secs(2);
                let mut last_reap_poll_error = None;
                let reap_outcome = loop {
                    match child.try_wait() {
                        Ok(Some(status)) => break format!("reaped with exit status {status}"),
                        Ok(None) if Instant::now() < reap_deadline => {
                            sleep(Duration::from_millis(10));
                        }
                        Ok(None) => break "timed out waiting to reap child".to_owned(),
                        Err(error) if Instant::now() < reap_deadline => {
                            last_reap_poll_error = Some(error);
                            sleep(Duration::from_millis(10));
                        }
                        Err(error) => {
                            break format!("reap polling failed: {error}; last error: {last_reap_poll_error:?}");
                        }
                    }
                };
                let final_kill_outcome = child.kill();
                let final_wait_outcome = child.wait();
                panic!(
                    "polling controlled descendant failed: {poll_error}; kill outcome: {kill_outcome:?}; reap outcome: {reap_outcome}; final kill outcome: {final_kill_outcome:?}; final wait outcome: {final_wait_outcome:?}"
                );
            }
        }
    }
    let _ = child.kill();
    let status = child.wait().expect("reap controlled descendant after timeout");
    panic!("ready descendant timed out after exit token revocation; killed child: {status}");
}

#[cfg(target_os = "linux")]
#[test]
fn test_process_runner_missing_ready_handshake_fails_within_bound() {
    let directory = tempfile::tempdir().expect("temp directory");
    let cleanup = DescendantCleanup::new(directory.path());
    let outside_sentinel = tempfile::NamedTempFile::new().expect("outside sentinel");
    let started = Instant::now();

    let error = cleanup
        .wait_until_ready(&directory.path().join("heartbeat"))
        .expect_err("missing ready marker is an error");
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(3), "handshake wait is bounded");
    drop(cleanup);
    assert!(
        !directory.path().join("exit-token").exists(),
        "cleanup revoked own exit token"
    );
    assert!(
        outside_sentinel.path().exists(),
        "cleanup left unrelated file untouched"
    );
}

#[test]
fn test_process_runner_helper() {
    let Ok(mode) = std::env::var(MODE) else {
        return;
    };
    match mode.as_str() {
        "normal" => {
            println!("fixed stdout marker");
            eprintln!("fixed stderr marker");
        }
        "near-deadline" => {
            sleep(Duration::from_millis(20));
            println!("near deadline marker");
        }
        "late-success" => {
            println!("late output marker");
            sleep(Duration::from_millis(180));
        }
        "failure" => std::process::exit(23),
        "volume" => {
            use std::io::Write;
            let chunk = [b'x'; 8192];
            for _ in 0..32 {
                std::io::stdout().write_all(&chunk).expect("write stdout");
                std::io::stderr().write_all(&chunk).expect("write stderr");
            }
        }
        "hang" => {
            println!("partial output marker");
            loop {
                sleep(Duration::from_secs(1));
            }
        }
        "grandparent" => {
            let path = std::env::var_os(HEARTBEAT).expect("heartbeat path");
            let mut child = helper("heartbeat");
            child.env(HEARTBEAT, &path);
            let mut child = child.spawn().expect("spawn heartbeat child");
            std::thread::spawn(move || child.wait().expect("reap heartbeat child"));
            #[cfg(target_os = "linux")]
            {
                let ready_marker = std::path::PathBuf::from(std::env::var_os(READY_MARKER).expect("ready marker path"));
                wait_for_ready_marker(&ready_marker).expect("descendant ready handshake");
            }
            #[cfg(not(target_os = "linux"))]
            wait_for_heartbeat(std::path::Path::new(&path));
            println!("partial output marker");
            loop {
                sleep(Duration::from_secs(1));
            }
        }
        "parent-exits" => {
            let path = std::env::var_os(HEARTBEAT).expect("heartbeat path");
            let mut child = helper("heartbeat");
            child.env(HEARTBEAT, &path);
            let mut child = child.spawn().expect("spawn heartbeat child");
            std::thread::spawn(move || child.wait().expect("reap heartbeat child"));
            #[cfg(target_os = "linux")]
            {
                let ready_marker = std::path::PathBuf::from(std::env::var_os(READY_MARKER).expect("ready marker path"));
                wait_for_ready_marker(&ready_marker).expect("descendant ready handshake");
            }
            #[cfg(not(target_os = "linux"))]
            wait_for_heartbeat(std::path::Path::new(&path));
        }
        "heartbeat" => {
            let path = std::env::var_os(HEARTBEAT).expect("heartbeat path");
            #[cfg(target_os = "linux")]
            let alive: (std::path::PathBuf, std::fs::File, Instant, std::path::PathBuf) = {
                let exit_token = std::env::var_os(EXIT_TOKEN).expect("exit token path");
                let alive_lock = std::env::var_os(ALIVE_LOCK).expect("alive lock path");
                let ready_marker = std::env::var_os(READY_MARKER).expect("ready marker path");
                let lock = std::fs::OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .read(true)
                    .write(true)
                    .open(alive_lock)
                    .expect("open descendant alive lock");
                // SAFETY: this child owns the opened descriptor and holds the lock until exit.
                assert_eq!(
                    unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) },
                    0,
                    "lock descendant identity"
                );
                (
                    exit_token.into(),
                    lock,
                    Instant::now() + Duration::from_secs(8),
                    ready_marker.into(),
                )
            };
            let mut count = 0_u64;
            loop {
                #[cfg(target_os = "linux")]
                if !alive.0.exists() {
                    return;
                }
                if Instant::now() >= alive.2 {
                    panic!("descendant exit token was not revoked within eight seconds");
                }
                count += 1;
                println!("descendant write {count}");
                std::io::Write::flush(&mut std::io::stdout()).expect("flush descendant output");
                publish_heartbeat(std::path::Path::new(&path), count).expect("publish heartbeat record");
                #[cfg(target_os = "linux")]
                if count == 1 {
                    std::fs::write(&alive.3, b"ready").expect("publish descendant ready marker");
                }
                sleep(Duration::from_millis(20));
            }
        }
        _ => panic!("unknown helper mode"),
    }
}

#[test]
fn test_process_runner_preserves_success_and_nonzero_output() {
    let output =
        run_with_timeout(&mut helper("normal"), Duration::from_secs(2), "normal helper").expect("successful helper");
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("fixed stdout marker"));
    assert!(String::from_utf8_lossy(&output.stderr).contains("fixed stderr marker"));

    let output = run_with_timeout(&mut helper("failure"), Duration::from_secs(2), "failure helper")
        .expect("nonzero helper is still an output");
    assert_eq!(output.status.code(), Some(23));
}

#[test]
fn test_process_runner_rejects_success_observed_after_deadline() {
    let near = run_with_timeout(
        &mut helper("near-deadline"),
        Duration::from_millis(100),
        "near deadline",
    )
    .expect("completion before deadline");
    assert!(near.status.success());
    let late = run_with_timeout(&mut helper("late-success"), Duration::from_millis(100), "late success")
        .expect_err("completion after deadline must time out");
    assert_eq!(late.kind(), io::ErrorKind::TimedOut);
    assert!(late.to_string().contains("late output marker"), "{late}");
}

#[test]
fn test_process_runner_handles_large_output_without_pipe_deadlock() {
    let output = run_with_timeout(&mut helper("volume"), Duration::from_secs(3), "large output helper")
        .expect("large output helper");
    assert!(output.status.success());
    assert!(output.stdout.len() >= 8192 * 32);
    assert!(output.stderr.len() >= 8192 * 32);
    assert!(
        output
            .stdout
            .windows(8192)
            .any(|bytes| bytes.iter().all(|byte| *byte == b'x'))
    );
    assert!(
        output
            .stderr
            .windows(8192)
            .any(|bytes| bytes.iter().all(|byte| *byte == b'x'))
    );
}

#[test]
fn test_process_runner_times_out_with_context_and_partial_output() {
    let started = Instant::now();
    let error = run_with_timeout(&mut helper("hang"), Duration::from_millis(300), "unique helper context")
        .expect_err("helper should time out");
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    let message = error.to_string();
    assert!(message.contains("unique helper context"), "{message}");
    assert!(message.contains("partial output marker"), "{message}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

fn assert_process_runner_timeout_stops_grandchild() {
    let directory = tempfile::tempdir().expect("temp directory");
    let heartbeat = directory.path().join("heartbeat");
    #[cfg(target_os = "linux")]
    let cleanup = DescendantCleanup::new(directory.path());
    let mut command = helper("grandparent");
    command.env(HEARTBEAT, &heartbeat);
    #[cfg(target_os = "linux")]
    cleanup.configure(&mut command);
    let error = run_with_timeout(&mut command, Duration::from_millis(300), "grandchild context")
        .expect_err("helper should time out");
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    #[cfg(target_os = "linux")]
    {
        cleanup
            .wait_until_ready(&heartbeat)
            .expect("ready handshake includes heartbeat before timeout");
        wait_for_heartbeat(&heartbeat);
        assert_heartbeat_stopped(&heartbeat);
        // Timeout cleanup should release the descendant lock before returning.
        cleanup.assert_lock_released();
    }
    #[cfg(not(target_os = "linux"))]
    assert_heartbeat_stopped(&heartbeat);
}

#[test]
fn test_process_runner_cleans_grandchild_after_parent_exits() {
    let directory = tempfile::tempdir().expect("temp directory");
    let heartbeat = directory.path().join("heartbeat");
    #[cfg(target_os = "linux")]
    let cleanup = DescendantCleanup::new(directory.path());
    let mut command = helper("parent-exits");
    command.env(HEARTBEAT, &heartbeat);
    #[cfg(target_os = "linux")]
    cleanup.configure(&mut command);
    let output = run_with_timeout(&mut command, Duration::from_secs(3), "parent exits first")
        .expect("parent exits normally and owned grandchild is cleaned");
    assert!(output.status.success());
    wait_for_heartbeat(&heartbeat);
    assert_heartbeat_stopped(&heartbeat);
    assert_descendant_writes_match_capture(&output, &heartbeat);
    #[cfg(target_os = "linux")]
    {
        cleanup
            .wait_until_ready(&heartbeat)
            .expect("ready handshake includes heartbeat before runner return");
        cleanup.assert_lock_released();
    }
}

#[cfg(unix)]
#[test]
fn test_process_runner_timeout_stops_grandchild_unix() {
    assert_process_runner_timeout_stops_grandchild();
}

#[cfg(windows)]
#[test]
fn test_process_runner_timeout_stops_grandchild_windows() {
    assert_process_runner_timeout_stops_grandchild();
}
