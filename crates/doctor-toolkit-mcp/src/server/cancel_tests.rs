//! A client that gives a call up (`notifications/cancelled`) cancels the
//! work of its tool.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use rmcp::ServiceExt as _;
use rmcp::handler::server::router::tool::ToolRoute;
use rmcp::model::Tool;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

use super::*;

/// A tool that works until it is cancelled, and tells how it ended.
fn endless(started: Sender<()>, ended: Sender<bool>) -> ToolRoute<Server> {
    let tool = Tool::new("endless", "A test", serde_json::Map::new());
    ToolRoute::new_dyn(tool, move |context: ToolCallContext<'_, Server>| {
        let (started, ended) = (started.clone(), ended.clone());
        Box::pin(async move {
            let run = context
                .service
                .run("endless", move |_| -> ToolResult<Output> {
                    started.send(())?;
                    for _ in 0..3000 {
                        if doctor_toolkit::work::check().is_err() {
                            ended.send(true)?;
                            return Err("cancelled".to_owned().into());
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    ended.send(false)?;
                    Err("nobody cancelled it".to_owned().into())
                });
            Ok(run.await?.into())
        })
    })
}

async fn next<T: Send + 'static>(from: Receiver<T>) -> T {
    let wait = move || from.recv_timeout(Duration::from_secs(60));
    tokio::task::spawn_blocking(wait).await.unwrap().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_given_up_cancels_its_work() {
    let dir = tempfile::tempdir().unwrap();
    doctor_toolkit::testing::write_game(dir.path()).unwrap();
    let mut config = crate::Config::new(dir.path());
    config.index_cache = None;
    config.bridge = None;
    let mut server = Server::new(crate::open(&config).unwrap());
    let ((started, starts), (ended, ends)) = (channel(), channel());
    server.tool_router.add_route(endless(started, ended));

    let (client, pipe) = tokio::io::duplex(1 << 20);
    tokio::spawn(async move {
        let running = server.serve(tokio::io::split(pipe)).await.unwrap();
        running.waiting().await.unwrap();
    });
    let (read, mut write) = tokio::io::split(client);
    let mut lines = BufReader::new(read).lines();
    let mut send = async |message: Value| {
        write
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    };
    send(json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": { "name": "test", "version": "1" },
        },
    }))
    .await;
    assert!(lines.next_line().await.unwrap().is_some());
    send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await;
    send(json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": "endless", "arguments": {} },
    }))
    .await;
    next(starts).await;
    send(json!({
        "jsonrpc": "2.0", "method": "notifications/cancelled",
        "params": { "requestId": 2, "reason": "a test" },
    }))
    .await;
    assert!(next(ends).await, "the work was told to stop");

    // The server goes on.
    send(json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" })).await;
    loop {
        let line = lines.next_line().await.unwrap().expect("an answer");
        let message: Value = serde_json::from_str(&line).unwrap();
        if message["id"] == json!(3) {
            break;
        }
    }
}
