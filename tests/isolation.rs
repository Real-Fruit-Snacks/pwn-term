//! The other tests must not touch the pwn-broker folders, the settings or the WSL distributions
//! of whoever runs them. This checks the [`Sandbox`] they start the program in.
//!
//! It has its own `main` because it also plays `wsl.exe`: a copy of it beside the program is
//! found before the real one, and leaves a note when it is started.

mod common;

use std::fs;
use std::path::Path;
use std::process::Output;

use common::Sandbox;

const CAST: &str = concat!(
    "{\"version\":3,\"term\":{\"cols\":40,\"rows\":10},\"timestamp\":1776400000,\"title\":\"forest dc01 box-1\"}\n",
    "[0.1,\"o\",\"hello\\r\\n\"]\n",
);

fn main() {
    let me = std::env::current_exe().unwrap();
    if me.file_stem().is_some_and(|name| name == "wsl") {
        let args: Vec<String> = std::env::args().skip(1).collect();
        fs::write(note(me.parent().unwrap()), args.join(" ")).unwrap();
        std::process::exit(1);
    }

    the_program_stays_in_the_folder_it_is_given(&me);
    the_other_tests_start_the_program_in_a_sandbox();
    println!("isolation: ok");
}

fn note(bin: &Path) -> std::path::PathBuf {
    bin.join("wsl-was-started.txt")
}

fn the_program_stays_in_the_folder_it_is_given(me: &Path) {
    let sandbox = Sandbox::new();
    let bin = sandbox.root.path().join("bin");
    if cfg!(windows) {
        fs::copy(me, bin.join("wsl.exe")).unwrap();
    }
    let cast = sandbox.root.path().join("demo.cast");
    fs::write(&cast, CAST).unwrap();
    let cast = cast.to_str().unwrap();

    let run = |args: &[&str]| -> Output {
        let out = sandbox.command().args(args).output().unwrap();
        let wsl = fs::read_to_string(note(&bin)).ok();
        assert_eq!(wsl, None, "`pwn-term {}` started wsl.exe", args.join(" "));
        assert!(out.status.success(), "{args:?} failed: {out:?}");
        out
    };
    let text = |out: Output| {
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
    };

    run(&["--version"]);
    run(&["--help"]);
    run(&["playbooks"]);
    run(&["status", "--json"]);
    run(&["cast-text", cast]);
    assert!(sandbox.root.path().join("demo.txt").is_file());

    let config = text(run(&["config"]));
    let settings = sandbox.config();
    assert!(
        config
            .lines()
            .next()
            .unwrap()
            .contains(settings.to_str().unwrap()),
        "read other settings than {}: {config}",
        settings.display()
    );

    // There is no pwn-broker in the sandbox, so `status` names the folders it looked in.
    let status = text(run(&["status"]));
    for folder in [&sandbox.opt, &sandbox.home] {
        assert!(
            status.contains(folder.to_str().unwrap()),
            "did not look in {}: {status}",
            folder.display()
        );
    }

    // The note works: left to choose its own backend, the program asks for `wsl.exe`.
    if cfg!(windows) {
        let out = sandbox
            .command_with_default_backend()
            .arg("config")
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(note(&bin).is_file(), "the stand-in was not started");
    }
}

fn the_other_tests_start_the_program_in_a_sandbox() {
    assert!(
        !include_str!("integration.rs").contains("CARGO_BIN_EXE"),
        "start the program with `Sandbox::command`"
    );
}
