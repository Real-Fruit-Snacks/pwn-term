//! `pwn-term` CLI and GUI entrypoint.

use std::process::ExitCode;

use clap::Parser;

use pwn_term::broker::paths::BrokerPaths;
use pwn_term::broker::playbooks::{build_auto_vars, fill_placeholders};
use pwn_term::broker::read_snapshot;
use pwn_term::cli::{Cli, Command, Console, VERSION_STR};
use pwn_term::config::Config;
use pwn_term::record::casttext::{
    infer_cast_metadata, write_text_copy, write_text_copy_exclusive,
};
use pwn_term::terminal::backend::resolve_backend;
use pwn_term::ui::{self, LaunchOptions};

fn main() -> ExitCode {
    let console = Console::detect();
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(err) => {
            let code = if err.use_stderr() { 2 } else { 0 };
            let _ = err.print();
            return ExitCode::from(code);
        }
    };

    if cli.version {
        println!("{VERSION_STR}");
        return ExitCode::SUCCESS;
    }

    let (mut config, config_path) = match Config::load(cli.config.as_deref()) {
        Ok(pair) => pair,
        Err(err) => {
            console.fail(&format!("{err} — fix the file or remove it to use defaults"));
            return ExitCode::from(1);
        }
    };

    if let Some(theme) = cli.theme {
        config.theme = theme.into();
    }
    if cli.no_highlight {
        config.highlight.enabled = false;
    }

    let backend = resolve_backend(
        &config,
        cli.backend,
        cli.wsl_distro.as_deref(),
        cli.ssh_host.as_deref(),
        cli.cwd.clone(),
        &cli.execute,
    );

    let allow_wsl_bridge = backend.is_wsl()
        || (cfg!(target_os = "windows")
            && cli.backend.is_none()
            && cli.ssh_host.is_none()
            && cli.command.is_some());
    let broker_paths = BrokerPaths::resolve(
        &config,
        cli.broker_opt.as_deref(),
        cli.broker_home.as_deref(),
        cli.wsl_distro.as_deref(),
        allow_wsl_bridge,
    );

    // Handle headless CLI subcommands
    if let Some(cmd) = cli.command {
        return run_subcommand(cmd, &config, &config_path, &broker_paths, &console);
    }

    // Launch native GUI terminal
    let opts = LaunchOptions {
        config,
        broker_paths,
        initial_backend: backend,
        initial_target: cli.target,
        start_recording: cli.record,
    };

    if let Err(err) = ui::run(opts) {
        console.fail(&err);
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

fn run_subcommand(
    cmd: Command,
    config: &Config,
    config_path: &std::path::Path,
    paths: &BrokerPaths,
    console: &Console,
) -> ExitCode {
    match cmd {
        Command::Status { json } => {
            let snap = read_snapshot(paths, None, false, 1);
            if json {
                match serde_json::to_string_pretty(&snap) {
                    Ok(s) => println!("{s}"),
                    Err(err) => {
                        console.fail(&format!("failed to serialize status: {err}"));
                        return ExitCode::from(1);
                    }
                }
                return ExitCode::SUCCESS;
            }
            if !snap.broker_available {
                console.warn(&format!(
                    "pwn-broker paths not found (opt: {}, home: {}) — pass --broker-opt / --broker-home",
                    paths.opt.display(),
                    paths.home.display()
                ));
                return ExitCode::SUCCESS;
            }
            if let Some(b) = &snap.active_box {
                let meta: Vec<&str> = [b.platform.as_str(), b.os.as_str()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect();
                let meta_suffix = if meta.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", meta.join(", "))
                };
                console.ok(&format!(
                    "box {}{} — {} target(s), {} cred(s), {} tool(s)",
                    b.name,
                    meta_suffix,
                    snap.targets.len(),
                    snap.creds.len(),
                    snap.active_tool_count
                ));
                for t in &snap.targets {
                    console.info(&format!(
                        "target {}  ips=[{}]  hosts=[{}]",
                        t.name,
                        t.ips.join(", "),
                        t.hostnames.join(", ")
                    ));
                }
            } else {
                console.info("no active box open in pwn-broker");
            }
            if let Some(ip) = &snap.vpn.address {
                console.ok(&format!(
                    "vpn {} ({})",
                    ip,
                    snap.vpn.interface.as_deref().unwrap_or("tun")
                ));
            } else {
                console.info("vpn: not active");
            }
            if let Some(srv) = &snap.serve {
                console.ok(&format!(
                    "serve {} ({} file(s))",
                    srv.base_url,
                    srv.offered.len()
                ));
            }
            if !snap.scans.is_empty() {
                for s in &snap.scans {
                    console.info(&format!("scan running: {} ({}) [{}]", s.target, s.ip, s.plan));
                }
            }
            if !snap.recordings.is_empty() {
                console.info(&format!("recordings active: {}", snap.recordings.len()));
            }
            console.info(&format!("playbooks installed: {}", snap.playbooks.len()));
            ExitCode::SUCCESS
        }

        Command::Playbooks {
            name,
            json,
            include_secrets,
        } => {
            let snap = read_snapshot(paths, None, false, 1);
            if let Some(wanted) = name {
                let found = snap
                    .playbooks
                    .iter()
                    .find(|p| p.name == wanted || p.rel == wanted);
                let Some(pb) = found else {
                    console.fail(&format!(
                        "no playbook matching '{wanted}' found ({} installed)",
                        snap.playbooks.len()
                    ));
                    return ExitCode::from(1);
                };
                let vars = build_auto_vars(
                    &snap,
                    None,
                    None,
                    config.broker.default_lport,
                    include_secrets,
                );
                if json {
                    let filled_cmds: Vec<_> = pb
                        .commands
                        .iter()
                        .map(|c| {
                            let (cmd, rem) = fill_placeholders(&c.command, &vars);
                            serde_json::json!({
                                "section": c.section,
                                "command": cmd,
                                "unfilled": rem,
                            })
                        })
                        .collect();
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "rel": pb.rel,
                            "title": pb.title,
                            "commands": filled_cmds,
                        }))
                        .unwrap()
                    );
                } else {
                    console.ok(&format!("{} — {}", pb.rel, pb.title));
                    for c in &pb.commands {
                        let (filled, rem) = fill_placeholders(&c.command, &vars);
                        if !c.section.is_empty() {
                            console.info(&c.section);
                        }
                        console.prompt(&filled);
                        if !rem.is_empty() {
                            console.warn(&format!("unfilled: {}", rem.join(", ")));
                        }
                    }
                }
                return ExitCode::SUCCESS;
            }

            if json {
                let list: Vec<_> = snap
                    .playbooks
                    .iter()
                    .map(|p| {
                        serde_json::json!({
                            "name": p.name,
                            "rel": p.rel,
                            "title": p.title,
                            "commands": p.commands.len(),
                        })
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&list).unwrap());
            } else if snap.playbooks.is_empty() {
                console.empty("0 playbooks installed — run `tool install playbooks` in pwn-broker");
            } else {
                for p in &snap.playbooks {
                    println!("{:<28}  {}", p.rel, p.title);
                }
            }
            ExitCode::SUCCESS
        }

        Command::Config { init } => {
            if init {
                if config_path.exists() {
                    console.info(&format!("config already exists at {}", config_path.display()));
                } else if let Err(err) = config.save_starter(config_path) {
                    console.fail(&format!("{err}"));
                    return ExitCode::from(1);
                } else {
                    console.ok(&format!("wrote starter config to {}", config_path.display()));
                }
            }
            console.info(&format!("config path: {}", config_path.display()));
            println!("{}", toml::to_string_pretty(config).unwrap());
            ExitCode::SUCCESS
        }

        Command::CastText {
            cast,
            box_name,
            box_id,
            target,
            force,
        } => {
            let txt_target = cast.with_extension("txt");
            if txt_target.exists() && !force {
                console.fail(&format!(
                    "{} already exists — pass --force to overwrite",
                    txt_target.display()
                ));
                return ExitCode::from(1);
            }
            let inferred = infer_cast_metadata(&cast);
            let final_box = box_name
                .or_else(|| inferred.as_ref().map(|(b, _, _)| b.clone()))
                .unwrap_or_else(|| "box".to_string());
            let final_target = target
                .or_else(|| inferred.as_ref().map(|(_, t, _)| t.clone()))
                .unwrap_or_else(|| "target".to_string());
            let final_id = box_id
                .or_else(|| inferred.as_ref().map(|(_, _, id)| id.clone()))
                .unwrap_or_default();
            let res = if force {
                write_text_copy(&cast, &final_box, &final_id, &final_target)
            } else {
                write_text_copy_exclusive(&cast, &final_box, &final_id, &final_target)
            };
            match res {
                Ok(out) => {
                    console.ok(&format!("rendered {}", out.display()));
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    console.fail(&format!("{err}"));
                    ExitCode::from(1)
                }
            }
        }
    }
}
