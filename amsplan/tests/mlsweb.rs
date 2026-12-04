//! mlsweb end to end: start the binary, read its URL, run the UI's command
//! sequence over HTTP (analyze -> suggest -> partition -> generate) and check
//! that the token and Host checks refuse what they should.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Returns (status line, body).
fn http(
    port: u16,
    method: &str,
    path: &str,
    host: &str,
    token: &str,
    body: &str,
) -> (String, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nX-Mlsweb-Token: {token}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    let status = out.lines().next().unwrap_or("").to_string();
    let body = out
        .split_once("\r\n\r\n")
        .map(|x| x.1)
        .unwrap_or("")
        .to_string();
    (status, body)
}

#[test]
fn ui_flow_over_http() {
    let m = env!("CARGO_MANIFEST_DIR");
    let mut child = Command::new(env!("CARGO_BIN_EXE_mlsweb"))
        .args(["--env", &format!("{m}/env/example")])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let _server = Server(child);
    let mut url = String::new();
    let mut line = String::new();
    while url.is_empty() {
        line.clear();
        assert!(out.read_line(&mut line).unwrap() > 0, "mlsweb exited");
        if let Some(i) = line.find("http://127.0.0.1:") {
            url = line[i..].trim().to_string();
        }
    }
    let rest = url.strip_prefix("http://127.0.0.1:").unwrap();
    let (port, token) = rest.split_once("/#t=").unwrap();
    let port: u16 = port.parse().unwrap();
    let host = format!("127.0.0.1:{port}");
    let call = |cmd: &str, args: serde_json::Value| -> serde_json::Value {
        let (st, body) = http(
            port,
            "POST",
            &format!("/api/{cmd}"),
            &host,
            token,
            &args.to_string(),
        );
        assert!(st.contains("200"), "{cmd}: {st} {body}");
        serde_json::from_str(&body).unwrap()
    };

    // Static UI
    let (st, body) = http(port, "GET", "/", &host, "", "");
    assert!(st.contains("200") && body.contains("app.js"), "{st}");
    let (st, body) = http(port, "GET", "/app.js", &host, "", "");
    assert!(st.contains("200") && body.contains("webInvoke"), "{st}");

    // Refusals: no token, wrong host
    let (st, _) = http(port, "POST", "/api/env_info", &host, "nope", "{}");
    assert!(st.contains("403"), "{st}");
    let (st, _) = http(
        port,
        "POST",
        "/api/env_info",
        &format!("evil.example:{port}"),
        token,
        "{}",
    );
    assert!(st.contains("403"), "{st}");

    let e = call("env_info", serde_json::json!({}));
    assert!(e["ok"]["error"].is_null(), "{e}");
    let e = call("suggest", serde_json::json!({ "target": "XT" }));
    assert_eq!(e["err"], "run the analysis first");

    let s = call(
        "analyze",
        serde_json::json!({ "req": {
            "netlists": [format!("{m}/../latchfind/tests/netlists/cells.cdl"),
                         format!("{m}/tests/netlists/pipeline.cdl")],
            "top": "TOP", "clocks": ["CK"], "rules": format!("{m}/tests/netlists/models.rules") } }),
    );
    assert!(s["ok"]["latches"].as_array().unwrap().len() >= 4, "{s}");
    let g = call("suggest", serde_json::json!({ "target": "XT" }))["ok"].clone();
    let plan = serde_json::json!({
        "target": "XT", "latches_before": g["before"], "latches_after": g["after"], "latch_side": "mls" });
    let p = call("partition", serde_json::json!({ "plan": plan }));
    assert!(
        p["ok"]["analog_insts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i == "XT"),
        "{p}"
    );

    let dir = std::env::temp_dir().join(format!("mlsweb-test-{}", std::process::id()));
    let r = call(
        "generate",
        serde_json::json!({ "plan": plan, "outDir": dir.display().to_string() }),
    );
    assert!(dir.join("run_ams.sh").is_file(), "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}
