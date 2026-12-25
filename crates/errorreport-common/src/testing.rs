//! A small HTTP server that records what a reporter sends.

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::Duration;

use serde_json::Value;

#[derive(Debug)]
pub struct Received {
    pub method: String,
    pub uri: String,
    /// The names are in lower case.
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

impl Received {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

#[derive(Clone)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Response {
    pub fn new(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.into(),
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
}

/// Listens on a free port of 127.0.0.1 until the process ends.
pub struct FakeServer {
    pub url: String,
    received: Receiver<Received>,
}

impl FakeServer {
    /// Answers every request with what `respond` returns.
    pub fn start(respond: impl Fn(&Received) -> Response + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (sender, received) = channel();

        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(request) = stream.and_then(|stream| serve(stream, &respond)) else {
                    continue;
                };
                if sender.send(request).is_err() {
                    return;
                }
            }
        });

        Self { url, received }
    }

    /// Waits for the next request.
    pub fn next(&self) -> Received {
        self.received
            .recv_timeout(Duration::from_secs(20))
            .expect("no request reached the server")
    }

    /// The next request, if it arrives within `timeout`.
    pub fn try_next(&self, timeout: Duration) -> Option<Received> {
        self.received.recv_timeout(timeout).ok()
    }
}

fn serve(stream: TcpStream, respond: &impl Fn(&Received) -> Response) -> io::Result<Received> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(stream);

    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split(' ');
    let method = parts.next().unwrap_or_default().to_owned();
    let uri = parts.next().unwrap_or_default().to_owned();

    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let Some((name, value)) = line.split_once(':') else {
            break;
        };
        headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
    }

    let length = headers
        .get("content-length")
        .map_or(0, |v| v.parse().unwrap_or(0));
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;

    let received = Received {
        method,
        uri,
        headers,
        body,
    };
    let response = respond(&received);

    let mut head = format!(
        "HTTP/1.1 {} Status\r\nContent-Length: {}\r\nConnection: close\r\n",
        response.status,
        response.body.len()
    );
    for (name, value) in &response.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }

    let mut stream = reader.into_inner();
    stream.write_all(format!("{head}\r\n{}", response.body).as_bytes())?;
    Ok(received)
}
