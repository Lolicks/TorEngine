//! torengine-mcp: MCP-сервер (rmcp, stdio) — мост ИИ-агент -> Remote Protocol -> ECS.
//! Отдельный бинарь, запускается из редактора/скриптов: `cargo run -p torengine-mcp`.
//! В релизных сборках движка этого бинаря нет (dev-only инструмент, Фаза 6).

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::model::{CallToolResult, ContentBlock, ServerCapabilities, ServerInfo};
use rmcp::transport::stdio;
use rmcp::{tool, tool_handler, tool_router, ErrorData as McpError, ServerHandler, ServiceExt};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};

const DEFAULT_PORT: u16 = 7331;

struct EngineClient {
    stream: Option<TcpStream>,
    reader: Option<BufReader<TcpStream>>,
    writer: Option<BufWriter<TcpStream>>,
    port: u16,
}

impl EngineClient {
    fn new(port: u16) -> Self {
        Self { stream: None, reader: None, writer: None, port }
    }

    fn ensure(&mut self) -> Result<(), String> {
        if self.stream.is_some() {
            return Ok(());
        }
        let s = TcpStream::connect(format!("127.0.0.1:{}", self.port))
            .map_err(|e| format!("connect engine remote (port {}): {e} — is the engine running with remote-protocol?", self.port))?;
        let r = s.try_clone().map_err(|e| e.to_string())?;
        let w = s.try_clone().map_err(|e| e.to_string())?;
        self.reader = Some(BufReader::new(r));
        self.writer = Some(BufWriter::new(w));
        self.stream = Some(s);
        Ok(())
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.ensure()?;
        let req = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
        {
            let w = self.writer.as_mut().expect("writer");
            writeln!(w, "{line}").map_err(|e| e.to_string())?;
            w.flush().map_err(|e| e.to_string())?;
        }
        let mut resp_line = String::new();
        self.reader.as_mut().expect("reader").read_line(&mut resp_line).map_err(|e| e.to_string())?;
        if resp_line.trim().is_empty() {
            self.stream = None;
            self.reader = None;
            self.writer = None;
            return Err("engine closed connection".into());
        }
        let resp: Value = serde_json::from_str(resp_line.trim()).map_err(|e| e.to_string())?;
        if let Some(err) = resp.get("error") {
            return Err(format!("engine error: {err}"));
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }
}

#[derive(Clone)]
struct McpServer {
    client: Arc<Mutex<EngineClient>>,
    tool_router: ToolRouter<McpServer>,
}

impl McpServer {
    fn new(port: u16) -> Self {
        Self {
            client: Arc::new(Mutex::new(EngineClient::new(port))),
            tool_router: Self::tool_router(),
        }
    }

    fn call(&self, method: &str, params: Value) -> Result<CallToolResult, McpError> {
        let mut c = self.client.lock().map_err(|_| McpError::internal_error("client lock poisoned", None))?;
        match c.call(method, params) {
            Ok(v) => Ok(CallToolResult::success(vec![ContentBlock::text(v.to_string())])),
            Err(e) => Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        }
    }
}

#[tool_router]
impl McpServer {
    /// Создать сущность с заданными компонентами (Transform/Velocity/Renderable).
    #[tool(description = "Spawn an entity with components: {Transform:{pos:[x,y,z],rot_z,scale}, Velocity:{v:[x,y,z]}, Renderable:{mesh_id,tint:[r,g,b,a],is_3d}}")]
    async fn world_spawn_entity(&self, params: Value) -> Result<CallToolResult, McpError> {
        self.call("world_spawn_entity", params)
    }

    /// Удалить сущность по ID (формат "e<N>").
    #[tool(description = "Despawn entity by id, e.g. \"e42\"")]
    async fn world_despawn_entity(&self, entity: String) -> Result<CallToolResult, McpError> {
        self.call("world_despawn_entity", json!({"entity": entity}))
    }

    /// Запросить сущности по архетипу компонентов (например "Transform,Velocity").
    #[tool(description = "Query entities by archetype components, sorted, with limit")]
    async fn world_query(&self, archetype: String, limit: Option<i64>) -> Result<CallToolResult, McpError> {
        let lim = limit.unwrap_or(64).max(0) as u64;
        self.call("world_query", json!({"archetype": archetype, "limit": lim}))
    }

    /// Прочитать один компонент сущности.
    #[tool(description = "Get a single component of an entity (Transform/Velocity/Renderable)")]
    async fn component_get(&self, entity: String, component: String) -> Result<CallToolResult, McpError> {
        self.call("component_get", json!({"entity": entity, "component": component}))
    }

    /// Изменить поля компонента сущности.
    #[tool(description = "Set fields of a component, e.g. Transform pos/rot_z/scale")]
    async fn component_set(&self, entity: String, component: String, fields: Value) -> Result<CallToolResult, McpError> {
        self.call("component_set", json!({"entity": entity, "component": component, "fields": fields}))
    }

    /// Список всех сущностей (опциональный фильтр по подстроке компонента).
    #[tool(description = "List all entities with their components; optional name filter")]
    async fn entity_list(&self, filter: Option<String>) -> Result<CallToolResult, McpError> {
        self.call("entity_list", json!({"filter": filter}))
    }

    /// Управление симуляцией: pause / resume / step, опционально fixed_dt.
    #[tool(description = "Control simulation: action pause|resume|step, optional fixed_dt seconds")]
    async fn sim_control(&self, action: String, fixed_dt: Option<f64>) -> Result<CallToolResult, McpError> {
        self.call("sim_control", json!({"action": action, "fixed_dt": fixed_dt}))
    }

    /// Снимок производительности: тик, время кадра, тела физики, сущности.
    #[tool(description = "Performance snapshot: tick, frame ms, physics bodies, entities")]
    async fn perf_snapshot(&self) -> Result<CallToolResult, McpError> {
        self.call("perf_snapshot", json!({}))
    }
}

#[tool_handler]
impl ServerHandler for McpServer {
    fn get_info(&self) -> ServerInfo {
        ServerInfo {
            capabilities: ServerCapabilities::builder().enable_tools().build(),
            ..Default::default()
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port = std::env::var("TORENGINE_REMOTE_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_PORT);
    let server = McpServer::new(port);
    let service = server.serve(stdio()).await?;
    eprintln!("[torengine-mcp] stdio server up, engine remote port {port}");
    service.waiting().await?;
    Ok(())
}
