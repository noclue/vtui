//! Logging in again when the server has ended our session.

use crate::config::ResolvedConfig;
use anyhow::{Context, Result, bail};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use vim_rs::core::client::{
    Client, ClientBuilder, Transport, TransportMode, VimClient, WireLoggingMode,
};
use vim_rs::vc_core::{Connection, Credentials, Error};

const LOGIN_TIMEOUT: Duration = Duration::from_secs(60);

/// Everything for a new session on the same connection. Keeps the password in memory.
#[derive(Clone)]
pub struct Login(Arc<Inner>);

struct Inner {
    connection: Connection,
    username: String,
    password: String,
    /// `None` for SOAP.
    json_release: Option<String>,
    wire_mode: WireLoggingMode,
    /// Only one login to the Automation API at a time.
    automation: tokio::sync::Mutex<()>,
    /// The Automation API has rejected the login, or the server doesn't have it. Without this, each
    /// summary would try again, and that could lock the account.
    no_automation: AtomicBool,
}

impl Login {
    pub fn new(client: &Client, config: &ResolvedConfig) -> Self {
        let is_json = client.transport() == Transport::Json;
        Self(Arc::new(Inner {
            connection: client.connection(),
            username: config.username.clone(),
            password: config.password.clone(),
            json_release: is_json.then(|| client.api_release()),
            wire_mode: config.logging.wire_mode,
            automation: tokio::sync::Mutex::new(()),
            no_automation: AtomicBool::new(false),
        }))
    }

    /// The clients that exist already use the new session afterwards.
    pub async fn run(&self) -> Result<(), String> {
        let login = &self.0;
        let builder = ClientBuilder::from_connection(&login.connection)
            .basic_authn(&login.username, &login.password)
            .wire_logging(login.wire_mode);
        // Not `Auto`: the existing clients need the protocol that they have.
        let builder = match &login.json_release {
            Some(release) => builder.transport(TransportMode::Json).api_release(release),
            None => builder.transport(TransportMode::Soap),
        };
        match tokio::time::timeout(LOGIN_TIMEOUT, builder.build()).await {
            // Dropped, not closed: that would log out everybody on this connection.
            Ok(Ok(_)) => {
                login.no_automation.store(false, Ordering::Relaxed);
                Ok(())
            }
            Ok(Err(error)) => Err(error.to_string()),
            Err(_) => Err("no answer from the server".into()),
        }
    }

    /// A client for the Automation API on the same connection. Logs in if that needs a session of
    /// its own, as with SOAP and before vCenter 8.0 U3. Logging out at the end covers it too.
    pub async fn automation(&self) -> Result<vc_auto::Client> {
        let login = &self.0;
        let _one = login.automation.lock().await;
        match vc_auto::Client::from_connection(&login.connection).await {
            Err(vc_auto::Error::LoginRequired) => {}
            result => return Ok(result?),
        }
        // Then it's our main session that is lost, and the app renews that one.
        if login.json_release.is_some() && login.connection.shares_session().await? {
            bail!("the session is lost");
        }
        if login.no_automation.load(Ordering::Relaxed) {
            bail!("no access to the Automation API");
        }
        let credentials = Credentials::password(&login.username, &login.password);
        let result = tokio::time::timeout(LOGIN_TIMEOUT, login.connection.login(&credentials))
            .await
            .context("no answer to the login")?;
        if let Err(Error::Http(error)) = &result
            && matches!(error.status(), 400..=499)
            && !matches!(error.status(), 408 | 429)
        {
            login.no_automation.store(true, Ordering::Relaxed);
        }
        result.context("login to the Automation API")?;
        Ok(vc_auto::Client::from_connection(&login.connection).await?)
    }

    #[cfg(test)]
    pub fn for_tests(connection: Connection, json_release: Option<&str>) -> Self {
        Self(Arc::new(Inner {
            connection,
            username: "user".into(),
            password: "pass".into(),
            json_release: json_release.map(Into::into),
            wire_mode: WireLoggingMode::Off,
            automation: tokio::sync::Mutex::new(()),
            no_automation: AtomicBool::new(false),
        }))
    }
}
