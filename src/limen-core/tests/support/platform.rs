//! A platform on the loopback that rotates refresh tokens as the real one
//! does. Shared by the test binaries that sign in to it.

// Shared by several test binaries, none of which uses all of it.
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A platform that rotates as the real one does: of all the refresh tokens
/// it ever gave, only the last works, once.
#[derive(Default)]
pub struct Rotating {
    pub current: String,
    pub given: u64,
    /// The refresh tokens that were sent after they were spent.
    pub refused: Vec<String>,
}

pub fn rotating_platform(first: &str) -> (String, Arc<Mutex<Rotating>>) {
    let state = Arc::new(Mutex::new(Rotating {
        current: first.into(),
        ..Rotating::default()
    }));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!(
        "http://127.0.0.1:{}/api",
        listener.local_addr().unwrap().port()
    );
    let shared = state.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let state = shared.clone();
            std::thread::spawn(move || rotate(stream, &state));
        }
    });
    (base, state)
}

fn rotate(mut s: TcpStream, state: &Mutex<Rotating>) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let (head, mut body) = loop {
        let n = s.read(&mut chunk).unwrap_or(0);
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break (
                String::from_utf8_lossy(&buf[..i]).to_string(),
                buf[i + 4..].to_vec(),
            );
        }
        if n == 0 {
            return;
        }
    };
    let len: usize = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(|v| v.trim().parse().unwrap())
        })
        .unwrap_or(0);
    while body.len() < len {
        let n = s.read(&mut chunk).unwrap();
        body.extend_from_slice(&chunk[..n]);
    }
    let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
    let (status, json) = if path == "/api/oauth/token" {
        // The tokens here are plain words: nothing in the form is escaped.
        let text = String::from_utf8_lossy(&body).into_owned();
        let form: HashMap<String, String> = text
            .split('&')
            .filter_map(|field| field.split_once('='))
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        let sent = form.get("refresh_token").cloned().unwrap_or_default();
        let mut state = state.lock().unwrap();
        if sent == state.current {
            state.given += 1;
            state.current = format!("rt-{}", state.given);
            let answer = format!(
                r#"{{"access_token":"at-{n}","token_type":"Bearer","expires_in":900,"refresh_token":"rt-{n}"}}"#,
                n = state.given
            );
            ("200 OK", answer)
        } else {
            state.refused.push(sent);
            (
                "400 Bad Request",
                r#"{"error":"invalid_grant","error_description":"refresh token was already used"}"#
                    .to_string(),
            )
        }
    } else if path == "/api/me" {
        ("200 OK", r#"{"id":"u-1","username":"jdoe"}"#.to_string())
    } else {
        ("404 Not Found", "{}".to_string())
    };
    // The answer takes a moment to arrive, as one from a real platform does:
    // whoever does not wait for it spends a token that is spent.
    std::thread::sleep(Duration::from_millis(15));
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
        json.len()
    );
    let _ = s.write_all(reply.as_bytes());
}
