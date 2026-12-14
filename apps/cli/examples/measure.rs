//! Measure warm MCP search against relevance judgments, with a concurrent inventory writer.
use anyhow::{Context, Result, ensure};
use cinebase_catalog::{Catalog, inventory};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    time::Instant,
};

fn main() -> Result<()> {
    let [binary, source, model, labels]: [PathBuf; 4] = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| anyhow::anyhow!("expected CLI, database, model directory and labels JSON"))?;
    let marks: BTreeMap<String, HashSet<i64>> = serde_json::from_slice(&std::fs::read(labels)?)?;
    ensure!(
        !marks.is_empty() && marks.values().all(|ids| !ids.is_empty()),
        "empty judgments"
    );
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("bench.sqlite");
    Catalog::read_only(&source)?.snapshot(&path)?;
    let mut db = Catalog::open(&path)?;
    for id in marks.values().flatten() {
        db.context(*id).context("unknown marked moment")?;
    }
    let mut child = Command::new(binary)
        .arg("--db")
        .arg(path)
        .args(["mcp", "--model"])
        .arg(model)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().context("missing stdin")?;
    let mut lines = BufReader::new(child.stdout.take().context("missing stdout")?).lines();
    let mut rpc = |id: u64, method: &str, params: Value| -> Result<Value> {
        let mut msg = json!({"jsonrpc":"2.0","method":method,"params":params});
        if id != 0 {
            msg["id"] = id.into();
        }
        writeln!(input, "{msg}")?;
        if id == 0 {
            return Ok(Value::Null);
        }
        let response: Value = serde_json::from_str(&lines.next().context("MCP closed")??)?;
        ensure!(
            response["id"] == id
                && response["error"].is_null()
                && response["result"]["isError"] != true,
            "MCP request failed"
        );
        Ok(response["result"].clone())
    };
    rpc(
        1,
        "initialize",
        json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"measure","version":"1"}}),
    )?;
    rpc(0, "notifications/initialized", json!({}))?;
    let mut id = 1;
    let mut search = |query: &str, approximate: bool| -> Result<Vec<Value>> {
        id += 1;
        let result = rpc(
            id,
            "tools/call",
            json!({"name":"search_moments","arguments":{"query":query,"limit":5,"approximate":approximate}}),
        )?;
        Ok(serde_json::from_str(
            result["content"][0]["text"]
                .as_str()
                .context("invalid result")?,
        )?)
    };
    search("warmup", false)?;
    let records = (0..2500)
        .map(|i| format!("1024\0fixture/{i}.jpg\0"))
        .collect::<String>();
    let rows = inventory(records.as_bytes())?;
    let (stop, rx) = mpsc::channel::<()>();
    let (started, ready) = mpsc::channel();
    let writer = std::thread::spawn(move || -> Result<()> {
        db.import("benchmark", &rows)?;
        started.send(())?;
        while matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)) {
            db.import("benchmark", &rows)?;
        }
        Ok(())
    });
    ready.recv()?;
    for approximate in [false, true] {
        let mut times = vec![];
        let mut recall = 0.;
        for _ in 0..5 {
            for (query, wanted) in &marks {
                let start = Instant::now();
                let hits = search(query, approximate)?;
                times.push(start.elapsed().as_secs_f64() * 1000.);
                let matched = hits
                    .iter()
                    .filter_map(|h| h["moment_id"].as_i64())
                    .filter(|id| wanted.contains(id))
                    .count();
                recall += matched as f64 / wanted.len() as f64;
            }
        }
        times.sort_by(f64::total_cmp);
        let n = times.len();
        println!(
            "{}",
            json!({"approximate":approximate,"requests":n,"macro_recall_at_5":recall/n as f64,"p95_ms":times[(95*n).div_ceil(100)-1]})
        );
    }
    drop(stop);
    writer
        .join()
        .map_err(|_| anyhow::anyhow!("writer failed"))??;
    drop(input);
    ensure!(child.wait()?.success(), "MCP failed");
    Ok(())
}
