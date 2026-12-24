//! The MCP server a connection talks to: the one of `knode mcp`, over Knode Service, with the
//! key of the connection's agent. Every call is checked by the service like that of any agent;
//! nothing here opens a space.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use knode_format::GrantLevel;
use knode_mcp::{Backend, KnodeServer, ServiceBackend, mcp_tools, tool_result, tools};
use knode_service::keys::{KeyStore, fingerprint};
use knode_service::{Client, RemoteHost};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, Implementation, InitializeRequestParams,
    InitializeResult, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler};
use tokio::task::block_in_place;

use crate::door::Connection;
use crate::lock;

/// The most connections to the service kept open between requests.
const MAX_OPEN: usize = 32;

/// The open connections to the service, by connection id. They are kept between requests
/// because the service remembers which version of a note an agent read.
#[derive(Default)]
pub struct Backends {
    open: Mutex<HashMap<String, Arc<ServiceBackend>>>,
}

impl Backends {
    /// The server for a connection, saving to the default space if it may write there, else to
    /// the first space it may write to. Blocking.
    pub fn server(
        &self,
        connection: &Connection,
        host: &dyn RemoteHost,
        keys: &dyn KeyStore,
    ) -> Result<RemoteServer, String> {
        let known = lock(&self.open).get(&connection.id).cloned();
        let base = match known {
            Some(base) => base,
            None => {
                let key = keys
                    .get(&connection.agent)
                    .map_err(|e| e.to_string())?
                    .filter(|key| fingerprint(key) == connection.fingerprint)
                    .ok_or("the key of this connection is missing")?;
                let socket = host.socket();
                let base = ServiceBackend::new(PathBuf::from("/"), move || {
                    Client::connect_as_agent(&socket, &key)
                })
                .map_err(|e| e.to_string())?;
                let base = Arc::new(base);
                let mut open = lock(&self.open);
                if open.len() >= MAX_OPEN
                    && let Some(id) = open.keys().next().cloned()
                {
                    open.remove(&id);
                }
                open.insert(connection.id.clone(), base.clone());
                base
            }
        };
        let spaces = base.reachable().map_err(|e| e.to_string())?;
        let default = knode_config::Config::load_from(&host.home().join(knode_config::CONFIG_FILE))
            .ok()
            .and_then(|config| config.default_space)
            .and_then(|space| std::fs::canonicalize(space).ok());
        let is_default = |r: &&knode_mcp::Reachable| {
            default.is_some() && std::fs::canonicalize(&r.path).ok() == default
        };
        let writable = || spaces.iter().filter(|r| r.writable);
        let home = writable()
            .find(is_default)
            .or_else(|| writable().next())
            .or_else(|| spaces.iter().find(is_default))
            .or_else(|| spaces.first())
            .ok_or("this connection may not see any space now")?;
        // The longest first, in case one is inside another.
        let mut places: Vec<(String, String)> = spaces
            .iter()
            .map(|r| (r.path.display().to_string(), r.name.clone()))
            .collect();
        places.extend(std::env::var("HOME").ok().map(|home| (home, "~".into())));
        places.retain(|(path, _)| path.len() > 1);
        places.sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
        Ok(RemoteServer {
            server: KnodeServer::new(base.for_space(&home.path)),
            places: places.into(),
        })
    }

    /// Closes the connection to the service of a connection that ended.
    pub fn close(&self, id: &str) {
        lock(&self.open).remove(id);
    }

    /// Closes them all.
    pub fn close_all(&self) {
        lock(&self.open).clear();
    }
}

/// The level an agent is given, as remote access takes it.
pub fn level(text: &str) -> Option<GrantLevel> {
    match text {
        "read" => Some(GrantLevel::Read),
        "write" => Some(GrantLevel::Write),
        _ => None,
    }
}

/// [`KnodeServer`] for an agent that is not on this computer: the same tools, without what
/// only makes sense next to the person's files and terminal.
#[derive(Clone)]
pub struct RemoteServer {
    server: KnodeServer<ServiceBackend>,
    /// Folders of this computer and what an error calls them: they name the person.
    places: Arc<[(String, String)]>,
}

impl RemoteServer {
    fn info(&self) -> ServerConfig {
        let mut server = Implementation::new(knode_mcp::SERVER_NAME, knode_mcp::version());
        server.title = Some("Knode".into());
        server.website_url = Some("https://knode.md".into());
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(server)
            // No client name: an agent elsewhere cannot run commands here, whatever its name.
            .with_instructions(block_in_place(|| self.server.instructions(None)))
    }
}

/// Why a call only makes sense for an agent on this computer, or `None`.
fn only_here(
    name: &str,
    arguments: &serde_json::Map<String, serde_json::Value>,
) -> Option<&'static str> {
    match name {
        "setup_guide" => Some(
            "Setting Knode up runs commands on the user's computer, so it cannot be done from \
             here. Ask the user to open the Knode app and choose Get started.",
        ),
        "attach_file" if arguments.get("path").is_some_and(|p| !p.is_null()) => Some(
            "path names a file on the user's computer, which a remote agent cannot use. Pass \
             name and content_base64.",
        ),
        _ => None,
    }
}

impl ServerHandler for RemoteServer {
    fn get_info(&self) -> ServerConfig {
        self.info()
    }

    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<InitializeResult, ErrorData> {
        context.peer.set_peer_info(request.clone());
        self.negotiate_initialize(&request)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(mcp_tools()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let arguments = request.arguments.unwrap_or_default();
        if let Some(why) = only_here(&request.name, &arguments) {
            return Ok(tool_result(tools::ToolOutput::error(why)).into());
        }
        // The service records the agent of the key; this name is only for results.
        block_in_place(|| {
            self.server
                .call(knode_mcp::UNKNOWN_AGENT, &request.name, arguments)
        })
        .map(|mut output| {
            if output.is_error {
                for (path, name) in self.places.iter() {
                    output.text = output.text.replace(path, name);
                }
            }
            tool_result(output).into()
        })
        .ok_or_else(|| ErrorData::invalid_params("there is no such tool", None))
    }
}
