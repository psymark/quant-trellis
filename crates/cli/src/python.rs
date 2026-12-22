use std::{
    env,
    io::{self, BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use trellis_backtest::{Context, Decision, Strategy, sha256};

const PROTOCOL_VERSION: u8 = 1;
const MAX_MESSAGE_BYTES: usize = 1_048_576;
const DEADLINE: Duration = Duration::from_secs(2);

pub struct Worker {
    connection: Connection,
}

/// The name and version a strategy file declares.
pub struct Identity {
    pub id: String,
    pub version: String,
}

/// What ran, for reproducing the result.
#[derive(Serialize)]
pub struct Provenance {
    api_version: u8,
    python: PythonIdentity,
    source_sha256: String,
}

impl Worker {
    pub fn start(python: &Path, source: &[u8]) -> Result<(Self, Identity, Provenance), String> {
        if source.len() >= MAX_MESSAGE_BYTES {
            return Err("Python strategy source exceeds the worker message limit".into());
        }
        let connection = Connection::start(python)?;
        let Reply::Ready { strategy, python } = connection
            .exchange(Request::Load { source })
            .map_err(|error| format!("starting Python strategy: {error}"))?
        else {
            return Err("expected Python worker startup metadata".into());
        };
        if strategy.api_version != 2 {
            return Err("unsupported TRELLIS_API_VERSION, expected 2".into());
        }
        if strategy.id.is_empty() {
            return Err("STRATEGY_ID must be a nonempty string".into());
        }
        semver::Version::parse(&strategy.version)
            .map_err(|error| format!("STRATEGY_VERSION must be a semantic version: {error}"))?;
        let identity = Identity {
            id: strategy.id,
            version: strategy.version,
        };
        let provenance = Provenance {
            api_version: strategy.api_version,
            source_sha256: sha256(source),
            python,
        };
        Ok((Self { connection }, identity, provenance))
    }

    pub fn finish(mut self) -> Result<(), String> {
        let Reply::Stopped = self.connection.exchange(Request::Stop)? else {
            return Err("expected Python worker shutdown acknowledgement".into());
        };
        self.connection.wait_for_exit()
    }
}

impl Strategy for Worker {
    fn on_close(&mut self, context: &Context<'_>) -> Result<Decision, String> {
        let Reply::Decision { decision } =
            self.connection
                .exchange(Request::OnClose { context })
                .map_err(|error| format!("Python strategy callback: {error}"))?
        else {
            return Err("expected a Python strategy decision".into());
        };
        Ok(decision)
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Request<'a> {
    Load { source: &'a [u8] },
    OnClose { context: &'a Context<'a> },
    Stop,
}

#[derive(Serialize)]
struct Message<'a> {
    protocol: u8,
    request: Request<'a>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    protocol: u8,
    reply: Reply,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Reply {
    Ready {
        strategy: StrategyIdentity,
        python: PythonIdentity,
    },
    Decision {
        decision: Decision,
    },
    Stopped,
    Error {
        message: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrategyIdentity {
    id: String,
    version: String,
    api_version: u8,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PythonIdentity {
    build: String,
    executable_sha256: String,
    version: String,
}

struct Connection {
    child: Child,
    requests: SyncSender<Vec<u8>>,
    responses: Receiver<io::Result<Vec<u8>>>,
}

impl Connection {
    fn start(python: &Path) -> Result<Self, String> {
        let mut command = Command::new(python);
        command.env_clear();
        // Let the OS search PATH for a bare name with the usual execution permission checks.
        // The worker removes it before loading the strategy.
        if python.file_name() == Some(python.as_os_str())
            && let Some(path) = env::var_os("PATH")
        {
            command.env("PATH", path);
        }
        let child = command
            .env("PYTHONHASHSEED", "0")
            .env("PYTHONSAFEPATH", "1")
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .args(["-B", "-s", "-S", "-u", "-X", "utf8", "-c"])
            .arg(include_str!("worker.py"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| format!("starting CPython at {}: {error}", python.display()))?;
        let (requests, incoming) = mpsc::sync_channel(1);
        let (outgoing, responses) = mpsc::sync_channel(1);
        let mut connection = Self {
            child,
            requests,
            responses,
        };
        let mut stdin = connection
            .child
            .stdin
            .take()
            .ok_or("opening Python worker stdin")?;
        let stdout = connection
            .child
            .stdout
            .take()
            .ok_or("opening Python worker stdout")?;
        // Keep blocking pipe I/O off the caller so the deadline covers writes as well as reads.
        thread::Builder::new()
            .name("trellis-python-io".into())
            .spawn(move || {
                let mut stdout = BufReader::new(stdout);
                for message in incoming {
                    let result = stdin
                        .write_all(&message)
                        .and_then(|()| read_message(&mut stdout));
                    let failed = result.is_err();
                    if outgoing.send(result).is_err() || failed {
                        break;
                    }
                }
            })
            .map_err(|error| format!("starting Python worker I/O: {error}"))?;
        Ok(connection)
    }

    fn exchange(&self, request: Request<'_>) -> Result<Reply, String> {
        let is_decision = matches!(request, Request::OnClose { .. });
        let mut message = serde_json::to_vec(&Message {
            protocol: PROTOCOL_VERSION,
            request,
        })
        .map_err(|error| format!("encoding Python worker request: {error}"))?;
        if message.len() >= MAX_MESSAGE_BYTES {
            return Err("Python worker request exceeds the message limit".into());
        }
        message.push(b'\n');
        self.requests
            .try_send(message)
            .map_err(|_| "Python worker I/O is unavailable".to_owned())?;
        let response = self
            .responses
            .recv_timeout(DEADLINE)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => "Python worker timed out",
                RecvTimeoutError::Disconnected => "Python worker I/O stopped",
            })?
            .map_err(|error| format!("communicating with Python worker: {error}"))?;
        let response: Response = serde_json::from_slice(&response).map_err(|error| {
            let invalid = if is_decision {
                "invalid Python strategy decision"
            } else {
                "invalid Python worker reply"
            };
            format!("{invalid}: {error}")
        })?;
        if response.protocol != PROTOCOL_VERSION {
            return Err(format!(
                "unsupported Python worker protocol {}",
                response.protocol
            ));
        }
        match response.reply {
            Reply::Error { message } => Err(message),
            reply => Ok(reply),
        }
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "a subprocess deadline never enters backtest data or financial logic"
    )]
    fn wait_for_exit(&mut self) -> Result<(), String> {
        let start = Instant::now();
        loop {
            if let Some(status) = self
                .child
                .try_wait()
                .map_err(|error| format!("checking Python worker exit: {error}"))?
            {
                return if status.success() {
                    Ok(())
                } else {
                    Err(format!("Python worker exited with {status}"))
                };
            }
            if start.elapsed() >= DEADLINE {
                return Err("Python worker timed out during shutdown".into());
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_message(reader: &mut impl BufRead) -> io::Result<Vec<u8>> {
    let limit = u64::try_from(MAX_MESSAGE_BYTES).map_err(io::Error::other)?;
    let mut message = Vec::new();
    reader.take(limit).read_until(b'\n', &mut message)?;
    if message.last() == Some(&b'\n') {
        Ok(message)
    } else if message.len() == MAX_MESSAGE_BYTES {
        Err(io::Error::other(
            "Python worker reply exceeds the message limit",
        ))
    } else {
        Err(io::Error::other(
            "Python worker exited without a complete reply",
        ))
    }
}
