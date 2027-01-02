use std::io;

use openengine_cluster_protocol::TARGET_REQUEST_CONFLICT_CODE as CONFLICT_CODE;
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::super::{
    TARGET_RUN_REJECTED_CODE, TargetAuthorityError, TargetAuthorityErrorKind, TargetHttpProblem,
};
use super::{MAX_HEADER_BYTES, MAX_PRIVATE_REQUEST_BYTES, valid_issued_bearer};

const INVALID_REQUEST_CODE: &str = "request.invalid";
const UNAUTHORIZED_CODE: &str = "request.unauthorized";
const NOT_FOUND_CODE: &str = "request.not_found";
const REQUEST_TIMEOUT_CODE: &str = "request.timeout";
const TARGET_UNAVAILABLE_CODE: &str = "target.unavailable";
const TARGET_INTERNAL_ERROR_CODE: &str = "target.internal_error";
const INTERNAL_PROBLEM_BODY: &[u8] =
    br#"{"code":"target.internal_error","message":"target request failed"}"#;

#[derive(Clone)]
pub(super) struct RequestHead {
    pub(super) method: String,
    pub(super) path: String,
    headers: Vec<(String, String)>,
    pub(super) encoded_len: usize,
}

impl RequestHead {
    pub(super) fn has_header(&self, name: &str) -> bool {
        self.headers.iter().any(|(candidate, _)| candidate == name)
    }

    #[cfg(feature = "ui")]
    pub(super) fn is_ui_route(&self) -> bool {
        is_ui_target(&self.path)
    }

    pub(super) fn is_websocket_upgrade(&self) -> bool {
        self.header_exact("upgrade")
            .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
    }

    pub(super) fn header_exact(&self, name: &str) -> Option<&str> {
        let mut values = self
            .headers
            .iter()
            .filter(|(candidate, _)| candidate == name)
            .map(|(_, value)| value.as_str());
        let value = values.next()?;
        if values.next().is_some() {
            return None;
        }
        Some(value)
    }

    pub(super) fn bearer(&self) -> Result<&str, ()> {
        let value = self.header_exact("authorization").ok_or(())?;
        let token = value.strip_prefix("Bearer ").ok_or(())?;
        if valid_issued_bearer(token) {
            Ok(token)
        } else {
            Err(())
        }
    }
}

pub(super) struct HttpRequest {
    pub(super) method: String,
    pub(super) path: String,
    pub(super) head: RequestHead,
    pub(super) body: Vec<u8>,
}

pub(super) async fn peek_request_head(stream: &TcpStream) -> io::Result<RequestHead> {
    let mut buffer = vec![0_u8; MAX_HEADER_BYTES];
    loop {
        let count = stream.peek(&mut buffer).await?;
        if count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "empty request",
            ));
        }
        let bytes = buffer.get(..count).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "request peek exceeded buffer")
        })?;
        match parse_request_head(bytes)? {
            Some(head) => return Ok(head),
            None if count == buffer.len() => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "request headers exceed limit",
                ));
            }
            None => tokio::time::sleep(std::time::Duration::from_millis(1)).await,
        }
    }
}

fn parse_request_head(bytes: &[u8]) -> io::Result<Option<RequestHead>> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut request = httparse::Request::new(&mut headers);
    let encoded_len = match request.parse(bytes).map_err(invalid_http)? {
        httparse::Status::Complete(length) => length,
        httparse::Status::Partial => return Ok(None),
    };
    let method = request
        .method
        .ok_or_else(|| invalid_http("missing method"))?
        .to_owned();
    let path = request
        .path
        .ok_or_else(|| invalid_http("missing path"))?
        .to_owned();
    if !path.starts_with('/') || path.contains('#') || (path.contains('?') && !is_ui_target(&path))
    {
        return Err(invalid_http("invalid request target"));
    }
    let headers = request
        .headers
        .iter()
        .map(|header| {
            let value = std::str::from_utf8(header.value).map_err(invalid_http)?;
            Ok((header.name.to_ascii_lowercase(), value.trim().to_owned()))
        })
        .collect::<io::Result<Vec<_>>>()?;
    Ok(Some(RequestHead {
        method,
        path,
        headers,
        encoded_len,
    }))
}

fn is_ui_target(target: &str) -> bool {
    let path = target.split('?').next().unwrap_or(target);
    path == "/"
        || path == "/ui"
        || path.starts_with("/ui/")
        || path == "/native-v2/run-timeline"
        || path.starts_with("/native-v2/run-timeline/")
        || path == "/native-v2/run-history"
        || path.starts_with("/native-v2/run-history/")
}

fn invalid_http(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

pub(super) async fn read_http_request(
    stream: &mut TcpStream,
    head: RequestHead,
) -> io::Result<HttpRequest> {
    if head.header_exact("transfer-encoding").is_some() {
        return Err(invalid_http("transfer encoding is unsupported"));
    }
    let content_length = match head.header_exact("content-length") {
        Some(value) => value.parse::<usize>().map_err(invalid_http)?,
        None => 0,
    };
    let limit = if head.path == openengine_cluster_protocol::MEMORY_EXPORT_PATH {
        openengine_cluster_protocol::MAX_MEMORY_EXPORT_REQUEST_BYTES
    } else {
        MAX_PRIVATE_REQUEST_BYTES
    };
    if content_length > limit {
        if head.path == openengine_cluster_protocol::MEMORY_EXPORT_PATH {
            let mut headers = vec![0; head.encoded_len];
            stream.read_exact(&mut headers).await?;
        }
        return Err(invalid_http("request body exceeds limit"));
    }
    let mut encoded = vec![0_u8; head.encoded_len.saturating_add(content_length)];
    stream.read_exact(&mut encoded).await?;
    let body = encoded.split_off(head.encoded_len);
    Ok(HttpRequest {
        method: head.method.clone(),
        path: head.path.clone(),
        head,
        body,
    })
}

pub(super) struct HttpResponse {
    status: u16,
    content_type: Option<&'static str>,
    no_store: bool,
    body: Vec<u8>,
}

impl HttpResponse {
    pub(super) fn publication(body: Vec<u8>) -> Self {
        Self {
            status: 200,
            content_type: Some("application/octet-stream"),
            no_store: true,
            body,
        }
    }

    pub(super) fn empty(status: u16) -> Self {
        Self {
            status,
            content_type: None,
            no_store: false,
            body: Vec::new(),
        }
    }

    pub(super) fn json(status: u16, value: &impl Serialize) -> Self {
        match serde_json::to_vec(value) {
            Ok(body) => Self {
                status,
                content_type: Some("application/json"),
                no_store: false,
                body,
            },
            Err(_) => Self::problem(
                500,
                TARGET_INTERNAL_ERROR_CODE,
                "target response serialization failed",
            ),
        }
    }

    pub(super) fn private_json(status: u16, value: &impl Serialize) -> Self {
        let mut response = Self::json(status, value);
        response.no_store = true;
        response
    }

    pub(super) fn problem(status: u16, code: &str, message: &str) -> Self {
        let body = TargetHttpProblem::new(code, message, None)
            .ok()
            .and_then(|problem| serde_json::to_vec(&problem).ok())
            .unwrap_or_else(|| INTERNAL_PROBLEM_BODY.to_vec());
        Self {
            status,
            content_type: Some("application/json"),
            no_store: true,
            body,
        }
    }
}

pub(super) fn invalid_request_response(message: &str) -> HttpResponse {
    HttpResponse::problem(400, INVALID_REQUEST_CODE, message)
}

pub(super) fn request_timeout_response() -> HttpResponse {
    HttpResponse::problem(408, REQUEST_TIMEOUT_CODE, "target request timed out")
}

pub(super) fn not_found_response() -> HttpResponse {
    HttpResponse::problem(404, NOT_FOUND_CODE, "target route was not found")
}

pub(super) fn unavailable_response() -> HttpResponse {
    HttpResponse::problem(
        503,
        TARGET_UNAVAILABLE_CODE,
        "target is temporarily unavailable",
    )
}

pub(super) fn authority_error_response(error: TargetAuthorityError) -> HttpResponse {
    match error.kind() {
        TargetAuthorityErrorKind::Invalid => invalid_request_response(error.message()),
        TargetAuthorityErrorKind::Unauthorized => {
            HttpResponse::problem(401, UNAUTHORIZED_CODE, "unauthorized")
        }
        TargetAuthorityErrorKind::Conflict => {
            HttpResponse::problem(409, CONFLICT_CODE, error.message())
        }
        TargetAuthorityErrorKind::Busy => {
            HttpResponse::problem(409, "target.busy", error.message())
        }
        TargetAuthorityErrorKind::Unavailable => unavailable_response(),
    }
}

pub(super) fn run_error_response(error: TargetAuthorityError) -> HttpResponse {
    if error.kind() != TargetAuthorityErrorKind::Invalid {
        return authority_error_response(error);
    }
    HttpResponse::problem(400, TARGET_RUN_REJECTED_CODE, error.message())
}

pub(super) async fn write_and_close(
    mut stream: TcpStream,
    response: HttpResponse,
) -> io::Result<()> {
    write_http_response(&mut stream, response).await
}

pub(super) async fn write_http_response(
    stream: &mut TcpStream,
    response: HttpResponse,
) -> io::Result<()> {
    let reason = http_reason(response.status);
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        response.status,
        reason,
        response.body.len()
    );
    if let Some(content_type) = response.content_type {
        head.push_str(&format!("Content-Type: {content_type}\r\n"));
    }
    if response.no_store {
        head.push_str("Cache-Control: no-store\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(&response.body).await?;
    stream.shutdown().await
}

fn http_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        408 => "Request Timeout",
        409 => "Conflict",
        426 => "Upgrade Required",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    }
}

#[cfg(test)]
#[path = "transport_http/tests.rs"]
mod tests;
