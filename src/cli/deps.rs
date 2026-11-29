use crate::packages::{self, Dependency};
use anyhow::Result;
use clap::{Arg, ArgAction, ArgMatches, Command};
use std::path::Path;

pub fn command() -> Command {
    let project = || {
        Arg::new("project")
            .long("project")
            .default_value(".")
            .help("Project directory containing vectrune.toml")
    };
    let require_signed = || {
        Arg::new("require-signed")
            .long("require-signed")
            .action(ArgAction::SetTrue)
            .help("Require verified signatures for all direct and transitive dependencies")
    };
    let trusted_signer = || {
        Arg::new("trusted-signer")
            .long("trusted-signer")
            .value_name("PRIMARY_FINGERPRINT")
            .action(ArgAction::Append)
            .help("Allow this primary signer for dependencies; repeat to allow multiple signers")
    };
    Command::new("deps")
        .about("Manage Git dependencies")
        .subcommand_required(true)
        .subcommand(
            Command::new("add")
                .about("Add a Git dependency to the manifest")
                .arg(Arg::new("url").required(true))
                .arg(Arg::new("name").long("name").required(true))
                .arg(
                    Arg::new("tag")
                        .long("tag")
                        .conflicts_with("rev")
                        .required_unless_present("rev"),
                )
                .arg(
                    Arg::new("rev")
                        .long("rev")
                        .conflicts_with("tag")
                        .required_unless_present("tag"),
                )
                .arg(
                    Arg::new("signer")
                        .long("signer")
                        .value_name("FINGERPRINT")
                        .help("Require an OpenPGP signature from this primary key fingerprint"),
                )
                .arg(project()),
        )
        .subcommand(
            Command::new("install")
                .about("Install locked dependencies or create the lockfile")
                .arg(Arg::new("locked").long("locked").action(ArgAction::SetTrue))
                .arg(require_signed())
                .arg(trusted_signer())
                .arg(project()),
        )
        .subcommand(
            Command::new("update")
                .about("Resolve dependencies and update the lockfile")
                .arg(require_signed())
                .arg(trusted_signer())
                .arg(project()),
        )
        .subcommand(
            Command::new("info")
                .about("Show an installed dependency's declared metadata as JSON")
                .arg(
                    Arg::new("name")
                        .required(true)
                        .help("Dependency alias path, e.g. outer/inner"),
                )
                .arg(project()),
        )
}

pub fn run(args: &ArgMatches) -> Result<()> {
    let (name, args) = args.subcommand().expect("subcommand required");
    let root = Path::new(
        args.get_one::<String>("project")
            .expect("project has default"),
    );
    match name {
        "add" => {
            packages::add(
                root,
                args.get_one::<String>("name").unwrap(),
                Dependency {
                    git: args.get_one::<String>("url").unwrap().clone(),
                    tag: args.get_one::<String>("tag").cloned(),
                    rev: args.get_one::<String>("rev").cloned(),
                    signer: args.get_one::<String>("signer").cloned(),
                },
            )?;
            println!("Dependency added. Run `vectrune deps update` to resolve and install it.");
        }
        "install" | "update" => {
            let update = name == "update";
            let locked = name == "install" && args.get_flag("locked");
            if let Some(signers) = args.get_many::<String>("trusted-signer") {
                let signers = signers.cloned().collect::<Vec<_>>();
                packages::install_with_trusted_signers(
                    root,
                    update,
                    locked,
                    args.get_flag("require-signed"),
                    &signers,
                )?;
            } else if args.get_flag("require-signed") {
                packages::install_with_policy(root, update, locked, true)?;
            } else {
                packages::install(root, update, locked)?;
            }
            println!("Dependencies installed.");
        }
        "info" => {
            let info = packages::info(root, args.get_one::<String>("name").unwrap())?;
            println!("{}", serde_json::to_string_pretty(&info)?);
        }
        _ => unreachable!(),
    }
    Ok(())
}
