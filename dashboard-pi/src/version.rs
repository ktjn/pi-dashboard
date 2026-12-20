/// The running release's version: the release tag CI stamps in through
/// `PI_DASHBOARD_VERSION` (see `Cross.toml`), or `<crate version>-dev` for
/// a local build, so a hand-built binary is never mistaken for a release.
pub const VERSION: &str = match option_env!("PI_DASHBOARD_VERSION") {
    Some(version) => version,
    None => concat!(env!("CARGO_PKG_VERSION"), "-dev"),
};
