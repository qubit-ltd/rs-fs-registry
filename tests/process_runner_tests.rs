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
        poll_observation(
            Ok(Option::<u8>::None),
            deadline,
            deadline,
            Duration::from_millis(10)
        ),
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
        assert_eq!(
            first, current,
            "heartbeat stopped after process runner returned"
        );
        observations += 1;
    }
    assert_eq!(
        observations, 5,
        "heartbeat remained stable for bounded observation"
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
            wait_for_heartbeat(std::path::Path::new(&path));
            println!("partial output marker");
            loop {
                sleep(Duration::from_secs(1));
            }
        }
        "parent-exits" => {
            let path = std::env::var_os(HEARTBEAT).expect("heartbeat path");
            let mut child = helper("heartbeat");
            let mut child = child
                .env(HEARTBEAT, &path)
                .spawn()
                .expect("spawn heartbeat child");
            std::thread::spawn(move || child.wait().expect("reap heartbeat child"));
            let deadline = Instant::now() + Duration::from_secs(2);
            while !std::path::Path::new(&path).exists() && Instant::now() < deadline {
                sleep(Duration::from_millis(10));
            }
            assert!(
                std::path::Path::new(&path).exists(),
                "heartbeat child started"
            );
        }
        "heartbeat" => {
            let path = std::env::var_os(HEARTBEAT).expect("heartbeat path");
            let mut count = 0_u64;
            loop {
                count += 1;
                std::fs::write(&path, count.to_string()).expect("write heartbeat");
                sleep(Duration::from_millis(20));
            }
        }
        _ => panic!("unknown helper mode"),
    }
}

#[test]
fn test_process_runner_preserves_success_and_nonzero_output() {
    let output = run_with_timeout(
        &mut helper("normal"),
        Duration::from_secs(2),
        "normal helper",
    )
    .expect("successful helper");
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("fixed stdout marker"));
    assert!(String::from_utf8_lossy(&output.stderr).contains("fixed stderr marker"));

    let output = run_with_timeout(
        &mut helper("failure"),
        Duration::from_secs(2),
        "failure helper",
    )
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
    let late = run_with_timeout(
        &mut helper("late-success"),
        Duration::from_millis(100),
        "late success",
    )
    .expect_err("completion after deadline must time out");
    assert_eq!(late.kind(), io::ErrorKind::TimedOut);
    assert!(late.to_string().contains("late output marker"), "{late}");
}

#[test]
fn test_process_runner_handles_large_output_without_pipe_deadlock() {
    let output = run_with_timeout(
        &mut helper("volume"),
        Duration::from_secs(3),
        "large output helper",
    )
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
    let error = run_with_timeout(
        &mut helper("hang"),
        Duration::from_millis(300),
        "unique helper context",
    )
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
    let mut command = helper("grandparent");
    command.env(HEARTBEAT, &heartbeat);
    let error = run_with_timeout(
        &mut command,
        Duration::from_millis(300),
        "grandchild context",
    )
    .expect_err("helper should time out");
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert_heartbeat_stopped(&heartbeat);
}

#[test]
fn test_process_runner_cleans_grandchild_after_parent_exits() {
    let directory = tempfile::tempdir().expect("temp directory");
    let heartbeat = directory.path().join("heartbeat");
    let mut command = helper("parent-exits");
    command.env(HEARTBEAT, &heartbeat);
    let output = run_with_timeout(&mut command, Duration::from_secs(3), "parent exits first")
        .expect("parent exits normally and owned grandchild is cleaned");
    assert!(output.status.success());
    wait_for_heartbeat(&heartbeat);
    assert_heartbeat_stopped(&heartbeat);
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
