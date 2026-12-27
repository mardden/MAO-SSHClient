//! The vault: every saved connection, password, key and known server in one encrypted file.
//!
//! Key: Argon2id from the master password. Content: XChaCha20-Poly1305, with the file's header
//! authenticated too, so neither the content nor the key settings can be changed unnoticed.

use std::path::{Path, PathBuf};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

const FORMAT: u32 = 1;
const KDF_MEMORY_KIB: u32 = 64 * 1024;
const KDF_PASSES: u32 = 3;
const KDF_LANES: u32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthKind {
    #[default]
    Password,
    Key,
    Ask,
}

/// What a session opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Ssh,
    /// A Linux inside Windows.
    Wsl,
    /// This computer's own shell, on Linux and Mac.
    Terminal,
}

impl Kind {
    /// The kind of local terminal this system has.
    pub fn local() -> Self {
        if cfg!(windows) { Self::Wsl } else { Self::Terminal }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ssh => "SSH",
            Self::Wsl => "WSL",
            Self::Terminal => "Terminal",
        }
    }
}

/// A saved connection.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Zeroize)]
#[serde(default)]
pub struct Bookmark {
    pub id: u64,
    /// Vaults from before 0.45 have none: SSH.
    #[zeroize(skip)]
    pub kind: Kind,
    /// Which Linux of the WSL; empty is the one Windows opens by default.
    pub distro: String,
    pub name: String,
    pub folder: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    #[zeroize(skip)]
    pub auth: AuthKind,
    pub password: String,
    /// The private key itself (not its path), so the vault is all you need on another computer.
    pub key_text: String,
    pub key_name: String,
    pub passphrase: String,
    /// Connect through this other bookmark (SSH gateway / jump host).
    pub jump: Option<u64>,
    pub command: String,
    pub remote_dir: String,
    pub notes: String,
    /// A server listed by the company's Vault: the signing role to ask for. Never saved here.
    #[serde(skip)]
    pub company: Option<String>,
}

impl Bookmark {
    pub fn title(&self) -> String {
        if !self.name.trim().is_empty() {
            self.name.trim().to_owned()
        } else if self.kind != Kind::Ssh {
            if self.distro.is_empty() { self.kind.label().into() } else { self.distro.clone() }
        } else if self.user.is_empty() {
            self.host.clone()
        } else {
            format!("{}@{}", self.user, self.host)
        }
    }

    pub fn address(&self) -> String {
        let user = if self.user.is_empty() { String::new() } else { format!("{}@", self.user) };
        match self.kind {
            Kind::Ssh => format!("{user}{}:{}", self.host, self.port),
            Kind::Wsl if self.distro.is_empty() => trf!("{user}WSL deste computador", "{user}WSL on this computer"),
            Kind::Wsl => format!("{user}{} (WSL)", self.distro),
            Kind::Terminal => tr!("Terminal deste computador", "Terminal on this computer").into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KnownHost {
    pub host: String,
    pub port: u16,
    pub key: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub dark: bool,
    pub font_size: f32,
    pub scrollback: usize,
    pub copy_on_select: bool,
    pub right_click_paste: bool,
    pub ctrl_v_pastes: bool,
    pub confirm_multiline_paste: bool,
    pub keepalive: bool,
    pub show_hidden: bool,
    pub keep_dates: bool,
    pub follow_folder: bool,
    pub lock_minutes: u32,
    /// Keep every session's output in a file.
    pub record: bool,
    /// Where; empty is the usual folder.
    pub record_folder: String,
    /// Look for a newer version when the program opens.
    pub check_updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            dark: true,
            font_size: 14.0,
            scrollback: 50_000,
            copy_on_select: true,
            right_click_paste: true,
            ctrl_v_pastes: false,
            confirm_multiline_paste: true,
            keepalive: true,
            show_hidden: false,
            keep_dates: true,
            follow_folder: false,
            lock_minutes: 0,
            record: false,
            record_folder: String::new(),
            check_updates: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VaultData {
    pub next_id: u64,
    pub bookmarks: Vec<Bookmark>,
    pub known_hosts: Vec<KnownHost>,
    pub settings: Settings,
    pub company: crate::company::Config,
}

#[derive(Clone, Serialize, Deserialize)]
struct Header {
    format: u32,
    memory_kib: u32,
    passes: u32,
    lanes: u32,
    salt: String,
}

#[derive(Serialize, Deserialize)]
struct VaultFile {
    header: Header,
    nonce: String,
    data: String,
}

/// What came of joining two vaults, in sessions.
#[derive(Debug, Default, PartialEq)]
pub struct Merged {
    pub added: usize,
    pub replaced: usize,
    /// Different there, but the one here stayed.
    pub kept: usize,
    pub same: usize,
}

#[derive(Debug, PartialEq)]
pub enum VaultError {
    WrongPassword,
    Damaged,
    ChangedOnDisk,
    Io(String),
}

impl std::fmt::Display for VaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongPassword => f.write_str(tr!("Senha mestra incorreta.", "Wrong master password.")),
            Self::Damaged => f.write_str(tr!(
                "O arquivo do cofre está danificado ou é de outra versão.",
                "The vault file is damaged or from another version."
            )),
            Self::ChangedOnDisk => f.write_str(tr!(
                "O cofre foi alterado por outra janela do programa. Bloqueie e desbloqueie para recarregar antes de salvar.",
                "The vault was changed by another window of the program. Lock and unlock it to reload before saving."
            )),
            Self::Io(e) => f.write_str(&trf!(
                "Não foi possível acessar o arquivo do cofre: {e}",
                "Could not access the vault file: {e}"
            )),
        }
    }
}

impl std::error::Error for VaultError {}

pub struct Vault {
    path: PathBuf,
    header: Header,
    key: Zeroizing<[u8; 32]>,
    /// Nonce of the file as we last read or wrote it: tells if someone else saved in between.
    last_nonce: String,
    pub data: VaultData,
}

impl Drop for Vault {
    fn drop(&mut self) {
        self.data.bookmarks.iter_mut().for_each(Zeroize::zeroize);
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.is_ascii() || s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

fn derive(password: &str, header: &Header) -> Result<Zeroizing<[u8; 32]>, VaultError> {
    // A tampered file must not be able to ask for absurd amounts of memory.
    if header.format != FORMAT
        || !(8 * 1024..=1024 * 1024).contains(&header.memory_kib)
        || !(1..=20).contains(&header.passes)
        || !(1..=8).contains(&header.lanes)
    {
        return Err(VaultError::Damaged);
    }
    let salt = unhex(&header.salt).filter(|s| s.len() >= 16).ok_or(VaultError::Damaged)?;
    let params = Params::new(header.memory_kib, header.passes, header.lanes, Some(32))
        .map_err(|_| VaultError::Damaged)?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), &salt, key.as_mut())
        .map_err(|_| VaultError::Damaged)?;
    Ok(key)
}

fn new_header() -> Header {
    let salt: [u8; 16] = rand::random();
    Header {
        format: FORMAT,
        memory_kib: KDF_MEMORY_KIB,
        passes: KDF_PASSES,
        lanes: KDF_LANES,
        salt: hex(&salt),
    }
}

fn aad(header: &Header) -> Vec<u8> {
    serde_json::to_vec(header).expect("header is plain data")
}

fn read_file(path: &Path) -> Result<VaultFile, VaultError> {
    // Any file can be picked to import; a vault is never this big.
    if std::fs::metadata(path).is_ok_and(|m| m.len() > 256 * 1024 * 1024) {
        return Err(VaultError::Damaged);
    }
    let bytes = std::fs::read(path).map_err(|e| VaultError::Io(e.to_string()))?;
    serde_json::from_slice(&bytes).map_err(|_| VaultError::Damaged)
}

impl Vault {
    pub fn default_path() -> PathBuf {
        let data = dirs::data_dir().unwrap_or_else(|| PathBuf::from("."));
        usual_path(&data)
    }

    pub fn create(path: &Path, password: &str) -> Result<Self, VaultError> {
        if path.exists() {
            return Err(VaultError::Io(tr!("já existe um cofre neste lugar", "there is already a vault in this place").into()));
        }
        let header = new_header();
        let key = derive(password, &header)?;
        let mut vault = Self {
            path: path.to_owned(),
            header,
            key,
            last_nonce: String::new(),
            data: VaultData { next_id: 1, ..Default::default() },
        };
        vault.save()?;
        Ok(vault)
    }

    pub fn open(path: &Path, password: &str) -> Result<Self, VaultError> {
        let file = read_file(path)?;
        let key = derive(password, &file.header)?;
        let nonce: [u8; 24] =
            unhex(&file.nonce).and_then(|n| n.try_into().ok()).ok_or(VaultError::Damaged)?;
        let sealed = unhex(&file.data).ok_or(VaultError::Damaged)?;
        let cipher = XChaCha20Poly1305::new(&(*key).into());
        let plain = cipher
            .decrypt(&XNonce::from(nonce), Payload { msg: &sealed, aad: &aad(&file.header) })
            .map(Zeroizing::new)
            .map_err(|_| VaultError::WrongPassword)?;
        let mut data: VaultData = serde_json::from_slice(&plain).map_err(|_| VaultError::Damaged)?;
        data.company.forget_old_defaults();
        Ok(Self { path: path.to_owned(), header: file.header, key, last_nonce: file.nonce, data })
    }

    /// Opens a vault file from elsewhere and makes it the one of this computer.
    pub fn adopt(from: &Path, path: &Path, password: &str) -> Result<Self, VaultError> {
        if path.exists() {
            return Err(VaultError::Io(tr!("já existe um cofre neste lugar", "there is already a vault in this place").into()));
        }
        let mut vault = Self::open(from, password)?;
        vault.path = path.to_owned();
        vault.save()?;
        Ok(vault)
    }

    /// Writes a copy of the vault, encrypted with the same master password.
    pub fn export(&mut self, to: &Path) -> Result<(), VaultError> {
        self.save()?;
        let io = |e: std::io::Error| VaultError::Io(e.to_string());
        let same = |a: &Path, b: &Path| a.canonicalize().ok().zip(b.canonicalize().ok()).is_some_and(|(a, b)| a == b);
        if same(to, &self.path) {
            return Err(VaultError::Io(
                tr!(
                    "esse é o próprio cofre em uso; escolha outro nome ou pasta",
                    "this is the vault in use; choose another name or folder"
                )
                .into(),
            ));
        }
        let bytes = std::fs::read(&self.path).map_err(io)?;
        write_private(to, &bytes).map_err(io)
    }

    /// Adds what another vault has. A session is the same when its name, folder and address are;
    /// then `replace` tells which one stays. Settings and known identities here are kept.
    pub fn merge(&mut self, other: &VaultData, replace: bool) -> Result<Merged, VaultError> {
        let mut before = self.data.clone();
        let result = self.merge_data(other, replace, &before.bookmarks);
        let saved = self.save();
        if saved.is_err() {
            std::mem::swap(&mut self.data, &mut before);
        }
        before.bookmarks.iter_mut().for_each(Zeroize::zeroize);
        saved.map(|()| result)
    }

    fn merge_data(&mut self, other: &VaultData, replace: bool, before: &[Bookmark]) -> Merged {
        let place = |b: &Bookmark| (b.title().to_lowercase(), b.folder.clone(), b.address());
        let mut result = Merged::default();
        // The numbers of the other vault, and the ones they have here.
        let mut numbers = std::collections::HashMap::new();
        let mut taken = Vec::new();
        for b in &other.bookmarks {
            let mut new = Bookmark { id: 0, jump: None, ..b.clone() };
            if let Some(ours) = before.iter().find(|o| place(o) == place(b)) {
                numbers.insert(b.id, ours.id);
                let equal = Bookmark { id: 0, jump: None, ..ours.clone() } == new && ours.jump.is_some() == b.jump.is_some();
                if equal || !replace {
                    *(if equal { &mut result.same } else { &mut result.kept }) += 1;
                    new.zeroize();
                    continue;
                }
                new.id = ours.id;
                result.replaced += 1;
            } else {
                result.added += 1;
            }
            let id = self.put(new);
            numbers.insert(b.id, id);
            taken.push((id, b.jump));
        }
        for (id, jump) in taken {
            let jump = jump.and_then(|j| numbers.get(&j).copied()).filter(|j| *j != id);
            if let Some(b) = self.data.bookmarks.iter_mut().find(|b| b.id == id) {
                b.jump = jump;
            }
        }
        for k in &other.known_hosts {
            if !self.data.known_hosts.iter().any(|o| o.host == k.host && o.port == k.port) {
                self.data.known_hosts.push(k.clone());
            }
        }
        if !self.data.company.ready() {
            self.data.company = other.company.clone();
        }
        result
    }

    pub fn save(&mut self) -> Result<(), VaultError> {
        if !self.last_nonce.is_empty() && self.path.exists() {
            let on_disk = read_file(&self.path)?;
            if on_disk.nonce != self.last_nonce {
                return Err(VaultError::ChangedOnDisk);
            }
        }
        let nonce: [u8; 24] = rand::random();
        let plain = Zeroizing::new(serde_json::to_vec(&self.data).expect("vault is plain data"));
        let sealed = XChaCha20Poly1305::new(&(*self.key).into())
            .encrypt(&XNonce::from(nonce), Payload { msg: &plain, aad: &aad(&self.header) })
            .map_err(|_| VaultError::Damaged)?;
        let file =
            VaultFile { header: self.header.clone(), nonce: hex(&nonce), data: hex(&sealed) };
        write_private(&self.path, &serde_json::to_vec(&file).expect("file is plain data"))
            .map_err(|e| VaultError::Io(e.to_string()))?;
        self.last_nonce = file.nonce;
        Ok(())
    }

    pub fn check_password(&self, password: &str) -> bool {
        derive(password, &self.header).is_ok_and(|k| *k == *self.key)
    }

    pub fn change_password(&mut self, password: &str) -> Result<(), VaultError> {
        let header = new_header();
        let key = derive(password, &header)?;
        let old = (std::mem::replace(&mut self.header, header), std::mem::replace(&mut self.key, key));
        let result = self.save();
        if result.is_err() {
            (self.header, self.key) = old;
        }
        result
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn bookmark(&self, id: u64) -> Option<&Bookmark> {
        self.data.bookmarks.iter().find(|b| b.id == id)
    }

    /// The different private keys in the vault, as (session that has it, name to show). A key is
    /// called by its session's name; one used by several sessions keeps the oldest one's.
    pub fn keys(&self) -> Vec<(u64, String)> {
        let mut owners: Vec<&Bookmark> = Vec::new();
        for b in self.data.bookmarks.iter().filter(|b| !b.key_text.is_empty()) {
            match owners.iter_mut().find(|o| o.key_text == b.key_text) {
                Some(o) if b.id < o.id => *o = b,
                Some(_) => {}
                None => owners.push(b),
            }
        }
        let mut keys: Vec<(u64, String)> = owners
            .iter()
            .map(|b| {
                let twin = owners.iter().any(|o| o.id != b.id && o.title() == b.title());
                let name = if twin { format!("{} ({})", b.title(), b.address()) } else { b.title() };
                (b.id, name)
            })
            .collect();
        keys.sort_by_key(|k| k.1.to_lowercase());
        keys
    }

    /// The name of a key that is already in the vault.
    pub fn key_name(&self, key_text: &str) -> Option<String> {
        let same = |id| self.bookmark(id).is_some_and(|b| b.key_text == key_text);
        self.keys().into_iter().find(|(id, _)| same(*id)).map(|(_, name)| name)
    }

    /// Adds the bookmark, or replaces the one with its id. Returns the id.
    pub fn put(&mut self, mut b: Bookmark) -> u64 {
        if b.id == 0 {
            b.id = self.data.next_id.max(1);
            self.data.next_id = b.id + 1;
        }
        let id = b.id;
        match self.data.bookmarks.iter_mut().find(|x| x.id == id) {
            Some(slot) => *slot = b,
            None => self.data.bookmarks.push(b),
        }
        id
    }

    pub fn remove(&mut self, id: u64) {
        self.data.bookmarks.retain(|b| b.id != id);
        for b in &mut self.data.bookmarks {
            if b.jump == Some(id) {
                b.jump = None;
            }
        }
    }

    pub fn trust_host(&mut self, host: &str, port: u16, key: &str) {
        self.data.known_hosts.retain(|k| !(k.host == host && k.port == port));
        self.data.known_hosts.push(KnownHost { host: host.into(), port, key: key.into() });
    }
}

/// The vault's place inside the system's data folder. Before the program was called MAO-SSHClient
/// its folder was "rusty-ssh": a vault that is only there keeps being used, so nothing is lost.
fn usual_path(data: &Path) -> PathBuf {
    let path = data.join("mao-sshclient").join("vault.json");
    let old = data.join("rusty-ssh").join("vault.json");
    if !path.exists() && old.exists() {
        return old;
    }
    path
}

/// Writes next to the target and then swaps, so a crash never leaves half a vault.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options.open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)
}

/// How many of the four character types a password uses.
fn kinds(p: &str) -> usize {
    [
        p.chars().any(|c| c.is_lowercase()),
        p.chars().any(|c| c.is_uppercase()),
        p.chars().any(|c| c.is_numeric()),
        p.chars().any(|c| !c.is_alphanumeric()),
    ]
    .iter()
    .filter(|x| **x)
    .count()
}

/// The original's "standard" rule: 8 characters and 3 of the 4 character types.
pub fn password_ok(p: &str) -> bool {
    p.chars().count() >= 8 && kinds(p) >= 3
}

/// 0.0 ..= 1.0; full marks at the original's "strong" rule (12 characters, 3 of 4 types).
pub fn password_strength(p: &str) -> f32 {
    let len = (p.chars().count() as f32 / 12.0).min(1.0);
    let variety = (kinds(p) as f32 / 3.0).min(1.0);
    len * variety
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let id: u64 = rand::random();
        std::env::temp_dir().join(format!("mao-sshclient-test-{id:x}")).join(name)
    }

    #[test]
    fn a_session_from_before_the_types_is_ssh() {
        let old: Bookmark = serde_json::from_str(r#"{"id":3,"name":"Site","host":"a","port":22}"#).unwrap();
        assert_eq!((old.kind, old.address().as_str()), (Kind::Ssh, "a:22"));
        let new = Bookmark { kind: Kind::Wsl, distro: "Ubuntu".into(), ..Default::default() };
        let text = serde_json::to_string(&new).unwrap();
        assert_eq!(serde_json::from_str::<Bookmark>(&text).unwrap(), new);
    }

    #[test]
    fn round_trip_and_nothing_readable_on_disk() {
        let path = temp("v.json");
        let mut v = Vault::create(&path, "Correta-123").unwrap();
        let id = v.put(Bookmark {
            name: "Produção".into(),
            host: "10.9.8.7".into(),
            user: "administrador".into(),
            password: "segredo-da-silva".into(),
            key_text: "-----BEGIN KEY-----".into(),
            port: 22,
            ..Default::default()
        });
        v.save().unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        for secret in ["10.9.8.7", "administrador", "segredo-da-silva", "BEGIN KEY"] {
            assert!(!raw.contains(secret));
            assert!(!raw.contains(&hex(secret.as_bytes())));
        }
        let again = Vault::open(&path, "Correta-123").unwrap();
        assert_eq!(again.bookmark(id).unwrap().password, "segredo-da-silva");
        assert_eq!(Vault::open(&path, "errada").err(), Some(VaultError::WrongPassword));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn keys_are_called_by_their_session() {
        let path = temp("v.json");
        let mut v = Vault::create(&path, "Correta-123").unwrap();
        let mut add = |name: &str, host: &str, key: &str| {
            v.put(Bookmark { name: name.into(), host: host.into(), key_text: key.into(), ..Default::default() })
        };
        let site = add("Site", "a", "K1");
        let copy = add("Cópia", "b", "K1");
        add("Sem chave", "c", "");
        let bank = add("Banco", "d", "K2");
        assert_eq!(v.keys(), [(bank, "Banco".to_owned()), (site, "Site".to_owned())]);
        // Renaming the session renames the key; removing it leaves the key with the other one.
        v.data.bookmarks[0].name = "Loja".into();
        assert_eq!(v.key_name("K1").as_deref(), Some("Loja"));
        v.remove(site);
        assert_eq!(v.key_name("K1").as_deref(), Some("Cópia"));
        assert_eq!(v.key_name("K3"), None);
        // Two sessions with one name can still be told apart.
        v.data.bookmarks.iter_mut().find(|b| b.id == copy).unwrap().name = "Banco".into();
        assert_eq!(v.keys().len(), 2);
        assert_ne!(v.keys()[0].1, v.keys()[1].1);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn exported_and_imported() {
        let path = temp("v.json");
        let dir = path.parent().unwrap().to_owned();
        let session = |name: &str, host: &str, password: &str, jump| Bookmark {
            name: name.into(),
            host: host.into(),
            port: 22,
            password: password.into(),
            jump,
            ..Default::default()
        };
        let mut old = Vault::create(&path, "Correta-123").unwrap();
        let door = old.put(session("Porta", "p", "1", None));
        old.put(session("Site", "a", "1", Some(door)));
        old.put(session("Banco", "b", "nova", None));
        old.trust_host("a", 22, "K-dela");
        old.trust_host("b", 22, "K");
        let copy = dir.join("copia.json");
        old.export(&copy).unwrap();
        assert!(old.export(&path).is_err(), "never over itself");

        // A computer without a vault takes it whole.
        let fresh = dir.join("outro/vault.json");
        assert_eq!(Vault::adopt(&copy, &fresh, "Errada-123").err(), Some(VaultError::WrongPassword));
        assert!(!fresh.exists());
        assert_eq!(Vault::adopt(&copy, &fresh, "Correta-123").unwrap().data, old.data);
        assert!(Vault::adopt(&copy, &fresh, "Correta-123").is_err(), "never over a vault");
        assert_eq!(Vault::open(&fresh, "Correta-123").unwrap().data, old.data);

        // One that has its own sessions joins them.
        let mut mine = Vault::create(&dir.join("meu.json"), "Minha-1234").unwrap();
        mine.put(session("Antes", "z", "1", None));
        let bank = mine.put(session("Banco", "b", "velha", None));
        mine.trust_host("a", 22, "K-minha");
        let other = Vault::open(&copy, "Correta-123").unwrap();
        let done = mine.merge(&other.data, false).unwrap();
        assert_eq!(done, Merged { added: 2, kept: 1, ..Default::default() });
        assert_eq!(mine.bookmark(bank).unwrap().password, "velha");
        let named = |v: &Vault, n: &str| v.data.bookmarks.iter().find(|b| b.name == n).unwrap().clone();
        assert_eq!(named(&mine, "Site").jump, Some(named(&mine, "Porta").id), "the jump follows its session");
        assert_eq!(mine.data.known_hosts.iter().find(|k| k.host == "a").unwrap().key, "K-minha");
        assert_eq!(mine.data.known_hosts.len(), 2);
        let done = mine.merge(&other.data, true).unwrap();
        assert_eq!(done, Merged { replaced: 1, same: 2, ..Default::default() });
        assert_eq!(mine.data.bookmarks.len(), 4);
        let again = Vault::open(mine.path(), "Minha-1234").unwrap();
        assert_eq!(again.bookmark(bank).unwrap().password, "nova", "kept on disk, under this vault's password");
        std::fs::write(dir.join("foto.png"), b"nada").unwrap();
        assert_eq!(Vault::open(&dir.join("foto.png"), "x").err(), Some(VaultError::Damaged));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tampering_is_noticed() {
        let path = temp("v.json");
        Vault::create(&path, "Correta-123").unwrap();
        let mut file = read_file(&path).unwrap();
        file.header.passes += 1;
        std::fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
        assert!(Vault::open(&path, "Correta-123").is_err());
        file.header.passes = KDF_PASSES;
        file.header.memory_kib = u32::MAX;
        std::fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
        assert_eq!(Vault::open(&path, "Correta-123").err(), Some(VaultError::Damaged));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn two_windows_do_not_overwrite_each_other() {
        let path = temp("v.json");
        let mut a = Vault::create(&path, "Correta-123").unwrap();
        let mut b = Vault::open(&path, "Correta-123").unwrap();
        a.put(Bookmark { host: "a".into(), ..Default::default() });
        a.save().unwrap();
        b.put(Bookmark { host: "b".into(), ..Default::default() });
        assert_eq!(b.save(), Err(VaultError::ChangedOnDisk));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn new_master_password_replaces_the_old_one() {
        let path = temp("v.json");
        let mut v = Vault::create(&path, "Correta-123").unwrap();
        v.change_password("Outra-Senha-9").unwrap();
        assert!(Vault::open(&path, "Correta-123").is_err());
        assert!(Vault::open(&path, "Outra-Senha-9").is_ok());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_vault_from_before_the_new_name_keeps_being_used() {
        let data = temp("dados");
        let new = data.join("mao-sshclient").join("vault.json");
        let old = data.join("rusty-ssh").join("vault.json");
        assert_eq!(usual_path(&data), new, "a new computer gets the new folder");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "{}").unwrap();
        assert_eq!(usual_path(&data), old, "only the old one exists");
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::write(&new, "{}").unwrap();
        assert_eq!(usual_path(&data), new, "the new one wins once it exists");
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    #[test]
    fn errors_speak_both_languages() {
        use crate::i18n::{with_lang, Lang};
        let error = VaultError::Io("x".into());
        assert_eq!(with_lang(Lang::Pt, || error.to_string()), "Não foi possível acessar o arquivo do cofre: x");
        assert_eq!(with_lang(Lang::En, || error.to_string()), "Could not access the vault file: x");
        assert_eq!(with_lang(Lang::En, || VaultError::WrongPassword.to_string()), "Wrong master password.");
    }

    #[test]
    fn a_vault_from_rusty_ssh_gets_the_new_vault_names_when_vault_was_never_set_up() {
        let path = temp("v.json");
        let mut v = Vault::create(&path, "Correta-123").unwrap();
        v.data.company.servers = "secret/rusty-ssh".into();
        v.data.company.ssh_role = "rusty-ssh".into();
        v.save().unwrap();
        let again = Vault::open(&path, "Correta-123").unwrap();
        assert_eq!(again.data.company.servers, "secret/mao-sshclient");
        assert_eq!(again.data.company.ssh_role, "mao-sshclient");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn password_rules_match_the_sheet() {
        assert!(!password_ok("abcdefgh"));
        assert!(!password_ok("Ab1-xyz"));
        assert!(password_ok("Abcdef12"));
        assert_eq!(password_strength("Abcdef-12345"), 1.0);
        assert!(password_strength("abc") < 0.2);
    }
}
