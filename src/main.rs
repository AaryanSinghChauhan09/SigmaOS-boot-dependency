#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! sigmaos-boot-dep — boot-path dependency audit.

use boot_dependency as lib;
use std::process::ExitCode;

fn usage() -> ! {
    eprintln!("usage: sigmaos-boot-dep <cmd> [args]");
    eprintln!("  audit [target...]   audit boot-path deps for targets (default: sysinit,basic,multi-user,graphical,default)");
    eprintln!("  units               list collected boot units");
    eprintln!("  dirs                show unit search dirs");
    std::process::exit(2);
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        usage();
    }
    let dirs = lib::default_dirs();
    let known = lib::scan_units(&dirs);
    match args[1].as_str() {
        "dirs" => {
            for d in &dirs {
                println!("{}", d.display());
            }
            ExitCode::SUCCESS
        }
        "units" => {
            let targets = if args.len() > 2 {
                args[2..].to_vec()
            } else {
                lib::default_targets()
            };
            let boot = lib::boot_units(&dirs, &targets);
            for u in &boot {
                println!("{u}");
            }
            eprintln!("{} boot units across {} targets", boot.len(), targets.len());
            ExitCode::SUCCESS
        }
        "audit" => {
            let targets = if args.len() > 2 {
                args[2..].to_vec()
            } else {
                lib::default_targets()
            };
            let boot = lib::boot_units(&dirs, &targets);
            let findings = lib::audit(&boot, &known, &dirs);
            if findings.is_empty() {
                println!("ok: no missing deps among {} boot units", boot.len());
            } else {
                for f in &findings {
                    if f.kind == "missing-unit-file" {
                        println!("{}: wanted by boot target but no unit file", f.unit);
                    } else {
                        println!("{}: dep {} does not resolve", f.unit, f.dep);
                    }
                }
                eprintln!("{} findings", findings.len());
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}
