//! mlsweb: the GUI (`gui/ui/`) in an ordinary web browser, for hosts where the
//! Tauri window cannot run (RHEL 7: WebKitGTK 2.20 < 2.24 that Tauri v1 needs).
//!
//! A small HTTP server on 127.0.0.1 only, std only (no extra crates, no system
//! libraries beyond glibc). It serves the same HTML/JS/CSS that is compiled
//! into `mlsgui` and answers the same five commands through `amsplan::app`.
//!
//! Other users on a shared host can reach 127.0.0.1 too, so every command needs
//! a random token that is only printed to this terminal (in the URL fragment,
//! which the browser never sends in requests or logs).
//!
//!   mlsweb [--env DIR] [--port N] [--open]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use amsplan::app::{self, App};

const INDEX: &str = include_str!("../../../gui/ui/index.html");
const APP_JS: &str = include_str!("../../../gui/ui/app.js");
const STYLE: &str = include_str!("../../../gui/ui/style.css");

/// Same policy as `gui/tauri.conf.json`.
const CSP: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'";
const MAX_HEADER: usize = 64 * 1024;
const MAX_BODY: usize = 64 * 1024 * 1024;
const TOKEN_HEADER: &str = "x-mlsweb-token";

const USAGE: &str = "\
usage: mlsweb [--env DIR] [--port N] [--open]

Serves the mlsgui screen to a browser on this machine (http://127.0.0.1:PORT).
  --env DIR   environment directory (env.json + templates); default as mlsgui:
              $MLSGUI_ENV, then env/ next to the executable, then the source example
  --port N    port to listen on (default: any free port)
  --open      also run xdg-open on the URL
";

fn fail(msg: &str) -> ! {
    eprintln!("mlsweb: {msg}");
    std::process::exit(1)
}

fn token() -> String {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .unwrap_or_else(|e| fail(&format!("cannot read /dev/urandom: {e}")));
    b.iter().map(|x| format!("{x:02x}")).collect()
}

struct Request {
    method: String,
    path: String,
    host: String,
    token: String,
    body: Vec<u8>,
}

fn read_request(stream: &TcpStream) -> Result<Request, String> {
    let mut r = BufReader::new(stream);
    let mut line = String::new();
    r.read_line(&mut line).map_err(|e| e.to_string())?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let (mut host, mut token, mut len, mut seen) =
        (String::new(), String::new(), 0usize, line.len());
    loop {
        line.clear();
        let n = r.read_line(&mut line).map_err(|e| e.to_string())?;
        seen += n;
        if n == 0 || seen > MAX_HEADER {
            return Err("bad request header".into());
        }
        let l = line.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
            match k.as_str() {
                "host" => host = v.to_string(),
                "content-length" => len = v.parse().map_err(|_| "bad content-length")?,
                TOKEN_HEADER => token = v.to_string(),
                _ => {}
            }
        }
    }
    if len > MAX_BODY {
        return Err("request too large".into());
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).map_err(|e| e.to_string())?;
    Ok(Request {
        method,
        path,
        host,
        token,
        body,
    })
}

fn respond(mut s: &TcpStream, status: &str, ctype: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n\
         Content-Security-Policy: {CSP}\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(head.as_bytes()).and_then(|_| s.write_all(body));
}

fn handle(stream: TcpStream, app: &App, token: &str, port: u16) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
    let req = match read_request(&stream) {
        Ok(r) => r,
        Err(e) => return respond(&stream, "400 Bad Request", "text/plain", e.as_bytes()),
    };
    // Only names of this machine (blocks DNS rebinding from other web pages).
    let ok_host = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !ok_host.contains(&req.host) {
        return respond(&stream, "403 Forbidden", "text/plain", b"bad host");
    }
    let path = req.path.split('?').next().unwrap_or("");
    match (req.method.as_str(), path) {
        ("GET", "/") | ("GET", "/index.html") => respond(
            &stream,
            "200 OK",
            "text/html; charset=utf-8",
            INDEX.as_bytes(),
        ),
        ("GET", "/app.js") => respond(
            &stream,
            "200 OK",
            "application/javascript; charset=utf-8",
            APP_JS.as_bytes(),
        ),
        ("GET", "/style.css") => respond(
            &stream,
            "200 OK",
            "text/css; charset=utf-8",
            STYLE.as_bytes(),
        ),
        ("POST", p) if p.starts_with("/api/") => {
            if req.token != token {
                return respond(&stream, "403 Forbidden", "text/plain", b"bad token");
            }
            let cmd = &p[5..];
            let t0 = Instant::now();
            let result = serde_json::from_slice::<serde_json::Value>(&req.body)
                .map_err(|e| format!("bad JSON: {e}"))
                .and_then(|args| app.call(cmd, &args));
            let reply = match &result {
                Ok(v) => serde_json::json!({ "ok": v }),
                Err(e) => serde_json::json!({ "err": e }),
            };
            eprintln!(
                "mlsweb: {cmd} {} in {:.2} s",
                if result.is_ok() { "ok" } else { "error" },
                t0.elapsed().as_secs_f64()
            );
            respond(
                &stream,
                "200 OK",
                "application/json",
                serde_json::to_string(&reply).unwrap_or_default().as_bytes(),
            )
        }
        _ => respond(&stream, "404 Not Found", "text/plain", b"not found"),
    }
}

fn main() {
    let (mut port, mut open) = (0u16, false);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return;
            }
            "--env" => {
                args.next().unwrap_or_else(|| fail("--env needs a value"));
            }
            "--port" => {
                port = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(|| fail("--port needs a number"))
            }
            "--open" => open = true,
            _ => fail(&format!("unknown argument {a}\n{USAGE}")),
        }
    }
    let app = Arc::new(App::new(app::env_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("env/example"),
    )));
    let listener = TcpListener::bind(("127.0.0.1", port))
        .unwrap_or_else(|e| fail(&format!("cannot listen on 127.0.0.1:{port}: {e}")));
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    let token = Arc::new(token());
    let url = format!("http://127.0.0.1:{port}/#t={token}");
    println!("mlsweb: env {}", app.env_dir.display());
    println!("mlsweb: open this URL in a browser on this machine (Ctrl-C to stop):\n  {url}");
    let _ = std::io::stdout().flush();
    if open {
        if let Err(e) = std::process::Command::new("xdg-open").arg(&url).spawn() {
            eprintln!("mlsweb: xdg-open failed ({e}); open the URL by hand");
        }
    }
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let (app, token) = (Arc::clone(&app), Arc::clone(&token));
        std::thread::spawn(move || handle(stream, &app, &token, port));
    }
}
