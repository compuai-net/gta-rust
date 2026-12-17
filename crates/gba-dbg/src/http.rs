//! Minimal HTTP/1.1 server (one connection at a time, keep-alive off).
//! Enough for a local debugger; gba-core has no web deps and we want none.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};

/// One parsed request.
pub struct Request {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    pub body: String,
}

/// One response: status line + JSON body.
pub struct Response {
    pub status: u16,
    pub body: String,
}

impl Response {
    pub fn json(status: u16, body: String) -> Response {
        Response { status, body }
    }

    fn render(&self) -> String {
        let text = match self.status {
            200 => "OK",
            400 => "Bad Request",
            404 => "Not Found",
            500 => "Internal Server Error",
            _ => "OK",
        };
        let body = &self.body;
        format!(
            "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            self.status,
            text,
            body.len(),
            body
        )
    }
}

/// A tiny router: register handlers by `METHOD /path`.
pub struct Router {
    routes: HashMap<String, Box<dyn Fn(&Request) -> Response + Send + 'static>>,
}

impl Router {
    pub fn new() -> Router {
        Router {
            routes: HashMap::new(),
        }
    }

    pub fn add<F>(&mut self, method: &str, path: &str, h: F)
    where
        F: Fn(&Request) -> Response + Send + 'static,
    {
        self.routes
            .insert(format!("{} {}", method, path), Box::new(h));
    }

    fn dispatch(&self, req: &Request) -> Response {
        let key = format!("{} {}", req.method, req.path);
        match self.routes.get(&key) {
            Some(h) => h(req),
            None => Response::json(404, r#"{"error":"not found"}"#.into()),
        }
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let mut it = line.trim().split_whitespace();
    let method = it.next()?.to_string();
    let target = it.next()?.to_string();

    // read headers
    let mut content_length = 0usize;
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h).ok()? == 0 {
            break;
        }
        let t = h.trim();
        if t.is_empty() {
            break;
        }
        if let Some(v) = t.strip_prefix("Content-Length:") {
            content_length = v.trim().parse().unwrap_or(0);
        }
        if let Some(v) = t.strip_prefix("content-length:") {
            content_length = v.trim().parse().unwrap_or(0);
        }
    }

    let mut body = String::new();
    if content_length > 0 {
        let mut buf = vec![0u8; content_length];
        use std::io::Read;
        if reader.read_exact(&mut buf).is_err() {
            return None;
        }
        body = String::from_utf8_lossy(&buf).into_owned();
    }

    // split path/query
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), crate::json::parse_query(q)),
        None => (target.clone(), HashMap::new()),
    };

    Some(Request {
        method,
        path,
        query,
        body,
    })
}

/// Serve `router` on `port` until `stop` is set. Blocks.
pub fn serve(router: Router, port: u16, stop: &std::sync::atomic::AtomicBool) {
    let addr = format!("127.0.0.1:{}", port);
    let listener = match TcpListener::bind(&addr) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("gba-dbg: cannot bind {}: {}", addr, e);
            return;
        }
    };
    eprintln!("gba-dbg: listening on http://{}", addr);

    // Accept loop: stop flag checked between connections; a 1s read timeout
    // lets us re-check the flag while a client is idle.
    for stream in listener.incoming() {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        let mut stream = match stream {
            Ok(s) => s,
            Err(_) => continue,
        };
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(1)));
        if let Some(req) = read_request(&mut stream) {
            let resp = router.dispatch(&req);
            let _ = stream.write_all(resp.render().as_bytes());
            let _ = stream.flush();
        }
    }
    eprintln!("gba-dbg: server stopped");
}