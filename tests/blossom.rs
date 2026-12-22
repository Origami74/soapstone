//! The HTTP fetcher against a small local server.

use std::time::Duration;

use soapstone::blob::{BlobError, BlobFetcher, HttpBlossom};
use soapstone::crypto::BlobHash;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Serves one fixed response to every request. `None` never answers. Returns
/// the base URL.
async fn server(response: Option<Vec<u8>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = [0u8; 4096];
            let _ = socket.read(&mut request).await;
            match &response {
                Some(response) => {
                    let _ = socket.write_all(response).await;
                    let _ = socket.shutdown().await;
                }
                None => open.push(socket),
            }
        }
    });
    url
}

fn ok(body: &[u8]) -> Vec<u8> {
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    [head.as_bytes(), body].concat()
}

/// A body without a declared length.
fn unsized_ok(body: &[u8]) -> Vec<u8> {
    [&b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n"[..], body].concat()
}

async fn fetch(servers: &[String], max: usize) -> Result<Vec<u8>, BlobError> {
    HttpBlossom::new(servers, Duration::from_millis(500))
        .unwrap()
        .fetch(&BlobHash::of(b"hello"), max)
        .await
}

const NOT_FOUND: &[u8] = b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n";

#[tokio::test]
async fn fetches_and_checks() {
    let good = server(Some(ok(b"hello"))).await;
    let wrong = server(Some(ok(b"HELLO"))).await;
    let absent = server(Some(NOT_FOUND.to_vec())).await;

    assert_eq!(
        fetch(std::slice::from_ref(&good), 5).await.unwrap(),
        b"hello"
    );
    // Later servers are tried after a miss or a bad answer.
    assert!(
        fetch(&[absent.clone(), wrong.clone(), good], 5)
            .await
            .is_ok()
    );
    assert_eq!(fetch(&[wrong], 5).await, Err(BlobError::HashMismatch));
    assert_eq!(fetch(&[absent], 5).await, Err(BlobError::Unavailable));
    assert_eq!(fetch(&[], 5).await, Err(BlobError::Unavailable));
}

#[tokio::test]
async fn caps_size_and_time() {
    let sized = server(Some(ok(b"hello"))).await;
    let streamed = server(Some(unsized_ok(&[b'a'; 100_000]))).await;
    let silent = server(None).await;

    assert_eq!(fetch(&[sized], 4).await, Err(BlobError::TooLarge));
    assert_eq!(fetch(&[streamed], 1000).await, Err(BlobError::TooLarge));
    assert_eq!(fetch(&[silent], 5).await, Err(BlobError::Unavailable));
}

#[tokio::test]
async fn does_not_follow_redirects() {
    let good = server(Some(ok(b"hello"))).await;
    let redirect = format!(
        "HTTP/1.1 302 Found\r\nlocation: {good}/x\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
    );
    let redirecting = server(Some(redirect.into_bytes())).await;
    assert_eq!(fetch(&[redirecting], 5).await, Err(BlobError::Unavailable));
}
