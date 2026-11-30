use crate::native::approval;
use anyhow::{Context, Result};
use clap::{Arg, ArgMatches, Command};
use std::path::{Path, PathBuf};

pub fn command() -> Command {
    let project = || {
        Arg::new("project")
            .long("project")
            .default_value(".")
            .help("Project directory")
    };
    let owner = || {
        Arg::new("package")
            .long("package")
            .required(true)
            .help("Native owner declared in the package manifest")
    };
    Command::new("native")
        .about("Inspect and approve experimental native libraries")
        .subcommand_required(true)
        .subcommand(
            Command::new("inspect")
                .about("Print a library path and SHA-256 without loading it")
                .arg(Arg::new("library").required(true)),
        )
        .subcommand(
            Command::new("approve")
                .about("Approve a package library for one project without loading it")
                .arg(Arg::new("library").required(true))
                .arg(
                    Arg::new("sha256")
                        .long("sha256")
                        .required(true)
                        .help("Independently reviewed SHA-256"),
                )
                .arg(project())
                .arg(owner()),
        )
        .subcommand(
            Command::new("status")
                .about("Check a package approval and current library digest")
                .arg(project())
                .arg(owner()),
        )
        .subcommand(
            Command::new("revoke")
                .about("Revoke a package approval")
                .arg(project())
                .arg(owner()),
        )
}

pub fn run(args: &ArgMatches) -> Result<()> {
    let (name, args) = args.subcommand().expect("subcommand required");
    if name == "inspect" {
        let (path, sha256) =
            approval::inspect(Path::new(args.get_one::<String>("library").unwrap()))?;
        println!("{}\nsha256: {sha256}", path.display());
        return Ok(());
    }
    let home =
        PathBuf::from(std::env::var_os("HOME").context("HOME is required for native approvals")?);
    let project = Path::new(args.get_one::<String>("project").unwrap());
    let owner = args.get_one::<String>("package").unwrap();
    match name {
        "approve" => {
            let approval = approval::approve(
                &home,
                project,
                owner,
                Path::new(args.get_one::<String>("library").unwrap()),
                args.get_one::<String>("sha256").unwrap(),
            )?;
            println!(
                "Approved {} ({}) for package {owner} in this project.",
                approval.library.display(),
                approval.sha256
            );
            eprintln!("Native code and its dynamic dependencies are unsandboxed; path changes after verification are not prevented.");
        }
        "status" => {
            let approval = approval::resolve(&home, project, owner)?;
            println!(
                "Approved {} ({})",
                approval.library.display(),
                approval.sha256
            );
        }
        "revoke" => {
            approval::revoke(&home, project, owner)?;
            println!("Approval for {owner} revoked.");
        }
        _ => unreachable!(),
    }
    Ok(())
}
