//! torengine-remote: JSON-RPC 2.0 поверх TCP — мост между MCP и ECS мира.
//! Только dev-сборки: крейт гейтится фичей `remote-protocol` в torengine-core,
//! в релизном бинаре его нет вообще (не рантайм-флаг, а отсутствие кода).

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

/// Запрос JSON-RPC 2.0.
#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct RpcRequest {
    pub jsonrpc: String,
    pub id: serde_json::Value,
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

/// Ответ JSON-RPC 2.0.
#[derive(Serialize, Clone, Debug)]
pub struct RpcResponse {
    pub jsonrpc: String,
    pub id: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

#[derive(Serialize, Clone, Debug)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
}

impl RpcResponse {
    pub fn ok(id: serde_json::Value, result: serde_json::Value) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id,
            result: Some(result),
            error: None,
        }
    }
    pub fn err(id: serde_json::Value, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id,
            result: None,
            error: Some(RpcError {
                code,
                message: message.into(),
            }),
        }
    }
}

/// Обратная связь моста в игровой мир: команды выполняются на главном потоке
/// через очередь (render/sim-поток никогда не блокируется сетью).
pub enum WorldCommand {
    SpawnEntity {
        components: serde_json::Value,
        reply: Reply,
    },
    DespawnEntity {
        entity: String,
        reply: Reply,
    },
    Query {
        archetype: String,
        limit: u32,
        reply: Reply,
    },
    ComponentGet {
        entity: String,
        component: String,
        reply: Reply,
    },
    ComponentSet {
        entity: String,
        component: String,
        fields: serde_json::Value,
        reply: Reply,
    },
    EntityList {
        filter: Option<String>,
        reply: Reply,
    },
    SimControl {
        action: String,
        fixed_dt: Option<f32>,
        reply: Reply,
    },
    PerfSnapshot {
        reply: Reply,
    },
    SerializeScene {
        reply: Reply,
    },
    DeserializeScene {
        data: serde_json::Value,
        reply: Reply,
    },
}

pub type Reply = std::sync::mpsc::Sender<Result<serde_json::Value, String>>;

/// Очередь команд мира. Главная петля движка дренит её каждый кадр.
pub type CommandQueue = Arc<Mutex<Vec<WorldCommand>>>;

pub fn new_queue() -> CommandQueue {
    Arc::new(Mutex::new(Vec::new()))
}

/// Запустить TCP-сервер Remote Protocol на `127.0.0.1:port` в фоновом потоке.
/// Порт: аргумент или env `TORENGINE_REMOTE_PORT` (по умолчанию 7331).
pub fn serve(queue: CommandQueue, port: u16) {
    std::thread::spawn(move || {
        let addr = format!("127.0.0.1:{port}");
        let listener = match TcpListener::bind(&addr) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("[remote] bind {addr} failed: {e}");
                return;
            }
        };
        eprintln!("[remote] JSON-RPC listening on {addr}");
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let q = queue.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let resp = handle_line(line.trim(), &q);
                            let mut out = serde_json::to_string(&resp).unwrap_or_default();
                            out.push('\n');
                            if stream.write_all(out.as_bytes()).is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
    });
}

fn handle_line(line: &str, queue: &CommandQueue) -> RpcResponse {
    let req: RpcRequest = match serde_json::from_str(line) {
        Ok(r) => r,
        Err(e) => {
            return RpcResponse::err(serde_json::Value::Null, -32700, format!("parse error: {e}"))
        }
    };
    let id = req.id.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let cmd = match req.method.as_str() {
        "world_spawn_entity" => WorldCommand::SpawnEntity {
            components: req.params,
            reply: tx,
        },
        "world_despawn_entity" => WorldCommand::DespawnEntity {
            entity: req
                .params
                .get("entity")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            reply: tx,
        },
        "world_query" => WorldCommand::Query {
            archetype: req
                .params
                .get("archetype")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            limit: req
                .params
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(64) as u32,
            reply: tx,
        },
        "component_get" => WorldCommand::ComponentGet {
            entity: req
                .params
                .get("entity")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            component: req
                .params
                .get("component")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            reply: tx,
        },
        "component_set" => WorldCommand::ComponentSet {
            entity: req
                .params
                .get("entity")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            component: req
                .params
                .get("component")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            fields: req
                .params
                .get("fields")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
            reply: tx,
        },
        "entity_list" => WorldCommand::EntityList {
            filter: req
                .params
                .get("filter")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            reply: tx,
        },
        "sim_control" => WorldCommand::SimControl {
            action: req
                .params
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            fixed_dt: req
                .params
                .get("fixed_dt")
                .and_then(|v| v.as_f64())
                .map(|v| v as f32),
            reply: tx,
        },
        "perf_snapshot" => WorldCommand::PerfSnapshot { reply: tx },
        "scene_serialize" => WorldCommand::SerializeScene { reply: tx },
        "scene_deserialize" => WorldCommand::DeserializeScene {
            data: req.params,
            reply: tx,
        },
        other => return RpcResponse::err(id, -32601, format!("method not found: {other}")),
    };
    queue.lock().expect("queue poisoned").push(cmd);
    match rx.recv() {
        Ok(Ok(v)) => RpcResponse::ok(id, v),
        Ok(Err(e)) => RpcResponse::err(id, -32000, e),
        Err(_) => RpcResponse::err(id, -32000, "world did not reply"),
    }
}

/// Порт из env или дефолт.
pub fn port_from_env() -> u16 {
    std::env::var("TORENGINE_REMOTE_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(7331)
}
