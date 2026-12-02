use assert_cmd::Command;
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::process::Stdio;
use tempfile::TempDir;

fn sample_docs_index_json() -> Value {
    json!({
        "schema_version": 1,
        "site_url": "https://vectrune.com",
        "base": "/",
        "docs_url": "https://vectrune.com/docs/",
        "counts": {
            "primary_entries": 2,
            "field_entries": 1,
            "total_entries": 3,
            "chapters": 2,
            "guides": 1
        },
        "coverage": {},
        "chapters": [
            {
                "id": "native",
                "title": "Native functions",
                "description": "Server builtins.",
                "url": "https://vectrune.com/docs/library/native/",
                "entry_count": 1
            },
            {
                "id": "declarations",
                "title": "Application declarations",
                "description": "Named sections.",
                "url": "https://vectrune.com/docs/library/declarations/",
                "entry_count": 1
            }
        ],
        "entries": [
            {
                "id": "memory-set",
                "name": "memory.set",
                "aliases": ["set-memory"],
                "category": "native",
                "category_title": "Native functions",
                "runtime": "Native / server",
                "signature": "memory.set <key> <value>",
                "summary": "Write a value into shared native memory.",
                "parameters": [{"name": "key", "description": "Memory path."}],
                "returns": "Updates shared memory.",
                "errors": "None.",
                "notes": ["Native server only."],
                "fields": [],
                "example": "memory.set count 1",
                "sources": ["src/builtins.rs"],
                "url": "https://vectrune.com/docs/library/native/#memory-set"
            },
            {
                "id": "background-job",
                "name": "@BackgroundJob",
                "aliases": [],
                "category": "declarations",
                "category_title": "Application declarations",
                "runtime": "Experimental native REST and GraphQL CLI servers",
                "signature": "@BackgroundJob/name",
                "summary": "Run a supervised background job.",
                "parameters": [],
                "returns": "",
                "errors": "",
                "notes": [],
                "fields": [
                    {
                        "name": "mode",
                        "type": "once | interval",
                        "default": "required",
                        "description": "Explicit scheduling mode.",
                        "url": "https://vectrune.com/docs/library/declarations/#background-job--mode"
                    }
                ],
                "example": "",
                "sources": ["src/background_jobs/mod.rs"],
                "url": "https://vectrune.com/docs/library/declarations/#background-job"
            }
        ],
        "guides": [
            {
                "route": "docs/getting-started",
                "label": "Quickstart",
                "title": "Build a REST API in Vectrune",
                "description": "Create a declarative REST API.",
                "url": "https://vectrune.com/docs/getting-started/",
                "sections": [
                    {
                        "id": "install",
                        "title": "1. Install",
                        "paragraphs": ["Install via Homebrew."],
                        "command": "vectrune --version"
                    }
                ]
            }
        ]
    })
}

#[test]
fn mcp_stdio_roundtrip_with_local_index() {
    let dir = TempDir::new().unwrap();
    let index_path = dir.path().join("docs-index.json");
    fs::write(
        &index_path,
        serde_json::to_string_pretty(&sample_docs_index_json()).unwrap(),
    )
    .unwrap();

    let bin = assert_cmd::cargo::cargo_bin("vectrune");
    let mut child = std::process::Command::new(bin)
        .args(["mcp", "--index", index_path.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn vectrune mcp");

    {
        let stdin = child.stdin.as_mut().unwrap();
        let requests = [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search_vectrune_docs","arguments":{"query":"memory","runtime":"Native"}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"get_vectrune_entry","arguments":{"name":"@BackgroundJob.mode"}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"list_vectrune_guides","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"get_vectrune_guide","arguments":{"route":"getting-started"}}}"#,
        ];
        for req in requests {
            writeln!(stdin, "{req}").unwrap();
        }
    }

    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<Value> = stdout
        .lines()
        .map(|l| serde_json::from_str(l).expect("valid JSON-RPC line on stdout"))
        .collect();

    // 6 requests with ids; 1 notification produces no response.
    assert_eq!(lines.len(), 6);
    assert_eq!(lines[0]["id"], 1);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "vectrune-mcp");
    assert_eq!(lines[1]["id"], 2);
    assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 4);
    assert!(lines[2]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("memory.set"));
    assert!(lines[3]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("once | interval"));
    assert!(lines[4]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Quickstart"));
    assert!(lines[5]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Build a REST API in Vectrune"));
}

#[test]
fn mcp_offline_without_cache_fails_cleanly() {
    let dir = TempDir::new().unwrap();
    Command::cargo_bin("vectrune")
        .unwrap()
        .args([
            "mcp",
            "--offline",
            "--cache-dir",
            dir.path().to_str().unwrap(),
        ])
        .assert()
        .failure();
}
