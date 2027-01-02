//! One Rex terminal block: what can be read from it and what can be typed into it.
//!
//! [`Block`] is the seam the delivery protocol is written and tested against; [`RexBlock`] is the
//! real one. It runs the `rex` command line, one process per call (about 30 ms each), because that
//! is the interface Rex documents for scripts. The state it hands back is only ever evidence: the
//! protocol decides what to do with it.

/// Why a call to a block did not give an answer. The text is for the log, never for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IoError(pub String);

impl IoError {
    pub fn new(message: impl Into<String>) -> Self {
        IoError(message.into())
    }
}

impl std::fmt::Display for IoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The program in the foreground of the block's terminal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub path: String,
    pub invoked_path: String,
    pub argv0: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Modes {
    /// The program asked for bracketed paste. Without it a pasted newline is an Enter.
    pub bracketed_paste: bool,
}

/// How the terminal hands typed input to the program (the tty's line discipline).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InputMode {
    pub echo: bool,
    pub canonical: bool,
}

/// One OSC 7501 status record the programs in the block have reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Status {
    /// `idle`, `working`, `done`, `blocked`, `error`.
    pub state: String,
    pub owner_pid: Option<u32>,
}

#[allow(async_fn_in_trait)]
pub(crate) trait Block {
    async fn process(&self) -> Result<ProcessInfo, IoError>;
    async fn modes(&self) -> Result<Modes, IoError>;
    async fn input_mode(&self) -> Result<InputMode, IoError>;
    async fn statuses(&self) -> Result<Vec<Status>, IoError>;
    /// The height of the terminal in rows.
    async fn rows(&self) -> Result<usize, IoError>;
    /// The end of the `vt` dump (scrollback and screen) with the cursor, at least the screen.
    async fn dump(&self) -> Result<String, IoError>;
    /// Types `text` as one bracketed paste.
    async fn paste(&self, text: &str) -> Result<(), IoError>;
    /// Types `data` as it is: keys that are not text, such as Backspace.
    async fn type_raw(&self, data: &str) -> Result<(), IoError>;
    /// One key press, named as `rex send-key` names it (`enter`, `ctrl+s`).
    async fn key(&self, key: &str) -> Result<(), IoError>;
}

/// How much of the end of the dump is read. A screen is a few kilobytes, and a terminal keeps up
/// to 64 MiB of scrollback in front of it, none of which is wanted.
#[cfg(any(target_os = "macos", target_os = "linux", test))]
const TAIL_BYTES: u64 = 96 * 1024;

/// The dump of a terminal is cut to its last `TAIL_BYTES` bytes at a line start. `parts` are the
/// answers of `format` with `max_bytes` set and of the `blob_read`s that followed it.
#[cfg(any(target_os = "macos", target_os = "linux", test))]
pub(crate) fn tail_of(content: &str, from_start: bool) -> &str {
    if from_start {
        return content;
    }
    // The cut can fall inside a line; that line is incomplete and is dropped.
    content.find('\n').map_or("", |at| &content[at + 1..])
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use live::RexBlock;

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod live {
    use super::*;
    use crate::integrations::rex::{resolve_binary, rex_server_command};
    use crate::integrations::terminal_focus::{parse_rex_block_inspect, validate_rex_arg};
    use serde_json::{json, Value};
    use std::path::PathBuf;
    use std::time::Duration;

    /// One call of the `rex` command line may take this long, as most.
    const CALL_TIMEOUT: Duration = Duration::from_secs(6);

    pub(crate) struct RexBlock {
        rex: PathBuf,
        server: Option<String>,
        session: String,
        block: String,
    }

    impl RexBlock {
        fn local_target(
            server: Option<&str>,
            block: &str,
        ) -> Result<(PathBuf, Option<String>, String), IoError> {
            let block = validate_rex_arg(block, "REX_BLOCK").map_err(IoError::new)?;
            let server = server
                .map(|raw| validate_rex_arg(raw, "REX_SERVER"))
                .transpose()
                .map_err(IoError::new)?;
            if server.is_some_and(|s| !s.starts_with("unix://")) {
                return Err(IoError::new("the Rex server is not on this Mac"));
            }
            let rex = resolve_binary()
                .ok_or_else(|| IoError::new("the rex command line is not installed"))?;
            Ok((rex, server.map(str::to_owned), block.to_owned()))
        }

        /// Open a persisted local target without looking up the Agent's environment.
        pub(crate) fn from_known(
            server: Option<String>,
            session_id: String,
            block_id: String,
        ) -> Result<Self, IoError> {
            let session = validate_rex_arg(&session_id, "session_id").map_err(IoError::new)?;
            let (rex, server, block) = Self::local_target(server.as_deref(), &block_id)?;
            Ok(Self {
                rex,
                server,
                session: session.to_owned(),
                block,
            })
        }

        /// The block the process `pid` runs in, found from its own environment and confirmed by
        /// Rex. Only a Rex on this Mac is used: a block of a remote server is not one this
        /// machine's processes and process ids can be checked against.
        pub async fn locate(pid: u32) -> Result<RexBlock, IoError> {
            let env = tokio::task::spawn_blocking(move || {
                crate::agents::detect::find_process_env_with(pid, "REX_BLOCK")
            })
            .await
            .map_err(|e| IoError::new(format!("environment lookup failed: {e}")))?
            .ok_or_else(|| IoError::new("the process has no REX_BLOCK"))?;
            let block = env
                .get("REX_BLOCK")
                .ok_or_else(|| IoError::new("the process has no REX_BLOCK"))?;
            let server = env
                .get("REX_SERVER")
                .map(String::as_str)
                .filter(|s| !s.trim().is_empty());
            let (rex, server, block) = Self::local_target(server, block)?;
            let mut inspect = rex_server_command(&rex, server.as_deref());
            inspect.args(["block", "inspect", "-s", &block, &block, "--json"]);
            let out = run(inspect, "block inspect").await?;
            let location = parse_rex_block_inspect(&out).map_err(IoError::new)?;
            Ok(RexBlock {
                rex,
                server,
                session: location.session_id,
                block,
            })
        }

        fn command(&self) -> std::process::Command {
            rex_server_command(&self.rex, self.server.as_deref())
        }

        async fn call(&self, method: &str, params: Value) -> Result<Value, IoError> {
            use tokio::io::AsyncWriteExt;
            let mut cmd = tokio::process::Command::from(self.command());
            cmd.args([
                "block",
                "call",
                "-s",
                &self.session,
                "-b",
                &self.block,
                method,
                "-",
            ])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
            let mut child = cmd
                .spawn()
                .map_err(|e| IoError::new(format!("rex {method} did not start: {e}")))?;
            let mut stdin = child.stdin.take().expect("piped stdin");
            let body = params.to_string();
            let output = tokio::time::timeout(CALL_TIMEOUT, async {
                stdin
                    .write_all(body.as_bytes())
                    .await
                    .map_err(|e| IoError::new(format!("rex {method}: {e}")))?;
                drop(stdin);
                child
                    .wait_with_output()
                    .await
                    .map_err(|e| IoError::new(format!("rex {method}: {e}")))
            })
            .await
            .map_err(|_| IoError::new(format!("rex {method} timed out")))??;
            if !output.status.success() {
                return Err(IoError::new(format!(
                    "rex {method} failed: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
            serde_json::from_slice(&output.stdout)
                .map_err(|e| IoError::new(format!("rex {method} answered garbage: {e}")))
        }
    }

    async fn run(cmd: std::process::Command, what: &str) -> Result<Vec<u8>, IoError> {
        let mut cmd = tokio::process::Command::from(cmd);
        cmd.stdin(std::process::Stdio::null()).kill_on_drop(true);
        let output = tokio::time::timeout(CALL_TIMEOUT, cmd.output())
            .await
            .map_err(|_| IoError::new(format!("rex {what} timed out")))?
            .map_err(|e| IoError::new(format!("rex {what} did not start: {e}")))?;
        if !output.status.success() {
            return Err(IoError::new(format!(
                "rex {what} failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(output.stdout)
    }

    fn text(value: &Value, key: &str) -> String {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    impl Block for RexBlock {
        async fn process(&self) -> Result<ProcessInfo, IoError> {
            let reply = self.call("process", json!({})).await?;
            let foreground = reply
                .get("foreground")
                .filter(|v| v.is_object())
                .ok_or_else(|| IoError::new("the terminal has no foreground program"))?;
            Ok(ProcessInfo {
                pid: foreground
                    .get("pid")
                    .and_then(Value::as_u64)
                    .and_then(|pid| u32::try_from(pid).ok())
                    .ok_or_else(|| IoError::new("the foreground program has no pid"))?,
                name: text(foreground, "name"),
                path: text(foreground, "path"),
                invoked_path: text(foreground, "invoked_path"),
                argv0: text(foreground, "argv0"),
            })
        }

        async fn modes(&self) -> Result<Modes, IoError> {
            let reply = self.call("modes", json!({})).await?;
            // A terminal that has no modes to list answers `null`; no mode is on then.
            let none = Vec::new();
            let modes = reply
                .get("modes")
                .and_then(Value::as_array)
                .unwrap_or(&none);
            let on = |number: u64| {
                modes.iter().any(|mode| {
                    mode.get("number").and_then(Value::as_u64) == Some(number)
                        && mode.get("ansi").and_then(Value::as_bool) != Some(true)
                        && mode.get("set").and_then(Value::as_bool) == Some(true)
                })
            };
            Ok(Modes {
                bracketed_paste: on(2004),
            })
        }

        async fn input_mode(&self) -> Result<InputMode, IoError> {
            let reply = self.call("input_mode", json!({})).await?;
            let flag = |key: &str| {
                reply
                    .get(key)
                    .and_then(Value::as_bool)
                    .ok_or_else(|| IoError::new(format!("rex input_mode has no {key}")))
            };
            Ok(InputMode {
                echo: flag("echo")?,
                canonical: flag("canonical")?,
            })
        }

        async fn statuses(&self) -> Result<Vec<Status>, IoError> {
            let reply = self.call("program_status", json!({})).await?;
            let records = reply
                .get("records")
                .and_then(Value::as_array)
                .ok_or_else(|| IoError::new("rex program_status listed no records"))?;
            Ok(records
                .iter()
                .map(|record| Status {
                    state: text(record, "state"),
                    owner_pid: record
                        .get("owner")
                        .and_then(|owner| owner.get("pid"))
                        .and_then(Value::as_u64)
                        .and_then(|pid| u32::try_from(pid).ok()),
                })
                .collect())
        }

        async fn rows(&self) -> Result<usize, IoError> {
            let reply = self.call("size", json!({})).await?;
            reply
                .get("rows")
                .and_then(Value::as_u64)
                .filter(|rows| (1..=1000).contains(rows))
                .map(|rows| rows as usize)
                .ok_or_else(|| IoError::new("rex size has no usable row count"))
        }

        async fn dump(&self) -> Result<String, IoError> {
            let first = self
                .call(
                    "format",
                    json!({
                        "format": "vt",
                        "extra_cursor": true,
                        "extra_modes": true,
                        "max_bytes": TAIL_BYTES * 3,
                    }),
                )
                .await?;
            let mut content = text(&first, "content");
            let Some(id) = first.get("id").and_then(Value::as_u64) else {
                // Everything fit in one answer.
                return Ok(content);
            };
            let total = first
                .get("total")
                .and_then(Value::as_u64)
                .ok_or_else(|| IoError::new("a split dump has no total"))?;
            let cut = total.saturating_sub(TAIL_BYTES);
            let mut offset = cut;
            content.clear();
            for part_number in 0..8 {
                // The cut may fall inside a multi-byte character, which Rex may refuse to start
                // at: the next few bytes are the same line's remainder, and that line is dropped.
                let mut answer = Err(IoError::new("blob_read was not tried"));
                for skew in 0..4u64 {
                    let at = if part_number == 0 {
                        offset + skew
                    } else {
                        offset
                    };
                    answer = self
                        .call(
                            "blob_read",
                            json!({"id": id, "offset": at, "max_bytes": TAIL_BYTES * 8}),
                        )
                        .await;
                    if answer.is_ok() || part_number > 0 {
                        offset = at;
                        break;
                    }
                }
                let part = answer?;
                let data = text(&part, "data");
                offset += data.len() as u64;
                content.push_str(&data);
                if part.get("eof").and_then(Value::as_bool) == Some(true) {
                    return Ok(tail_of(&content, cut == 0).to_string());
                }
                if data.is_empty() {
                    break;
                }
            }
            Err(IoError::new("the end of the dump could not be read"))
        }

        async fn paste(&self, text: &str) -> Result<(), IoError> {
            self.call(
                "write",
                json!({"data": format!("\u{1b}[200~{text}\u{1b}[201~")}),
            )
            .await
            .map(|_| ())
        }

        async fn type_raw(&self, data: &str) -> Result<(), IoError> {
            self.call("write", json!({"data": data})).await.map(|_| ())
        }

        async fn key(&self, key: &str) -> Result<(), IoError> {
            let mut cmd = self.command();
            cmd.args(["send-key", "-s", &self.session, "-b", &self.block, key]);
            run(cmd, "send-key").await.map(|_| ())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn known_targets_reject_remote_servers_and_invalid_ids_before_binary_lookup() {
        for (server, session, block, reason) in [
            (
                Some("ssh://example.invalid"),
                "session:1",
                "block:1",
                "not on this Mac",
            ),
            (Some("--bad"), "session:1", "block:1", "invalid REX_SERVER"),
            (None, "-s", "block:1", "invalid session_id"),
            (None, "session:1", "", "invalid REX_BLOCK"),
        ] {
            let error =
                RexBlock::from_known(server.map(str::to_owned), session.into(), block.into())
                    .err()
                    .expect("invalid persisted target");
            assert!(error.0.contains(reason), "{error}");
        }
    }

    #[test]
    fn a_tail_starts_at_a_line_start() {
        assert_eq!(
            tail_of("rt of a line\r\nnext\r\nlast", false),
            "next\r\nlast"
        );
        assert_eq!(tail_of("whole\r\ndump", true), "whole\r\ndump");
        assert_eq!(tail_of("no line start at all", false), "");
    }
}
