use std::{
    fs::{self, File},
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener},
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::Arc,
};

use axum::{
    extract::{Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    Router,
};
use rmcp::{
    handler::server::wrapper::Parameters,
    model::{CallToolResult, Implementation, ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router,
    transport::streamable_http_server::{
        session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
    },
    ServerHandler,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use subtle::ConstantTimeEq;
use tokio::runtime::Handle;
use uuid::Uuid;

use super::super::{
    application::{agent_queries::ApproveAgentQuery, Workspace},
    domain::Result as WorkspaceResult,
};

const PORT: u16 = 17345;
const ENDPOINT: &str = "/mcp";

#[derive(Clone)]
struct RowlarkMcp {
    workspace: Arc<Workspace>,
    approval: Arc<dyn ApproveAgentQuery>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct OpenConnection {
    /// Saved connection ID returned by list_connections.
    connection_id: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct CloseConnection {
    /// Saved connection ID returned by list_connections.
    connection_id: String,
    /// ID returned by this caller's open_connection call.
    lease_id: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ExecuteQuery {
    /// ID returned by list_connections.
    connection_id: String,
    /// ID returned by open_connection. May be omitted for a connection open in the desktop app.
    lease_id: Option<String>,
    /// SQL sent to the database using the selected connection's credentials.
    sql: String,
    /// BigQuery job location, when different from the connection's default.
    location: Option<String>,
}

#[tool_router]
impl RowlarkMcp {
    #[tool(
        description = "List saved database connections and whether each is open. Use the ID with open_connection or execute_query."
    )]
    async fn list_connections(&self) -> CallToolResult {
        tool_result(self.workspace.agent_connections().await.map(|connections| {
            json!({
                "connections": connections
            })
        }))
    }

    #[tool(
        description = "Open a saved Rowlark connection or reuse its existing session. Keep the returned leaseId and call close_connection when finished."
    )]
    async fn open_connection(
        &self,
        Parameters(input): Parameters<OpenConnection>,
    ) -> CallToolResult {
        tool_result(
            self.workspace
                .open_agent_connection(&input.connection_id)
                .await
                .map(|lease| json!({ "connectionId": input.connection_id, "leaseId": lease })),
        )
    }

    #[tool(
        description = "Release the lease returned by open_connection. The session stays open while the desktop or other clients hold it."
    )]
    async fn close_connection(
        &self,
        Parameters(input): Parameters<CloseConnection>,
    ) -> CallToolResult {
        tool_result(
            self.workspace
                .close_agent_connection(&input.connection_id, &input.lease_id)
                .await
                .map(|is_open| json!({ "connectionId": input.connection_id, "isOpen": is_open })),
        )
    }

    #[tool(
        description = "Run SQL as supplied on an open Rowlark connection. Pass a leaseId unless the connection is open in the desktop app. Statements may modify data or schema if the database grants permission. Production queries require local approval. Results use Rowlark's query row limit."
    )]
    async fn execute_query(&self, Parameters(input): Parameters<ExecuteQuery>) -> CallToolResult {
        tool_result(
            self.workspace
                .execute_agent_query(
                    &input.connection_id,
                    input.lease_id.as_deref(),
                    &input.sql,
                    input.location.as_deref(),
                    self.approval.as_ref(),
                )
                .await,
        )
    }
}

fn tool_result<T: Serialize>(result: WorkspaceResult<T>) -> CallToolResult {
    match result {
        Ok(value) => CallToolResult::structured(json!(value)),
        Err(error) => CallToolResult::structured_error(json!({ "error": error })),
    }
}

#[tool_handler]
impl ServerHandler for RowlarkMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("Rowlark", env!("CARGO_PKG_VERSION")))
            .with_instructions("List saved connections, call open_connection to acquire one, run SQL, then call close_connection with the same leaseId even if a query fails.")
    }
}

async fn authenticate(
    State(expected): State<HeaderValue>,
    request: Request,
    next: Next,
) -> Response {
    // This endpoint is for local native clients. Browsers always send an Origin on cross-origin POSTs.
    if request.headers().contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let valid = request
        .headers()
        .get(header::AUTHORIZATION)
        .is_some_and(|value| bool::from(value.as_bytes().ct_eq(expected.as_bytes())));
    if !valid {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
        )
            .into_response();
    }
    next.run(request).await
}

pub(super) fn router(
    workspace: Arc<Workspace>,
    token: &str,
    approval: Arc<dyn ApproveAgentQuery>,
) -> Router {
    let handler = RowlarkMcp {
        workspace,
        approval,
    };
    let config = StreamableHttpServerConfig::default()
        .with_allowed_hosts(["127.0.0.1", "localhost"])
        .with_legacy_session_mode(false)
        .with_json_response(true);
    let service = StreamableHttpService::new(
        move || Ok(handler.clone()),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    let mut authorization = HeaderValue::from_str(&format!("Bearer {token}")).expect("hex token");
    authorization.set_sensitive(true);
    Router::new()
        .route_service(ENDPOINT, service)
        .route_layer(middleware::from_fn_with_state(authorization, authenticate))
}

fn read_token(path: &Path) -> io::Result<String> {
    let file = File::open(path)?;
    if file.metadata()?.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::other(
            "MCP token must be private to the current user.",
        ));
    }
    let mut token = String::new();
    file.take(65).read_to_string(&mut token)?;
    if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(io::Error::other("The stored MCP token is invalid."));
    }
    Ok(token)
}

fn load_token(folder: &Path) -> io::Result<String> {
    fs::create_dir_all(folder)?;
    let path = folder.join("mcp-token");
    match read_token(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        result => return result,
    }
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let mut temporary = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o600))
        .tempfile_in(folder)?;
    temporary.write_all(token.as_bytes())?;
    match temporary.persist_noclobber(&path) {
        Ok(_) => Ok(token),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => read_token(&path),
        Err(error) => Err(error.error),
    }
}

pub(super) fn start(
    folder: &Path,
    workspace: Arc<Workspace>,
    runtime: &Handle,
    approval: Arc<dyn ApproveAgentQuery>,
) -> io::Result<String> {
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, PORT))?;
    listener.set_nonblocking(true)?;
    let token = load_token(folder)?;
    let routes = router(workspace, &token, approval);
    runtime.spawn(async move {
        let result = async {
            let listener = tokio::net::TcpListener::from_std(listener)?;
            axum::serve(listener, routes).await
        }
        .await;
        if let Err(error) = result {
            eprintln!("Rowlark MCP server stopped: {error}");
        }
    });
    let config = json!({
        "mcpServers": {
            "rowlark": {
                "type": "http",
                "url": format!("http://127.0.0.1:{PORT}{ENDPOINT}"),
                "headers": {"Authorization": format!("Bearer {token}")}
            }
        }
    });
    Ok(serde_json::to_string_pretty(&config).expect("serializable MCP config"))
}
