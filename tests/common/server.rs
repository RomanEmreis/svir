//! The suite's scripted server: its replies played by `svir::testing::MockServer`.

use std::path::Path;

use serde_json::{Value, json};
use svir::testing::{MockServer, Received, Reply};

/// Starts a server that plays `script`, the replies of a case in the suite's notation.
/// `body_file` is relative to `dir`, and `{server}` in a header stands for the server's origin.
pub async fn start(dir: &Path, script: &[Value]) -> MockServer {
    let server = MockServer::start([]).await.unwrap();
    for reply in script {
        server.push(reply_of(dir, reply, server.url()));
    }
    server
}

fn reply_of(dir: &Path, notation: &Value, base: &str) -> Reply {
    if notation.get("stall").and_then(Value::as_str) == Some("headers") {
        return Reply::hang();
    }

    let mut body = match (notation.get("body"), notation.get("body_file")) {
        (Some(b), _) => b.as_str().unwrap().to_owned(),
        (None, Some(f)) => std::fs::read_to_string(dir.join(f.as_str().unwrap())).unwrap(),
        _ => String::new(),
    };
    if let Some(cut) = notation.get("cut_before").and_then(Value::as_str) {
        let at = body.find(cut).expect("cut_before not found");
        body.truncate(at);
    }

    let mut reply = Reply::status(notation["status"].as_u64().unwrap() as u16);
    for (name, value) in notation["headers"].as_object().into_iter().flatten() {
        reply = reply.header(name, &value.as_str().unwrap().replace("{server}", base));
    }
    if !body.is_empty() {
        reply = reply.body(body);
    }
    if notation.get("then").and_then(Value::as_str) == Some("stall") {
        reply = reply.stall();
    }
    reply
}

/// Checks the recorded requests against `expect_requests`.
pub fn check_requests(expected: &Value, got: &[Received]) -> Vec<String> {
    let mut diffs = Vec::new();
    let Some(list) = expected.as_array() else {
        return diffs;
    };
    if list.len() != got.len() {
        diffs.push(format!("{} requests, expected {}", got.len(), list.len()));
    }
    for (i, (want, got)) in list.iter().zip(got).enumerate() {
        let header = |name: &str| {
            got.headers
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
        };
        if let Some(m) = want.get("method") {
            if m.as_str() != Some(&got.method) {
                diffs.push(format!("#{i} method {} != {m}", got.method));
            }
        }
        if let Some(p) = want.get("path") {
            if p.as_str() != Some(&got.path) {
                diffs.push(format!("#{i} path {} != {p}", got.path));
            }
        }
        for (k, v) in want
            .get("headers")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            if header(k).as_deref() != v.as_str() {
                diffs.push(format!("#{i} header {k}: {:?} != {v}", header(k)));
            }
        }
        for k in want
            .get("absent_headers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(v) = header(k.as_str().unwrap()) {
                diffs.push(format!("#{i} header {k} present: {v:?}"));
            }
        }
        if got.method == "POST" {
            // Invariants of every POST, whatever the case lists.
            if header("content-type").as_deref() != Some("application/json") {
                diffs.push(format!("#{i} content-type {:?}", header("content-type")));
            }
            match header("content-length").map(|len| len.parse::<usize>()) {
                Some(Ok(len)) if len == got.body.len() => {}
                other => diffs.push(format!(
                    "#{i} content-length {other:?}, body {}",
                    got.body.len()
                )),
            }
            if let Some(encoding) = header("transfer-encoding") {
                diffs.push(format!("#{i} transfer-encoding {encoding}"));
            }
            let body: Value = serde_json::from_slice(&got.body).unwrap_or(json!(null));
            for (k, v) in want
                .get("body_includes")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                if &body[k] != v {
                    diffs.push(format!("#{i} body.{k} {} != {v}", body[k]));
                }
            }
            for k in want
                .get("body_excludes")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if body.get(k.as_str().unwrap()).is_some() {
                    diffs.push(format!("#{i} body has {k}"));
                }
            }
        }
    }
    diffs
}
