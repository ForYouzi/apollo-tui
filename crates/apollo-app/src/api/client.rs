use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use interprocess::local_socket::traits::Stream as _;
use serde::de::DeserializeOwned;

use crate::api::schema::{
    ErrorResponse, Request, SuccessResponse,
};
use crate::ipc::LocalStream;

/// Who answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionTarget {
    /// The engine of this process, which starts if none runs.
    Here,
    SocketPath(PathBuf),
}

/// Reusable client for Apollo's newline-delimited JSON API.
#[derive(Debug, Clone)]
pub struct ApiClient {
    target: ConnectionTarget,
}

impl ApiClient {
    pub fn local() -> Self {
        Self::for_target(ConnectionTarget::Here)
    }

    pub fn for_target(target: ConnectionTarget) -> Self {
        Self { target }
    }

    pub fn request(&self, request: Request) -> Result<SuccessResponse, ApiClientError> {
        let value = self.request_value(&request)?;
        parse_response_value(value)
    }

    pub fn request_value(&self, request: &Request) -> Result<serde_json::Value, ApiClientError> {
        read_json_line(&mut self.send(request)?)
    }

    /// Sends a request of any shape, and gives what comes back line by line.
    pub(crate) fn send(
        &self,
        request: &impl serde::Serialize,
    ) -> Result<impl BufRead, ApiClientError> {
        let mut stream = self.connect()?;
        write_request(&mut stream, request)?;
        Ok(BufReader::new(stream))
    }

    pub fn request_value_with_timeout(
        &self,
        request: &Request,
        timeout: Duration,
    ) -> Result<serde_json::Value, ApiClientError> {
        let mut stream = self.connect()?;
        set_timeout_best_effort(&stream, TimeoutKind::Send, timeout)?;
        set_timeout_best_effort(&stream, TimeoutKind::Recv, timeout)?;
        write_request(&mut stream, request)?;

        let mut reader = BufReader::new(stream);
        read_json_line(&mut reader)
    }

    pub(crate) fn probe(&self, request: &Request, timeout: Duration) -> Result<SuccessResponse, ApiClientError> {
        let mut stream = self.connect()?;
        write_request(&mut stream, request)?;
        crate::ipc::set_local_stream_polling(&mut stream, true)?;
        let mut reader = BufReader::new(DeadlineReader {
            stream: &mut stream,
            deadline: Instant::now() + timeout,
        });
        parse_response_value(read_json_line(&mut reader)?)
    }

    fn connect(&self) -> io::Result<LocalStream> {
        let path = match &self.target {
            ConnectionTarget::SocketPath(path) => path.clone(),
            ConnectionTarget::Here => {
                crate::engine::start(crate::engine::Role::Command)?;
                crate::api::socket_path().ok_or(io::ErrorKind::NotConnected)?
            }
        };
        crate::ipc::connect_local_stream(&path)
    }
}

enum TimeoutKind {
    Send,
    Recv,
}

fn set_timeout_best_effort(
    stream: &LocalStream,
    kind: TimeoutKind,
    timeout: Duration,
) -> io::Result<()> {
    let result = match kind {
        TimeoutKind::Send => stream.set_send_timeout(Some(timeout)),
        TimeoutKind::Recv => stream.set_recv_timeout(Some(timeout)),
    };
    match result {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(err) if err.kind() == io::ErrorKind::Unsupported => Ok(()),
        Err(err) => Err(err),
    }
}

#[derive(Debug)]
pub enum ApiClientError {
    Io(io::Error),
    Json(serde_json::Error),
    ErrorResponse(ErrorResponse),
    EmptyResponse,
    UnexpectedResult(String),
}

impl fmt::Display for ApiClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "{err}"),
            Self::Json(err) => write!(f, "{err}"),
            Self::ErrorResponse(response) => write!(f, "{}", response.error.message),
            Self::EmptyResponse => write!(f, "empty api response"),
            Self::UnexpectedResult(result) => write!(f, "unexpected api result: {result}"),
        }
    }
}

impl std::error::Error for ApiClientError {}

impl From<io::Error> for ApiClientError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<serde_json::Error> for ApiClientError {
    fn from(err: serde_json::Error) -> Self {
        Self::Json(err)
    }
}

fn write_request(
    stream: &mut LocalStream,
    request: &impl serde::Serialize,
) -> Result<(), ApiClientError> {
    stream.write_all(serde_json::to_string(request)?.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;
    Ok(())
}

struct DeadlineReader<'a> {
    stream: &'a mut LocalStream,
    deadline: Instant,
}

impl Read for DeadlineReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        loop {
            if Instant::now() >= self.deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "server status probe timed out",
                ));
            }
            // Windows named pipes have no read timeout; peek-before-read keeps
            // both idle and partial responses subject to the same deadline.
            match crate::ipc::poll_local_stream_read_count(self.stream, buffer)? {
                crate::ipc::LocalStreamReadCount::Data(count) => return Ok(count),
                crate::ipc::LocalStreamReadCount::Closed => return Ok(0),
                crate::ipc::LocalStreamReadCount::Pending => {
                    std::thread::sleep(Duration::from_millis(2))
                }
            }
        }
    }
}

pub(crate) fn read_json_line<T: DeserializeOwned>(
    reader: &mut impl BufRead,
) -> Result<T, ApiClientError> {
    let mut line = String::new();
    let read = reader.read_line(&mut line)?;
    if read == 0 || line.trim().is_empty() {
        return Err(ApiClientError::EmptyResponse);
    }
    serde_json::from_str(&line).map_err(|_| ApiClientError::UnexpectedResult("invalid API response".into()))
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum WireResponse {
    Success(Box<SuccessResponse>),
    Error(ErrorResponse),
}

pub(crate) fn parse_response_value(
    value: serde_json::Value,
) -> Result<SuccessResponse, ApiClientError> {
    let decoded = serde_json::from_value(value)
        .map_err(|_| ApiClientError::UnexpectedResult("invalid API response".into()))?;
    match decoded {
        WireResponse::Success(response) => Ok(*response),
        WireResponse::Error(response) => Err(ApiClientError::ErrorResponse(response)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mailbox_malformed_responses_never_echo_private_values() {
        let secret = "private-body-or-credential";
        let mut reader = std::io::Cursor::new(format!("{{\"result\":\"{secret}\"}}\n"));
        let error = read_json_line::<SuccessResponse>(&mut reader).unwrap_err();
        assert!(!format!("{error:?} {error}").contains(secret));
        let error = parse_response_value(serde_json::json!({"result":{"type":secret,"body":secret}})).unwrap_err();
        assert!(!format!("{error:?} {error}").contains(secret));
    }
}
