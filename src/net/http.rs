//! Bounded, instantaneously cancellable async HTTP client (zero subprocesses).
//! Preserves exact Financial Calendar contract:
//! - connect 5s, read 15s, total wall-clock 35s
//! - 8 MiB streaming body cap
//! - up to 2 retries with 0.5s backoff on 429/500/502/503/504, Retry-After capped at 2.0s

use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::header::HeaderMap;
use tokio_util::sync::CancellationToken;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const TOTAL_DEADLINE: Duration = Duration::from_secs(35);
const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
const MAX_RETRIES: u32 = 2;
const BACKOFF_BASE_MS: u64 = 500;
const RETRY_AFTER_CAP: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    #[error("Richiesta annullata")]
    Cancelled,
    #[error("Timeout richiesta HTTP (> 35s)")]
    Timeout,
    #[error("Risposta troppo grande (> 8 MiB)")]
    TooLarge,
    #[error("HTTP {status}")]
    Status { status: u16 },
    #[error("{0}")]
    Transport(String),
}

pub fn build_http_client() -> Result<reqwest::Client, HttpError> {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .redirect(reqwest::redirect::Policy::limited(5))
        .pool_max_idle_per_host(2)
        .build()
        .map_err(|e| HttpError::Transport(e.to_string()))
}

fn is_retryable_status(code: u16) -> bool {
    matches!(code, 429 | 500 | 502 | 503 | 504)
}

fn parse_retry_after(header_val: &str) -> Option<Duration> {
    let trimmed = header_val.trim();
    if let Ok(secs) = trimmed.parse::<f64>()
        && secs.is_finite()
        && secs >= 0.0
    {
        return Some(Duration::from_secs_f64(
            secs.min(RETRY_AFTER_CAP.as_secs_f64()),
        ));
    }
    None
}

pub async fn get_json_bounded(
    client: &reqwest::Client,
    url: &str,
    headers: HeaderMap,
    query: &[(&str, &str)],
    cancel: &CancellationToken,
) -> Result<(serde_json::Value, u32), HttpError> {
    if cancel.is_cancelled() {
        return Err(HttpError::Cancelled);
    }
    let deadline = Instant::now() + TOTAL_DEADLINE;
    let mut attempt = 0u32;

    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or(HttpError::Timeout)?;

        let req_fut = async {
            let mut req = client.get(url).headers(headers.clone());
            if !query.is_empty() {
                req = req.query(query);
            }
            let resp = req
                .send()
                .await
                .map_err(|e| (HttpError::Transport(e.to_string()), None))?;

            let status = resp.status().as_u16();
            if status >= 400 {
                let retry_after = resp
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_retry_after);
                return Err((HttpError::Status { status }, retry_after));
            }

            if resp
                .content_length()
                .is_some_and(|len| len > MAX_BODY_BYTES as u64)
            {
                return Err((HttpError::TooLarge, None));
            }

            let mut body = Vec::new();
            let mut stream = resp.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|e| (HttpError::Transport(e.to_string()), None))?;
                if body.len() + chunk.len() > MAX_BODY_BYTES {
                    return Err((HttpError::TooLarge, None));
                }
                body.extend_from_slice(&chunk);
            }
            Ok(body)
        };

        let outcome = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(HttpError::Cancelled),
            res = tokio::time::timeout(remaining, req_fut) => {
                match res {
                    Ok(inner) => inner,
                    Err(_) => return Err(HttpError::Timeout),
                }
            }
        };

        match outcome {
            Ok(bytes) => {
                let parsed: serde_json::Value = serde_json::from_slice(&bytes)
                    .map_err(|e| HttpError::Transport(format!("JSON non valido: {e}")))?;
                return Ok((parsed, attempt));
            }
            Err((err, retry_after)) => {
                let should_retry = attempt < MAX_RETRIES
                    && match &err {
                        HttpError::Status { status } => is_retryable_status(*status),
                        HttpError::Transport(_) => true,
                        _ => false,
                    };
                if !should_retry {
                    return Err(err);
                }
                attempt += 1;
                let backoff = retry_after.unwrap_or_else(|| {
                    Duration::from_millis(BACKOFF_BASE_MS * (1u64 << (attempt - 1)))
                });
                let wait = backoff.min(
                    deadline
                        .checked_duration_since(Instant::now())
                        .unwrap_or(Duration::ZERO),
                );
                if wait.is_zero() {
                    return Err(HttpError::Timeout);
                }
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Err(HttpError::Cancelled),
                    _ = tokio::time::sleep(wait) => {}
                }
            }
        }
    }
}
