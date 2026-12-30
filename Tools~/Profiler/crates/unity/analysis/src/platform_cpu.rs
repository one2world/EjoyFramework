//! Platform CPU record adapter shared by CLI and HTTP.
//! Only trusted host configuration selects the interpreter and analysis tools.
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::io::Write;
use std::process::{Command, Stdio};

pub fn execute(request: &Value) -> Result<Value> {
    let python = std::env::var_os("UPROF_PYTHON").unwrap_or_else(|| {
        if cfg!(windows) { "python".into() } else { "python3".into() }
    });
    let mut child = Command::new(python)
        .args(["-I", "-B", "-c"])
        .arg(concat!(
            include_str!("../../../../tools/platform_cpu/time_profile.py"),
            "\n",
            include_str!("../../../../tools/platform_cpu/offline.py")
        ))
        .arg(include_str!("../../../../tools/platform_cpu/report_worker.py"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn().context("Starting the CPU analysis adapter")?;
    let sent = child.stdin.take().unwrap().write_all(&serde_json::to_vec(request)?);
    let output = child.wait_with_output()?;
    ensure!(output.status.success(), "CPU adapter {}: {}", output.status,
            String::from_utf8_lossy(&output.stderr).trim());
    sent?;
    Ok(serde_json::from_slice(&output.stdout)?)
}
