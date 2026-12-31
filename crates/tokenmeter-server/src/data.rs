//! The server's own folder: its address, its certificate, the people and their
//! reports. Whoever can read it can pose as the server, so it is private.
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokenmeter_remote::{Address, Connection, Fingerprint, Key};
use tokenmeter_report::{
    LONGEST_NAME, MAX_REPORTS, Origin, Report, Row, file_name, is_label, report_ids,
};
use uuid::Uuid;

const SETTINGS: &str = "server.json";
const CERTIFICATE: &str = "certificate.der";
const PRIVATE_KEY: &str = "private-key.der";
const PEOPLE: &str = "people.json";
const LOCK: &str = "lock";
const REPORTS: &str = "reports";
const VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServerError {
    /// There is a server in this folder already.
    Exists,
    /// There is no complete server in this folder.
    Missing,
    InvalidAddress,
    InvalidName,
    UnknownPerson,
    PortUnavailable,
    /// The company's certificate or its key cannot be used.
    InvalidCertificate,
    /// Nobody has set up the gateway in front of a model server.
    NoModels,
    Random,
    Storage,
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Exists => "This folder already has a server. Choose a new one.",
            Self::Missing => "This folder has no server, or its files are damaged.",
            Self::InvalidAddress => {
                "The address must be a host name or an IP address, without https:// or a port."
            }
            Self::InvalidName => "A name has 1 to 80 characters in one line.",
            Self::UnknownPerson => "Nobody with this name has access.",
            Self::PortUnavailable => "This address or port cannot be used. Is it already in use?",
            Self::InvalidCertificate => {
                "The certificate and its private key must be two readable PEM files that belong together."
            }
            Self::NoModels => "Set up the model server first, with the command models.",
            Self::Random => "The system gave no random numbers.",
            Self::Storage => "A file in the server's folder cannot be read or written.",
        })
    }
}
impl std::error::Error for ServerError {}
impl From<io::Error> for ServerError {
    fn from(_: io::Error) -> Self {
        Self::Storage
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelProvider {
    Ollama,
    LmStudio,
}

/// How requests to the model server cross the network.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Protection {
    /// TLS with a certificate that the company's computers trust, in PEM files.
    /// The tools that use the models check it in the usual way.
    #[serde(rename_all = "camelCase")]
    Certificate {
        certificate: PathBuf,
        private_key: PathBuf,
    },
    /// Nothing. Keys, prompts and replies can be read on the way.
    None,
}

/// The gateway in front of the company's own model server.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelSettings {
    pub provider: ModelProvider,
    pub listen: SocketAddr,
    /// Where the model server listens on this computer, on 127.0.0.1.
    pub model_port: u16,
    pub protection: Protection,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Settings {
    version: u32,
    /// What the connection codes say.
    address: String,
    /// Where the server listens on this computer.
    listen: SocketAddr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    models: Option<ModelSettings>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Person {
    /// Random. The names of this person's report files begin with a part of it.
    id: Uuid,
    pub name: String,
    /// The digest of the key. None if the person no longer has access.
    key: Option<String>,
    /// Whether this person may read the reports of everyone.
    pub reader: bool,
    /// The digest of the key for the model server. It is another one, because
    /// the tools that hold it may protect it less.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model_key: Option<String>,
}

impl Person {
    /// Whether this person can send reports.
    pub fn reports(&self) -> bool {
        self.key.is_some()
    }

    /// Whether this person can use the model server.
    pub fn uses_models(&self) -> bool {
        self.model_key.is_some()
    }

    /// The name of the report file for one of this person's installations. Nobody
    /// can reach the file of another person, whatever their report says.
    fn report_id(&self, installation: Uuid) -> Uuid {
        file_id(self.id, installation.as_bytes())
    }

    fn owns(&self, report: Uuid) -> bool {
        report.as_bytes()[..8] == self.id.as_bytes()[..8]
    }
}

fn file_id(person: Uuid, installation: &[u8]) -> Uuid {
    let digest = Sha256::digest(installation);
    let mut id = *person.as_bytes();
    id[8..].copy_from_slice(&digest[..8]);
    Uuid::from_bytes(id)
}

/// Stands in for the number of an installation. No number is this long.
const MODEL_SERVER: &[u8] = b"tokenmeter-model-server";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct People {
    version: u32,
    people: Vec<Person>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StoreFailure {
    /// This person or the server has as many reports as it accepts.
    Full,
    Storage,
}

/// Readable only for the account of the server. Windows takes the permissions of
/// the folder above.
fn private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    #[cfg(unix)]
    hand_over(&file.metadata()?, path, |user, group| {
        std::os::unix::fs::fchown(&file, Some(user), Some(group))
    })?;
    Ok(file)
}

/// An administrator may run a command for a server that has an own account. What
/// root creates then belongs to the owner of the folder, or the server could not
/// read it. Only for something that this process has just created.
#[cfg(unix)]
fn hand_over(
    created: &fs::Metadata,
    path: &Path,
    give: impl FnOnce(u32, u32) -> io::Result<()>,
) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let owner = fs::metadata(folder)?;
    if created.uid() != 0 || owner.uid() == 0 {
        return Ok(());
    }
    give(owner.uid(), owner.gid())
}

/// A folder inside the folder of a server.
fn private_subfolder(path: &Path) -> io::Result<()> {
    private_folder(path)?;
    #[cfg(unix)]
    hand_over(&fs::symlink_metadata(path)?, path, |user, group| {
        std::os::unix::fs::lchown(path, Some(user), Some(group))
    })?;
    Ok(())
}

fn private_folder(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(false);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

fn make_private(folder: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::set_permissions(folder, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    #[cfg(not(unix))]
    let _ = folder;
    Ok(())
}

fn write_new(path: &Path, content: &[u8]) -> io::Result<()> {
    let mut file = private_file(path)?;
    file.write_all(content)?;
    file.sync_all()
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, ServerError> {
    let text = fs::read(path).map_err(|_| ServerError::Missing)?;
    serde_json::from_slice(&text).map_err(|_| ServerError::Missing)
}

pub(crate) fn now_ms() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |d| d.as_millis() as i64)
}

/// The folder of one server.
#[derive(Clone, Debug)]
pub struct Data {
    folder: PathBuf,
    address: Address,
    settings: Settings,
}

impl Data {
    /// Set up a new server in a folder that does not exist yet or is empty.
    pub fn create(folder: &Path, host: &str, listen: SocketAddr) -> Result<Self, ServerError> {
        let address = Address::new(host, listen.port()).ok_or(ServerError::InvalidAddress)?;
        match fs::read_dir(folder).map(|mut entries| entries.next().is_none()) {
            Ok(false) => return Err(ServerError::Exists),
            // An administrator may have made it, with permissions of their own.
            Ok(true) => make_private(folder)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => private_folder(folder)?,
            Err(_) => return Err(ServerError::Storage),
        }
        private_subfolder(&folder.join(REPORTS))?;
        // The name in the certificate means nothing. A code names its digest.
        let own = rcgen::generate_simple_self_signed(["tokenmeter-server".to_owned()]);
        let own = own.map_err(|_| ServerError::Random)?;
        write_new(&folder.join(CERTIFICATE), own.cert.der())?;
        write_new(&folder.join(PRIVATE_KEY), &own.signing_key.serialize_der())?;
        let data = Self {
            folder: folder.to_owned(),
            settings: Settings {
                version: VERSION,
                address: address.host().to_owned(),
                listen,
                models: None,
            },
            address,
        };
        data.save_people(Vec::new())?;
        // Last, because `open` needs it. A setup that was cut short is no server.
        data.replace(SETTINGS, &data.settings)?;
        Ok(data)
    }

    pub fn open(folder: &Path) -> Result<Self, ServerError> {
        let settings: Settings = read_json(&folder.join(SETTINGS))?;
        let address = Address::new(&settings.address, settings.listen.port());
        let address = address.filter(|_| settings.version == VERSION);
        Ok(Self {
            folder: folder.to_owned(),
            address: address.ok_or(ServerError::Missing)?,
            settings,
        })
    }

    pub fn address(&self) -> &Address {
        &self.address
    }

    pub fn listen(&self) -> SocketAddr {
        self.settings.listen
    }

    pub fn models(&self) -> Option<&ModelSettings> {
        self.settings.models.as_ref()
    }

    /// Stand in front of a model server, or no longer. A running server has to be
    /// started again.
    pub fn set_models(&mut self, models: Option<ModelSettings>) -> Result<(), ServerError> {
        if let Some(models) = &models {
            crate::models::protection(models)?;
        }
        let settings = Settings {
            models,
            ..self.settings.clone()
        };
        self.replace(SETTINGS, &settings)?;
        self.settings = settings;
        Ok(())
    }

    /// The reports, in the form of a shared folder.
    pub fn reports(&self) -> PathBuf {
        self.folder.join(REPORTS)
    }

    pub(crate) fn certificate(&self) -> Result<Vec<u8>, ServerError> {
        fs::read(self.folder.join(CERTIFICATE)).map_err(|_| ServerError::Missing)
    }

    pub(crate) fn private_key(&self) -> Result<Vec<u8>, ServerError> {
        fs::read(self.folder.join(PRIVATE_KEY)).map_err(|_| ServerError::Missing)
    }

    /// Everyone who has or had access, in order of name.
    pub fn people(&self) -> Result<Vec<Person>, ServerError> {
        let people: People = read_json(&self.folder.join(PEOPLE))?;
        let valid = people.version == VERSION;
        valid.then_some(people.people).ok_or(ServerError::Missing)
    }

    fn save_people(&self, mut people: Vec<Person>) -> Result<(), ServerError> {
        people.sort_by_key(|person| person.name.to_lowercase());
        let version = VERSION;
        self.replace(PEOPLE, &People { version, people })
    }

    /// Replace a file as a whole, so a crash leaves the old or the new one.
    fn replace(&self, name: &str, content: &impl Serialize) -> Result<(), ServerError> {
        let content = serde_json::to_vec_pretty(content).map_err(io::Error::from)?;
        let temporary = self.folder.join(format!("{name}.{}.new", Uuid::new_v4()));
        let written = write_new(&temporary, &content)
            .and_then(|()| fs::rename(&temporary, self.folder.join(name)));
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        Ok(written?)
    }

    /// Change the people while no other process does. A running server notices it
    /// with the next request.
    fn change<T>(
        &self,
        work: impl FnOnce(&mut Vec<Person>) -> Result<T, ServerError>,
    ) -> Result<T, ServerError> {
        let path = self.folder.join(LOCK);
        let lock = match private_file(&path) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                OpenOptions::new().write(true).open(&path)?
            }
            created => created?,
        };
        lock.lock()?;
        let mut people = self.people()?;
        let result = work(&mut people)?;
        self.save_people(people)?;
        Ok(result)
    }

    /// Give a person a new key. An earlier key of theirs stops working, and their
    /// earlier reports stay theirs, so nothing counts twice.
    pub fn add(&self, name: &str, reader: bool) -> Result<Connection, ServerError> {
        let connection = Connection {
            address: self.address.clone(),
            certificate: Fingerprint::of(&self.certificate()?),
            key: Key::generate().ok_or(ServerError::Random)?,
        };
        self.change_person(name, |person| {
            person.key = Some(connection.key.digest());
            person.reader = reader;
        })?;
        Ok(connection)
    }

    /// Give a person a new key for the model server. An earlier one stops working.
    pub fn add_model_key(&self, name: &str) -> Result<Key, ServerError> {
        self.models().ok_or(ServerError::NoModels)?;
        let key = Key::generate().ok_or(ServerError::Random)?;
        self.change_person(name, |person| person.model_key = Some(key.digest()))?;
        Ok(key)
    }

    fn change_person(
        &self,
        name: &str,
        change: impl FnOnce(&mut Person),
    ) -> Result<(), ServerError> {
        if !is_label(name, LONGEST_NAME) {
            return Err(ServerError::InvalidName);
        }
        self.change(|people| {
            let lower = name.to_lowercase();
            let known = people.iter().position(|p| p.name.to_lowercase() == lower);
            let index = known.unwrap_or_else(|| {
                people.push(Person {
                    id: Uuid::new_v4(),
                    name: name.to_owned(),
                    key: None,
                    reader: false,
                    model_key: None,
                });
                people.len() - 1
            });
            change(&mut people[index]);
            Ok(())
        })
    }

    /// Take a person's access away. Their reports stay.
    pub fn remove(&self, name: &str) -> Result<(), ServerError> {
        self.change(|people| {
            let lower = name.to_lowercase();
            let mut all = people.iter_mut();
            let has_access = |p: &Person| p.reports() || p.uses_models();
            let person = all.find(|p| has_access(p) && p.name.to_lowercase() == lower);
            let person = person.ok_or(ServerError::UnknownPerson)?;
            (person.key, person.model_key, person.reader) = (None, None, false);
            Ok(())
        })
    }

    pub(crate) fn person_with(&self, key: &Key) -> Result<Option<Person>, ServerError> {
        let digest = Some(key.digest());
        Ok(self.people()?.into_iter().find(|p| p.key == digest))
    }

    pub(crate) fn person_with_model_key(&self, key: &Key) -> Option<Uuid> {
        let digest = Some(key.digest());
        let mut people = self.people().ok()?.into_iter();
        people.find(|p| p.model_key == digest).map(|p| p.id)
    }

    /// What the model server counted for a person before. A damaged file is kept
    /// under another name, and counting starts again.
    pub(crate) fn model_rows(&self, person: Uuid) -> Result<Vec<Row>, ServerError> {
        let (folder, id) = (self.reports(), file_id(person, MODEL_SERVER));
        if let Some(report) = Report::read(&folder, id) {
            return Ok(report.rows);
        }
        if report_ids(&folder)?.contains(&id) {
            let file = folder.join(file_name(id));
            let kept = format!("{}.damaged-{}", file_name(id), now_ms());
            fs::rename(file, folder.join(kept))?;
            eprintln!("A damaged report was set aside in {}.", folder.display());
        }
        Ok(Vec::new())
    }

    /// Replace what the model server counted for a person.
    pub(crate) fn store_model_rows(&self, person: Uuid, rows: &[Row]) -> Result<(), ServerError> {
        let people = self.people()?;
        let known = people.iter().find(|p| p.id == person);
        let name = known.ok_or(ServerError::UnknownPerson)?.name.clone();
        let id = file_id(person, MODEL_SERVER);
        let report = Report::new(id, name, now_ms(), rows.to_vec());
        let mut report = report.ok_or(ServerError::Storage)?;
        report.origin = Origin::ModelServer;
        Ok(report.write(&self.reports())?)
    }

    /// Keep a report under the name that belongs to the key, not the one in it.
    /// Only one call may run at a time.
    pub(crate) fn store(
        &self,
        person: &Person,
        mut report: Report,
        most: usize,
    ) -> Result<(), StoreFailure> {
        let folder = self.reports();
        report.id = person.report_id(report.id);
        report.name.clone_from(&person.name);
        report.origin = Origin::Computer;
        // The clock of the server is the same for everyone.
        report.reported_at_ms = now_ms();
        let known = report_ids(&folder).map_err(|_| StoreFailure::Storage)?;
        if !known.contains(&report.id) {
            let models = file_id(person.id, MODEL_SERVER);
            let own = known
                .iter()
                .filter(|id| person.owns(**id) && **id != models);
            let own = own.count();
            if own >= most || known.len() >= MAX_REPORTS {
                return Err(StoreFailure::Full);
            }
        }
        report.write(&folder).map_err(|_| StoreFailure::Storage)
    }
}
