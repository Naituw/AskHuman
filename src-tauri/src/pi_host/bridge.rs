//! One `__pi-host` connection. The extension owns reconnects, so EOF on either stream ends
//! the bridge. Only the daemon envelopes depend on the outer IPC protocol.

use super::{CheckIn, Down, Up, LINK_VERSION};
use crate::ipc::{write_msg, ClientMsg, MessageReader, ServerMsg};
use serde::Deserialize;
use std::io;
use tokio::io::{AsyncRead, AsyncWrite, BufReader};

/// Pi owns reconnects. Connecting here must never launch or replace a daemon.
pub fn bridge_main(args: &[String]) -> i32 {
    if !args.is_empty() {
        eprintln!("usage: AskHuman __pi-host");
        return 2;
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("askhuman pi-host: could not start: {error}");
            return 1;
        }
    };
    let result = runtime.block_on(async {
        let (reader, writer) = crate::client::connect_stream().await?.into_split();
        run_bridge_io(tokio::io::stdin(), tokio::io::stdout(), reader, writer).await
    });
    // A blocking stdin read can outlive the daemon connection.
    runtime.shutdown_background();
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("askhuman pi-host: {error}");
            1
        }
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum FirstFrame {
    Hello {
        id: String,
        pid: u32,
        session_id: String,
        generation: String,
        idle: bool,
        #[serde(default)]
        strict_steer: bool,
    },
}

async fn run_bridge_io(
    input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
    reader: impl AsyncRead + Unpin,
    mut writer: impl AsyncWrite + Unpin,
) -> io::Result<()> {
    let mut plugin = MessageReader::new(BufReader::new(input));
    let Some(FirstFrame::Hello {
        id,
        pid,
        session_id,
        generation,
        idle,
        strict_steer,
    }) = plugin.read().await?
    else {
        return Ok(());
    };
    let check_in = Up::CheckIn(CheckIn {
        id,
        link_version: LINK_VERSION,
        version: env!("CARGO_PKG_VERSION").into(),
        pid,
        bridge_pid: std::process::id(),
        session_id,
        generation,
        idle,
        strict_steer,
    });
    write_msg(&mut writer, &ClientMsg::PiHost { frame: check_in }).await?;
    let mut daemon = MessageReader::new(BufReader::new(reader));
    loop {
        tokio::select! {
            frame = plugin.read::<Up>() => match frame? {
                None => return Ok(()),
                Some(Up::Unknown | Up::CheckIn(_)) => {}
                Some(up) => write_msg(&mut writer, &ClientMsg::PiHost { frame: up }).await?,
            },
            message = daemon.read::<ServerMsg>() => match message? {
                None => return Ok(()),
                Some(ServerMsg::PiHost { frame }) => {
                    write_msg(&mut output, &frame).await?;
                    if matches!(frame, Down::Refused { .. }) {
                        return Ok(());
                    }
                }
                Some(_) => {}
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pi_host::fixtures::send;
    use serde_json::{json, Value};
    use tokio::io::{duplex, split};

    #[tokio::test]
    async fn hello_and_commands_cross_the_jsonl_bridge_until_eof() {
        let (plugin, child) = duplex(4096);
        let (client, daemon) = duplex(4096);
        let (input, output) = split(child);
        let (reader, writer) = split(client);
        let bridge = tokio::spawn(run_bridge_io(input, output, reader, writer));
        let (read, mut plugin) = split(plugin);
        let mut output = MessageReader::new(BufReader::new(read));
        let (read, mut daemon) = split(daemon);
        let mut input = MessageReader::new(BufReader::new(read));
        let hello = json!({
            "type":"hello", "id":"host", "pid":7, "sessionId":"session-1",
            "generation":"g", "idle":true
        });
        write_msg(&mut plugin, &hello).await.unwrap();
        let check_in = input.read::<Value>().await.unwrap().unwrap();
        assert_eq!(check_in["type"], "piHost");
        assert_eq!(
            check_in["frame"],
            json!({
                "type":"checkIn", "id":"host", "pid":7, "sessionId":"session-1","generation":"g","idle":true,
                "bridgePid":std::process::id(),"linkVersion":1,"version":env!("CARGO_PKG_VERSION")
            })
        );
        for frame in [
            Down::Welcome,
            Down::Run {
                command_id: "c1".into(),
                command: send("hello\nthere"),
            },
        ] {
            write_msg(
                &mut daemon,
                &ServerMsg::PiHost {
                    frame: frame.clone(),
                },
            )
            .await
            .unwrap();
            assert_eq!(output.read::<Down>().await.unwrap(), Some(frame));
        }
        for frame in [
            json!({"type":"done","commandId":"c1","outcome":{"ok":true,"data":{"accepted":true}}}),
            json!({"type":"event","sessionId":"session-1","operationId":"op-1","status":"delivered"}),
            json!({"type":"state","sessionId":"session-1","idle":false}),
        ] {
            write_msg(&mut plugin, &frame).await.unwrap();
            assert_eq!(
                input.read::<Value>().await.unwrap(),
                Some(json!({"type":"piHost","frame":frame}))
            );
        }
        drop(plugin);
        drop(output);
        bridge.await.unwrap().unwrap();

        let (plugin, child) = duplex(4096);
        let (client, daemon) = duplex(4096);
        let (input, output) = split(child);
        let (reader, writer) = split(client);
        let bridge = tokio::spawn(run_bridge_io(input, output, reader, writer));
        let (read_out, mut plugin) = split(plugin);
        let (read, _daemon) = split(daemon);
        let mut input = MessageReader::new(BufReader::new(read));
        write_msg(
            &mut plugin,
            &json!({
                "type":"hello", "id":"host2", "pid":7, "sessionId":"session-1",
                "generation":"g", "idle":true, "strictSteer":true
            }),
        )
        .await
        .unwrap();
        let check_in = input.read::<Value>().await.unwrap().unwrap();
        assert_eq!(check_in["frame"]["strictSteer"], true);
        drop(plugin);
        drop(read_out);
        bridge.await.unwrap().unwrap();
    }
}
