//! The one way this app talks HTTP: a bounded, timed request over the system's TLS (so a
//! company's own certificate authority is trusted the way it is everywhere else on the Mac).
//!
//! A response of any status is a response; only a failure to get one is an error.

use std::io::Read;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub timeout: Duration,
}

impl Request {
    pub fn get(url: impl Into<String>) -> Request {
        Request { method: "GET", url: url.into(), headers: Vec::new(), body: None, timeout: Duration::from_secs(15) }
    }

    pub fn post(url: impl Into<String>, body: Vec<u8>) -> Request {
        Request { method: "POST", url: url.into(), headers: Vec::new(), body: Some(body), timeout: Duration::from_secs(15) }
    }

    pub fn header(mut self, name: &str, value: &str) -> Request {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

impl Response {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn json(&self) -> Option<serde_json::Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

/// No answer is read past this; nothing the app asks for is anywhere near it.
pub const BODY_LIMIT: u64 = 32 * 1024 * 1024;

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        let mut builder = ureq::AgentBuilder::new().redirects(5);
        if let Ok(connector) = native_tls::TlsConnector::new() {
            builder = builder.tls_connector(Arc::new(connector));
        }
        builder.build()
    })
}

pub fn send(request: &Request) -> Result<Response, String> {
    let mut call = agent().request(request.method, &request.url).timeout(request.timeout);
    for (name, value) in &request.headers {
        call = call.set(name, value);
    }
    let answered = match &request.body {
        Some(body) => call.send_bytes(body),
        None => call.call(),
    };
    let response = match answered {
        Ok(response) | Err(ureq::Error::Status(_, response)) => response,
        Err(ureq::Error::Transport(error)) => return Err(error.to_string()),
    };
    let (status, content_type) = (response.status(), response.header("Content-Type").unwrap_or("").to_string());
    let mut body = Vec::new();
    response.into_reader().take(BODY_LIMIT).read_to_end(&mut body).map_err(|error| error.to_string())?;
    Ok(Response { status, content_type, body })
}

/// A download is not read past this.
pub const DOWNLOAD_LIMIT: u64 = 2 * 1024 * 1024 * 1024;

/// Sends a request and writes the answer's body to `file`, reporting how much has arrived as
/// 0...1 when the size is known (the answer's own length, else `expected_size`). A status other
/// than 200 writes nothing. The agent never forwards `Authorization` across a redirect: GitHub
/// answers an asset's API address with a redirect to storage that must not receive it.
pub fn download(request: &Request, file: &std::path::Path, expected_size: u64, mut progress: impl FnMut(f64)) -> Result<u16, String> {
    let mut call = agent().request(request.method, &request.url).timeout(request.timeout);
    for (name, value) in &request.headers {
        call = call.set(name, value);
    }
    let response = match call.call() {
        Ok(response) | Err(ureq::Error::Status(_, response)) => response,
        Err(ureq::Error::Transport(error)) => return Err(error.to_string()),
    };
    let status = response.status();
    if status != 200 {
        return Ok(status);
    }
    let total = response.header("Content-Length").and_then(|l| l.parse::<u64>().ok()).filter(|l| *l > 0).unwrap_or(expected_size);
    let mut out = std::fs::File::create(file).map_err(|error| error.to_string())?;
    let mut reader = response.into_reader().take(DOWNLOAD_LIMIT);
    let (mut buffer, mut written) = (vec![0u8; 64 * 1024], 0u64);
    loop {
        let count = reader.read(&mut buffer).map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        std::io::Write::write_all(&mut out, &buffer[..count]).map_err(|error| error.to_string())?;
        written += count as u64;
        if total > 0 {
            progress((written as f64 / total as f64).min(1.0));
        }
    }
    Ok(status)
}

/// `a=b&c=d` with everything but letters, digits and `-._~` escaped.
pub fn query(items: &[(&str, &str)]) -> String {
    items.iter().map(|(name, value)| format!("{}={}", escape(name), escape(value))).collect::<Vec<_>>().join("&")
}

pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The inverse of `escape`, for reading a query back.
pub fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let (mut out, mut index) = (Vec::with_capacity(bytes.len()), 0);
    while index < bytes.len() {
        let hex =
            (bytes[index] == b'%').then(|| text.get(index + 1..index + 3).and_then(|pair| u8::from_str_radix(pair, 16).ok())).flatten();
        match hex {
            Some(byte) => {
                out.push(byte);
                index += 3;
            }
            None => {
                out.push(if bytes[index] == b'+' { b' ' } else { bytes[index] });
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `Basic`'s encoding, the standard alphabet with padding.
pub fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let word = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for index in 0..4 {
            if index <= chunk.len() {
                out.push(ALPHABET[(word >> (18 - 6 * index) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A web server on this machine that answers what a test tells it to and remembers what it was
/// asked: how the services are exercised without the services, their accounts or the network.
#[doc(hidden)]
pub mod standin {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Clone, Default)]
    pub struct Asked {
        pub method: String,
        /// The path with its query, as sent.
        pub target: String,
        /// Header names in lower case.
        pub headers: Vec<(String, String)>,
        pub body: String,
    }

    impl Asked {
        pub fn header(&self, name: &str) -> Option<&str> {
            self.headers.iter().find(|(key, _)| key == &name.to_lowercase()).map(|(_, value)| value.as_str())
        }

        pub fn path(&self) -> &str {
            self.target.split('?').next().unwrap_or("")
        }

        /// One query value, unescaped.
        pub fn query(&self, name: &str) -> Option<String> {
            let query = self.target.split_once('?')?.1;
            query.split('&').filter_map(|pair| pair.split_once('=')).find(|(key, _)| *key == name).map(|(_, value)| super::unescape(value))
        }
    }

    pub struct StandIn {
        pub url: String,
        asked: Arc<Mutex<Vec<Asked>>>,
    }

    impl StandIn {
        /// Serves until the process ends. `answer` gives the status, content type and body.
        pub fn serve(answer: impl Fn(&Asked) -> (u16, &'static str, String) + Send + 'static) -> StandIn {
            let listener = TcpListener::bind("127.0.0.1:0").expect("a local port");
            let url = format!("http://{}", listener.local_addr().expect("its address"));
            let asked: Arc<Mutex<Vec<Asked>>> = Arc::default();
            let record = asked.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let mut data = Vec::new();
                    let mut buffer = [0u8; 4096];
                    let (mut head_end, mut length) = (None, 0);
                    loop {
                        if head_end.is_none() {
                            if let Some(at) = data.windows(4).position(|window| window == b"\r\n\r\n") {
                                head_end = Some(at + 4);
                                let head = String::from_utf8_lossy(&data[..at]).to_lowercase();
                                length = head
                                    .lines()
                                    .find_map(|line| line.strip_prefix("content-length:"))
                                    .and_then(|value| value.trim().parse().ok())
                                    .unwrap_or(0);
                            }
                        }
                        if head_end.is_some_and(|end| data.len() >= end + length) {
                            break;
                        }
                        match stream.read(&mut buffer) {
                            Ok(0) | Err(_) => break,
                            Ok(count) => data.extend_from_slice(&buffer[..count]),
                        }
                    }
                    let Some(end) = head_end else { continue };
                    let head = String::from_utf8_lossy(&data[..end]).into_owned();
                    let mut lines = head.lines();
                    let mut first = lines.next().unwrap_or("").split(' ');
                    let request = Asked {
                        method: first.next().unwrap_or("").to_string(),
                        target: first.next().unwrap_or("").to_string(),
                        headers: lines
                            .filter_map(|line| line.split_once(':'))
                            .map(|(name, value)| (name.trim().to_lowercase(), value.trim().to_string()))
                            .collect(),
                        body: String::from_utf8_lossy(&data[end..]).into_owned(),
                    };
                    let (status, content_type, body) = answer(&request);
                    record.lock().unwrap().push(request);
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status} Answer\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                }
            });
            StandIn { url, asked }
        }

        pub fn asked(&self) -> Vec<Asked> {
            self.asked.lock().unwrap().clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_carries_its_headers_and_body_and_any_status_is_an_answer() {
        let server = standin::StandIn::serve(|asked| match asked.path() {
            "/ok" => (200, "application/json", r#"{"fine":true}"#.to_string()),
            _ => (404, "text/plain", "nothing here".to_string()),
        });
        let ok = send(
            &Request::post(format!("{}/ok?{}", server.url, query(&[("q", "a b&c"), ("n", "1")])), b"{\"x\":1}".to_vec())
                .header("Authorization", "key")
                .header("Content-Type", "application/json"),
        )
        .unwrap();
        assert_eq!((ok.status, ok.is_success(), ok.json()), (200, true, Some(serde_json::json!({"fine": true}))));
        assert!(ok.content_type.contains("json"));
        let missing = send(&Request::get(format!("{}/gone", server.url))).unwrap();
        assert_eq!((missing.status, missing.is_success(), missing.body.as_slice()), (404, false, b"nothing here".as_slice()));
        let asked = server.asked();
        assert_eq!((asked[0].method.as_str(), asked[0].path(), asked[0].body.as_str()), ("POST", "/ok", "{\"x\":1}"));
        assert_eq!(
            (asked[0].header("authorization"), asked[0].query("q").as_deref(), asked[0].query("n").as_deref()),
            (Some("key"), Some("a b&c"), Some("1"))
        );
        assert!(send(&Request::get("http://127.0.0.1:1/unreachable")).is_err(), "no answer at all is the error");
    }

    #[test]
    fn escaping_and_base64_are_the_standard_ones() {
        assert_eq!(query(&[("jql", "text ~ \"fix*\" ORDER BY updated DESC")]), "jql=text%20~%20%22fix%2A%22%20ORDER%20BY%20updated%20DESC");
        assert_eq!(unescape("caf%C3%A9+au%20lait"), "café au lait");
        assert_eq!(
            [base64(b""), base64(b"f"), base64(b"fo"), base64(b"foo"), base64(b"a@b.c:token")],
            ["", "Zg==", "Zm8=", "Zm9v", "YUBiLmM6dG9rZW4="]
        );
    }
}
