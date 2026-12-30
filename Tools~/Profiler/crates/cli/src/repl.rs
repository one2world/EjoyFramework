use crate::completer::{CompletionState, ReplCompleter};
use crate::editor::{ReadOutcome, SmartEditor};
use crate::i18n::{
    find_command_spec, CommandCategory, CommandSpec, Lang, COMMAND_SPECS,
};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::sync::{Arc, RwLock};
use unity_analysis::crawler::NodeKind;
use unity_analysis::diff::compare_snapshots;
use unity_analysis::dominator::IgnoredBackref;
use unity_analysis::export::{
    export_backtrace_dot, export_diagnosis_report_html, export_dominator_dot, export_treemap_html,
    export_types_csv,
};
use unity_analysis::object_memory::{
    build_synthetic_object_memory_snapshot, diff_object_memory, export_object_memory_html,
    ObjectMemoryDiffReport, ObjectMemorySnapshot,
};
use unity_analysis::profiler::{
    build_synthetic_pd3u_stream, export_cpu_profile_html, CpuProfileSession,
};
use unity_analysis::unity_views::{format_bytes, format_signed_bytes};
use unity_analysis::AnalyzedSnapshot;
use unity_snap_format::build_synthetic_unity_snapshot;
use profiler_transport::{
    capture_object_memory_from_endpoint, capture_profiler_from_endpoint,
    capture_snapshot_from_endpoint, discover_unity_players, discover_usb_unity_targets,
    CaptureOptions, ObjectMemoryCaptureOptions, ProfilerCaptureOptions,
    TargetEndpoint,
};

/// Parsed command matching `MemorySnapshotAnalyzer`'s `CommandLineParser.cs` conventions:
/// - Positional args (strings in `"..."` or bare tokens/expressions)
/// - Flags & named options prefixed with `'` (e.g., `'lifelines`, `'depth 6`, `'out "dom.dot"`, `'replace`)
#[derive(Debug, Default)]
pub struct ParsedCommand {
    pub name: String,
    pub positional: Vec<String>,
    pub options: BTreeMap<String, Option<String>>,
}

impl ParsedCommand {
    pub fn has_flag(&self, name: &str) -> bool {
        self.options.contains_key(&name.to_lowercase())
    }

    pub fn get_opt(&self, name: &str) -> Option<&str> {
        self.options
            .get(&name.to_lowercase())
            .and_then(|v| v.as_deref())
    }

    pub fn parse(line: &str) -> Result<Option<Self>> {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            return Ok(None);
        }

        let tokens = tokenize_command(trimmed)?;
        if tokens.is_empty() {
            return Ok(None);
        }

        let name = tokens[0].text.to_lowercase();
        let mut positional = Vec::new();
        let mut options = BTreeMap::new();

        let pure_flags = [
            "lifelines",
            "groupstatics",
            "recursive",
            "fields",
            "replace",
            "synthetic",
            "b",
            "list",
            "clear",
            "ptr",
            "utf16",
            "bytype",
            "bilingual",
            "usb",
            "ios",
            "agent",
            "deep",
            "total",
            "tree",
            "gc",
        ];

        let mut i = 1;
        while i < tokens.len() {
            let tok = &tokens[i];
            if !tok.quoted && tok.text.starts_with('\'') && tok.text.len() > 1 {
                let opt_name = tok.text[1..].to_lowercase();
                if pure_flags.contains(&opt_name.as_str()) {
                    options.insert(opt_name, None);
                    i += 1;
                } else if i + 1 < tokens.len()
                    && (tokens[i + 1].quoted || !tokens[i + 1].text.starts_with('\''))
                {
                    options.insert(opt_name, Some(tokens[i + 1].text.clone()));
                    i += 2;
                } else {
                    options.insert(opt_name, None);
                    i += 1;
                }
            } else {
                positional.push(tok.text.clone());
                i += 1;
            }
        }

        Ok(Some(Self {
            name,
            positional,
            options,
        }))
    }
}

#[derive(Debug)]
struct Token {
    text: String,
    quoted: bool,
}

fn tokenize_command(input: &str) -> Result<Vec<Token>> {
    let mut out = Vec::new();
    let mut chars = input.chars().peekable();

    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if ch == '"' {
            chars.next();
            let mut s = String::new();
            let mut closed = false;
            while let Some(c) = chars.next() {
                if c == '\\' {
                    if let Some(esc) = chars.next() {
                        s.push(esc);
                    }
                } else if c == '"' {
                    closed = true;
                    break;
                } else {
                    s.push(c);
                }
            }
            if !closed {
                bail!("Unterminated string literal");
            }
            out.push(Token {
                text: s,
                quoted: true,
            });
        } else {
            let mut s = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() || c == '"' {
                    break;
                }
                s.push(c);
                chars.next();
            }
            out.push(Token {
                text: s,
                quoted: false,
            });
        }
    }

    Ok(out)
}

/// Evaluates hex/decimal arithmetic expressions (`0x10000100 + 32`, `0x5000_0400 - 0x10`, `16 * 4`).
pub fn eval_u64_expr(expr: &str) -> Result<u64> {
    let s = expr.replace('_', "");
    let mut chars = s.chars().peekable();

    fn parse_atom(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Result<i128> {
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        let mut neg = false;
        if chars.peek() == Some(&'-') {
            neg = true;
            chars.next();
        } else if chars.peek() == Some(&'+') {
            chars.next();
        }
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        if chars.peek() == Some(&'(') {
            chars.next();
            let val = parse_add_sub(chars)?;
            while chars.peek().is_some_and(|c| c.is_whitespace()) {
                chars.next();
            }
            if chars.next() != Some(')') {
                bail!("Expected closing ')'");
            }
            return Ok(if neg { val.checked_neg().context("Arithmetic overflow")? } else { val });
        }
        let mut buf = String::new();
        while let Some(&c) = chars.peek() {
            if c.is_ascii_hexdigit() || c == 'x' || c == 'X' || c == 'b' || c == 'B' {
                buf.push(c);
                chars.next();
            } else {
                break;
            }
        }
        if buf.is_empty() {
            bail!("Expected number in expression");
        }
        let num = if let Some(h) = buf.strip_prefix("0x").or_else(|| buf.strip_prefix("0X")) {
            i128::from_str_radix(h, 16)?
        } else if let Some(b) = buf.strip_prefix("0b").or_else(|| buf.strip_prefix("0B")) {
            i128::from_str_radix(b, 2)?
        } else {
            buf.parse::<i128>()?
        };
        Ok(if neg { -num } else { num })
    }

    fn parse_mul_div(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Result<i128> {
        let mut lhs = parse_atom(chars)?;
        loop {
            while chars.peek().is_some_and(|c| c.is_whitespace()) {
                chars.next();
            }
            match chars.peek().copied() {
                Some('*') => {
                    chars.next();
                    lhs = lhs.checked_mul(parse_atom(chars)?).context("Arithmetic overflow")?;
                }
                Some('/') => {
                    chars.next();
                    let rhs = parse_atom(chars)?;
                    if rhs == 0 {
                        bail!("Division by zero");
                    }
                    lhs = lhs.checked_div(rhs).context("Arithmetic overflow")?;
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    fn parse_add_sub(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Result<i128> {
        let mut lhs = parse_mul_div(chars)?;
        loop {
            while chars.peek().is_some_and(|c| c.is_whitespace()) {
                chars.next();
            }
            match chars.peek().copied() {
                Some('+') => {
                    chars.next();
                    lhs = lhs.checked_add(parse_mul_div(chars)?).context("Arithmetic overflow")?;
                }
                Some('-') => {
                    chars.next();
                    lhs = lhs.checked_sub(parse_mul_div(chars)?).context("Arithmetic overflow")?;
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    let v = parse_add_sub(&mut chars)?;
    while chars.peek().is_some_and(|c| c.is_whitespace()) {
        chars.next();
    }
    if chars.peek().is_some() {
        bail!("Unexpected trailing characters in expression '{expr}'");
    }
    if v < 0 {
        bail!("Expression evaluated to negative address: {v}");
    }
    u64::try_from(v).context("Address exceeds u64")
}

pub struct ReplEngine {
    pub contexts: BTreeMap<usize, AnalyzedSnapshot>,
    pub active_context: usize,
    pub object_memories: BTreeMap<usize, ObjectMemorySnapshot>,
    pub active_object_memory: usize,
    pub cpu_profile: Option<CpuProfileSession>,
    pub lang: Lang,
    next_context_id: usize,
    next_omem_id: usize,
}

impl Default for ReplEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl ReplEngine {
    pub fn new() -> Self {
        Self::with_lang(Lang::detect_default())
    }

    pub fn with_lang(lang: Lang) -> Self {
        Self {
            contexts: BTreeMap::new(),
            active_context: 0,
            object_memories: BTreeMap::new(),
            active_object_memory: 0,
            cpu_profile: None,
            lang,
            next_context_id: 0,
            next_omem_id: 0,
        }
    }

    pub fn insert_object_memory(
        &mut self,
        omem: ObjectMemorySnapshot,
        replace_current: bool,
    ) -> usize {
        let id = if replace_current && self.object_memories.contains_key(&self.active_object_memory)
        {
            self.active_object_memory
        } else if !self.object_memories.contains_key(&self.active_object_memory)
            && self.object_memories.is_empty()
        {
            let id = self.active_object_memory;
            self.next_omem_id = id + 1;
            id
        } else {
            while self.object_memories.contains_key(&self.next_omem_id) {
                self.next_omem_id += 1;
            }
            let id = self.next_omem_id;
            self.next_omem_id += 1;
            id
        };
        self.object_memories.insert(id, omem);
        self.active_object_memory = id;
        id
    }

    pub fn current_object_memory(&self) -> Result<&ObjectMemorySnapshot> {
        let lang = self.lang;
        self.object_memories
            .get(&self.active_object_memory)
            .ok_or_else(|| match lang {
                Lang::Zh => anyhow!(
                    "尚未加载 ObjectMemory 快照。请执行 `objload \"file.omem\"`、`objcapture 'ios` 或 `objload 'synthetic`。"
                ),
                Lang::En => anyhow!(
                    "No ObjectMemory snapshot loaded. Run `objload \"file.omem\"`, `objcapture 'ios`, or `objload 'synthetic`."
                ),
            })
    }

    pub fn current_cpu_profile(&self) -> Result<&CpuProfileSession> {
        let lang = self.lang;
        self.cpu_profile.as_ref().ok_or_else(|| match lang {
            Lang::Zh => anyhow!(
                "尚未加载 CPU Profiler 帧流。请执行 `cpuload \"file.raw\"`、`cpucapture 'ios` 或 `cpuload 'synthetic`。"
            ),
            Lang::En => anyhow!(
                "No CPU Profiler stream loaded. Run `cpuload \"file.raw\"`, `cpucapture 'ios`, or `cpuload 'synthetic`."
            ),
        })
    }

    pub fn insert_snapshot(&mut self, snap: AnalyzedSnapshot, replace_current: bool) -> usize {
        let id = if replace_current && self.contexts.contains_key(&self.active_context) {
            self.active_context
        } else if !self.contexts.contains_key(&self.active_context) && self.contexts.is_empty() {
            let id = self.active_context;
            self.next_context_id = id + 1;
            id
        } else {
            while self.contexts.contains_key(&self.next_context_id) {
                self.next_context_id += 1;
            }
            let id = self.next_context_id;
            self.next_context_id += 1;
            id
        };
        self.contexts.insert(id, snap);
        self.active_context = id;
        id
    }

    pub fn current(&self) -> Result<&AnalyzedSnapshot> {
        let lang = self.lang;
        self.contexts.get(&self.active_context).ok_or_else(|| {
            match lang {
                Lang::Zh => anyhow!(
                    "当前上下文 [{}] 尚未加载快照。请先执行 `load \"file.snap\"` 或 `load 'synthetic`。",
                    self.active_context
                ),
                Lang::En => anyhow!(
                    "Context [{}] has no loaded snapshot. Run `load \"file.snap\"` or `load 'synthetic` first.",
                    self.active_context
                ),
            }
        })
    }

    pub fn current_mut(&mut self) -> Result<&mut AnalyzedSnapshot> {
        let id = self.active_context;
        let lang = self.lang;
        self.contexts.get_mut(&id).ok_or_else(|| match lang {
            Lang::Zh => anyhow!("上下文 [{id}] 尚未加载快照。"),
            Lang::En => anyhow!("Context [{id}] has no loaded snapshot."),
        })
    }

    /// Executes a single line (supports `;`-separated commands unless inside quotes). Returns `Ok(false)` on `quit`/`exit`.
    pub fn execute_line(&mut self, line: &str, out: &mut dyn Write) -> Result<bool> {
        for sub in split_semicolons(line) {
            let Some(cmd) = ParsedCommand::parse(&sub)? else {
                continue;
            };
            if !self.dispatch(cmd, out)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn dispatch(&mut self, cmd: ParsedCommand, out: &mut dyn Write) -> Result<bool> {
        let lang = self.lang;
        match cmd.name.as_str() {
            "quit" | "exit" | "q" => return Ok(false),

            "lang" | "language" => {
                match cmd.positional.first().map(|s| s.to_lowercase()).as_deref() {
                    None | Some("status") => {
                        writeln!(
                            out,
                            "{}",
                            match lang {
                                Lang::Zh => format!(
                                    "当前语言: {}。用法: `lang zh` (中文) | `lang en` (英文) | `lang toggle` (切换)",
                                    lang.display_name()
                                ),
                                Lang::En => format!(
                                    "Active language: {}. Usage: `lang zh` | `lang en` | `lang toggle`",
                                    lang.display_name()
                                ),
                            }
                        )?;
                    }
                    Some("toggle" | "switch") => {
                        self.lang = self.lang.toggle();
                        writeln!(
                            out,
                            "{}",
                            match self.lang {
                                Lang::Zh => "已切换界面与命令解释语言为: 简体中文 (zh)。输入 `help` 查看中文命令说明。",
                                Lang::En => "Switched UI & command help language to: English (en). Type `help` for English command docs.",
                            }
                        )?;
                    }
                    Some(other) => {
                        if let Some(target_lang) = Lang::parse_str(other) {
                            self.lang = target_lang;
                            writeln!(
                                out,
                                "{}",
                                match self.lang {
                                    Lang::Zh => "已切换界面与命令解释语言为: 简体中文 (zh)。输入 `help` 查看中文命令说明。",
                                    Lang::En => "Switched UI & command help language to: English (en). Type `help` for English command docs.",
                                }
                            )?;
                        } else {
                            bail!(
                                "{}",
                                lang.pick(
                                    "不支持的语言选项，请使用: `lang zh`、`lang en` 或 `lang toggle`",
                                    "Unsupported language. Use: `lang zh`, `lang en`, or `lang toggle`"
                                )
                            );
                        }
                    }
                }
            }

            "help" | "?" => {
                let bilingual = cmd.has_flag("bilingual");
                if let Some(topic) = cmd.positional.first() {
                    print_command_help(topic, self.lang, bilingual, out)?;
                } else {
                    print_help_overview(self.lang, bilingual, out)?;
                }
            }

            "advise" | "doctor" | "opt" => {
                let snap = self.current()?;
                let base_snap = if let Some(rel_str) = cmd.get_opt("relativeto") {
                    let bid: usize = rel_str.parse()?;
                    Some(
                        self.contexts
                            .get(&bid)
                            .ok_or_else(|| anyhow!("Context {bid} is not loaded"))?,
                    )
                } else {
                    self.contexts
                        .iter()
                        .find(|(&k, _)| k != self.active_context)
                        .map(|(_, v)| v)
                };

                let report = snap.advise(base_snap);

                if let Some(out_file) = cmd.get_opt("out") {
                    fs::write(out_file, export_diagnosis_report_html(snap, base_snap, 5))?;
                    writeln!(
                        out,
                        "{}",
                        match lang {
                            Lang::Zh => format!("★ 已生成可视化 HTML5 内存诊断与优化行动报告: '{out_file}'（可直接用浏览器打开）"),
                            Lang::En => format!("★ Exported HTML5 Optimization Diagnosis Report to '{out_file}'"),
                        }
                    )?;
                }

                if let Some(id_arg) = cmd.positional.first() {
                    let target_id: usize = id_arg.parse()?;
                    let act = report
                        .actions
                        .iter()
                        .find(|a| a.id == target_id)
                        .ok_or_else(|| {
                            anyhow!(
                                "{}",
                                match lang {
                                    Lang::Zh => format!(
                                        "未找到编号 #{target_id} 的优化项（当前共有 {} 项，输入 `advise` 查看全部）",
                                        report.actions.len()
                                    ),
                                    Lang::En => format!(
                                        "Optimization item #{target_id} not found (total: {})",
                                        report.actions.len()
                                    ),
                                }
                            )
                        })?
                        .clone();

                    print_single_advice_card(&act, lang, out)?;
                    if !act.drilldown_commands.is_empty() {
                        writeln!(
                            out,
                            "\n{}",
                            lang.pick(
                                ">>> 正在为你自动执行根因下钻排查命令 (Auto Drill-Down) <<<",
                                ">>> Auto-executing root-cause drill-down commands <<<"
                            )
                        )?;
                        for dcmd in &act.drilldown_commands {
                            writeln!(out, "\n$ {dcmd}")?;
                            self.execute_line(dcmd, out)?;
                        }
                    }
                } else {
                    print_advisor_report(&report, lang, out)?;
                }
            }

            "guide" | "workflow" | "howto" => {
                let topic = cmd
                    .positional
                    .first()
                    .map(|s| s.to_lowercase())
                    .unwrap_or_else(|| "all".to_string());
                let active_snap = self.contexts.get(&self.active_context);
                print_optimization_guide(&topic, active_snap, lang, out)?;
            }

            "load" => {
                let replace = cmd.has_flag("replace");
                if cmd.has_flag("synthetic") {
                    let is_b = cmd.has_flag("b");
                    let label = if is_b {
                        "synthetic://StarArena_WaveB.snap"
                    } else {
                        "synthetic://StarArena_BaselineA.snap"
                    };
                    let snap = AnalyzedSnapshot::from_bytes(
                        label,
                        build_synthetic_unity_snapshot(is_b),
                    )?;
                    let cid = self.insert_snapshot(snap, replace);
                    let sum = self.contexts[&cid].summary();
                    match lang {
                        Lang::Zh => writeln!(
                            out,
                            "[上下文 {cid}] 已加载 {label} (格式 v{}, {} {}, 托管对象: {}, Native 对象: {})",
                            sum.format_version,
                            sum.product_name,
                            sum.unity_version,
                            sum.managed_objects_count,
                            sum.native_objects_count
                        )?,
                        Lang::En => writeln!(
                            out,
                            "[Context {cid}] Loaded {label} (v{}, {} {}, {} managed objs, {} native objs)",
                            sum.format_version,
                            sum.product_name,
                            sum.unity_version,
                            sum.managed_objects_count,
                            sum.native_objects_count
                        )?,
                    }
                    print_post_load_hint(&self.contexts[&cid], lang, out)?;
                } else {
                    let path = cmd.positional.first().ok_or_else(|| {
                        anyhow!(
                            "{}",
                            lang.pick(
                                "用法: load \"<文件.snap | .omem | .raw>\" ['replace] | load 'synthetic ['b]",
                                "Usage: load \"<file.snap | .omem | .raw>\" ['replace] | load 'synthetic ['b]"
                            )
                        )
                    })?;
                    let plower = path.to_lowercase();
                    if plower.ends_with(".omem") {
                        let omem = ObjectMemorySnapshot::load_file(path)?;
                        let oid = self.insert_object_memory(omem, replace);
                        writeln!(
                            out,
                            "[ObjectMemory #{oid}] {} '{}' ({} entries) — run `objadvise` / `objrefs`",
                            lang.pick("已加载", "Loaded"),
                            path,
                            self.object_memories[&oid].entries.len()
                        )?;
                        return Ok(true);
                    } else if plower.ends_with(".raw") {
                        let sess = CpuProfileSession::load_file(path)?;
                        writeln!(
                            out,
                            "[CPU Profiler] {} '{}' ({} frames, {}) — run `cpuadvise` / `hotspots`",
                            lang.pick("已加载", "Loaded"),
                            path,
                            sess.frames.len(),
                            sess.header.platform_name
                        )?;
                        self.cpu_profile = Some(sess);
                        return Ok(true);
                    }
                    let snap = AnalyzedSnapshot::open(path)?;
                    let cid = self.insert_snapshot(snap, replace);
                    let sum = self.contexts[&cid].summary();
                    match lang {
                        Lang::Zh => writeln!(
                            out,
                            "[上下文 {cid}] 已加载 '{}' (格式 v{}, {} {}, 提交内存: {}, 托管对象: {}, Native 对象: {})",
                            path,
                            sum.format_version,
                            sum.product_name,
                            sum.unity_version,
                            format_bytes(sum.total_committed),
                            sum.managed_objects_count,
                            sum.native_objects_count
                        )?,
                        Lang::En => writeln!(
                            out,
                            "[Context {cid}] Loaded '{}' (v{}, {} {}, Committed: {}, Managed: {} objs, Native: {} objs)",
                            path,
                            sum.format_version,
                            sum.product_name,
                            sum.unity_version,
                            format_bytes(sum.total_committed),
                            sum.managed_objects_count,
                            sum.native_objects_count
                        )?,
                    }
                    print_post_load_hint(&self.contexts[&cid], lang, out)?;
                }
            }

            "discover" | "devices" => {
                let lan_players =
                    discover_unity_players(std::time::Duration::from_millis(1500), &[])
                        .unwrap_or_default();
                let usb_targets = discover_usb_unity_targets();
                if lan_players.is_empty() && usb_targets.is_empty() {
                    writeln!(
                        out,
                        "{}",
                        lang.pick(
                            "未在局域网 (225.0.0.222) 或 USB (adb/iproxy) 发现运行中的 Unity 真机。",
                            "No running Unity Players discovered on LAN (225.0.0.222) or USB (adb/iproxy)."
                        )
                    )?;
                } else {
                    for u in &usb_targets {
                        writeln!(
                            out,
                            "  [USB:{}] {} ({}) -> {}  =>  `capture 'usb 'out \"live.snap\"`",
                            u.platform.label(),
                            u.device_model,
                            u.device_serial,
                            u.package_or_socket
                        )?;
                    }
                    for p in &lan_players {
                        writeln!(
                            out,
                            "  [LAN] {} | {}:{} (Pkg: {:?})  =>  `capture {}:{} 'out \"live.snap\"`",
                            p.id, p.ip, p.profiler_port, p.package_name, p.ip, p.profiler_port
                        )?;
                    }
                }
            }

            "capture" | "snap" => {
                let replace = cmd.has_flag("replace");
                let endpoint = resolve_repl_endpoint(&cmd, lang, "capture")?;
                let (endpoint, _lease) = profiler_transport::device_lock::claim_capture(endpoint, "Memory Snapshot")?;
                profiler_transport::preflight::preflight(&endpoint, None)?;
                let opts = CaptureOptions::default();
                writeln!(
                    out,
                    "{}",
                    match lang {
                        Lang::Zh => format!("正在连接 Unity 真机 ({endpoint:?}) 抓取原生全量内存快照 (.snap)..."),
                        Lang::En => format!("Capturing live memory snapshot (.snap) from {endpoint:?}..."),
                    }
                )?;
                let (source_label, bytes) =
                    capture_snapshot_from_endpoint(&endpoint, &opts, |_rx, _tot, _msg| {})?;
                if let Some(out_file) = cmd.get_opt("out") {
                    if let Some(parent) = std::path::Path::new(out_file)
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                    {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(out_file, &bytes)?;
                    writeln!(
                        out,
                        "{}",
                        match lang {
                            Lang::Zh => format!("已保存真机快照文件: '{}' ({})", out_file, format_bytes(bytes.len() as u64)),
                            Lang::En => format!("Saved live snapshot to '{}' ({})", out_file, format_bytes(bytes.len() as u64)),
                        }
                    )?;
                }
                let snap = AnalyzedSnapshot::from_bytes(source_label.clone(), bytes)?;
                let cid = self.insert_snapshot(snap, replace);
                let sum = self.contexts[&cid].summary();
                writeln!(
                    out,
                    "{}",
                    match lang {
                        Lang::Zh => format!(
                            "[上下文 {cid}] 已载入真机快照 {source_label} (v{}, {} {}, 提交内存: {}, 托管对象: {}, Native 对象: {})",
                            sum.format_version,
                            sum.product_name,
                            sum.unity_version,
                            format_bytes(sum.total_committed),
                            sum.managed_objects_count,
                            sum.native_objects_count
                        ),
                        Lang::En => format!(
                            "[Context {cid}] Loaded live capture {source_label} (v{}, {} {}, Committed: {}, Managed: {} objs, Native: {} objs)",
                            sum.format_version,
                            sum.product_name,
                            sum.unity_version,
                            format_bytes(sum.total_committed),
                            sum.managed_objects_count,
                            sum.native_objects_count
                        ),
                    }
                )?;
                print_post_load_hint(&self.contexts[&cid], lang, out)?;
            }

            "objcapture" | "ocap" => {
                let replace = cmd.has_flag("replace");
                let endpoint = resolve_repl_endpoint(&cmd, lang, "objcapture")?;
                let (endpoint, _lease) = profiler_transport::device_lock::claim_capture(endpoint, "Object Memory")?;
                profiler_transport::preflight::preflight(&endpoint, Some(std::path::Path::new(cmd.get_opt("data-dir").unwrap_or(".unity-profiler"))))?;
                writeln!(
                    out,
                    "{}",
                    lang.pick(
                        "正在连接 Unity 真机抓取 ObjectMemory (Take Sample) 对象快照...",
                        "Capturing live Unity ObjectMemory (Take Sample) snapshot..."
                    )
                )?;
                let (desc, bytes) = capture_object_memory_from_endpoint(
                    &endpoint,
                    &ObjectMemoryCaptureOptions::default(),
                    |_rx, _msg| {},
                )?;
                if let Some(out_file) = cmd.get_opt("out") {
                    if let Some(parent) = std::path::Path::new(out_file)
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                    {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(out_file, &bytes)?;
                }
                let omem = ObjectMemorySnapshot::from_bytes(desc, &bytes)?;
                let oid = self.insert_object_memory(omem, replace);
                print_object_memory_report(
                    &self.object_memories[&oid],
                    None,
                    None,
                    lang,
                    out,
                )?;
            }

            "objload" | "oload" => {
                let replace = cmd.has_flag("replace");
                let omem = if cmd.has_flag("synthetic") {
                    let is_b = cmd.has_flag("b");
                    let lbl = if is_b {
                        "synthetic://ObjectSample_WaveB.omem"
                    } else {
                        "synthetic://ObjectSample_BaselineA.omem"
                    };
                    let bytes = build_synthetic_object_memory_snapshot(is_b);
                    ObjectMemorySnapshot::from_bytes(lbl, &bytes)?
                } else {
                    let p = cmd.positional.first().ok_or_else(|| {
                        anyhow!(
                            "{}",
                            lang.pick(
                                "用法: objload \"<文件.omem>\" ['replace] | objload 'synthetic ['b]",
                                "Usage: objload \"<file.omem>\" ['replace] | objload 'synthetic ['b]"
                            )
                        )
                    })?;
                    ObjectMemorySnapshot::load_file(p)?
                };
                let oid = self.insert_object_memory(omem, replace);
                let rep = self.object_memories[&oid].analyze();
                writeln!(
                    out,
                    "[ObjectMemory #{oid}] {} '{}' (Unity Objects: {} / {}, Total Tracked: {})",
                    lang.pick("已加载", "Loaded"),
                    rep.source_name,
                    rep.unity_objects_count,
                    format_bytes(rep.unity_objects_bytes),
                    format_bytes(rep.total_tracked_bytes)
                )?;
            }

            "objadvise" | "omem" | "objstats" => {
                let omem = self.current_object_memory()?;
                let filter = cmd.positional.first().map(|s| s.as_str());
                let diff_rep = if let Some(rel_str) = cmd.get_opt("relativeto") {
                    let base_id: usize = rel_str.parse()?;
                    let base = self
                        .object_memories
                        .get(&base_id)
                        .ok_or_else(|| anyhow!("ObjectMemory #{base_id} not loaded"))?;
                    Some(diff_object_memory(base, omem))
                } else {
                    None
                };
                if let Some(html_path) = cmd.get_opt("out") {
                    if let Some(parent) = std::path::Path::new(html_path)
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                    {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(
                        html_path,
                        export_object_memory_html(omem, diff_rep.as_ref()),
                    )?;
                    writeln!(
                        out,
                        "{}: {}",
                        lang.pick("已导出 HTML5 ObjectMemory 诊断报告", "Exported HTML5 ObjectMemory Report"),
                        html_path
                    )?;
                }
                print_object_memory_report(omem, filter, diff_rep.as_ref(), lang, out)?;
            }

            "objrefs" | "orefs" => {
                let omem = self.current_object_memory()?;
                let q = cmd.positional.first().ok_or_else(|| {
                    anyhow!(
                        "{}",
                        lang.pick(
                            "用法: objrefs <\"对象名称\" | #索引 | id:InstanceID> ['depth 6]",
                            "Usage: objrefs <\"Name\" | #idx | id:InstanceID> ['depth 6]"
                        )
                    )
                })?;
                let depth: usize = cmd
                    .get_opt("depth")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(6);
                print_object_refs(omem, q, depth, lang, out)?;
            }

            "cpucapture" | "pcap" | "profcap" => {
                let endpoint = resolve_repl_endpoint(&cmd, lang, "cpucapture")?;
                let (endpoint, _lease) = profiler_transport::device_lock::claim_capture(endpoint, "CPU Profiler")?;
                profiler_transport::preflight::preflight(&endpoint, None)?;
                let max_frames: usize = cmd
                    .get_opt("frames")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(120);
                let opts = ProfilerCaptureOptions {
                    max_frames,
                    deep_profiler: cmd.has_flag("deep"),
                    ..Default::default()
                };
                writeln!(
                    out,
                    "{} ({} frames)...",
                    lang.pick(
                        "正在连接 Unity 真机录制 CPU Profiler (PD3U) 帧流",
                        "Capturing live Unity CPU Profiler (PD3U) frame stream"
                    ),
                    max_frames
                )?;
                let (desc, raw_bytes) =
                    capture_profiler_from_endpoint(&endpoint, &opts, |_rx, _fc, _msg| {})?;
                if let Some(out_file) = cmd.get_opt("out") {
                    if let Some(parent) = std::path::Path::new(out_file)
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                    {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(out_file, &raw_bytes)?;
                }
                let sess = CpuProfileSession::from_bytes(desc, &raw_bytes)?;
                print_cpu_profile_report(&sess, 15, false, lang, out)?;
                self.cpu_profile = Some(sess);
            }

            "cpuload" | "pload" => {
                let sess = if cmd.has_flag("synthetic") {
                    let raw = build_synthetic_pd3u_stream(30);
                    CpuProfileSession::from_bytes("synthetic://StarArena_60fps.raw", &raw)?
                } else {
                    let p = cmd.positional.first().ok_or_else(|| {
                        anyhow!(
                            "{}",
                            lang.pick(
                                "用法: cpuload \"<文件.raw>\" | cpuload 'synthetic",
                                "Usage: cpuload \"<file.raw>\" | cpuload 'synthetic"
                            )
                        )
                    })?;
                    CpuProfileSession::load_file(p)?
                };
                writeln!(
                    out,
                    "[CPU Profiler] {} '{}' ({} frames, {}, {:?}) — run `cpuadvise` / `hotspots`",
                    lang.pick("已加载", "Loaded"),
                    sess.source_name,
                    sess.frames.len(),
                    sess.header.platform_name,
                    sess.header.unity_version
                )?;
                self.cpu_profile = Some(sess);
            }

            "cpuadvise" | "profile" | "cpustats" => {
                let sess = self.current_cpu_profile()?;
                let limit: usize = cmd
                    .get_opt("limit")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(15);
                if let Some(html_path) = cmd.get_opt("out") {
                    if let Some(parent) = std::path::Path::new(html_path)
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                    {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(html_path, export_cpu_profile_html(sess, limit))?;
                    writeln!(
                        out,
                        "{}: {}",
                        lang.pick("已导出 HTML5 CPU Profiler 诊断报告", "Exported HTML5 CPU Profiler Report"),
                        html_path
                    )?;
                }
                print_cpu_profile_report(sess, limit, false, lang, out)?;
            }

            "hotspots" | "markers" => {
                let sess = self.current_cpu_profile()?;
                let limit: usize = cmd
                    .get_opt("limit")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(25);
                let rep = sess.analyze(limit);
                if cmd.has_flag("gc") {
                    writeln!(
                        out,
                        "=== GC.Alloc {} ({}/frame avg, {} total) ===",
                        lang.pick("托管内存分配热点榜", "Hotspots"),
                        format_bytes(rep.avg_gc_alloc_bytes_per_frame),
                        format_bytes(rep.total_gc_alloc_bytes)
                    )?;
                    for g in rep.gc_alloc_hotspots.iter().take(limit) {
                        writeln!(
                            out,
                            "  {:<46} {:>12}/frame | Total: {:>12} | Allocs: {:>6} | Max: {}",
                            truncate_str(&g.marker_name, 46),
                            format_bytes(g.avg_bytes_per_frame),
                            format_bytes(g.total_bytes),
                            g.alloc_count,
                            format_bytes(g.max_single_bytes)
                        )?;
                    }
                } else if cmd.has_flag("tree") {
                    writeln!(
                        out,
                        "=== {} ===",
                        lang.pick("主线程聚合调用树 (Main Thread Call Tree)", "Main Thread Call Tree")
                    )?;
                    for c in rep.main_thread_call_tree.iter().take(limit) {
                        writeln!(
                            out,
                            "  {:<54} {:>8.3} ms/f | Self: {:>8.2} ms | Calls: {:>6} | GC: {}",
                            truncate_str(&c.path, 54),
                            c.avg_frame_ms,
                            c.self_ms,
                            c.calls,
                            format_bytes(c.gc_alloc_bytes)
                        )?;
                    }
                } else {
                    let by_total = cmd.has_flag("total");
                    let rows = if by_total {
                        &rep.hot_markers_by_total
                    } else {
                        &rep.hot_markers_by_self
                    };
                    writeln!(
                        out,
                        "=== CPU Marker {} ({}) ===",
                        lang.pick("耗时热点榜", "Hotspots"),
                        if by_total { "Sorted by Total ms" } else { "Sorted by Self ms" }
                    )?;
                    writeln!(
                        out,
                        "{:<40} {:<12} {:>11} {:>11} {:>9} {:>10} {:>10}",
                        "Marker", "Category", "Self ms/f", "Total ms/f", "Calls/f", "Max ms", "GC.Alloc"
                    )?;
                    writeln!(out, "{}", "-".repeat(108))?;
                    for m in rows.iter().take(limit) {
                        writeln!(
                            out,
                            "{:<40} {:<12} {:>11.3} {:>11.3} {:>9.1} {:>10.2} {:>10}",
                            truncate_str(&m.marker_name, 40),
                            truncate_str(&m.category_name, 12),
                            m.avg_self_ms_per_frame,
                            m.avg_total_ms_per_frame,
                            m.calls_per_frame,
                            m.max_single_call_ms,
                            format_bytes(m.gc_alloc_bytes)
                        )?;
                    }
                }
            }

            "context" | "ctx" | "contexts" => {
                if let Some(arg) = cmd.positional.first() {
                    let id: usize = arg.parse()?;
                    self.active_context = id;
                    if let Some(s) = self.contexts.get(&id) {
                        match lang {
                            Lang::Zh => writeln!(out, "已切换到上下文 [{id}]: {}", s.raw.source_name)?,
                            Lang::En => writeln!(out, "Switched to context [{id}]: {}", s.raw.source_name)?,
                        }
                    } else {
                        match lang {
                            Lang::Zh => writeln!(out, "已切换到空上下文 [{id}]")?,
                            Lang::En => writeln!(out, "Switched to empty context [{id}]")?,
                        }
                    }
                } else if self.contexts.is_empty() {
                    match lang {
                        Lang::Zh => writeln!(
                            out,
                            "当前没有已加载的快照（活动上下文: {}）。",
                            self.active_context
                        )?,
                        Lang::En => writeln!(
                            out,
                            "No snapshots loaded (active context: {}).",
                            self.active_context
                        )?,
                    }
                } else {
                    for (&id, snap) in &self.contexts {
                        let mark = if id == self.active_context { "*" } else { " " };
                        let sum = snap.summary();
                        writeln!(
                            out,
                            "{mark} [{id}] {} | {} ({}) | {}: {} | {}: {}",
                            snap.raw.source_name,
                            sum.product_name,
                            sum.platform,
                            lang.pick("提交内存", "Committed"),
                            format_bytes(sum.total_committed),
                            lang.pick("泄漏壳", "Leaks"),
                            sum.leaked_shells_count
                        )?;
                    }
                }
            }

            "unload" => {
                let id = cmd
                    .positional
                    .first()
                    .map(|s| s.parse::<usize>())
                    .transpose()?
                    .unwrap_or(self.active_context);
                if self.contexts.remove(&id).is_some() {
                    writeln!(
                        out,
                        "{}",
                        match lang {
                            Lang::Zh => format!("已卸载上下文 [{id}]。"),
                            Lang::En => format!("Unloaded context [{id}]."),
                        }
                    )?;
                } else {
                    writeln!(
                        out,
                        "{}",
                        match lang {
                            Lang::Zh => format!("上下文 [{id}] 本身为空。"),
                            Lang::En => format!("Context [{id}] was already empty."),
                        }
                    )?;
                }
            }

            "print" | "p" => {
                let expr = cmd.positional.join(" ");
                let val = eval_u64_expr(&expr)?;
                writeln!(out, "0x{val:016X} ({val})")?;
            }

            "summary" | "issues" => {
                let snap = self.current()?;
                let sum = snap.summary();
                writeln!(
                    out,
                    "=== {}: {} (Unity {}, {}, {}) ===",
                    lang.pick("快照总览", "Snapshot Summary"),
                    sum.product_name,
                    sum.unity_version,
                    sum.platform,
                    sum.scripting_backend
                )?;
                writeln!(
                    out,
                    "{}: v{} | {}: {}",
                    lang.pick("快照版本", "Format"),
                    sum.format_version,
                    lang.pick("描述", "Description"),
                    sum.description
                )?;
                writeln!(
                    out,
                    "{}: {:>12} | {}: {:>12}",
                    lang.pick("总提交内存 (Committed)", "Total Committed"),
                    format_bytes(sum.total_committed),
                    lang.pick("总物理驻留 (Resident)", "Total Resident"),
                    format_bytes(sum.total_resident)
                )?;
                writeln!(
                    out,
                    "{:<24} {:>14} {:>14}",
                    lang.pick("内存分类 (Category)", "Category"),
                    lang.pick("提交 (Committed)", "Committed"),
                    lang.pick("驻留 (Resident)", "Resident")
                )?;
                writeln!(out, "{}", "-".repeat(56))?;
                for c in &sum.categories {
                    writeln!(
                        out,
                        "{:<24} {:>14} {:>14}",
                        c.category,
                        format_bytes(c.committed_bytes),
                        format_bytes(c.resident_bytes)
                    )?;
                }
                if !sum.issues.is_empty() {
                    writeln!(
                        out,
                        "\n--- {} ({}) ---",
                        lang.pick("诊断问题与风险提示", "Top Issues"),
                        sum.issues.len()
                    )?;
                    for iss in &sum.issues {
                        writeln!(out, "[{:?}] {}: {}", iss.severity, iss.title, iss.details)?;
                    }
                }
            }

            "stats" => {
                let snap = self.current()?;
                let sub = cmd
                    .positional
                    .first()
                    .map(|s| s.to_lowercase())
                    .unwrap_or_else(|| "types".to_string());
                let limit: usize = cmd
                    .get_opt("limit")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(25);
                match sub.as_str() {
                    "types" => {
                        let rows = snap.dominator.summarize_by_type(&snap.graph, &snap.raw);
                        writeln!(
                            out,
                            "{:<42} {:>8} {:>14} {:>14}",
                            lang.pick("类型名称 (Type)", "Type"),
                            lang.pick("数量", "Count"),
                            lang.pick("自身大小", "Shallow"),
                            lang.pick("保留大小", "Retained")
                        )?;
                        writeln!(out, "{}", "-".repeat(82))?;
                        for r in rows.iter().take(limit) {
                            writeln!(
                                out,
                                "{:<42} {:>8} {:>14} {:>14}",
                                truncate_str(&r.type_name, 42),
                                r.instance_count,
                                format_bytes(r.shallow_size),
                                format_bytes(r.retained_size)
                            )?;
                        }
                    }
                    "unity" => {
                        let uo = snap.unity_objects();
                        writeln!(
                            out,
                            "{:<42} {:>8} {:>14} {:>14}",
                            lang.pick("Unity 对象类型", "Unity Object Type"),
                            lang.pick("数量", "Count"),
                            "Native",
                            lang.pick("总计", "Total")
                        )?;
                        writeln!(out, "{}", "-".repeat(82))?;
                        for g in uo.iter().take(limit) {
                            writeln!(
                                out,
                                "{:<42} {:>8} {:>14} {:>14}",
                                truncate_str(&g.type_name, 42),
                                g.count,
                                format_bytes(g.native_size),
                                format_bytes(g.total_size)
                            )?;
                        }
                    }
                    "allocators" => {
                        writeln!(
                            out,
                            "{:<28} {:>14} {:>14} {:>10}",
                            lang.pick("底层分配器 (Allocator)", "Allocator"),
                            lang.pick("已用", "Used"),
                            lang.pick("预留", "Reserved"),
                            lang.pick("分配数", "Allocs")
                        )?;
                        writeln!(out, "{}", "-".repeat(70))?;
                        for a in &snap.raw.native_allocators {
                            writeln!(
                                out,
                                "{:<28} {:>14} {:>14} {:>10}",
                                a.name,
                                format_bytes(a.used_size),
                                format_bytes(a.reserved_size),
                                a.allocation_count
                            )?;
                        }
                    }
                    "labels" => {
                        writeln!(
                            out,
                            "{:<32} {:>14}",
                            lang.pick("内存标签 (Memory Label)", "Memory Label"),
                            lang.pick("大小", "Size")
                        )?;
                        writeln!(out, "{}", "-".repeat(48))?;
                        let mut labels = snap.raw.native_labels.clone();
                        labels.sort_by(|a, b| b.size.cmp(&a.size));
                        for l in labels.iter().filter(|l| l.size > 0).take(limit) {
                            writeln!(out, "{:<32} {:>14}", l.name, format_bytes(l.size))?;
                        }
                    }
                    _ => {
                        writeln!(
                            out,
                            "{}",
                            lang.pick(
                                "用法: stats [types | unity | allocators | labels] ['limit N]",
                                "Usage: stats [types | unity | allocators | labels] ['limit N]"
                            )
                        )?;
                    }
                }
            }

            "leaks" | "leakedshells" => {
                let snap = self.current()?;
                let leaks = snap.leaked_shells();
                if leaks.is_empty() {
                    writeln!(
                        out,
                        "{}",
                        lang.pick(
                            "未检测到泄漏的 UnityEngine.Object 托管壳。",
                            "No leaked managed UnityEngine.Object shells detected."
                        )
                    )?;
                } else {
                    writeln!(
                        out,
                        "{}",
                        match lang {
                            Lang::Zh => format!(
                                "检测到 {} 个 Leaked Managed Shell (m_CachedPtr == NULL 但仍被 GC 堆引用锁死):",
                                leaks.len()
                            ),
                            Lang::En => format!(
                                "Found {} Leaked Managed Shell(s) (m_CachedPtr == NULL while still reachable on GC heap):",
                                leaks.len()
                            ),
                        }
                    )?;
                    for l in &leaks {
                        writeln!(
                            out,
                            "  Node #{:<4} @ 0x{:X} | {} | Shallow: {} | Retained: {}\n    {}: {}",
                            l.node_id,
                            l.address,
                            l.managed_type,
                            format_bytes(l.shallow_size),
                            format_bytes(l.retained_size),
                            lang.pick("最短滞留引用链", "Retained by"),
                            l.shortest_retaining_path
                        )?;
                    }
                }
            }

            "duplicates" => {
                let snap = self.current()?;
                let dups = snap.potential_duplicates();
                if dups.is_empty() {
                    writeln!(
                        out,
                        "{}",
                        lang.pick(
                            "未检测到疑似重复的 Native 资产。",
                            "No potential duplicate NativeObjects detected."
                        )
                    )?;
                } else {
                    for d in &dups {
                        writeln!(
                            out,
                            "  {} \"{}\" x{} ({}: {}, {}: {}) IDs: {:?}",
                            d.native_type,
                            d.object_name,
                            d.count,
                            lang.pick("单份", "Each"),
                            format_bytes(d.each_size),
                            lang.pick("浪费内存", "Wasted"),
                            format_bytes(d.wasted_bytes),
                            d.instance_ids
                        )?;
                    }
                }
            }

            "listsegs" | "ls" => {
                let snap = self.current()?;
                writeln!(
                    out,
                    "--- {} ({}) ---",
                    lang.pick("托管堆与线程栈内存段", "Managed Heap & Stack Sections"),
                    snap.raw.heap_sections.len() + snap.raw.stack_sections.len()
                )?;
                for s in snap.raw.heap_sections.iter().chain(snap.raw.stack_sections.iter()) {
                    writeln!(
                        out,
                        "  [{:<2}] 0x{:016X} .. 0x{:016X} ({:>10}) {:?}",
                        s.index,
                        s.start_address,
                        s.end_address(),
                        format_bytes(s.size()),
                        s.kind
                    )?;
                }
                if !snap.raw.system_regions.is_empty() {
                    writeln!(
                        out,
                        "\n--- {} ({}) ---",
                        lang.pick("操作系统虚拟内存区域", "OS System Memory Regions"),
                        snap.raw.system_regions.len()
                    )?;
                    for r in snap.raw.system_regions.iter().take(30) {
                        writeln!(
                            out,
                            "  [{:<2}] 0x{:016X} ({:>10}, Resident: {:>10}) {:?} {}",
                            r.index,
                            r.address,
                            format_bytes(r.size),
                            format_bytes(r.resident),
                            r.memory_type,
                            r.name
                        )?;
                    }
                }
            }

            "dumpseg" | "ds" => {
                let snap = self.current()?;
                let addr_str = cmd.positional.first().ok_or_else(|| {
                    anyhow!(
                        "{}",
                        lang.pick(
                            "用法: dumpseg <地址表达式> [字节长度]",
                            "Usage: dumpseg <addr_expr> [byte_len]"
                        )
                    )
                })?;
                let addr = eval_u64_expr(addr_str)?;
                let len = cmd
                    .positional
                    .get(1)
                    .map(|s| eval_u64_expr(s))
                    .transpose()?
                    .unwrap_or(64) as usize;
                let Some((sec, slice)) = snap.raw.find_any_section_slice(addr) else {
                    bail!(
                        "{}",
                        match lang {
                            Lang::Zh => format!("地址 0x{addr:X} 不在任何已捕获的托管堆或线程栈内存段中"),
                            Lang::En => format!("Address 0x{addr:X} is not within any captured heap or stack section"),
                        }
                    );
                };
                let take = len.min(slice.len());
                writeln!(
                    out,
                    "Segment {:?}[{}] @ 0x{addr:016X} ({take} bytes):",
                    sec.kind, sec.index
                )?;
                let ptr_sz = snap.raw.vm_info.pointer_size as usize;
                for (row_idx, chunk) in slice[..take].chunks(16).enumerate() {
                    let cur_addr = addr + (row_idx * 16) as u64;
                    let mut hex_part = String::new();
                    let mut ascii_part = String::new();
                    for b in chunk {
                        hex_part.push_str(&format!("{b:02X} "));
                        ascii_part.push(if b.is_ascii_graphic() || *b == b' ' {
                            *b as char
                        } else {
                            '.'
                        });
                    }
                    let mut notes = Vec::new();
                    for w in chunk.chunks_exact(ptr_sz) {
                        if let Some(p) = snap.raw.read_ptr(w) {
                            if let Some(&t_idx) = snap.raw.type_info_to_index.get(&p) {
                                notes.push(format!("TypeInfo<{}>", snap.raw.managed_types[t_idx].name));
                            } else if let Some(&m_idx) = snap.graph.address_to_managed.get(&p) {
                                let nid = snap.graph.managed_to_node[m_idx];
                                notes.push(snap.graph.node_display_name(nid, &snap.raw));
                            }
                        }
                    }
                    let suffix = if notes.is_empty() {
                        String::new()
                    } else {
                        format!("  ; {}", notes.join(" | "))
                    };
                    writeln!(out, "0x{cur_addr:016X}: {hex_part:<48} |{ascii_part:<16}|{suffix}")?;
                }
            }

            "describe" => {
                let snap = self.current()?;
                let expr = cmd.positional.join(" ");
                let addr = eval_u64_expr(&expr)?;
                describe_address(snap, addr, lang, out)?;
            }

            "dumptype" | "dt" => {
                let snap = self.current()?;
                let pattern = cmd.positional.first().map(|s| s.as_str()).unwrap_or("");
                let show_fields =
                    cmd.has_flag("fields") || cmd.has_flag("recursive") || !pattern.is_empty();
                let mut matched = 0usize;
                for ty in &snap.raw.managed_types {
                    if !pattern.is_empty() && !ty.name.contains(pattern) {
                        continue;
                    }
                    matched += 1;
                    writeln!(
                        out,
                        "[Type {}] {} ({}) | Size: {}B | TypeInfo: 0x{:X} | ValueType={} Array={}",
                        ty.index,
                        ty.name,
                        ty.assembly,
                        ty.size,
                        ty.type_info_address,
                        ty.is_value_type(),
                        ty.is_array()
                    )?;
                    if show_fields {
                        for &fid in &ty.instance_field_indices {
                            let f = &snap.raw.managed_fields[fid];
                            let ft_name = snap
                                .raw
                                .managed_types
                                .get(f.type_index)
                                .map(|t| t.name.as_str())
                                .unwrap_or("?");
                            writeln!(out, "    +0x{:02X} {:<24} : {}", f.offset, f.name, ft_name)?;
                        }
                        for &fid in &ty.static_field_indices {
                            let f = &snap.raw.managed_fields[fid];
                            let ft_name = snap
                                .raw
                                .managed_types
                                .get(f.type_index)
                                .map(|t| t.name.as_str())
                                .unwrap_or("?");
                            writeln!(
                                out,
                                "    static +0x{:02X} {:<17} : {}",
                                f.offset, f.name, ft_name
                            )?;
                        }
                    }
                    if matched >= 40 {
                        writeln!(
                            out,
                            "{}",
                            lang.pick(
                                "... (已截断显示前 40 个类型，请提供更精确的过滤词)",
                                "... (truncated at 40 types; refine filter)"
                            )
                        )?;
                        break;
                    }
                }
            }

            "dumpobj" | "do" => {
                let snap = self.current()?;
                let target_arg = cmd.positional.first().ok_or_else(|| {
                    anyhow!(
                        "{}",
                        lang.pick(
                            "用法: dumpobj <0x地址 | #节点ID | po:后序索引>",
                            "Usage: dumpobj <0xAddr | #node_id | po:idx>"
                        )
                    )
                })?;
                let nid = if let Some(id) = snap.resolve_node(target_arg) {
                    id
                } else {
                    let addr = eval_u64_expr(target_arg)?;
                    snap.resolve_node(&format!("0x{addr:X}"))
                        .ok_or_else(|| anyhow!("No object found at {target_arg}"))?
                };
                match snap.graph.nodes[nid].kind {
                    NodeKind::ManagedObject { managed_index } => {
                        let details = snap.inspect_managed_object(managed_index).unwrap();
                        writeln!(
                            out,
                            "ManagedObject #{} (Postorder: {:?}) @ 0x{:X}",
                            details.node_id, details.postorder_index, details.address
                        )?;
                        writeln!(
                            out,
                            "  {}: {} ({}){}",
                            lang.pick("类型", "Type"),
                            details.type_name,
                            details.assembly,
                            if details.is_leaked_shell {
                                " [LEAKED MANAGED SHELL]"
                            } else {
                                ""
                            }
                        )?;
                        writeln!(
                            out,
                            "  Shallow Size: {} | Retained Size: {}",
                            format_bytes(details.shallow_size),
                            format_bytes(details.retained_size)
                        )?;
                        if let Some(s) = &details.string_preview {
                            writeln!(out, "  String Value: \"{s}\"")?;
                        }
                        if let Some(alen) = details.array_length {
                            writeln!(out, "  Array Length: {alen}")?;
                        }
                        for f in &details.fields {
                            writeln!(
                                out,
                                "    +0x{:02X} {:<22} ({}) = {}",
                                f.offset, f.name, f.type_name, f.value
                            )?;
                        }
                    }
                    NodeKind::NativeObject { native_index } => {
                        let n = &snap.raw.native_objects[native_index];
                        let tname = &snap.raw.native_types[n.native_type_index].name;
                        writeln!(
                            out,
                            "NativeObject #{} \"{}\" (InstanceID: {}, Type: {}) @ 0x{:X} | Size: {} | Retained: {}",
                            nid,
                            n.name,
                            n.instance_id,
                            tname,
                            n.address,
                            format_bytes(n.size),
                            format_bytes(snap.dominator.retained_sizes[nid])
                        )?;
                        if let Some(meta) = &n.metadata {
                            writeln!(out, "  Metadata: {meta:?}")?;
                        }
                    }
                    other => {
                        writeln!(
                            out,
                            "Graph Node #{nid} ({other:?}): Retained = {}",
                            format_bytes(snap.dominator.retained_sizes[nid])
                        )?;
                    }
                }
            }

            "heapdom" | "dom" => {
                let snap = self.current()?;
                let max_depth: usize = cmd
                    .get_opt("depth")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(3);
                let limit: usize = cmd
                    .get_opt("limit")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(20);
                let root_nid = if let Some(t) = cmd.positional.first() {
                    snap.resolve_node(t)
                        .ok_or_else(|| anyhow!("Cannot resolve target node '{t}'"))?
                } else {
                    snap.graph.virtual_root_id
                };

                if let Some(out_file) = cmd.get_opt("out") {
                    if out_file.ends_with(".html") {
                        fs::write(out_file, export_treemap_html(snap, max_depth.max(4)))?;
                        writeln!(
                            out,
                            "{}",
                            match lang {
                                Lang::Zh => format!("已导出交互式 HTML5 Treemap 到 '{out_file}'。"),
                                Lang::En => format!("Exported interactive HTML treemap to '{out_file}'."),
                            }
                        )?;
                    } else {
                        fs::write(
                            out_file,
                            export_dominator_dot(snap, root_nid, max_depth.max(4), 0),
                        )?;
                        writeln!(
                            out,
                            "{}",
                            match lang {
                                Lang::Zh => format!("已导出支配树 GraphViz DOT 到 '{out_file}'。"),
                                Lang::En => format!("Exported GraphViz DOT dominator tree to '{out_file}'."),
                            }
                        )?;
                    }
                }

                if let Some(rel_ctx_str) = cmd.get_opt("relativeto") {
                    let base_id: usize = rel_ctx_str.parse()?;
                    let base_snap = self
                        .contexts
                        .get(&base_id)
                        .ok_or_else(|| anyhow!("Context {base_id} is not loaded"))?;
                    let diff = compare_snapshots(base_snap, snap);
                    writeln!(
                        out,
                        "=== {} (Context {} -> Context {}) ===",
                        lang.pick(
                            "支配树保留大小对比",
                            "Dominator Retained Size Diff"
                        ),
                        base_id,
                        self.active_context
                    )?;
                    for r in diff.managed_types.iter().take(limit) {
                        writeln!(
                            out,
                            "  {:<38} Count: {:+5} | Retained Δ: {:>12} (Now: {})",
                            truncate_str(&r.type_name, 38),
                            r.delta_count,
                            format_signed_bytes(r.delta_retained),
                            format_bytes(r.retained_b)
                        )?;
                    }
                } else if cmd.has_flag("bytype") {
                    for r in snap
                        .dominator
                        .summarize_by_type(&snap.graph, &snap.raw)
                        .iter()
                        .take(limit)
                    {
                        writeln!(
                            out,
                            "  {:<40} {:>6} objs | Retained: {:>12} | Shallow: {:>12}",
                            truncate_str(&r.type_name, 40),
                            r.instance_count,
                            format_bytes(r.retained_size),
                            format_bytes(r.shallow_size)
                        )?;
                    }
                } else {
                    print_dominator_tree(snap, root_nid, 0, max_depth, limit, out)?;
                }
            }

            "backtrace" | "bt" => {
                let snap = self.current()?;
                let target_str = cmd.positional.first().ok_or_else(|| {
                    anyhow!(
                        "{}",
                        lang.pick(
                            "用法: backtrace <0x地址 | #节点ID> ['lifelines] ['groupstatics] ['depth N] ['out \"bt.dot\"]",
                            "Usage: backtrace <0xAddr | #node_id> ['lifelines] ['groupstatics] ['depth N] ['out \"bt.dot\"]"
                        )
                    )
                })?;
                let nid = snap
                    .resolve_node(target_str)
                    .ok_or_else(|| anyhow!("Could not resolve node '{target_str}'"))?;
                let depth: usize = cmd
                    .get_opt("depth")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(6);
                let group_statics = cmd.has_flag("groupstatics");
                let lifelines_only = cmd.has_flag("lifelines");

                let report = snap
                    .backtrace(nid, depth, group_statics)
                    .ok_or_else(|| anyhow!("Failed to compute backtrace for #{nid}"))?;

                if let Some(out_path) = cmd.get_opt("out") {
                    fs::write(out_path, export_backtrace_dot(&report))?;
                    writeln!(
                        out,
                        "{}",
                        match lang {
                            Lang::Zh => format!("已导出反向引用图 DOT 到 '{out_path}'。"),
                            Lang::En => format!("Wrote backtrace GraphViz DOT to '{out_path}'."),
                        }
                    )?;
                }

                writeln!(out, "=== Backtrace: #{} {} ===", nid, report.target_name)?;
                writeln!(
                    out,
                    "\n[{}]:",
                    lang.pick(
                        "Lifeline 关键支配链（切断任一环节即可释放目标）",
                        "Lifeline Dominator Chain (severing any link releases target)"
                    )
                )?;
                for (i, step) in report.lifeline_dominators.iter().enumerate() {
                    let indent = "  ".repeat(i + 1);
                    let via = step
                        .edge_to_next
                        .as_deref()
                        .map(|e| format!(" ==[{e}]==>"))
                        .unwrap_or_default();
                    writeln!(
                        out,
                        "{indent}#{} {} (Retained: {}){via}",
                        step.node_id,
                        step.node_name,
                        format_bytes(step.retained_size)
                    )?;
                }

                if !lifelines_only {
                    writeln!(
                        out,
                        "\n[{}]:",
                        lang.pick(
                            "最短根引用路径 (Root -> Target)",
                            "Shortest Root-to-Target Reference Path"
                        )
                    )?;
                    for (i, step) in report.shortest_path_from_root.iter().enumerate() {
                        let indent = "  ".repeat(i + 1);
                        let via = step
                            .edge_to_next
                            .as_deref()
                            .map(|e| format!(" --[{e}]-->"))
                            .unwrap_or_default();
                        writeln!(out, "{indent}#{} {}{via}", step.node_id, step.node_name)?;
                    }
                }
            }

            "ignorebackref" => {
                let snap = self.current_mut()?;
                if cmd.has_flag("clear") {
                    snap.clear_ignored_backrefs();
                    writeln!(
                        out,
                        "{}",
                        lang.pick(
                            "已清空全部忽略引用规则并重新计算支配树。",
                            "Cleared all ignored backrefs and recomputed dominator tree."
                        )
                    )?;
                } else if cmd.has_flag("list") || cmd.positional.is_empty() {
                    if snap.ignored_backrefs.is_empty() {
                        writeln!(
                            out,
                            "{}",
                            lang.pick(
                                "当前没有生效的忽略引用规则。",
                                "No ignored backref rules active."
                            )
                        )?;
                    } else {
                        for (i, r) in snap.ignored_backrefs.iter().enumerate() {
                            writeln!(out, "  [{i}] {r:?}")?;
                        }
                    }
                } else if cmd.positional.len() >= 2 {
                    let a = &cmd.positional[0];
                    let b = &cmd.positional[1];
                    let rule =
                        if let (Some(na), Some(nb)) = (snap.resolve_node(a), snap.resolve_node(b)) {
                            IgnoredBackref::NodePair {
                                from_node: na,
                                to_node: nb,
                            }
                        } else {
                            IgnoredBackref::FieldPattern {
                                type_contains: a.clone(),
                                field_name: b.clone(),
                            }
                        };
                    snap.add_ignored_backref(rule.clone());
                    writeln!(
                        out,
                        "{}",
                        match lang {
                            Lang::Zh => format!("已添加忽略引用规则 {:?} 并重算支配树。", rule),
                            Lang::En => format!("Added ignorebackref rule {:?} and recomputed dominators.", rule),
                        }
                    )?;
                } else {
                    writeln!(
                        out,
                        "{}",
                        lang.pick(
                            "用法: ignorebackref <类型子串|#源节点> <字段名|#目标节点> | ignorebackref 'list | ignorebackref 'clear",
                            "Usage: ignorebackref <type_substr|#from> <field_name|#to> | ignorebackref 'list | ignorebackref 'clear"
                        )
                    )?;
                }
            }

            "find" => {
                let snap = self.current()?;
                let query = cmd.positional.first().ok_or_else(|| {
                    anyhow!(
                        "{}",
                        lang.pick(
                            "用法: find \"<搜索文本>\" ['utf16] | find <0x目标指针> 'ptr",
                            "Usage: find \"<text>\" ['utf16] | find <0xPtr> 'ptr"
                        )
                    )
                })?;
                let needle: Vec<u8> = if cmd.has_flag("ptr") {
                    let addr = eval_u64_expr(query)?;
                    if snap.raw.vm_info.pointer_size == 8 {
                        addr.to_le_bytes().to_vec()
                    } else {
                        (addr as u32).to_le_bytes().to_vec()
                    }
                } else if cmd.has_flag("utf16") {
                    query
                        .encode_utf16()
                        .flat_map(|u| u.to_le_bytes())
                        .collect()
                } else {
                    query.as_bytes().to_vec()
                };
                let hits = snap.raw.find_pattern(&needle, 30);
                writeln!(
                    out,
                    "{}",
                    match lang {
                        Lang::Zh => format!("共找到 {} 处匹配:", hits.len()),
                        Lang::En => format!("Found {} match(es):", hits.len()),
                    }
                )?;
                for h in hits {
                    writeln!(
                        out,
                        "  0x{:016X} in {:?}[{}]",
                        h.address, h.section_kind, h.section_index
                    )?;
                }
            }

            "diff" => {
                let other_id: usize = if let Some(arg) = cmd.positional.first() {
                    arg.parse()?
                } else {
                    self.contexts
                        .keys()
                        .copied()
                        .find(|&k| k != self.active_context)
                        .ok_or_else(|| {
                            anyhow!(
                                "{}",
                                lang.pick(
                                    "请先在另一个 Context 加载第二份快照，然后执行 `diff <基准上下文ID>`。",
                                    "Load a second snapshot in another context first, then run `diff <other_ctx_id>`."
                                )
                            )
                        })?
                };
                let a = self
                    .contexts
                    .get(&other_id)
                    .ok_or_else(|| anyhow!("Context {other_id} not loaded"))?;
                let b = self.current()?;
                let d = compare_snapshots(a, b);
                writeln!(
                    out,
                    "=== {}: [{}] {}  ==>  [{}] {} ===",
                    lang.pick("双快照对比", "Diff"),
                    other_id,
                    d.snapshot_a_name,
                    self.active_context,
                    d.snapshot_b_name
                )?;
                writeln!(
                    out,
                    "{}: {} ({} -> {})",
                    lang.pick("总提交内存变化", "Total Committed Delta"),
                    format_signed_bytes(d.delta_committed),
                    format_bytes(d.total_committed_a),
                    format_bytes(d.total_committed_b)
                )?;
                for c in &d.categories {
                    writeln!(
                        out,
                        "  {:<24} {:>14} ({} -> {})",
                        c.category,
                        format_signed_bytes(c.delta_bytes),
                        format_bytes(c.bytes_a),
                        format_bytes(c.bytes_b)
                    )?;
                }
            }

            "exportcsv" => {
                let snap = self.current()?;
                let out_path = cmd.positional.first().ok_or_else(|| {
                    anyhow!(
                        "{}",
                        lang.pick(
                            "用法: exportcsv \"<输出路径.csv>\"",
                            "Usage: exportcsv \"<out.csv>\""
                        )
                    )
                })?;
                fs::write(out_path, export_types_csv(snap))?;
                writeln!(
                    out,
                    "{}",
                    match lang {
                        Lang::Zh => format!("已导出 CSV 报表到 '{out_path}'。"),
                        Lang::En => format!("Exported CSV report to '{out_path}'."),
                    }
                )?;
            }

            "query" | "oql" => {
                let snap = self.current()?;
                let q_str = cmd.positional.join(" ");
                let rep = unity_analysis::snap_deep::execute_snap_query(
                    snap,
                    if q_str.is_empty() { "limit:50" } else { &q_str },
                );
                crate::present::print_snap_query_report(&rep, lang, out)?;
            }

            "waste" => {
                let snap = self.current()?;
                let rep = unity_analysis::snap_deep::audit_memory_waste(snap, 25);
                crate::present::print_memory_waste_report(&rep, lang, out)?;
            }

            "memmap" | "fragmentation" => {
                let snap = self.current()?;
                let rep = unity_analysis::snap_deep::build_virtual_memory_map(snap);
                crate::present::print_virtual_memory_map(&rep, lang, out)?;
            }

            "mergedroots" => {
                let snap = self.current()?;
                let target = cmd
                    .positional
                    .first()
                    .map(|s| s.as_str())
                    .unwrap_or("Texture2D");
                let rep = unity_analysis::snap_deep::compute_merged_backtraces(snap, target, 8);
                crate::present::print_merged_backtraces(&rep, lang, out)?;
            }

            "sandwich" => {
                let sess = self.current_cpu_profile()?;
                let focus = cmd
                    .positional
                    .first()
                    .map(|s| s.as_str())
                    .unwrap_or("PlayerLoop");
                let mut filter = unity_analysis::cpu_analysis::CpuQueryFilter::default();
                if let Some(fr) = cmd.get_opt("frames") {
                    let (s, e) = unity_analysis::cpu_analysis::CpuQueryFilter::parse_frame_range(fr)?;
                    filter.frame_start = Some(s);
                    filter.frame_end = Some(e);
                }
                let sw = unity_analysis::cpu_analysis::build_sandwich_view(sess, &filter, focus);
                crate::present::print_sandwich_report(&sw, lang, out)?;
            }

            "inverted" | "cpudeep" => {
                let sess = self.current_cpu_profile()?;
                let mut filter = unity_analysis::cpu_analysis::CpuQueryFilter::default();
                if let Some(fr) = cmd.get_opt("frames") {
                    let (s, e) = unity_analysis::cpu_analysis::CpuQueryFilter::parse_frame_range(fr)?;
                    filter.frame_start = Some(s);
                    filter.frame_end = Some(e);
                }
                if let Some(th) = cmd.get_opt("thread") {
                    filter.thread_filter = Some(th.to_string());
                }
                let deep = unity_analysis::cpu_analysis::analyze_cpu_deep(sess, &filter);
                crate::present::print_deep_cpu_report(&deep, true, lang, out)?;
            }

            other => {
                return Err(anyhow!(match lang {
                        Lang::Zh => format!("未知命令 '{other}'。输入 `help` 查看命令列表，或按 <Tab> 自动补全。"),
                        Lang::En => format!("Unknown command '{other}'. Type `help` for commands or press <Tab> to autocomplete."),
                    }));
            }
        }
        Ok(true)
    }
}

fn print_help_overview(lang: Lang, bilingual: bool, out: &mut dyn Write) -> Result<()> {
    writeln!(
        out,
        "{}",
        lang.pick(
            "=== Custom Unity Memory Profiler 交互命令手册 (支持 <Tab> 智能补全) ===",
            "=== Custom Unity Memory Profiler REPL Commands (<Tab> Autocomplete Enabled) ==="
        )
    )?;
    writeln!(
        out,
        "{}",
        lang.pick(
            "语法提示: 字符串用 \"双引号\"，选项前缀用单引号 'flag (如 'lifelines, 'depth 5)，地址支持算术表达式 (0x1000 + 32)",
            "Syntax: \"double quotes\" for strings, 'apostrophe for flags (e.g. 'lifelines, 'depth 5), math expressions (0x1000 + 32)"
        )
    )?;

    for cat in CommandCategory::ALL {
        writeln!(out, "\n[{}]", cat.title(lang))?;
        for spec in COMMAND_SPECS.iter().filter(|s| s.category == cat) {
            let alias_str = if spec.aliases.is_empty() {
                String::new()
            } else {
                format!(" ({})", spec.aliases.join(", "))
            };
            let title_col = format!("{}{}", spec.name, alias_str);
            if bilingual {
                writeln!(out, "  {:<22} {}", title_col, spec.summary_zh)?;
                writeln!(out, "  {:<22} {}", "", spec.summary_en)?;
            } else {
                writeln!(out, "  {:<22} {}", title_col, spec.summary(lang))?;
            }
        }
    }

    writeln!(
        out,
        "\n{}",
        lang.pick(
            "提示: 输入 `help <命令名>` (如 `help backtrace`) 查看详细参数与示例；输入 `help 'bilingual` 对照中英文；输入 `lang en` / `lang zh` 切换语言。",
            "Tip: Run `help <cmd>` (e.g. `help backtrace`) for detailed options & examples; `help 'bilingual` for CN+EN; `lang zh` / `lang en` to switch language."
        )
    )?;
    Ok(())
}

fn print_command_help(topic: &str, lang: Lang, bilingual: bool, out: &mut dyn Write) -> Result<()> {
    let Some(spec): Option<&CommandSpec> = find_command_spec(topic) else {
        writeln!(
            out,
            "{}",
            match lang {
                Lang::Zh => format!("未找到命令 '{topic}' 的帮助文档。输入 `help` 查看所有命令。"),
                Lang::En => format!("No help found for command '{topic}'. Type `help` to list all commands."),
            }
        )?;
        return Ok(());
    };

    let aliases = if spec.aliases.is_empty() {
        "-".to_string()
    } else {
        spec.aliases.join(", ")
    };

    writeln!(
        out,
        "=== {} ({}: {}) ===",
        spec.name,
        lang.pick("别名", "Aliases"),
        aliases
    )?;

    if bilingual {
        writeln!(out, "用法 (ZH): {}", spec.usage_zh)?;
        writeln!(out, "Usage(EN): {}", spec.usage_en)?;
        writeln!(out, "\n[中文说明]\n  {}", spec.details_zh.replace('\n', "\n  "))?;
        writeln!(out, "\n[English Description]\n  {}", spec.details_en.replace('\n', "\n  "))?;
    } else {
        writeln!(out, "{}: {}", lang.pick("用法", "Usage"), spec.usage(lang))?;
        writeln!(out, "{}: {}", lang.pick("简述", "Summary"), spec.summary(lang))?;
        writeln!(
            out,
            "\n{}:\n  {}",
            lang.pick("详细说明", "Details"),
            spec.details(lang).replace('\n', "\n  ")
        )?;
    }

    if !spec.subargs.is_empty() {
        writeln!(out, "\n{}:", lang.pick("可选子参数", "Subcommands / Modes"))?;
        for sub in spec.subargs {
            if bilingual {
                writeln!(out, "  {:<14} {} / {}", sub.token, sub.desc_zh, sub.desc_en)?;
            } else {
                writeln!(out, "  {:<14} {}", sub.token, sub.desc(lang))?;
            }
        }
    }

    if !spec.flags.is_empty() {
        writeln!(out, "\n{}:", lang.pick("支持的 'flag 选项", "Options & Flags"))?;
        for fl in spec.flags {
            let sig = match fl.takes_value {
                Some(v) => format!("'{} {}", fl.name, v),
                None => format!("'{}", fl.name),
            };
            if bilingual {
                writeln!(out, "  {:<18} {} | {}", sig, fl.desc_zh, fl.desc_en)?;
            } else {
                writeln!(out, "  {:<18} {}", sig, fl.desc(lang))?;
            }
        }
    }

    if !spec.examples.is_empty() {
        writeln!(out, "\n{}:", lang.pick("示例", "Examples"))?;
        for ex in spec.examples {
            writeln!(out, "  > {ex}")?;
        }
    }
    Ok(())
}

fn describe_address(
    snap: &AnalyzedSnapshot,
    addr: u64,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    let mut matched = false;
    if let Some(&t_idx) = snap.raw.type_info_to_index.get(&addr) {
        let ty = &snap.raw.managed_types[t_idx];
        writeln!(
            out,
            "0x{addr:X} -> Managed TypeInfo `{}` ({})",
            ty.name, ty.assembly
        )?;
        matched = true;
    }
    for m in &snap.graph.managed_objects {
        if addr >= m.address && addr < m.address + m.size {
            let nid = snap.graph.managed_to_node[m.index];
            let delta = addr - m.address;
            writeln!(
                out,
                "0x{addr:X} -> ManagedObject #{} {} + 0x{delta:X} (size {}B)",
                nid,
                snap.graph.node_display_name(nid, &snap.raw),
                m.size
            )?;
            matched = true;
            break;
        }
    }
    for n in &snap.raw.native_objects {
        if addr >= n.address && addr < n.address + n.size {
            let tname = &snap.raw.native_types[n.native_type_index].name;
            writeln!(
                out,
                "0x{addr:X} -> NativeObject \"{}\" ({}, InstanceID {}) + 0x{:X}",
                n.name,
                tname,
                n.instance_id,
                addr - n.address
            )?;
            matched = true;
            break;
        }
    }
    if let Some((sec, _)) = snap.raw.find_any_section_slice(addr) {
        writeln!(
            out,
            "0x{addr:X} -> {:?}[{}] (0x{:X}..0x{:X})",
            sec.kind,
            sec.index,
            sec.start_address,
            sec.end_address()
        )?;
        matched = true;
    }
    if !matched {
        writeln!(
            out,
            "{}",
            match lang {
                Lang::Zh => format!("0x{addr:X} 不属于任何已知对象或已捕获的内存段。"),
                Lang::En => format!("0x{addr:X} does not belong to any known object or captured segment."),
            }
        )?;
    }
    Ok(())
}

fn print_dominator_tree(
    snap: &AnalyzedSnapshot,
    nid: usize,
    depth: usize,
    max_depth: usize,
    sibling_limit: usize,
    out: &mut dyn Write,
) -> Result<()> {
    let indent = "  ".repeat(depth);
    writeln!(
        out,
        "{indent}#{} {} | Retained: {} | Shallow: {} (doms: {})",
        nid,
        snap.graph.node_display_name(nid, &snap.raw),
        format_bytes(snap.dominator.retained_sizes[nid]),
        format_bytes(snap.graph.nodes[nid].shallow_size),
        snap.dominator.dominated_counts[nid]
    )?;
    if depth >= max_depth {
        return Ok(());
    }
    let children = &snap.dominator.children[nid];
    for &ch in children.iter().take(sibling_limit) {
        if snap.dominator.retained_sizes[ch] == 0 && snap.dominator.children[ch].is_empty() {
            continue;
        }
        print_dominator_tree(snap, ch, depth + 1, max_depth, sibling_limit, out)?;
    }
    if children.len() > sibling_limit {
        writeln!(
            out,
            "{}  ... ({} more dominated children)",
            indent,
            children.len() - sibling_limit
        )?;
    }
    Ok(())
}

fn split_semicolons(line: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if in_quotes && c == '\\' {
            cur.push(c);
            if let Some(next) = chars.next() {
                cur.push(next);
            }
        } else if c == '"' {
            in_quotes = !in_quotes;
            cur.push(c);
        } else if c == ';' && !in_quotes {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur);
    }
    parts
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max_chars.saturating_sub(3)).collect();
        t.push_str("...");
        t
    }
}

fn resolve_repl_endpoint(cmd: &ParsedCommand, lang: Lang, cname: &str) -> Result<TargetEndpoint> {
    anyhow::ensure!(cmd.positional.len() + ["android","ios","usb"].iter().filter(|k|cmd.has_flag(k)).count()==1,
        "请选择唯一的采集目标");
    if let Some(addr_str) = cmd.positional.first() {
        let a: std::net::SocketAddr = addr_str.parse()?;
        Ok(TargetEndpoint::Tcp(a))
    } else if cmd.has_flag("android") {
        let pkg = cmd.get_opt("android").unwrap_or_default();
        Ok(TargetEndpoint::AndroidUsb {
            serial: cmd.get_opt("serial").map(str::to_owned),
            package_or_socket: (!pkg.is_empty()).then(|| pkg.to_string()),
        })
    } else if cmd.has_flag("ios") {
        Ok(TargetEndpoint::IosUsb {
            udid: cmd.get_opt("serial").map(str::to_owned),
            remote_port: None,
        })
    } else if cmd.has_flag("usb") {
        Ok(TargetEndpoint::UsbAuto { serial: cmd.get_opt("serial").map(str::to_owned) })
    } else {
        bail!(
            "{}",
            match lang {
                Lang::Zh => format!(
                    "用法: `{cname} 'ios` | `{cname} 'usb` | `{cname} <ip>:<port>` | `{cname} 'android \"com.pkg.game\"`"
                ),
                Lang::En => format!(
                    "Usage: `{cname} 'ios` | `{cname} 'usb` | `{cname} <ip>:<port>` | `{cname} 'android \"com.pkg.game\"`"
                ),
            }
        )
    }
}

pub fn print_object_memory_report(
    omem: &ObjectMemorySnapshot,
    class_filter: Option<&str>,
    diff: Option<&ObjectMemoryDiffReport>,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    let rep = omem.analyze();
    writeln!(
        out,
        "=== Unity ObjectMemory {} [{}] ===",
        lang.pick("对象快照体检", "Snapshot Report"),
        rep.source_name
    )?;
    writeln!(
        out,
        "  {}: {}/100 | {}: {} | Unity Objects: {} ({} objs)",
        lang.pick("健康评分", "Health Score"),
        rep.health_score,
        lang.pick("总追踪内存", "Total Tracked"),
        format_bytes(rep.total_tracked_bytes),
        format_bytes(rep.unity_objects_bytes),
        rep.unity_objects_count
    )?;
    writeln!(
        out,
        "  Managed Heap: Used {} / ReservedUnused {} | Native Subsystems: {} | Executable & DLLs: {}",
        format_bytes(rep.managed_heap_used_bytes),
        format_bytes(rep.managed_heap_reserved_unused_bytes),
        format_bytes(rep.native_subsystem_bytes),
        format_bytes(rep.executable_and_dlls_bytes),
    )?;

    if !rep.recommendations.is_empty() {
        writeln!(
            out,
            "\n[★ {}]",
            lang.pick("ObjectMemory 优化建议", "Optimization Recommendations")
        )?;
        for (i, r) in rep.recommendations.iter().enumerate() {
            writeln!(
                out,
                "  {}. [{}] {}",
                i + 1,
                r.severity,
                lang.pick(&r.title_zh, &r.title_en)
            )?;
            writeln!(
                out,
                "     {}",
                lang.pick(&r.recommendation_zh, &r.recommendation_en)
            )?;
            for ev in r.evidence.iter().take(3) {
                writeln!(out, "     - {ev}")?;
            }
        }
    }

    if let Some(d) = diff {
        writeln!(
            out,
            "\n[{} vs {}] Total Δ: {} | Unity Objects Δ: {} | Managed Used Δ: {}",
            lang.pick("增量对比", "Diff"),
            d.base_name,
            format_signed_bytes(d.delta_total_tracked),
            format_signed_bytes(d.delta_unity_objects),
            format_signed_bytes(d.delta_managed_used)
        )?;
        for cd in d.class_diffs.iter().take(12) {
            writeln!(
                out,
                "  {:<28} {:>6} -> {:<6} ({:+5}) | {:>14}",
                cd.class_name,
                cd.count_a,
                cd.count_b,
                cd.delta_count,
                format_signed_bytes(cd.delta_bytes)
            )?;
        }
    }

    writeln!(
        out,
        "\n[{}]",
        lang.pick("按驻留原因分布 (LoadedObjectReason)", "Breakdown by LoadedObjectReason")
    )?;
    for r in &rep.reason_breakdown {
        writeln!(
            out,
            "  {:<36} {:>7} objs | {:>12} | {}",
            r.reason,
            r.count,
            format_bytes(r.total_bytes),
            r.description_zh
        )?;
    }

    let fl = class_filter.map(|s| s.to_lowercase());
    writeln!(
        out,
        "\n[{}]",
        lang.pick("Unity 对象类型 Top 排行", "Top Unity Object Classes")
    )?;
    writeln!(
        out,
        "  {:<28} {:>8} {:>14} {:>14} {:>16}",
        "Class", "Count", "Total", "Max Single", "MarkedDontSave"
    )?;
    writeln!(out, "  {}", "-".repeat(84))?;
    for g in rep
        .class_groups
        .iter()
        .filter(|g| {
            fl.as_ref().is_none_or(|f| {
                g.class_name.to_lowercase().contains(f)
                    || g.top_objects
                        .iter()
                        .any(|o| o.name.to_lowercase().contains(f))
            })
        })
        .take(20)
    {
        writeln!(
            out,
            "  {:<28} {:>8} {:>14} {:>14} {:>6} ({})",
            truncate_str(&g.class_name, 28),
            g.count,
            format_bytes(g.total_bytes),
            format_bytes(g.max_bytes),
            g.dont_save_count,
            format_bytes(g.dont_save_bytes)
        )?;
    }

    writeln!(
        out,
        "\n[{}]",
        lang.pick("最大单体 Unity 对象 (可用 `objrefs #序号` 查引用链)", "Largest Unity Objects (`objrefs #idx` for retainers)")
    )?;
    for o in rep
        .top_unity_objects
        .iter()
        .filter(|o| {
            fl.as_ref().is_none_or(|f| {
                o.class_name.to_lowercase().contains(f) || o.name.to_lowercase().contains(f)
            })
        })
        .take(15)
    {
        writeln!(
            out,
            "  #{:<5} {:<18} {:<32} {:>11} | {:<20} | refs_in={}",
            o.index,
            truncate_str(&o.class_name, 18),
            truncate_str(&o.name, 32),
            format_bytes(o.bytes),
            truncate_str(&o.reason, 20),
            o.referenced_by_count
        )?;
    }
    Ok(())
}

pub fn print_object_refs(
    omem: &ObjectMemorySnapshot,
    query: &str,
    max_depth: usize,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    let idx = omem.find_entry(query).ok_or_else(|| {
        anyhow!(
            "{} '{query}'",
            lang.pick("在 ObjectMemory 中未找到匹配对象:", "No matching entry in ObjectMemory:")
        )
    })?;
    let e = &omem.entries[idx];
    writeln!(
        out,
        "=== Object #{} (InstanceID={}): {} \"{}\" | {} | {} ===",
        e.index,
        e.instance_id,
        e.class_name,
        e.name,
        format_bytes(e.byte_size()),
        e.reason.label()
    )?;

    let paths = omem.find_retention_paths(idx, max_depth, 8);
    writeln!(
        out,
        "\n[{}] ({} direct referencers):",
        lang.pick("向上保留链 (Referenced By)", "Referenced By Chains"),
        omem.incoming_refs[idx].len()
    )?;
    if paths.is_empty() {
        writeln!(
            out,
            "  {}",
            lang.pick(
                "(无托管或对象入边 — 由引擎内部 / Native 代码 / DontSave 直接持有)",
                "(No incoming object/GC edges — held directly by Engine / Native code / DontSave)"
            )
        )?;
    } else {
        for (pi, p) in paths.iter().enumerate() {
            writeln!(out, "  Chain #{}:", pi + 1)?;
            for (hop, &nid) in p.iter().enumerate() {
                writeln!(
                    out,
                    "    {}#{} {}",
                    "  ".repeat(hop),
                    nid,
                    omem.format_entry_short(nid)
                )?;
            }
        }
    }

    let outgoing = &omem.outgoing_refs[idx];
    if !outgoing.is_empty() {
        writeln!(
            out,
            "\n[{}] ({}):",
            lang.pick("向下引用目标 (References)", "Outgoing References"),
            outgoing.len()
        )?;
        for &ch in outgoing.iter().take(15) {
            writeln!(out, "  -> #{} {}", ch, omem.format_entry_short(ch))?;
        }
    }
    Ok(())
}

pub fn print_cpu_profile_report(
    session: &CpuProfileSession,
    top_n: usize,
    include_calltree: bool,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    let rep = session.analyze(top_n);
    writeln!(
        out,
        "=== Unity CPU / Frame Profiler {} [{}] ===",
        lang.pick("性能诊断报告", "Performance Report"),
        rep.source_name
    )?;
    writeln!(
        out,
        "  Unity: {} | Platform: {} | Frames: {} ({:.1} ms total) | Health: {}/100",
        rep.unity_version.as_deref().unwrap_or("Unknown"),
        rep.platform,
        rep.frame_count,
        rep.total_duration_ms,
        rep.health_score
    )?;
    writeln!(
        out,
        "  FPS: {:.1} | Avg: {:.2} ms | P50: {:.2} ms | P90: {:.2} ms | P95: {:.2} ms | P99: {:.2} ms | Max: #{maxf} ({:.2} ms)",
        rep.avg_fps,
        rep.avg_frame_ms,
        rep.p50_frame_ms,
        rep.p90_frame_ms,
        rep.p95_frame_ms,
        rep.p99_frame_ms,
        rep.max_frame_ms,
        maxf = rep.max_frame_index
    )?;
    writeln!(
        out,
        "  Main Thread: {:.2} ms busy / {:.2} ms wait | Render Thread: {:.2} ms busy | GC.Alloc: {}/frame ({} total)",
        rep.avg_main_thread_busy_ms,
        rep.avg_main_thread_wait_ms,
        rep.avg_render_thread_busy_ms,
        format_bytes(rep.avg_gc_alloc_bytes_per_frame),
        format_bytes(rep.total_gc_alloc_bytes)
    )?;
    writeln!(
        out,
        "  ★ {}: {}",
        lang.pick("瓶颈定性", "Bottleneck"),
        lang.pick(&rep.bottleneck_summary_zh, &rep.bottleneck_summary_en)
    )?;

    if !rep.recommendations.is_empty() {
        writeln!(
            out,
            "\n[★ {}]",
            lang.pick("CPU 性能优化行动建议", "CPU Optimization Recommendations")
        )?;
        for (i, r) in rep.recommendations.iter().enumerate() {
            writeln!(
                out,
                "  {}. [{}] {}",
                i + 1,
                r.severity,
                lang.pick(&r.title_zh, &r.title_en)
            )?;
            writeln!(
                out,
                "     {}",
                lang.pick(&r.recommendation_zh, &r.recommendation_en)
            )?;
            for ev in r.evidence.iter().take(3) {
                writeln!(out, "     - {ev}")?;
            }
        }
    }

    writeln!(
        out,
        "\n[{}]",
        lang.pick("Top CPU 自耗时热点 (已剔除空闲等待)", "Top CPU Markers by Self Time (Excl. Idle/Wait)")
    )?;
    writeln!(
        out,
        "  {:<40} {:<12} {:>10} {:>10} {:>9} {:>9} {:>10}",
        "Marker", "Category", "Self ms/f", "Tot ms/f", "Calls/f", "Max ms", "GC.Alloc"
    )?;
    writeln!(out, "  {}", "-".repeat(106))?;
    for m in rep.hot_markers_by_self.iter().take(top_n) {
        writeln!(
            out,
            "  {:<40} {:<12} {:>10.3} {:>10.3} {:>9.1} {:>9.2} {:>10}",
            truncate_str(&m.marker_name, 40),
            truncate_str(&m.category_name, 12),
            m.avg_self_ms_per_frame,
            m.avg_total_ms_per_frame,
            m.calls_per_frame,
            m.max_single_call_ms,
            format_bytes(m.gc_alloc_bytes)
        )?;
    }

    if !rep.worst_frames.is_empty() {
        writeln!(
            out,
            "\n[{}]",
            lang.pick("最慢卡顿尖峰帧 (Worst Spike Frames)", "Worst Spike Frames")
        )?;
        for w in rep.worst_frames.iter().take(5) {
            writeln!(
                out,
                "  Frame #{:<6} {:>7.2} ms (Main {:.2} ms, Render {:.2} ms, GC {}) | Dominant: {}",
                w.frame_index,
                w.frame_ms,
                w.main_busy_ms,
                w.render_busy_ms,
                format_bytes(w.gc_alloc_bytes),
                w.dominant_marker
            )?;
        }
    }

    if include_calltree && !rep.main_thread_call_tree.is_empty() {
        writeln!(
            out,
            "\n[{}]",
            lang.pick("主线程分层调用树 (Main Thread Call Tree)", "Main Thread Call Tree")
        )?;
        for c in rep.main_thread_call_tree.iter().take(top_n) {
            writeln!(
                out,
                "  {:<56} {:>8.3} ms/f | Self: {:>7.2} ms | Calls: {:>5}",
                truncate_str(&c.path, 56),
                c.avg_frame_ms,
                c.self_ms,
                c.calls
            )?;
        }
    }
    Ok(())
}

pub fn print_post_load_hint(
    snap: &AnalyzedSnapshot,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    let adv = snap.advise(None);
    if adv.actions.is_empty() {
        writeln!(
            out,
            "{}",
            match lang {
                Lang::Zh => format!("  ✓ 内存健康评分: {}/100 ({})", adv.health_score, adv.grade),
                Lang::En => format!("  ✓ Health Score: {}/100 ({})", adv.health_score, adv.grade),
            }
        )?;
    } else {
        writeln!(
            out,
            "{}",
            match lang {
                Lang::Zh => format!(
                    "  💡 智能诊断: 健康分 {}/100，发现 {} 项优化空间（预计可省 {}）！输入 `advise` 查看优化方案，输入 `advise 1` 一键下钻首优问题，或输入 `guide` 查看排查方法论。",
                    adv.health_score,
                    adv.actions.len(),
                    format_bytes(adv.total_estimated_savings_bytes)
                ),
                Lang::En => format!(
                    "  💡 Advisor: Health {}/100 — found {} optimization(s) (~{} recoverable)! Run `advise` for the action plan, `advise 1` to drill down, or `guide` for the playbook.",
                    adv.health_score,
                    adv.actions.len(),
                    format_bytes(adv.total_estimated_savings_bytes)
                ),
            }
        )?;
    }
    Ok(())
}

pub fn print_advisor_report(
    report: &unity_analysis::advisor::OptimizationReport,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    writeln!(
        out,
        "================================================================================"
    )?;
    writeln!(
        out,
        "  {}  |  {}: {}/100 [{}]",
        lang.pick(
            "Unity 内存健康诊断与优化行动报告",
            "Unity Memory Diagnosis & Optimization Plan"
        ),
        lang.pick("健康评分", "Health Score"),
        report.health_score,
        report.grade
    )?;
    writeln!(
        out,
        "  {}: {}  |  {}: {} ({:.1}%)",
        lang.pick("总提交内存", "Committed"),
        format_bytes(report.total_committed_bytes),
        lang.pick("预计可释放/节省空间", "Est. Potential Savings"),
        format_bytes(report.total_estimated_savings_bytes),
        report.savings_ratio_percent
    )?;
    writeln!(
        out,
        "================================================================================"
    )?;
    writeln!(
        out,
        "{}\n",
        lang.pick(&report.executive_summary_zh, &report.executive_summary_en)
    )?;

    for act in &report.actions {
        print_single_advice_card(act, lang, out)?;
        writeln!(out)?;
    }

    if !report.actions.is_empty() {
        writeln!(
            out,
            "{}",
            lang.pick(
                "👉 下一步操作: 输入 `advise 1` (或按 `advise <Tab>` 选择问题编号) 可自动执行对应根因追踪命令；输入 `advise 'out \"report.html\"` 导出网页版诊断书。",
                "👉 Next Step: Run `advise 1` (or `advise <Tab>`) to auto-run root-cause drill-down commands, or `advise 'out \"report.html\"` for a visual HTML report."
            )
        )?;
    }
    Ok(())
}

pub fn print_single_advice_card(
    act: &unity_analysis::advisor::OptimizationAction,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    let badge = match lang {
        Lang::Zh => act.priority.badge(),
        Lang::En => act.priority.badge_en(),
    };
    let title = lang.pick(&act.title_zh, &act.title_en);
    writeln!(
        out,
        "┌─ [#{id} | {badge}] {title}  ({save_lbl}: {save})",
        id = act.id,
        save_lbl = lang.pick("预计收益", "Est. Save"),
        save = format_bytes(act.estimated_savings_bytes)
    )?;
    writeln!(
        out,
        "│  [{}] {}",
        lang.pick("原因剖析", "Why"),
        lang.pick(&act.summary_zh, &act.summary_en)
    )?;
    if !act.evidence.is_empty() {
        writeln!(
            out,
            "│  [{}]:",
            lang.pick("定位证据 (罪魁祸首对象)", "Culprit Evidence")
        )?;
        for ev in &act.evidence {
            writeln!(out, "│    • {ev}")?;
        }
    }
    let steps = match lang {
        Lang::Zh => &act.fix_steps_zh,
        Lang::En => &act.fix_steps_en,
    };
    writeln!(
        out,
        "│  [{}]:",
        lang.pick("Unity 落地修复方案", "How to Fix in Unity")
    )?;
    for (idx, st) in steps.iter().enumerate() {
        writeln!(out, "│    {}. {st}", idx + 1)?;
    }
    if !act.drilldown_commands.is_empty() {
        writeln!(
            out,
            "└─ [{}]: `{}`  ({}: `advise {}`)",
            lang.pick("继续深挖命令", "Drill-down"),
            act.drilldown_commands.join("  |  "),
            lang.pick("一键执行", "Auto-run"),
            act.id
        )?;
    }
    Ok(())
}

fn print_optimization_guide(
    topic: &str,
    snap: Option<&AnalyzedSnapshot>,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    let sample_leak_cmd = snap
        .and_then(|s| s.leaked_shells().first().map(|l| format!("backtrace #{} 'lifelines", l.node_id)))
        .unwrap_or_else(|| "backtrace <泄漏节点ID> 'lifelines".to_string());

    match lang {
        Lang::Zh => {
            writeln!(
                out,
                "=== Unity 内存高效分析与优化实战指南 (SOP 五步法) ==="
            )?;
            if topic == "all" || topic == "1" {
                writeln!(
                    out,
                    "\n【第 1 步：一键体检定大盘（先看收益最高的问题，不盲目翻对象表）】\n  • 执行 `advise`：直接拿到 0~100 健康分和按节省 MB 排序的 P0/P1 清单。\n  • 执行 `summary`：看清大头在 Graphics（贴图/网格/RT）、Native 还是 Managed（C# GC 堆），同时对照明细中的 Committed（虚拟提交）与 Resident（真实物理页占用，决定 OOM 强退风险）。"
                )?;
            }
            if topic == "all" || topic == "leaks" {
                writeln!(
                    out,
                    "\n【第 2 步：抓“假死”泄漏壳与引用链（解决切场景内存不降）】\n  • 痛点：Unity `Destroy(go)` 只销毁了 C++ 对象，若 C# 静态事件/单例 List 没移除引用，这个失效壳（`m_CachedPtr == 0`）会把它身上挂的所有 `byte[]`、配置、子引用全部锁死在 GC 堆！\n  • 实操：\n    1) `leaks`                -> 列出所有悬空壳及它们各自锁死的 Retained Size（保留内存）\n    2) `{sample_leak_cmd}` -> 查看【Lifeline 支配瓶颈链】，链上最后一个业务字段就是必须置 null/反注册的地方！\n    3) `ignorebackref \"类名\" \"字段名\"` -> 在分析器里模拟把该字段置空，再次 `leaks` 验证是否彻底释放！"
                )?;
            }
            if topic == "all" || topic == "assets" {
                writeln!(
                    out,
                    "\n【第 3 步：砍大头 Native 资产（贴图/网格往往占总内存 60%+，投入产出比最高）】\n  • 查重复加载：`duplicates` -> 同名同尺寸出现 >=2 份，90% 是未抽公共 AssetBundle 或误用 `renderer.material`。\n  • 砍双倍内存：在 `advise` 中检查 `Read/Write Enabled` 告警 -> 关掉 Inspector 的 Read/Write 立省 50% CPU 内存副本。\n  • 压贴图格式：`stats unity` 找到最大 `Texture2D`，检查是否为未压缩 `RGBA32`，移动端统一改为 `ASTC 6x6/4x4`（省 75%+）。"
                )?;
            }
            if topic == "all" || topic == "gc" {
                writeln!(
                    out,
                    "\n【第 4 步：治 C# 托管堆大户与 Boehm GC 碎片】\n  • 找谁独占了托管内存：不要只看 Shallow Size（`byte[]` 永远排第一但不知道是谁持有的），要执行 `heapdom 'depth 3` 看 **Retained Size**！谁在支配树顶层，谁就是真正的内存源头（通常是 `Static<某Manager>`）。\n  • 治 GC Reserved 虚高：Boehm GC 不整理碎片。大块临时 `byte[]` 改用 `ArrayPool<byte>.Shared`，`List/Dictionary` 预设初始 `capacity`。"
                )?;
            }
            if topic == "all" || topic == "diff" {
                writeln!(
                    out,
                    "\n【第 5 步：A/B 双快照回归法（抓隐蔽慢性泄漏的黄金标准）】\n  • 方法：进副本前抓快照 A -> 进出副本 3 次并触发 `GC.Collect` + `UnloadUnusedAssets` 后抓快照 B。\n  • 实操：`load \"A.snap\"; load \"B.snap\"; advise 'relativeto 0`（或 `heapdom 'relativeto 0`），所有 Retained Δ > 0 的净增长类型即为泄漏点！"
                )?;
            }
        }
        Lang::En => {
            writeln!(
                out,
                "=== Practical 5-Step Unity Memory Analysis & Optimization Playbook ==="
            )?;
            if topic == "all" || topic == "1" {
                writeln!(
                    out,
                    "\n[Step 1: Automated Triage First]\n  • Run `advise` to get a ranked P0–P3 list sorted by estimated MB saved.\n  • Run `summary` to see whether Graphics, Native, or Managed dominates Resident RAM (which drives OS OOM kills)."
                )?;
            }
            if topic == "all" || topic == "leaks" {
                writeln!(
                    out,
                    "\n[Step 2: Hunt Leaked Managed Shells]\n  • Why: `Object.Destroy` frees the C++ side (`m_CachedPtr == 0`), but lingering C# static events/lists keep the managed shell and all its arrays alive!\n  • Commands:\n    1) `leaks` -> find dead shells ranked by Retained Size\n    2) `{sample_leak_cmd}` -> inspect the Lifeline chain to find the exact C# field to null/unsubscribe\n    3) `ignorebackref \"ClassName\" \"FieldName\"` -> virtually sever the reference and verify release!"
                )?;
            }
            if topic == "all" || topic == "assets" {
                writeln!(
                    out,
                    "\n[Step 3: Cut Heavy Native Assets (Highest ROI)]\n  • Run `duplicates` to catch assets duplicated across AssetBundles or cloned via `.material`/`.mesh`.\n  • Disable `Read/Write Enabled` on Textures/Meshes flagged by `advise` to eliminate duplicate CPU RAM copies.\n  • Convert large `RGBA32` textures to `ASTC 6x6` / `BC7` (~75% reduction)."
                )?;
            }
            if topic == "all" || topic == "gc" {
                writeln!(
                    out,
                    "\n[Step 4: Dominator Tree & Boehm GC Fragmentation]\n  • Look at **Retained Size** (`heapdom 'depth 3`), not just Shallow Size—find which `Static<Manager>` owns the `byte[]` / `String` arrays.\n  • Pool temporary buffers via `ArrayPool<byte>.Shared` and pre-size `List<T>(capacity)`."
                )?;
            }
            if topic == "all" || topic == "diff" {
                writeln!(
                    out,
                    "\n[Step 5: Symmetrical A/B Snapshot Diff]\n  • Capture Snapshot A in Lobby -> enter/exit gameplay -> capture Snapshot B in Lobby.\n  • Run `load \"A.snap\"; load \"B.snap\"; advise 'relativeto 0` to isolate net-growing types."
                )?;
            }
        }
    }
    Ok(())
}

pub fn run_interactive_repl(engine: &mut ReplEngine) -> Result<()> {
    let mut editor = SmartEditor::new();
    let shared_state = Arc::new(RwLock::new(CompletionState::default()));
    let completer = ReplCompleter::new(Arc::clone(&shared_state));

    println!(
        "{}",
        engine.lang.pick(
            concat!("Custom Unity Memory Profiler 交互终端 v",env!("CARGO_PKG_VERSION"),"\n  • 快速开始: 输入 `advise` 自动体检并给出优化方案 | 输入 `advise 1` 一键下钻根因 | 输入 `guide` 查看五步排查方法论\n  • 智能补全: <Tab>/<Shift+Tab>/↑↓ 循环切换候选 | Enter/→/空格 选定并可继续按 <Tab> 向后补全 | `lang en` 切换英文"),
            concat!("Custom Unity Memory Profiler REPL v",env!("CARGO_PKG_VERSION"),"\n  • Quick Start: Run `advise` for ranked fixes | `advise 1` to auto-drill down | `guide` for the 5-step playbook\n  • Smart Tab: <Tab>/<Shift+Tab>/↑↓ cycle candidates | Enter/→/Space confirm & press <Tab> for next arg | `lang zh` for Chinese"))
    );
    if let Some(snap) = engine.contexts.get(&engine.active_context) {
        let _ = print_post_load_hint(snap, engine.lang, &mut std::io::stdout());
    }

    loop {
        {
            let mut st = shared_state.write().unwrap();
            st.sync_from_snapshot(engine.lang, engine.active_context, &engine.contexts);
        }
        let prompt = format!("[ctx {}|{}]> ", engine.active_context, engine.lang.code());
        match editor.readline(&prompt, &completer)? {
            ReadOutcome::Submitted(line) => {
                let mut stdout = std::io::stdout();
                match engine.execute_line(&line, &mut stdout) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(err) => {
                        eprintln!("{}: {err}", engine.lang.pick("错误", "Error"));
                    }
                }
            }
            ReadOutcome::Interrupted => {}
            ReadOutcome::Eof => break,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repl_bilingual_lang_system_and_commands() {
        assert_eq!(eval_u64_expr("0x1000_0100 + 32 * 2").unwrap(), 0x1000_0140);
        let parsed =
            ParsedCommand::parse(r#"backtrace 0x10000500 'lifelines 'depth 5 'out "leak.dot""#)
                .unwrap()
                .unwrap();
        assert_eq!(parsed.name, "backtrace");
        assert!(parsed.has_flag("lifelines"));
        assert_eq!(parsed.get_opt("depth"), Some("5"));
        assert_eq!(parsed.get_opt("out"), Some("leak.dot"));

        let mut engine = ReplEngine::with_lang(Lang::Zh);

        // Test Chinese help + command detail
        let mut zh_out = Vec::new();
        engine
            .execute_line("help backtrace", &mut zh_out)
            .expect("zh help");
        let zh_text = String::from_utf8(zh_out).unwrap();
        assert!(zh_text.contains("反向追踪"));
        assert!(zh_text.contains("'lifelines"));

        // Test switching to English via `lang en`
        let mut en_out = Vec::new();
        engine
            .execute_line("lang en; help backtrace", &mut en_out)
            .expect("en help");
        assert_eq!(engine.lang, Lang::En);
        let en_text = String::from_utf8(en_out).unwrap();
        assert!(en_text.contains("Trace how an object"));

        // Test side-by-side bilingual help via `help heapdom 'bilingual`
        let mut bi_out = Vec::new();
        engine
            .execute_line("help heapdom 'bilingual", &mut bi_out)
            .expect("bilingual help");
        let bi_text = String::from_utf8(bi_out).unwrap();
        assert!(bi_text.contains("[中文说明]"));
        assert!(bi_text.contains("[English Description]"));

        // Test `lang toggle` back to Zh and full analysis pipeline
        let mut out = Vec::new();
        engine
            .execute_line(
                "lang toggle; load 'synthetic; load 'synthetic 'b; contexts; diff 0; leaks; dumpobj 0x10000500; dumpseg 0x10000100 32; describe 0x10000110; find \"DragonKnight\" 'utf16",
                &mut out,
            )
            .expect("execute REPL batch");
        assert_eq!(engine.lang, Lang::Zh);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("StarArenaRPG"));
        assert!(text.contains("Leaked Managed Shell"));
        assert!(text.contains("Destroyed_Goblin_LeakedShell"));

        // Verify `advise` + `advise 1` auto drill-down + `guide` + `help capture`
        let mut adv_out = Vec::new();
        engine
            .execute_line("advise; advise 1; guide leaks; help capture", &mut adv_out)
            .expect("execute advise & guide");
        let adv_text = String::from_utf8(adv_out).unwrap();
        assert!(adv_text.contains("健康评分"));
        assert!(adv_text.contains("Unity 落地修复方案"));
        assert!(adv_text.contains("Auto Drill-Down"));
        assert!(adv_text.contains("SOP 五步法"));
        assert!(adv_text.contains("GeneralConnection"));

        // Verify end-to-end zero-script Unity GeneralConnection stream -> AnalyzedSnapshot -> Advisor
        let raw_snap = build_synthetic_unity_snapshot(true);
        let wire_stream =
            profiler_transport::encode_snap_to_unity_stream(&raw_snap).expect("encode Mode-0 stream");
        let mut wire_packets = Vec::new();
        let begin_guid =
            profiler_transport::string_to_unity_guid(profiler_transport::UNITY_GUID_SNAPSHOT_DATA_BEGIN).unwrap();
        let chunk_guid =
            profiler_transport::string_to_unity_guid(profiler_transport::UNITY_GUID_SNAPSHOT_DATA_CHUNK).unwrap();
        let end_guid =
            profiler_transport::string_to_unity_guid(profiler_transport::UNITY_GUID_SNAPSHOT_DATA_END).unwrap();
        profiler_transport::write_general_connection_message(&mut wire_packets, &begin_guid, &[]).unwrap();
        for ch in wire_stream.chunks(1024) {
            profiler_transport::write_general_connection_message(&mut wire_packets, &chunk_guid, ch)
                .unwrap();
        }
        profiler_transport::write_general_connection_message(&mut wire_packets, &end_guid, &[]).unwrap();

        struct MemDuplex(std::io::Cursor<Vec<u8>>, Vec<u8>);
        impl std::io::Read for MemDuplex {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                self.0.read(b)
            }
        }
        impl std::io::Write for MemDuplex {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.1.extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut md = MemDuplex(std::io::Cursor::new(wire_packets), Vec::new());
        let captured_bytes = profiler_transport::capture_via_native_unity_player(
            &mut md,
            &profiler_transport::CaptureOptions::default(),
            &mut |_, _, _| {},
        )
        .expect("capture native stream");
        let analyzed =
            AnalyzedSnapshot::from_bytes("adb://Unity-com.studio.stararena", captured_bytes)
                .expect("analyze native-captured .snap");
        assert_eq!(analyzed.leaked_shells().len(), 1);
        assert_eq!(analyzed.potential_duplicates().len(), 1);
        assert!(!analyzed.advise(None).actions.is_empty());

        // Verify new ObjectMemory & CPU Profiler REPL commands end-to-end!
        let mut suite_out = Vec::new();
        engine
            .execute_line(
                "objload 'synthetic; objload 'synthetic 'b; objadvise 'relativeto 0; objrefs #0; cpuload 'synthetic; cpuadvise; hotspots 'tree; hotspots 'gc",
                &mut suite_out,
            )
            .expect("execute ObjectMemory & CPU Profiler REPL workflow");
        let suite_text = String::from_utf8(suite_out).unwrap();
        assert!(suite_text.contains("UI_MainAtlas_2048"));
        assert!(suite_text.contains("GCHandle -> Game.UIManager.s_Instance"));
        assert!(suite_text.contains("TMP_Text.GenerateTextMesh"));
        assert!(suite_text.contains("Update.ScriptRunBehaviourUpdate"));
    }
}

#[test]
fn escaped_quotes_android_and_address_limits() {
    let parts = split_semicolons(r#"query "a\";b"; summary"#);
    assert_eq!(parts.len(), 2);
    let cmd = ParsedCommand::parse("capture 'android").unwrap().unwrap();
    assert!(matches!(resolve_repl_endpoint(&cmd, Lang::En, "capture").unwrap(),
        TargetEndpoint::AndroidUsb { package_or_socket: None, .. }));
    assert!(eval_u64_expr("18446744073709551616").is_err());
    assert!(eval_u64_expr("18446744073709551616 * 18446744073709551616").is_err());
}

#[test]
fn repl_omem_blocks_before_connecting() -> Result<()> {
    let dir=std::env::temp_dir().join(format!("up-repl-policy-{}",std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let listener=std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let addr=listener.local_addr()?;
    std::fs::write(dir.join("omem-blocked-targets.json"), format!(r#"{{"tcp:{addr}":"blocked fixture"}}"#))?;
    let mut engine=ReplEngine::new();
    let cmd=format!("ocap {addr} 'data-dir \"{}\"",dir.display());
    assert!(engine.execute_line(&cmd,&mut Vec::new()).unwrap_err().to_string().contains("blocked fixture"));
    assert_eq!(listener.accept().unwrap_err().kind(),std::io::ErrorKind::WouldBlock);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
