//! Runs the built program inside a throwaway folder.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use tempfile::TempDir;

/// The folder the program gets for its settings, its pwn-broker folders and everything it writes.
///
/// Without these arguments the program reads the settings and the pwn-broker folders of whoever
/// runs the tests, and on Windows it starts `wsl.exe` to look for them in a WSL distribution.
pub struct Sandbox {
    pub root: TempDir,
    pub opt: PathBuf,
    pub home: PathBuf,
    program: PathBuf,
}

impl Sandbox {
    pub fn new() -> Self {
        let root = TempDir::new().unwrap();
        let mut program = PathBuf::from(env!("CARGO_BIN_EXE_pwn-term"));
        if cfg!(windows) {
            // Windows looks for `wsl.exe` in the program's own folder first. This empty one
            // cannot run, so the real one is out of reach.
            let bin = root.path().join("bin");
            fs::create_dir(&bin).unwrap();
            fs::write(bin.join("wsl.exe"), "").unwrap();
            let beside = bin.join("pwn-term.exe");
            if fs::hard_link(&program, &beside).is_err() {
                fs::copy(&program, &beside).unwrap();
            }
            program = beside;
        }
        Self {
            opt: root.path().join("opt"),
            home: root.path().join("home"),
            root,
            program,
        }
    }

    pub fn config(&self) -> PathBuf {
        self.root.path().join("config.toml")
    }

    /// The program, kept inside the folder. Add a subcommand or flags to it.
    pub fn command(&self) -> Command {
        let mut cmd = self.command_with_default_backend();
        cmd.args(["--backend", "local"]);
        cmd
    }

    /// Like [`Self::command`], but the program picks the backend and so asks for `wsl.exe`.
    pub fn command_with_default_backend(&self) -> Command {
        let mut cmd = Command::new(&self.program);
        cmd.current_dir(self.root.path())
            .env("NO_COLOR", "1")
            .env("HOME", self.root.path())
            .env_remove("XDG_CONFIG_HOME")
            .arg("--config")
            .arg(self.config())
            .arg("--broker-opt")
            .arg(&self.opt)
            .arg("--broker-home")
            .arg(&self.home);
        cmd
    }
}
