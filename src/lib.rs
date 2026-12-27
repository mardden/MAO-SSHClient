#[macro_use]
pub mod i18n;

pub mod app;
pub mod company;
pub mod dialogs;
pub mod local;
pub mod localfs;
pub mod record;
pub mod session;
pub mod sftp;
pub mod sidebar;
pub mod ssh;
pub mod term;
pub mod theme;
pub mod update;
pub mod vault;

/// The licenses of the libraries built into the program, which every copy must carry: shown in
/// Help → Licenses. Written by `packaging/licenses/make.sh`; run it again when Cargo.lock changes.
pub const THIRD_PARTY_LICENSES: &str = include_str!("../THIRD-PARTY-LICENSES.txt");
