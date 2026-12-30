//! The server refuses what it must: it runs commands.
use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

struct Server(Child, u16);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start() -> Server {
    let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).expect("port").port();
    let data = std::env::temp_dir().join(format!("fa-gui-http-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let child = Command::new(env!("CARGO_BIN_EXE_fast-anything-web"))
        .env("FA_GUI_BIND", format!("127.0.0.1:{port}"))
        .env("FA_GUI_DATA", data)
        .stdout(Stdio::null())
        .spawn()
        .expect("start server");
    let server = Server(child, port);
    for _ in 0..200 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return server;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("server did not start");
}

impl Server {
    fn ask(&self, method: &str, path: &str, origin: Option<&str>, body: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", self.1)).expect("connect");
        let origin = origin.map(|o| format!("Origin: {o}\r\n")).unwrap_or_default();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{origin}Content-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.1,
            body.len()
        );
        stream.write_all(request.as_bytes()).expect("send");
        let mut answer = String::new();
        stream.read_to_string(&mut answer).expect("answer");
        answer
    }
}

fn status(answer: &str) -> &str {
    answer.split(' ').nth(1).unwrap_or_default()
}

#[test]
fn refuses_strangers() {
    let server = start();
    let run = r#"{"raw":"--version","confirmed":true}"#;
    assert_eq!(status(&server.ask("POST", "/api/run", None, run)), "401");
    for path in ["/api/jobs", "/api/job/1", "/api/catalog", "/api/folders", "/api/report?path=x"] {
        assert_eq!(status(&server.ask("GET", path, None, "")), "401", "{path}");
    }
    let foreign = Some("http://evil.example");
    assert_eq!(status(&server.ask("POST", "/api/run", foreign, run)), "403");
    assert_eq!(status(&server.ask("POST", "/api/login", foreign, "{}")), "403");
    let state = server.ask("GET", "/api/state", None, "");
    assert_eq!(status(&state), "200");
    assert!(state.contains(r#""claimed":false"#), "{state}");
}
