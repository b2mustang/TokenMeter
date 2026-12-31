//! The command line of the report server.
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::ExitCode;

use tokenmeter_server::{Data, Server, ServerError};

/// Provisional, and not registered for anything known to this project.
const DEFAULT_PORT: u16 = 47_800;
const USAGE: &str = "\
Collects TokenMeter reports in a company's own network.

  tokenmeter-server setup <folder> --address <name or IP> [--port <port>] [--listen <IP>]
      Make a new server. The address is how the other computers reach this one.
  tokenmeter-server add <folder> <person> [--reader]
      Give a person access and show their connection code once. With --reader,
      they can also read the reports of everyone. For a person who already has
      access, this replaces the code.
  tokenmeter-server remove <folder> <person>
      Take a person's access away. Their reports stay.
  tokenmeter-server list <folder>
      Show who has access.
  tokenmeter-server run <folder>
      Accept reports until the program is stopped.";

enum Failure {
    Usage,
    Server(ServerError),
}

impl From<ServerError> for Failure {
    fn from(error: ServerError) -> Self {
        Self::Server(error)
    }
}

fn setup(folder: &Path, options: &[&str]) -> Result<(), Failure> {
    let (mut host, mut port, mut ip) = (None, DEFAULT_PORT, IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    for option in options.chunks(2) {
        match option {
            ["--address", value] => host = Some(*value),
            ["--port", value] => port = value.parse().map_err(|_| Failure::Usage)?,
            ["--listen", value] => ip = value.parse().map_err(|_| Failure::Usage)?,
            _ => return Err(Failure::Usage),
        }
    }
    let host = host.ok_or(Failure::Usage)?;
    let data = Data::create(folder, host, SocketAddr::new(ip, port))?;
    println!("The server is set up for {}.", data.address());
    println!(
        "Only its administrator and its own account may open {}.",
        folder.display()
    );
    println!("Next, add the first person: tokenmeter-server add <folder> <person>");
    Ok(())
}

fn add(folder: &Path, name: &str, reader: bool) -> Result<(), Failure> {
    let connection = Data::open(folder)?.add(name, reader)?;
    println!("Connection code for {name}:\n\n{}\n", connection.code());
    println!("It has a personal key. Give it only to this person. It is not shown again.");
    Ok(())
}

fn list(folder: &Path) -> Result<(), Failure> {
    for person in Data::open(folder)?.people()? {
        let access = match (person.has_access(), person.reader) {
            (false, _) => "no access",
            (true, false) => "reports",
            (true, true) => "reports and reads everyone",
        };
        println!("{}: {access}", person.name);
    }
    Ok(())
}

fn run(folder: &Path) -> Result<(), Failure> {
    let data = Data::open(folder)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build();
    runtime.map_err(|_| ServerError::Storage)?.block_on(async {
        let server = Server::start(data).await?;
        println!("Accepting reports on {}.", server.address());
        server.wait().await;
        Ok(())
    })
}

fn execute(arguments: &[&str]) -> Result<(), Failure> {
    match arguments {
        ["setup", folder, options @ ..] => setup(Path::new(folder), options),
        ["add", folder, name] => add(Path::new(folder), name, false),
        ["add", folder, name, "--reader"] => add(Path::new(folder), name, true),
        ["remove", folder, name] => {
            Data::open(Path::new(folder))?.remove(name)?;
            println!("{name} no longer has access.");
            Ok(())
        }
        ["list", folder] => list(Path::new(folder)),
        ["run", folder] => run(Path::new(folder)),
        _ => Err(Failure::Usage),
    }
}

fn main() -> ExitCode {
    let arguments: Result<Vec<_>, _> = std::env::args_os()
        .skip(1)
        .map(|a| a.into_string())
        .collect();
    let result = match &arguments {
        Ok(arguments) => execute(&arguments.iter().map(String::as_str).collect::<Vec<_>>()),
        Err(_) => Err(Failure::Usage),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Usage) => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
        Err(Failure::Server(error)) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
