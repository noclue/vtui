//! Logging in again when the server has ended our session.

use crate::config::ResolvedConfig;
use std::sync::Arc;
use std::time::Duration;
use vim_rs::core::client::{
    Client, ClientBuilder, Transport, TransportMode, VimClient, WireLoggingMode,
};
use vim_rs::vc_core::Connection;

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
            Ok(client) => client.map(drop).map_err(|error| error.to_string()),
            Err(_) => Err("no answer from the server".into()),
        }
    }
}
