//! Commands run inside containers (interactive or captured).

use super::*;

pub enum ExecInput {
    Data(Vec<u8>),
    Resize(u16, u16),
}

pub struct ExecSession {
    pub output: async_channel::Receiver<OutputChunk>,
    pub input: async_channel::Sender<ExecInput>,
}

/// Start an interactive process in a container. Output and input are bridged
/// through channels; the session ends when the process exits or when both
/// channels are dropped.
pub fn exec_session(id: String, cmd: Vec<String>, tty: bool, cols: u16, rows: u16) -> ExecSession {
    let (in_tx, in_rx) = async_channel::unbounded::<ExecInput>();
    let output = crate::runtime::channel(256, move |tx| async move {
        let res: Result<()> = async {
            let d = docker()?;
            let exec = d
                .create_exec(
                    &id,
                    bollard::models::ExecConfig {
                        attach_stdin: Some(true),
                        attach_stdout: Some(true),
                        attach_stderr: Some(true),
                        tty: Some(tty),
                        cmd: Some(cmd),
                        env: Some(vec![
                            "TERM=xterm-256color".into(),
                            format!("COLUMNS={cols}"),
                            format!("LINES={rows}"),
                        ]),
                        ..Default::default()
                    },
                )
                .await?;
            let started = d
                .start_exec(
                    &exec.id,
                    Some(bollard::exec::StartExecOptions {
                        detach: false,
                        tty,
                        output_capacity: None,
                    }),
                )
                .await?;
            let bollard::exec::StartExecResults::Attached {
                mut output,
                mut input,
            } = started
            else {
                return Err(anyhow!("exec started detached"));
            };
            if tty {
                let _ = d
                    .resize_exec(
                        &exec.id,
                        qp::ResizeExecOptions {
                            h: rows as i32,
                            w: cols as i32,
                        },
                    )
                    .await;
            }
            let exec_id = exec.id.clone();
            let d2 = d.clone();
            let writer = tokio::spawn(async move {
                use tokio::io::AsyncWriteExt;
                while let Ok(msg) = in_rx.recv().await {
                    match msg {
                        ExecInput::Data(bytes) => {
                            if input.write_all(&bytes).await.is_err() {
                                break;
                            }
                            let _ = input.flush().await;
                        }
                        ExecInput::Resize(c, r) => {
                            let _ = d2
                                .resize_exec(
                                    &exec_id,
                                    qp::ResizeExecOptions {
                                        h: r as i32,
                                        w: c as i32,
                                    },
                                )
                                .await;
                        }
                    }
                }
                let _ = input.shutdown().await;
            });
            while let Some(item) = output.next().await {
                let chunk = match item {
                    Ok(o) => o.into(),
                    Err(e) => OutputChunk::Error(e.to_string()),
                };
                if tx.send(chunk).await.is_err() {
                    break;
                }
            }
            writer.abort();
            Ok(())
        }
        .await;
        if let Err(e) = res {
            let _ = tx.send(OutputChunk::Error(e.to_string())).await;
        }
        let _ = tx.send(OutputChunk::End).await;
    });
    ExecSession {
        output,
        input: in_tx,
    }
}

/// Run a command to completion and capture its stdout (used by the file browser).
pub async fn exec_capture(id: String, cmd: Vec<String>) -> Result<(String, String)> {
    let d = docker()?;
    let exec = d
        .create_exec(
            &id,
            bollard::models::ExecConfig {
                attach_stdout: Some(true),
                attach_stderr: Some(true),
                cmd: Some(cmd),
                ..Default::default()
            },
        )
        .await?;
    let started = d.start_exec(&exec.id, None).await?;
    let mut out = Vec::new();
    let mut err = Vec::new();
    if let bollard::exec::StartExecResults::Attached { mut output, .. } = started {
        while let Some(item) = output.next().await {
            match item? {
                bollard::container::LogOutput::StdErr { message } => {
                    err.extend_from_slice(&message)
                }
                o => out.extend_from_slice(&o.into_bytes()),
            }
        }
    }
    Ok((
        String::from_utf8_lossy(&out).into_owned(),
        String::from_utf8_lossy(&err).into_owned(),
    ))
}
