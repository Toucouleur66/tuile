// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Setting the application up from a configuration file, in one step.
//!
//! A file arrives — opened from Files, AirDrop, Mail or a download on a
//! phone, by a double-click or *File › Open…* on a Mac, by a share on
//! Android, or fetched from the address an `import` link names — and
//! [`import`] does the rest:
//!
//! 1. reads and checks it ([`crate::config_file::parse`]): a file that is
//!    wrong in any way changes nothing, and the message names the file and
//!    the key;
//! 2. hands the token to the system's secure storage ([`crate::secrets`]);
//! 3. writes the rest to the application's settings — the file
//!    [`settings_file`], TOML without the token — replacing what an earlier
//!    file set: the file is the whole configuration;
//! 4. answers with what a short confirmation names.
//!
//! The session takes the token at once — a phone's waiting start-up is
//! tried again straight away, and a desktop's — and the API address with
//! it. The terrain, the layers and the start view are the process's, read
//! when it starts: the confirmation says so when the file changed them.
//!
//! # The link
//!
//! ```text
//! tuile://import?src=https://example.org/team/config.tuile
//! ```
//!
//! The application fetches the file from `src` and imports it the same way.
//! **The token never travels in the link**: the link holds an address and
//! nothing else, and an address whose query names a token, a key, a secret
//! or a password is refused. `src` is `https` (or `http` on this machine's
//! own loopback, for a test), at most [`LONGEST_SOURCE`] characters, and the
//! answer at most [`crate::config_file::LONGEST_FILE`] bytes.

use std::path::{Path, PathBuf};

use crate::config_file::{self, ConfigError, Settings};
use crate::secrets::Secrets;

/// The longest `src` a link may name.
pub(crate) const LONGEST_SOURCE: usize = 2048;

/// The settings file's name, in the application's support directory.
pub(crate) const SETTINGS_FILE: &str = "settings.tuile";

/// The configuration a desktop reads at start when no `--config` names one:
/// the person's own file, in the support directory.
pub(crate) const DEFAULT_CONFIG_FILE: &str = "config.tuile";

/// What an import did: what the confirmation says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Imported {
    /// The file's name, as the person knows it.
    pub file: String,
    /// The asset the file is recognised by, when it names one.
    pub headline: Option<String>,
    /// Whether a token was stored.
    pub token: bool,
    /// Whether the terrain, the layers or the start view changed: those
    /// apply from the next start.
    pub next_start: bool,
}

impl Imported {
    /// The confirmation, in one sentence: never the token.
    pub(crate) fn sentence(&self) -> String {
        let what = match &self.headline {
            Some(asset) => format!("set up for {asset}"),
            None => "set up".to_owned(),
        };
        let token = if self.token {
            ", token kept in the system's secure storage"
        } else {
            ""
        };
        let later = if self.next_start {
            " The new layers and start view apply the next time the application starts."
        } else {
            ""
        };
        format!("{}: {what}{token}.{later}", self.file)
    }
}

/// The settings file, in the support directory.
pub(crate) fn settings_file(host: &dyn crate::host::Host) -> Option<PathBuf> {
    Some(crate::host::support_dir(host)?.join(SETTINGS_FILE))
}

/// The configuration file this session was started with: `--config`, or the
/// default one. Read once, at start, and never kept.
static SESSION: std::sync::OnceLock<config_file::ConfigFile> = std::sync::OnceLock::new();

/// The settings the process started with: the layers, the terrain and the
/// start view it adopted.
static RUNNING: std::sync::OnceLock<Settings> = std::sync::OnceLock::new();

/// The token of the session's configuration file, if it has one.
pub(crate) fn session_token() -> Option<&'static config_file::Token> {
    SESSION.get()?.token.as_ref()
}

/// The key the collector's token is kept under in secure storage: never the
/// host's credential's.
pub(crate) const TELEMETRY_TOKEN: &str = "TUILE_TELEMETRY_TOKEN";

/// The collector's token: the session's configuration file's, else what an
/// import kept in secure storage.
pub(crate) fn telemetry_token() -> Option<config_file::Token> {
    if let Some(token) = SESSION.get().and_then(|s| s.telemetry_token.clone()) {
        return Some(token);
    }
    crate::secrets::System.get(TELEMETRY_TOKEN)
}

/// A template layer's token: the session's configuration file's, else what
/// an import kept in secure storage.
pub(crate) fn layer_token(key: &str) -> Option<config_file::Token> {
    let from_file = SESSION.get().and_then(|s| {
        s.layer_tokens
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, t)| t.clone())
    });
    from_file.or_else(|| crate::secrets::System.get(&config_file::layer_token_variable(key)))
}

/// The settings the process started with.
pub(crate) fn running() -> Settings {
    RUNNING.get().cloned().unwrap_or_default()
}

/// Reads the configuration at start: `flag`'s file when the command line
/// named one — an error in it is the command line's error — else, on a
/// desktop, `default_file` in the support directory if it is there, else
/// the settings an earlier import kept. Returns the settings the process
/// runs with.
///
/// `name` is the application's: its support directory is read before the
/// process has adopted its identity. `default_file` is the person's own
/// file for this front end: [`DEFAULT_CONFIG_FILE`] for the window, a file
/// of its own for a front end that must not read the window's.
///
/// Reading writes nothing: the file is held for this session only, and the
/// kept settings and the secure storage are as they were.
pub(crate) fn start(
    section: &str,
    flag: Option<&Path>,
    host: &dyn crate::host::Host,
    name: &str,
    default_file: &str,
) -> Result<Settings, ConfigError> {
    let (settings, session) = read_start(section, flag, host, name, default_file)?;
    if let Some(read) = session {
        let _ = SESSION.set(read);
    }
    let _ = RUNNING.set(settings.clone());
    Ok(settings)
}

/// [`start`] without adopting anything: the settings the process would run
/// with, and the file read for the session, if one was.
pub(crate) fn read_start(
    section: &str,
    flag: Option<&Path>,
    host: &dyn crate::host::Host,
    name: &str,
    default_file: &str,
) -> Result<(Settings, Option<config_file::ConfigFile>), ConfigError> {
    let dir = crate::host::support_dir_of(host, name);
    let stored = || {
        stored_settings(
            dir.as_ref().map(|d| d.join(SETTINGS_FILE)).as_deref(),
            section,
        )
    };
    let session = match flag {
        Some(path) => Some(read_session(path, section)?),
        None => dir
            .as_ref()
            .map(|d| d.join(default_file))
            .filter(|path| !host.is_handheld() && path.is_file())
            .and_then(|path| match read_session(&path, section) {
                Ok(read) => Some(read),
                Err(error) => {
                    tracing::error!("the default configuration is ignored: {error}");
                    None
                }
            }),
    };
    if let Some(read) = &session {
        // That a token was found, never which.
        tracing::info!(
            token = read.token.is_some(),
            "configuration file read for this session"
        );
    }
    let settings = match &session {
        Some(read) if read.settings != Settings::default() => read.settings.clone(),
        _ => stored(),
    };
    Ok((settings, session))
}

fn read_session(path: &Path, section: &str) -> Result<config_file::ConfigFile, ConfigError> {
    let text = read_file(path)?;
    config_file::parse(&file_name(&path.display().to_string()), &text, section)
}

/// The API address to use now: the session file's, else what the last
/// import kept — read afresh, so an import takes effect at the next
/// connection.
pub(crate) fn current_api(section: &str, host: &dyn crate::host::Host) -> Option<url::Url> {
    if let Some(read) = SESSION.get() {
        if read.settings.api.is_some() {
            return read.settings.api.clone();
        }
    }
    stored_settings(settings_file(host).as_deref(), section).api
}

/// Imports a file into this application: the host's section and
/// credential, the system's secure storage, the support directory's
/// settings.
pub(crate) fn import_here(file: &str, text: &str) -> Result<Imported, ConfigError> {
    let identity = crate::embed::identity();
    let section = &identity.config_section;
    if identity.credential_variable.is_empty() && text.contains("token") {
        if let Ok(read) = config_file::parse(file, text, section) {
            if read.token.is_some() {
                return Err(ConfigError {
                    file: file.to_owned(),
                    key: format!("{section}.token"),
                    why: "this application takes no token".into(),
                });
            }
        }
    }
    let host = crate::host::Machine;
    import(
        file,
        text,
        section,
        &identity.credential_variable,
        &crate::secrets::System,
        settings_file(&host).as_deref(),
        &running(),
    )
}

/// Imports `text`, the contents of the file called `file`.
///
/// `section` is the host's section of the file, `variable` the name its
/// credential goes by — the secure store's key. `settings` is where the
/// settings are kept; `running` what the process started with, to say
/// whether the new ones wait for the next start.
pub(crate) fn import(
    file: &str,
    text: &str,
    section: &str,
    variable: &str,
    secrets: &dyn Secrets,
    settings: Option<&Path>,
    running: &Settings,
) -> Result<Imported, ConfigError> {
    let read = config_file::parse(file, text, section)?;
    let fail = |key: String, why: String| ConfigError {
        file: file.to_owned(),
        key,
        why,
    };
    // Nothing is written until the whole file has been read and checked.
    if read.telemetry_token.is_some() && !secrets.keyed() {
        return Err(fail(
            "telemetry.token".into(),
            "this platform keeps one token, the source's: give the collector's \
             as OTEL_EXPORTER_OTLP_HEADERS instead"
                .into(),
        ));
    }
    if !read.layer_tokens.is_empty() && !secrets.keyed() {
        return Err(fail(
            format!("{section}.imagery"),
            "this platform keeps one token, the source's: a layer's token cannot be kept here"
                .into(),
        ));
    }
    if let Some(token) = &read.token {
        secrets
            .put(variable, token)
            .map_err(|why| fail(format!("{section}.token"), why))?;
    }
    if let Some(token) = &read.telemetry_token {
        secrets
            .put(TELEMETRY_TOKEN, token)
            .map_err(|why| fail("telemetry.token".into(), why))?;
    }
    for (key, token) in &read.layer_tokens {
        secrets
            .put(&config_file::layer_token_variable(key), token)
            .map_err(|why| fail(format!("{section}.imagery.{key}.token"), why))?;
    }
    if let Some(path) = settings {
        let kept = config_file::settings_text(section, &read.settings);
        let written = if kept.trim().is_empty() {
            match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        } else {
            crate::secrets::write_private(path, &kept)
        };
        written.map_err(|e| fail(String::new(), format!("could not keep the settings: {e}")))?;
    }
    let s = &read.settings;
    let next_start = s.terrain != running.terrain
        || s.imagery
            .iter()
            .map(|l| (&l.key, l.asset))
            .ne(running.imagery.iter().map(|l| (&l.key, l.asset)))
        || s.templates != running.templates
        || s.start != running.start;
    Ok(Imported {
        file: file.to_owned(),
        headline: s.headline(),
        token: read.token.is_some() || !read.layer_tokens.is_empty(),
        next_start,
    })
}

/// The settings an earlier import kept, read with the same checks as a file.
/// A settings file that no longer reads is said once and treated as absent.
pub(crate) fn stored_settings(path: Option<&Path>, section: &str) -> Settings {
    let Some(path) = path else {
        return Settings::default();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return Settings::default();
    };
    match config_file::parse(&path.display().to_string(), &text, section) {
        Ok(read) => read.settings,
        Err(error) => {
            tracing::error!("the kept settings are ignored: {error}");
            Settings::default()
        }
    }
}

/// The file's name, as a person would recognise it: the last part of a
/// path or an address.
pub(crate) fn file_name(path_or_url: &str) -> String {
    path_or_url
        .trim_end_matches('/')
        .rsplit(['/', '\\'])
        .next()
        .filter(|n| !n.is_empty())
        .map_or_else(|| "the configuration".to_owned(), str::to_owned)
}

/// Reads a configuration file from disk, bounded.
pub(crate) fn read_file(path: &Path) -> Result<String, ConfigError> {
    let file = file_name(&path.display().to_string());
    let fail = |why: String| ConfigError {
        file: file.clone(),
        key: String::new(),
        why,
    };
    let size = std::fs::metadata(path)
        .map_err(|e| fail(format!("cannot be read: {e}")))?
        .len();
    if size > config_file::LONGEST_FILE as u64 {
        return Err(fail(format!(
            "larger than {} KiB: not a configuration",
            config_file::LONGEST_FILE / 1024
        )));
    }
    std::fs::read_to_string(path).map_err(|e| fail(format!("cannot be read as text: {e}")))
}

/// Whether `url` is an import link of the scheme `scheme`, and if so the
/// address it names — or why it is refused.
pub(crate) fn link_source(url: &str, scheme: &str) -> Option<Result<url::Url, String>> {
    let parsed = url::Url::parse(url).ok()?;
    if !parsed.scheme().eq_ignore_ascii_case(scheme) || parsed.host_str() != Some("import") {
        return None;
    }
    Some(source_of(&parsed))
}

fn source_of(link: &url::Url) -> Result<url::Url, String> {
    let pairs: Vec<(String, String)> = link.query_pairs().into_owned().collect();
    let [(key, src)] = pairs.as_slice() else {
        return Err("an import link has exactly one parameter, src".into());
    };
    if key != "src" {
        return Err(format!(
            "an import link has one parameter, src, not {key:?}"
        ));
    }
    if src.len() > LONGEST_SOURCE {
        return Err(format!("src is longer than {LONGEST_SOURCE} characters"));
    }
    let source = url::Url::parse(src).map_err(|_| "src is not an address".to_owned())?;
    let local = matches!(source.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    if source.scheme() != "https" && !(source.scheme() == "http" && local) {
        return Err("src must be an https:// address".into());
    }
    if !source.username().is_empty() || source.password().is_some() {
        return Err("src must not carry a user or a password".into());
    }
    let secret = |name: &str| {
        let name = name.to_ascii_lowercase();
        ["token", "key", "secret", "password"]
            .iter()
            .any(|word| name.contains(word))
    };
    if source.query_pairs().any(|(name, _)| secret(&name)) {
        return Err("a token never travels in a link: src names one in its query".into());
    }
    if link.fragment().is_some() || source.fragment().is_some() {
        return Err("an import link has no fragment".into());
    }
    Ok(source)
}

/// Fetches the file a link names: `https`, a few redirects at most (each
/// held to the same rule), a time limit, and a size limit.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn fetch(source: url::Url) -> Result<(String, String), String> {
    use futures_util::StreamExt;

    let name = file_name(source.path());
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 3 || attempt.url().scheme() != "https" {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|e| format!("cannot fetch: {e}"))?;
    let response = client
        .get(source.clone())
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| format!("{name}: could not be fetched: {}", e.without_url()))?;
    if response
        .content_length()
        .is_some_and(|n| n > config_file::LONGEST_FILE as u64)
    {
        return Err(format!("{name}: larger than a configuration"));
    }
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk =
            chunk.map_err(|e| format!("{name}: could not be fetched: {}", e.without_url()))?;
        body.extend_from_slice(&chunk);
        if body.len() > config_file::LONGEST_FILE {
            return Err(format!("{name}: larger than a configuration"));
        }
    }
    let text = String::from_utf8(body).map_err(|_| format!("{name}: not text"))?;
    Ok((name, text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::fake::Fake;

    const FAKE: &str = "fake.0123456789abcdef.not-a-real-token";

    fn file(extra: &str) -> String {
        format!("[ion]\ntoken = \"{FAKE}\"\n{extra}")
    }

    #[test]
    fn a_file_puts_the_token_in_the_store_and_the_rest_in_the_settings() {
        let dir = tempfile::tempdir().expect("a directory");
        let settings = dir.path().join(SETTINGS_FILE);
        let store = Fake::default();
        let done = import(
            "mine.tuile",
            &file("terrain = 1\n[[ion.imagery]]\nkey = \"aerial\"\nname = \"Aerial\"\nasset = 2\n"),
            "ion",
            "SOME_TOKEN",
            &store,
            Some(&settings),
            &Settings::default(),
        )
        .expect("imported");
        assert_eq!(
            store.get("SOME_TOKEN").as_ref().map(|t| t.expose()),
            Some(FAKE)
        );
        let kept = std::fs::read_to_string(&settings).expect("settings kept");
        assert!(!kept.contains(FAKE), "the settings file holds the token");
        assert_eq!(stored_settings(Some(&settings), "ion").terrain, Some(1));
        assert!(done.token && done.next_start);
        assert_eq!(done.headline.as_deref(), Some("Aerial (asset 2)"));
        let said = done.sentence();
        assert!(
            said.starts_with("mine.tuile: set up for Aerial (asset 2)"),
            "{said}"
        );
        assert!(!said.contains(FAKE));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&settings)
                .expect("metadata")
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "the settings are readable by others");
        }
    }

    /// The collector's token goes under its own key, never the source's,
    /// and never into the settings; a store of one token refuses it rather
    /// than lose the source's.
    #[test]
    fn the_collector_s_token_is_kept_apart() {
        const COLLECTOR: &str = "collector.0123456789abcdef.not-a-real-token";
        let dir = tempfile::tempdir().expect("a directory");
        let settings = dir.path().join(SETTINGS_FILE);
        let text = file(&format!(
            "[telemetry]\nendpoint = \"https://collector.example/otlp\"\ntoken = \"{COLLECTOR}\"\n"
        ));
        let store = Fake::default();
        import(
            "mine.tuile",
            &text,
            "ion",
            "SOME_TOKEN",
            &store,
            Some(&settings),
            &Settings::default(),
        )
        .expect("imported");
        assert_eq!(
            store.get("SOME_TOKEN").as_ref().map(|t| t.expose()),
            Some(FAKE)
        );
        assert_eq!(
            store.get(TELEMETRY_TOKEN).as_ref().map(|t| t.expose()),
            Some(COLLECTOR)
        );
        let kept = std::fs::read_to_string(&settings).expect("settings kept");
        assert!(
            !kept.contains(COLLECTOR),
            "the settings file holds the token"
        );
        assert_eq!(
            stored_settings(Some(&settings), "ion")
                .telemetry
                .and_then(|t| t.endpoint)
                .as_deref(),
            Some("https://collector.example/otlp")
        );

        let single = Fake {
            single: true,
            ..Fake::default()
        };
        let e = import(
            "mine.tuile",
            &text,
            "ion",
            "SOME_TOKEN",
            &single,
            None,
            &Settings::default(),
        )
        .expect_err("a store of one token");
        assert_eq!(e.key, "telemetry.token");
        assert!(single.get("SOME_TOKEN").is_none(), "something was written");
    }

    /// A template layer's token goes under the layer's own key, never the
    /// source's, and never into the settings — which keep the layer and
    /// say it takes a token; a store of one token refuses it.
    #[test]
    fn a_layer_s_token_is_kept_apart() {
        const TILES: &str = "tiles.0123456789abcdef.not-a-real-token";
        let dir = tempfile::tempdir().expect("a directory");
        let settings = dir.path().join(SETTINGS_FILE);
        let text = file(&format!(
            "[[ion.imagery]]\nkey = \"far\"\n\
             template = \"https://tiles.example/{{z}}/{{x}}/{{y}}.webp\"\n\
             token = \"{TILES}\"\ntoken_header = \"X-Tile-Token\"\n"
        ));
        let store = Fake::default();
        let done = import(
            "mine.tuile",
            &text,
            "ion",
            "SOME_TOKEN",
            &store,
            Some(&settings),
            &Settings::default(),
        )
        .expect("imported");
        assert!(done.token && done.next_start);
        assert!(!done.sentence().contains(TILES));
        assert_eq!(
            store
                .get("TUILE_IMAGERY_TOKEN_FAR")
                .as_ref()
                .map(|t| t.expose()),
            Some(TILES)
        );
        assert_eq!(
            store.get("SOME_TOKEN").as_ref().map(|t| t.expose()),
            Some(FAKE)
        );
        let kept = std::fs::read_to_string(&settings).expect("settings kept");
        assert!(!kept.contains(TILES), "the settings file holds the token");
        let back = stored_settings(Some(&settings), "ion");
        assert_eq!(back.templates.len(), 1);
        assert_eq!(
            back.templates[0].token_header.as_deref(),
            Some("X-Tile-Token")
        );

        let single = Fake {
            single: true,
            ..Fake::default()
        };
        let e = import(
            "mine.tuile",
            &text,
            "ion",
            "SOME_TOKEN",
            &single,
            None,
            &Settings::default(),
        )
        .expect_err("a store of one token");
        assert_eq!(e.key, "ion.imagery");
        assert!(single.get("SOME_TOKEN").is_none(), "something was written");
    }

    #[test]
    fn a_wrong_file_changes_nothing() {
        let dir = tempfile::tempdir().expect("a directory");
        let settings = dir.path().join(SETTINGS_FILE);
        std::fs::write(&settings, "[ion]\nterrain = 7\n").expect("an earlier import");
        let store = Fake::default();
        let error = import(
            "bad.tuile",
            &file("terrain = \"one\"\n"),
            "ion",
            "SOME_TOKEN",
            &store,
            Some(&settings),
            &Settings::default(),
        )
        .expect_err("refused");
        assert_eq!(error.key, "ion.terrain");
        assert!(
            store.get("SOME_TOKEN").is_none(),
            "a refused file stored its token"
        );
        assert_eq!(stored_settings(Some(&settings), "ion").terrain, Some(7));
    }

    #[test]
    fn a_store_that_refuses_is_said_by_key_and_keeps_the_settings() {
        let dir = tempfile::tempdir().expect("a directory");
        let settings = dir.path().join(SETTINGS_FILE);
        let store = Fake {
            refuse: true,
            ..Fake::default()
        };
        let error = import(
            "mine.tuile",
            &file("terrain = 1\n"),
            "ion",
            "SOME_TOKEN",
            &store,
            Some(&settings),
            &Settings::default(),
        )
        .expect_err("refused");
        assert_eq!(error.key, "ion.token");
        assert!(!error.to_string().contains(FAKE));
        assert!(!settings.exists());
    }

    #[test]
    fn a_token_only_file_clears_earlier_settings() {
        let dir = tempfile::tempdir().expect("a directory");
        let settings = dir.path().join(SETTINGS_FILE);
        std::fs::write(&settings, "[ion]\nterrain = 7\n").expect("an earlier import");
        let done = import(
            "mine.tuile",
            &file(""),
            "ion",
            "SOME_TOKEN",
            &Fake::default(),
            Some(&settings),
            &Settings::default(),
        )
        .expect("imported");
        assert!(!settings.exists());
        assert!(!done.next_start);
    }

    #[test]
    fn import_links_name_an_address_and_never_a_token() {
        let ok = link_source(
            "tuile://import?src=https://example.test/team/config.tuile",
            "tuile",
        )
        .expect("an import link")
        .expect("a good link");
        assert_eq!(ok.as_str(), "https://example.test/team/config.tuile");
        // Percent-encoded, as a page would write it.
        assert!(link_source(
            "tuile://import?src=https%3A%2F%2Fexample.test%2Fc.tuile%3Fv%3D2",
            "tuile"
        )
        .expect("an import link")
        .is_ok());
        assert!(link_source("tuile://goto?lon=1", "tuile").is_none());
        assert!(link_source("other://import?src=https://example.test/c", "tuile").is_none());
        for refused in [
            "tuile://import",
            "tuile://import?src=http://example.test/c.tuile",
            "tuile://import?src=https://example.test/c.tuile&token=abc",
            "tuile://import?src=https%3A%2F%2Fexample.test%2Fc%3Faccess_token%3Dabc",
            "tuile://import?src=https://me:pw@example.test/c.tuile",
            "tuile://import?source=https://example.test/c.tuile",
            "tuile://import?src=https://example.test/c.tuile#x",
            "tuile://import?src=file:///etc/passwd",
        ] {
            assert!(
                matches!(link_source(refused, "tuile"), Some(Err(_))),
                "{refused} was accepted"
            );
        }
        assert!(
            link_source("tuile://import?src=http://127.0.0.1:8000/c.tuile", "tuile")
                .expect("an import link")
                .is_ok()
        );
    }

    /// A machine whose home is a temporary directory.
    struct Home(std::path::PathBuf);

    impl crate::host::Host for Home {
        fn var(&self, name: &str) -> Option<String> {
            (name == "HOME").then(|| self.0.display().to_string())
        }
        fn read(&self, path: &Path) -> std::io::Result<String> {
            std::fs::read_to_string(path)
        }
        fn is_macos(&self) -> bool {
            true
        }
    }

    /// At start the settings are read from the support directory of the
    /// application's own name — a renamed copy's, not the default one's —
    /// and a file that `--config` names wins over them.
    #[test]
    fn the_settings_are_read_where_the_application_named_keeps_them() {
        let home = tempfile::tempdir().expect("a home");
        let dir = home.path().join("Library/Application Support/Tuile Other");
        std::fs::create_dir_all(&dir).expect("a support directory");
        std::fs::write(dir.join(SETTINGS_FILE), "[ion]\nterrain = 42\n").expect("settings");
        let host = Home(home.path().to_owned());
        let read = |flag: Option<&Path>| {
            read_start("ion", flag, &host, "Tuile Other", DEFAULT_CONFIG_FILE)
                .expect("read")
                .0
        };
        assert_eq!(read(None).terrain, Some(42));
        let given = home.path().join("given.tuile");
        std::fs::write(&given, "[ion]\nterrain = 7\n").expect("a file");
        assert_eq!(read(Some(&given)).terrain, Some(7));
        let wrong = home.path().join("wrong.tuile");
        std::fs::write(&wrong, "[ion]\nterrain = \"x\"\n").expect("a file");
        let error = read_start(
            "ion",
            Some(&wrong),
            &host,
            "Tuile Other",
            DEFAULT_CONFIG_FILE,
        )
        .expect_err("refused");
        assert_eq!(error.key, "ion.terrain");
    }

    /// A machine, on macOS's layout, whose home is a temporary directory:
    /// an environment, a secure storage, and the token of the file the
    /// session read — as the real machine has them.
    struct Session {
        home: std::path::PathBuf,
        vars: Vec<(&'static str, &'static str)>,
        secret: Option<&'static str>,
        configured: Option<String>,
    }

    impl crate::host::Host for Session {
        fn var(&self, name: &str) -> Option<String> {
            if name == "HOME" {
                return Some(self.home.display().to_string());
            }
            self.vars
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_owned())
        }
        fn read(&self, path: &Path) -> std::io::Result<String> {
            std::fs::read_to_string(path)
        }
        fn is_macos(&self) -> bool {
            true
        }
        fn configured(&self) -> Option<String> {
            self.configured.clone()
        }
        fn secret(&self, _key: &str) -> Option<String> {
            self.secret.map(str::to_owned)
        }
    }

    const VARIABLE: &str = "SOME_TOKEN";
    const TERMINAL_FILE: &str = "terminal.tuile";

    fn support(home: &Path) -> std::path::PathBuf {
        let dir = home.join("Library/Application Support/Tuile");
        std::fs::create_dir_all(&dir).expect("a support directory");
        dir
    }

    fn token_file(token: &str) -> String {
        format!("[ion]\ntoken = \"{token}\"\n")
    }

    /// The token a terminal session would find, and where from.
    fn found(
        home: &Path,
        flag: Option<&Path>,
        env: bool,
        secret: Option<&'static str>,
    ) -> Option<(String, crate::host::TokenFrom)> {
        let mut machine = Session {
            home: home.to_owned(),
            vars: if env {
                vec![(VARIABLE, "from-env")]
            } else {
                vec![]
            },
            secret,
            configured: None,
        };
        let (_, session) = read_start("ion", flag, &machine, "Tuile", TERMINAL_FILE).expect("read");
        machine.configured = session.and_then(|s| s.token).map(|t| t.expose().to_owned());
        crate::host::token(&machine, VARIABLE).ok()
    }

    /// The order: the environment, `--config`'s file, `terminal.tuile`, then
    /// what the window application stored. Each is beaten by the one before
    /// it, and found when it is alone.
    #[test]
    fn the_token_comes_from_the_environment_then_the_flag_then_the_default_file_then_the_store() {
        use crate::host::TokenFrom;
        let home = tempfile::tempdir().expect("a home");
        let dir = support(home.path());
        let given = home.path().join("given.tuile");
        std::fs::write(&given, token_file("from-flag")).expect("a file");
        std::fs::write(dir.join(TERMINAL_FILE), token_file("from-default")).expect("a file");
        let secret = Some("from-store");

        let all = |env, flag: Option<&Path>| found(home.path(), flag, env, secret);
        assert_eq!(
            all(true, Some(given.as_path())),
            Some(("from-env".into(), TokenFrom::Environment))
        );
        assert_eq!(
            all(false, Some(given.as_path())),
            Some(("from-flag".into(), TokenFrom::ConfigFile))
        );
        assert_eq!(
            all(false, None),
            Some(("from-default".into(), TokenFrom::ConfigFile))
        );
        std::fs::remove_file(dir.join(TERMINAL_FILE)).expect("removed");
        assert_eq!(
            all(false, None),
            Some(("from-store".into(), TokenFrom::SecureStorage))
        );
        assert_eq!(found(home.path(), None, false, None), None);
    }

    /// The window's own file is the window's: a terminal reads `terminal.tuile`.
    #[test]
    fn the_terminal_does_not_read_the_windows_default_file() {
        let home = tempfile::tempdir().expect("a home");
        let dir = support(home.path());
        std::fs::write(dir.join(DEFAULT_CONFIG_FILE), token_file("the-windows")).expect("a file");
        assert_eq!(found(home.path(), None, false, None), None);
        assert_ne!(DEFAULT_CONFIG_FILE, TERMINAL_FILE);
    }

    /// A file `--config` names that is wrong is refused, by its name and the
    /// key; one that is missing is refused too. A default file that is not
    /// there is not an error.
    #[test]
    fn a_config_file_that_cannot_be_read_is_refused_by_name() {
        let home = tempfile::tempdir().expect("a home");
        support(home.path());
        let machine = Session {
            home: home.path().to_owned(),
            vars: vec![],
            secret: None,
            configured: None,
        };
        let read = |flag: &Path| read_start("ion", Some(flag), &machine, "Tuile", TERMINAL_FILE);

        let malformed = home.path().join("broken.tuile");
        std::fs::write(&malformed, format!("[ion]\ntoken = {FAKE}\n")).expect("a file");
        let error = read(&malformed).expect_err("refused");
        assert_eq!(error.file, "broken.tuile");
        assert!(error.to_string().starts_with("broken.tuile:"), "{error}");
        assert!(!error.to_string().contains(FAKE), "{error}");

        let wrong = home.path().join("wrong.tuile");
        std::fs::write(&wrong, "[ion]\ntoken = 7\n").expect("a file");
        let error = read(&wrong).expect_err("refused");
        assert_eq!(
            (error.file.as_str(), error.key.as_str()),
            ("wrong.tuile", "ion.token")
        );

        let absent = home.path().join("absent.tuile");
        let error = read(&absent).expect_err("refused");
        assert_eq!(error.file, "absent.tuile");

        let (settings, session) =
            read_start("ion", None, &machine, "Tuile", TERMINAL_FILE).expect("silence");
        assert!(session.is_none());
        assert_eq!(settings, Settings::default());
    }

    /// Reading a file for a session writes nothing and keeps nothing: the
    /// support directory is as it was, and no settings file appears.
    #[test]
    fn reading_a_file_writes_nothing() {
        let home = tempfile::tempdir().expect("a home");
        let dir = support(home.path());
        std::fs::write(dir.join(TERMINAL_FILE), file("terrain = 42\n")).expect("a file");
        let given = home.path().join("given.tuile");
        std::fs::write(&given, file("terrain = 7\n")).expect("a file");
        let listing = |path: &Path| {
            let mut all: Vec<_> = walk(path)
                .into_iter()
                .map(|p| (p.clone(), std::fs::read(&p).expect("readable")))
                .collect();
            all.sort();
            all
        };
        fn walk(path: &Path) -> Vec<std::path::PathBuf> {
            let mut files = Vec::new();
            for entry in std::fs::read_dir(path).expect("a directory").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    files.extend(walk(&path));
                } else {
                    files.push(path);
                }
            }
            files
        }
        let before = listing(home.path());
        let machine = Session {
            home: home.path().to_owned(),
            vars: vec![],
            secret: None,
            configured: None,
        };
        for flag in [None, Some(given.as_path())] {
            let (settings, session) =
                read_start("ion", flag, &machine, "Tuile", TERMINAL_FILE).expect("read");
            assert!(session.is_some());
            assert!(settings.terrain.is_some());
        }
        assert_eq!(listing(home.path()), before);
        assert!(!dir.join(SETTINGS_FILE).exists());
    }

    /// A writer the log goes to, to be read back.
    #[derive(Clone, Default)]
    struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for Log {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("a log").extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Log {
        type Writer = Log;
        fn make_writer(&'a self) -> Log {
            self.clone()
        }
    }

    /// The token is in no log line and in no `Debug` of what was read: not
    /// from a file that reads, not from one that is wrong.
    #[test]
    fn the_token_is_in_no_log_line_and_no_debug_output() {
        let home = tempfile::tempdir().expect("a home");
        let dir = support(home.path());
        std::fs::write(
            dir.join(TERMINAL_FILE),
            format!("[ion]\ntoken = 5 # {FAKE}\n"),
        )
        .expect("a file");
        let given = home.path().join("given.tuile");
        std::fs::write(&given, file("terrain = 7\n")).expect("a file");
        let machine = Session {
            home: home.path().to_owned(),
            vars: vec![],
            secret: None,
            configured: None,
        };
        let log = Log::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(log.clone())
            .with_max_level(tracing::Level::TRACE)
            .finish();
        let (settings, session) = tracing::subscriber::with_default(subscriber, || {
            // The default file is wrong (said in the log, ignored), then the
            // flag's file reads.
            let ignored = read_start("ion", None, &machine, "Tuile", TERMINAL_FILE);
            assert!(ignored.expect("ignored").1.is_none());
            read_start("ion", Some(&given), &machine, "Tuile", TERMINAL_FILE).expect("read")
        });
        let text = String::from_utf8(log.0.lock().expect("a log").clone()).expect("text");
        // Whether a line shows up here depends on which thread met its call
        // site first, so the lines themselves are not asserted: only that
        // none of them carries the token.
        assert!(!text.contains(FAKE), "{text}");
        let session = session.expect("a session");
        assert!(session.token.is_some());
        for debugged in [
            format!("{session:?}"),
            format!("{settings:?}"),
            format!("{:?}", session.token),
        ] {
            assert!(!debugged.contains(FAKE), "{debugged}");
        }
    }

    #[test]
    fn names_are_the_last_part() {
        assert_eq!(file_name("/a/b/mine.tuile"), "mine.tuile");
        assert_eq!(file_name("https://x.test/a/c.tuile"), "c.tuile");
        assert_eq!(file_name(""), "the configuration");
    }

    /// The example committed beside the host is a configuration in every
    /// respect but its placeholder token, which is refused by name.
    #[test]
    fn the_committed_example_reads_and_asks_for_a_real_token() {
        let text = include_str!("../../../examples/wgpu-viewer/config.example.tuile");
        let error =
            config_file::parse("config.example.tuile", text, "ion").expect_err("placeholder");
        assert_eq!(error.key, "ion.token");
        assert!(error.why.contains("placeholder"));
        let filled = text.replace("YOUR-ION-TOKEN", FAKE);
        assert!(config_file::parse("mine.tuile", &filled, "ion").is_ok());
        // And with every optional part switched on.
        let all = filled
            .lines()
            .map(|l| {
                l.strip_prefix("# ")
                    .filter(|r| r.contains('=') || r.starts_with('['))
                    .unwrap_or(l)
            })
            .collect::<Vec<_>>()
            .join("\n")
            .replace("YOUR-INGEST-TOKEN", FAKE)
            .replace("YOUR-TILE-TOKEN", FAKE);
        let read = config_file::parse("mine.tuile", &all, "ion").expect("every option");
        assert_eq!(read.settings.imagery.len(), 3);
        assert_eq!(read.settings.templates.len(), 1);
        assert_eq!(read.layer_tokens.len(), 1);
        assert_eq!(read.settings.start.len(), 5);
        assert!(read.telemetry_token.is_some());
        assert!(read
            .settings
            .telemetry
            .is_some_and(|t| t.endpoint.is_some()));
    }
}
