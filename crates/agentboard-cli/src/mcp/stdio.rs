use agentboard_core::AbResult;
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};

const MAX_LINE: usize = 1024 * 1024;
const LATEST: &str = "2025-11-25";

enum Phase {
    New,
    Initializing,
    Ready,
}

pub(super) fn serve(server: super::Server<'_>) -> AbResult<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut phase = Phase::New;
    let mut line = Vec::new();
    loop {
        line.clear();
        let mut frame = input.by_ref().take(MAX_LINE as u64 + 1);
        if frame.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let reply = if line.len() > MAX_LINE && !line.ends_with(b"\n") {
            // Discard the entire oversized message, never dispatch its tail.
            input.skip_until(b'\n')?;
            error(Value::Null, -32600, "Message exceeds 1 MiB")
        } else {
            match serde_json::from_slice(&line) {
                Ok(message) => match dispatch(&server, &mut phase, message) {
                    Some(reply) => reply,
                    None => continue,
                },
                Err(_) => error(Value::Null, -32700, "Parse error"),
            }
        };
        serde_json::to_writer(&mut output, &reply)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn dispatch(server: &super::Server<'_>, phase: &mut Phase, mut message: Value) -> Option<Value> {
    let invalid = || error(Value::Null, -32600, "Invalid Request");
    if message["jsonrpc"] != "2.0" || !message["method"].is_string() {
        return Some(invalid());
    }
    let mut params = message.get_mut("params").map(Value::take).unwrap_or_else(|| json!({}));
    let Some(id) = message.get_mut("id").map(Value::take) else {
        if message["method"] == "notifications/initialized"
            && params.is_object()
            && matches!(phase, Phase::Initializing)
        {
            *phase = Phase::Ready;
        }
        return None;
    };
    if !id.is_string() && !id.is_i64() && !id.is_u64() {
        return Some(invalid());
    }
    if !params.is_object() {
        return Some(error(id, -32602, "Expected object params"));
    }
    let result = match message["method"].as_str() {
        Some("ping") => json!({}),
        Some("initialize") => {
            if !matches!(phase, Phase::New) {
                return Some(error(id, -32600, "Already initialized"));
            }
            let version = match params["protocolVersion"].as_str() {
                Some(v @ ("2024-11-05" | "2025-03-26" | "2025-06-18")) => v,
                Some(_) => LATEST,
                None => return Some(error(id, -32602, "Expected protocolVersion string")),
            };
            *phase = Phase::Initializing;
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "agentboard", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "The owner's project board. Call get_compass before you propose or change anything, and again after your context was compacted: it says what is settled and what was rejected."
            })
        }
        _ if !matches!(phase, Phase::Ready) => {
            return Some(error(id, -32002, "Server not initialized"));
        }
        Some("tools/list") => json!({"tools": server.tools}),
        Some("tools/call") => {
            let arguments = params.get_mut("arguments").map(Value::take).unwrap_or_else(|| json!({}));
            let Some(name) = params["name"].as_str() else {
                return Some(error(id, -32602, "Expected tool name"));
            };
            if !arguments.is_object() {
                return Some(error(id, -32602, "Expected object arguments"));
            }
            if !server.tools.iter().any(|tool| tool["name"] == name) {
                return Some(error(id, -32602, "Unknown tool"));
            }
            let (text, failed) = match server.call(name, arguments) {
                Ok(value) => (value.to_string(), false),
                Err(err) => (err.to_string(), true),
            };
            json!({"content": [{"type": "text", "text": text}], "isError": failed})
        }
        _ => return Some(error(id, -32601, "Method not found")),
    };
    let mut reply = json!({"jsonrpc": "2.0", "id": id});
    reply["result"] = result;
    Some(reply)
}
