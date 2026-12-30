use anyhow::Result;
use clap::{Args, Subcommand};
use serde_json::json;
use std::{fs::File, io::Write, path::PathBuf};

#[derive(Args)]
pub struct OfflineCpu {
    #[arg(long, global = true, default_value = ".unity-profiler")]
    data_dir: PathBuf,
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Retain the original file and parse a new offline record.
    Import { file: PathBuf },
    /// Print the JSON analysis for a record, optionally selecting [start, end).
    Report(Selection),
    /// Write the same JSON analysis to a new file.
    Export {
        #[command(flatten)]
        selection: Selection,
        #[arg(long)]
        output: PathBuf,
    },
}

#[derive(Args, serde::Serialize)]
struct Selection {
    id: String,
    /// Simpleperf OS thread ID.
    #[arg(long)]
    tid: Option<u32>,
    /// System Trace thread instance ID.
    #[arg(long)]
    utid: Option<u64>,
    #[arg(long, requires = "end_ns")]
    start_ns: Option<u64>,
    #[arg(long, requires = "start_ns")]
    end_ns: Option<u64>,
}

impl OfflineCpu {
    pub fn run(self, source: &str) -> Result<()> {
        let (mut request, output) = match self.command {
            Action::Import { file } => (json!({"action":"import","file":file}), None),
            Action::Report(q) => (json!(q), None),
            Action::Export { selection, output } => (json!(selection), Some(output)),
        };
        if request.get("id").is_some() {
            request["action"] = json!("report");
        }
        request["source"] = json!(source);
        request["data_dir"] = json!(self.data_dir);
        let result = unity_analysis::platform_cpu::execute(&request)?;
        let bytes = serde_json::to_vec_pretty(&result)?;
        match output {
            Some(path) => File::create_new(path)?.write_all(&bytes)?,
            None => println!("{}", std::str::from_utf8(&bytes)?),
        }
        Ok(())
    }
}
