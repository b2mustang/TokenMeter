//! The command line of the server.
#[cfg(windows)]
mod service;

use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::ExitCode;

use tokenmeter_remote::Address;
use tokenmeter_server::{
    Data, ModelProvider, ModelServer, ModelSettings, Protection, Server, ServerError,
};

/// Both are provisional, and not registered for anything known to this project.
const DEFAULT_PORT: u16 = 47_800;
const DEFAULT_MODELS_PORT: u16 = 47_801;
const USAGE: &str = "\
Collects TokenMeter reports in a company's own network.

  tokenmeter-server setup <folder> --address <name or IP> [--port <port>] [--listen <IP>]
      Make a new server. The address is how the other computers reach this one.
  tokenmeter-server add <folder> <person> [--reader]
      Give a person access and show their connection code once. With --reader,
      they can also read the reports of everyone. For a person who already has
      access, this replaces the code.
  tokenmeter-server add <folder> <person> --models
      Give a person a key for the model server and show it once.
  tokenmeter-server remove <folder> <person>
      Take a person's access away. Their reports stay.
  tokenmeter-server list <folder>
      Show who has access.
  tokenmeter-server models <folder> --provider <ollama or lmstudio>
      (--certificate <file> --key <file> | --unprotected)
      [--port <port>] [--listen <IP>] [--model-port <port>]
      Stand in front of the Ollama or LM Studio on this computer and count what
      each person uses. The certificate and its private key are PEM files. With
      --unprotected, keys, prompts and replies can be read in the network.
  tokenmeter-server models <folder> --off
      Stop standing in front of it.
  tokenmeter-server run <folder>
      Run until the program is stopped.";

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

fn add_models(folder: &Path, name: &str) -> Result<(), Failure> {
    let data = Data::open(folder)?;
    let key = data.add_model_key(name)?;
    println!("Key for the model server for {name}:\n\n{}\n", key.expose());
    if let Some(models) = data.models() {
        println!("Address: {}", models_address(&data, models));
    }
    println!("Give the key only to this person. It is not shown again.");
    Ok(())
}

/// How the other computers reach the gateway in front of the model server.
fn models_address(data: &Data, models: &ModelSettings) -> String {
    let scheme = match models.protection {
        Protection::Certificate { .. } => "https",
        Protection::None => "http",
    };
    let address = Address::new(data.address().host(), models.listen.port());
    address.map_or_else(String::new, |address| format!("{scheme}://{address}"))
}

const UNPROTECTED: &str =
    "Warning: keys, prompts and replies of the model server cross the network unprotected.";

fn models(folder: &Path, options: &[&str]) -> Result<(), Failure> {
    let mut data = Data::open(folder)?;
    if options == ["--off"] {
        data.set_models(None)?;
        println!("The model server is off after the next start.");
        return Ok(());
    }
    let (mut provider, mut certificate, mut key, mut unprotected) = (None, None, None, false);
    let (mut port, mut model_port) = (DEFAULT_MODELS_PORT, None);
    let mut ip = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
    // The program may be started from another folder later.
    let file = |value: &str| std::path::absolute(value).map_err(|_| Failure::Usage);
    let mut options = options.iter().copied();
    while let Some(option) = options.next() {
        if option == "--unprotected" {
            unprotected = true;
            continue;
        }
        let value = options.next().ok_or(Failure::Usage)?;
        match option {
            "--provider" => {
                provider = Some(match value {
                    "ollama" => ModelProvider::Ollama,
                    "lmstudio" => ModelProvider::LmStudio,
                    _ => return Err(Failure::Usage),
                });
            }
            "--certificate" => certificate = Some(file(value)?),
            "--key" => key = Some(file(value)?),
            "--port" => port = value.parse().map_err(|_| Failure::Usage)?,
            "--listen" => ip = value.parse().map_err(|_| Failure::Usage)?,
            "--model-port" => model_port = Some(value.parse().map_err(|_| Failure::Usage)?),
            _ => return Err(Failure::Usage),
        }
    }
    let provider = provider.ok_or(Failure::Usage)?;
    let settings = ModelSettings {
        provider,
        listen: SocketAddr::new(ip, port),
        model_port: model_port.unwrap_or(match provider {
            ModelProvider::Ollama => 11_434,
            ModelProvider::LmStudio => 1_234,
        }),
        protection: match (certificate, key, unprotected) {
            (Some(certificate), Some(private_key), false) => Protection::Certificate {
                certificate,
                private_key,
            },
            (None, None, true) => Protection::None,
            _ => return Err(Failure::Usage),
        },
    };
    let address = models_address(&data, &settings);
    if settings.protection == Protection::None {
        println!("{UNPROTECTED}");
    }
    data.set_models(Some(settings))?;
    println!("After the next start, people reach the models at {address}.");
    println!("Give each of them a key: tokenmeter-server add <folder> <person> --models");
    Ok(())
}

fn list(folder: &Path) -> Result<(), Failure> {
    for person in Data::open(folder)?.people()? {
        let access: Vec<_> = [
            (person.reports(), "reports"),
            (person.reports() && person.reader, "reads everyone"),
            (person.uses_models(), "uses models"),
        ]
        .into_iter()
        .filter_map(|(has, right)| has.then_some(right))
        .collect();
        if access.is_empty() {
            println!("{}: no access", person.name);
        } else {
            println!("{}: {}", person.name, access.join(", "));
        }
    }
    Ok(())
}

/// Wait until the system or the administrator stops the program.
async fn stopped() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut end) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = end.recv() => return,
                _ = tokio::signal::ctrl_c() => return,
            }
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows::{ctrl_break, ctrl_close, ctrl_shutdown};
        if let (Ok(mut stop), Ok(mut close), Ok(mut end)) =
            (ctrl_break(), ctrl_close(), ctrl_shutdown())
        {
            tokio::select! {
                _ = stop.recv() => return,
                _ = close.recv() => return,
                _ = end.recv() => return,
                _ = tokio::signal::ctrl_c() => return,
            }
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

fn run(folder: &Path) -> Result<(), Failure> {
    let ready = |server: &Server, models: Option<&(ModelServer, Protection)>| {
        println!("Accepting reports on {}.", server.address());
        if let Some((models, protection)) = models {
            println!("Passing on requests to the models on {}.", models.address());
            if *protection == Protection::None {
                println!("{UNPROTECTED}");
            }
        }
    };
    Ok(serve(folder, ready, stopped())?)
}

/// Run both parts until `stop`. `ready` follows when both accept connections.
fn serve(
    folder: &Path,
    ready: impl FnOnce(&Server, Option<&(ModelServer, Protection)>),
    stop: impl Future<Output = ()>,
) -> Result<(), ServerError> {
    let data = Data::open(folder)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build();
    runtime.map_err(|_| ServerError::Storage)?.block_on(async {
        let server = Server::start(data.clone()).await?;
        let models = match data.models() {
            Some(settings) => {
                let models = ModelServer::start(data.clone(), settings).await?;
                Some((models, settings.protection.clone()))
            }
            None => None,
        };
        ready(&server, models.as_ref());
        tokio::select! {
            () = server.wait() => {}
            () = stop => {}
        }
        if let Some((models, _)) = models {
            models.stop().await;
        }
        Ok(())
    })
}

fn execute(arguments: &[&str]) -> Result<(), Failure> {
    match arguments {
        ["setup", folder, options @ ..] => setup(Path::new(folder), options),
        ["add", folder, name] => add(Path::new(folder), name, false),
        ["add", folder, name, "--reader"] => add(Path::new(folder), name, true),
        ["add", folder, name, "--models"] => add_models(Path::new(folder), name),
        ["models", folder, options @ ..] => models(Path::new(folder), options),
        ["remove", folder, name] => {
            Data::open(Path::new(folder))?.remove(name)?;
            println!("{name} no longer has access.");
            Ok(())
        }
        ["list", folder] => list(Path::new(folder)),
        ["run", folder] => run(Path::new(folder)),
        // Only Windows itself can start it this way, so the usage leaves it out.
        #[cfg(windows)]
        ["service", _] if service::run() => Ok(()),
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
