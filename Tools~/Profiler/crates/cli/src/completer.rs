use crate::i18n::{
    find_command_spec, ArgCompletionKind, CommandSpec, Lang, COMMAND_SPECS,
};
use std::fs;
use std::path::Path;
use std::sync::{Arc, RwLock};
use unity_analysis::unity_views::format_bytes;
use unity_analysis::AnalyzedSnapshot;

/// A smart completion candidate supporting interactive menu switching and forward continuation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmartCandidate {
    /// Formatted label shown in the interactive popup menu (includes localized description).
    pub display: String,
    /// Exact replacement text inserted at `replace_start..cursor_pos`.
    pub replacement: String,
    /// True when selecting this candidate stays inside the same token (e.g. a directory `"samples/`),
    /// rather than advancing to the next space-separated argument.
    pub continues_within_token: bool,
}

/// Dynamic snapshot metadata synchronized from `ReplEngine` before every prompt so `<Tab>` can complete
/// live Context IDs, C# Type names, C# Field names, Leaked Shell addresses, Strings, and Dominator nodes!
#[derive(Clone, Debug, Default)]
pub struct CompletionState {
    pub lang: Lang,
    pub active_context: usize,
    /// `(context_id, source_name)`
    pub contexts: Vec<(usize, String)>,
    /// `(type_name, field_names)` from the active snapshot
    pub managed_types: Vec<(String, Vec<String>)>,
    /// `(addr_hex, node_ref, description)` prioritized by Leaked Shells & Top Dominators
    pub notable_objects: Vec<(String, String, String)>,
    /// `(addr_hex, section_desc)` for `dumpseg` / `describe`
    pub segment_addresses: Vec<(String, String)>,
    /// Sample string literals from the heap for `find`
    pub sample_strings: Vec<String>,
    /// `(issue_id_str, zh_display, en_display)` for `advise <Tab>`
    pub advice_items: Vec<(String, String, String)>,
}

impl CompletionState {
    pub fn sync_from_snapshot(
        &mut self,
        lang: Lang,
        active_context: usize,
        contexts: &std::collections::BTreeMap<usize, AnalyzedSnapshot>,
    ) {
        self.lang = lang;
        self.active_context = active_context;
        self.contexts = contexts
            .iter()
            .map(|(&id, s)| (id, s.raw.source_name.clone()))
            .collect();

        self.managed_types.clear();
        self.notable_objects.clear();
        self.segment_addresses.clear();
        self.sample_strings.clear();
        self.advice_items.clear();

        let Some(snap) = contexts.get(&active_context) else {
            return;
        };

        // 0. Precompute Optimization Advisor items so `advise <Tab>` lists every issue & savings!
        let baseline = contexts
            .iter()
            .find(|(&k, _)| k != active_context)
            .map(|(_, v)| v);
        let report = snap.advise(baseline);
        for act in &report.actions {
            self.advice_items.push((
                act.id.to_string(),
                format!("[{}] {}", act.priority.badge(), act.title_zh),
                format!("[{}] {}", act.priority.badge_en(), act.title_en),
            ));
        }

        // 1. Collect C# types and their instance + static field names
        for ty in &snap.raw.managed_types {
            let mut fields = Vec::new();
            for &fid in ty
                .instance_field_indices
                .iter()
                .chain(ty.static_field_indices.iter())
            {
                let fname = &snap.raw.managed_fields[fid].name;
                if !fields.contains(fname) {
                    fields.push(fname.clone());
                }
            }
            self.managed_types.push((ty.name.clone(), fields));
        }

        // 2. Collect Leaked Shells first, then Top Dominators
        for leak in snap.leaked_shells().into_iter().take(20) {
            self.notable_objects.push((
                format!("0x{:X}", leak.address),
                format!("#{}", leak.node_id),
                format!(
                    "[LEAK] {} ({})",
                    leak.managed_type,
                    format_bytes(leak.retained_size)
                ),
            ));
        }

        for dom in snap.dominator.top_dominators(&snap.graph, &snap.raw, 30) {
            let node_tok = format!("#{}", dom.node_id);
            if self.notable_objects.iter().any(|(_, n, _)| n == &node_tok) {
                continue;
            }
            let addr_tok = snap
                .managed_index_for_node(dom.node_id)
                .map(|m_idx| format!("0x{:X}", snap.graph.managed_objects[m_idx].address))
                .unwrap_or_else(|| node_tok.clone());
            self.notable_objects.push((
                addr_tok,
                node_tok,
                format!("{} ({})", dom.type_name, format_bytes(dom.retained_size)),
            ));
        }

        // 3. Collect segment base addresses
        for sec in snap
            .raw
            .heap_sections
            .iter()
            .chain(snap.raw.stack_sections.iter())
            .take(20)
        {
            self.segment_addresses.push((
                format!("0x{:X}", sec.start_address),
                format!("{:?}[{}] ({})", sec.kind, sec.index, format_bytes(sec.size())),
            ));
        }

        // 4. Collect up to 15 non-empty string previews for `find`
        for m in &snap.graph.managed_objects {
            if let Some(s) = &m.string_preview {
                let trimmed = s.trim();
                if !trimmed.is_empty()
                    && trimmed.len() <= 48
                    && !self.sample_strings.iter().any(|x| x == trimmed)
                {
                    self.sample_strings.push(trimmed.to_string());
                    if self.sample_strings.len() >= 15 {
                        break;
                    }
                }
            }
        }
    }
}

pub struct ReplCompleter {
    pub state: Arc<RwLock<CompletionState>>,
}

impl ReplCompleter {
    pub fn new(state: Arc<RwLock<CompletionState>>) -> Self {
        Self { state }
    }

    /// Computes `(replace_byte_start, candidates)` for `line[..pos]`.
    /// Tracks exact positional argument slots & used `'flags` so once an item is selected,
    /// pressing `<Tab>` automatically completes the NEXT parameter or flag forward!
    pub fn complete_input(&self, line: &str, pos: usize) -> (usize, Vec<SmartCandidate>) {
        let safe_pos = clamp_char_boundary(line, pos.min(line.len()));
        let upto_cursor = &line[..safe_pos];
        let state = self.state.read().unwrap().clone();
        let lang = state.lang;

        // Isolate current `;`-delimited subcommand segment
        let seg_offset = last_unquoted_semicolon_offset(upto_cursor);
        let segment = &upto_cursor[seg_offset..];

        let (spans, in_unclosed_quote) = scan_segment_tokens(segment);

        let editing_new_token = !in_unclosed_quote
            && (segment.is_empty() || segment.ends_with(char::is_whitespace));

        let (tok_rel_start, raw_partial, token_index, prev_token) = if editing_new_token {
            let prev = spans.last().map(|t| t.clean.as_str());
            (segment.len(), "", spans.len(), prev)
        } else if let Some(last) = spans.last() {
            let prev = if spans.len() >= 2 {
                Some(spans[spans.len() - 2].clean.as_str())
            } else {
                None
            };
            (last.raw_start, &segment[last.raw_start..], spans.len() - 1, prev)
        } else {
            (segment.len(), "", 0, None)
        };

        let abs_start = seg_offset + tok_rel_start;

        // 1. Completing Command Name (token 0): primary command names first, then aliases
        if token_index == 0 {
            let prefix = raw_partial.trim().to_lowercase();
            let mut primary = Vec::new();
            let mut aliases = Vec::new();
            for spec in COMMAND_SPECS {
                if spec.name.starts_with(&prefix) {
                    primary.push(SmartCandidate {
                        display: format!("{:<15} — {}", spec.name, spec.summary(lang)),
                        replacement: format!("{} ", spec.name),
                        continues_within_token: false,
                    });
                } else {
                    for &alias in spec.aliases {
                        if alias.starts_with(&prefix) {
                            aliases.push(SmartCandidate {
                                display: format!(
                                    "{:<15} → {} ({})",
                                    alias,
                                    spec.name,
                                    spec.summary(lang)
                                ),
                                replacement: format!("{alias} "),
                                continues_within_token: false,
                            });
                        }
                    }
                }
            }
            primary.extend(aliases);
            return (abs_start, primary);
        }

        let cmd_word = &spans[0].clean;
        let Some(spec) = find_command_spec(cmd_word) else {
            return (abs_start, Vec::new());
        };

        // 2. Previous token is a value-taking `'flag` (e.g. `'depth <Tab>`, `'relativeto <Tab>`, `'out <Tab>`)
        if let Some(prev) = prev_token {
            if let Some(prev_flag) = prev.strip_prefix('\'') {
                if flag_takes_value(spec, prev_flag) {
                    return (
                        abs_start,
                        complete_flag_value(spec.name, prev_flag, raw_partial, &state, lang),
                    );
                }
            }
        }

        // 3. Explicit apostrophe flag prefix (`'li<Tab>`)
        let prior_pos_args = collect_prior_positional_args(spec, &spans, token_index);
        let pos_slot = prior_pos_args.len();

        if raw_partial.starts_with('\'') {
            return (
                abs_start,
                complete_unused_flags(spec, &spans, token_index, pos_slot, raw_partial, lang),
            );
        }

        // 4. Multi-step Positional Argument State Machine!
        let mut candidates = complete_positional_slot(
            spec,
            pos_slot,
            &prior_pos_args,
            &spans[..token_index],
            raw_partial,
            &state,
            lang,
        );

        // 5. Append remaining unused `'flags` when on blank space and valid at `pos_slot`
        if raw_partial.is_empty() && !spec.flags.is_empty() {
            let mut flag_cands =
                complete_unused_flags(spec, &spans, token_index, pos_slot, "", lang);
            candidates.append(&mut flag_cands);
        }

        (abs_start, candidates)
    }

    /// Generates an inline ghost hint for `line` when the completion menu is closed.
    pub fn inline_hint(&self, line: &str, history: &[String]) -> Option<(String, Option<String>)> {
        if line.is_empty() {
            return None;
        }
        // 1. Reverse history prefix match (Right-Arrow accepts it!)
        for entry in history.iter().rev() {
            if entry != line && entry.starts_with(line) {
                let tail = entry[line.len()..].to_string();
                return Some((tail.clone(), Some(tail)));
            }
        }

        // 2. Command name completion / localized usage signature hint
        let seg_off = last_unquoted_semicolon_offset(line);
        let seg = line[seg_off..].trim_start();
        if seg.is_empty() {
            return None;
        }
        let lang = self.state.read().unwrap().lang;
        if !seg.contains(char::is_whitespace) {
            let lower = seg.to_lowercase();
            for spec in COMMAND_SPECS {
                if spec.name.starts_with(&lower) && spec.name != lower {
                    let rest = &spec.name[lower.len()..];
                    return Some((
                        format!("{rest}  — {}", spec.summary(lang)),
                        Some(format!("{rest} ")),
                    ));
                }
            }
            if let Some(spec) = find_command_spec(&lower) {
                let usage_tail = spec
                    .usage(lang)
                    .strip_prefix(spec.name)
                    .unwrap_or("")
                    .trim_start();
                if !usage_tail.is_empty() {
                    return Some((format!(" {usage_tail}"), None));
                }
            }
        } else if seg.ends_with(' ') && seg.split_whitespace().count() == 1 {
            let first = seg.split_whitespace().next().unwrap_or("");
            if let Some(spec) = find_command_spec(first) {
                let usage_tail = spec
                    .usage(lang)
                    .strip_prefix(spec.name)
                    .unwrap_or("")
                    .trim_start();
                if !usage_tail.is_empty() {
                    return Some((usage_tail.to_string(), None));
                }
            }
        }
        None
    }
}

fn flag_takes_value(spec: &CommandSpec, flag_name: &str) -> bool {
    spec.flags
        .iter()
        .any(|f| f.name.eq_ignore_ascii_case(flag_name) && f.takes_value.is_some())
}

fn collect_prior_positional_args<'a>(
    spec: &CommandSpec,
    spans: &'a [SpanToken],
    upto_index: usize,
) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut i = 1;
    let end = upto_index.min(spans.len());
    while i < end {
        let tok = &spans[i].clean;
        if let Some(fname) = tok.strip_prefix('\'') {
            if flag_takes_value(spec, fname) {
                // Skip both the flag AND its value argument!
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        out.push(tok.as_str());
        i += 1;
    }
    out
}

fn complete_unused_flags(
    spec: &CommandSpec,
    spans: &[SpanToken],
    upto_index: usize,
    pos_slot: usize,
    raw_partial: &str,
    lang: Lang,
) -> Vec<SmartCandidate> {
    let flag_prefix = raw_partial.trim_start_matches('\'').to_lowercase();
    let prior = &spans[1..upto_index.min(spans.len())];
    let has_synthetic = prior.iter().any(|s| s.clean.eq_ignore_ascii_case("'synthetic"));

    let mut out = Vec::new();
    for fl in spec.flags {
        // Standalone flags (`'list`, `'clear` on `ignorebackref`; `'synthetic`, `'b` on `load`)
        // are mutually exclusive with positional `<type> <field>` or `<file.snap>` arguments!
        if spec.name == "ignorebackref" && (fl.name == "list" || fl.name == "clear") && pos_slot > 0
        {
            continue;
        }
        if (spec.name == "load" || spec.name == "objload" || spec.name == "cpuload")
            && (fl.name == "synthetic" || fl.name == "b")
            && pos_slot > 0
        {
            continue;
        }
        if (spec.name == "load" || spec.name == "objload")
            && fl.name == "b"
            && !has_synthetic
            && flag_prefix != "b"
        {
            continue;
        }
        let already_used = prior
            .iter()
            .any(|s| s.clean.eq_ignore_ascii_case(&format!("'{}", fl.name)));
        if already_used {
            continue;
        }
        if fl.name.starts_with(&flag_prefix) {
            let syntax = match fl.takes_value {
                Some(v) => format!("'{} {}", fl.name, v),
                None => format!("'{}", fl.name),
            };
            out.push(SmartCandidate {
                display: format!("{:<18} — {}", syntax, fl.desc(lang)),
                replacement: format!("'{} ", fl.name),
                continues_within_token: false,
            });
        }
    }
    out
}

fn complete_flag_value(
    cmd_name: &str,
    flag_name: &str,
    raw_partial: &str,
    state: &CompletionState,
    lang: Lang,
) -> Vec<SmartCandidate> {
    let clean = raw_partial.trim_matches('"');
    match flag_name.to_lowercase().as_str() {
        "relativeto" => complete_context_ids(clean, state, lang, true),
        "depth" => ["3", "5", "8", "12"]
            .into_iter()
            .filter(|v| v.starts_with(clean))
            .map(|v| SmartCandidate {
                display: format!(
                    "{v:<6} — {}",
                    lang.pick("最大展开层数", "Max traversal depth")
                ),
                replacement: format!("{v} "),
                continues_within_token: false,
            })
            .collect(),
        "limit" => ["10", "25", "50", "100"]
            .into_iter()
            .filter(|v| v.starts_with(clean))
            .map(|v| SmartCandidate {
                display: format!(
                    "{v:<6} — {}",
                    lang.pick("最大输出条数", "Max output rows")
                ),
                replacement: format!("{v} "),
                continues_within_token: false,
            })
            .collect(),
        "frames" => ["60", "120", "240", "600"]
            .into_iter()
            .filter(|v| v.starts_with(clean))
            .map(|v| SmartCandidate {
                display: format!(
                    "{v:<6} — {}",
                    lang.pick("采样目标帧数", "Target frames to capture")
                ),
                replacement: format!("{v} "),
                continues_within_token: false,
            })
            .collect(),
        "out" => {
            let mut out = Vec::new();
            let presets: &[(&str, &str, &str)] = if cmd_name == "advise"
                || cmd_name == "doctor"
                || cmd_name == "opt"
            {
                &[(
                    "diagnosis_report.html",
                    "导出图文并茂的 HTML5 内存诊断与优化行动报告",
                    "Self-contained HTML5 Optimization Diagnosis Report",
                )]
            } else if cmd_name == "objcapture" || cmd_name == "ocap" {
                &[(
                    "live_objects.omem",
                    "保存真机抓取的 Unity ObjectMemory (.omem) 快照",
                    "Save live Unity ObjectMemory (.omem) snapshot",
                )]
            } else if cmd_name == "objadvise" || cmd_name == "omem" || cmd_name == "objstats" {
                &[(
                    "object_memory_report.html",
                    "导出 HTML5 ObjectMemory 对象内存诊断报告",
                    "Standalone HTML5 ObjectMemory Diagnosis Report",
                )]
            } else if cmd_name == "cpucapture" || cmd_name == "pcap" || cmd_name == "profcap" {
                &[(
                    "live_profile.raw",
                    "保存真机录制的 Unity PD3U (.raw) CPU 帧流文件",
                    "Save live Unity PD3U (.raw) CPU profiler stream",
                )]
            } else if cmd_name == "cpuadvise" || cmd_name == "profile" || cmd_name == "cpustats" {
                &[(
                    "cpu_profile_report.html",
                    "导出 HTML5 CPU Profiler 帧耗时与热点诊断报告",
                    "Standalone HTML5 CPU Profiler Diagnosis Report",
                )]
            } else if cmd_name == "capture" || cmd_name == "snap" {
                &[(
                    "live_capture.snap",
                    "保存真机实时抓取的 Unity .snap 内存快照文件",
                    "Save live captured Unity .snap memory snapshot",
                )]
            } else if cmd_name == "heapdom" || cmd_name == "dom" {
                &[
                    (
                        "treemap.html",
                        "导出交互式 HTML5 Treemap 树图",
                        "Interactive HTML5 Treemap",
                    ),
                    (
                        "dominators.dot",
                        "导出 GraphViz DOT 支配树",
                        "GraphViz DOT Dominator Tree",
                    ),
                ]
            } else {
                &[(
                    "backtrace.dot",
                    "导出 GraphViz DOT 引用回溯图",
                    "GraphViz DOT Backtrace Graph",
                )]
            };
            for &(fname, zh, en) in presets {
                if fname.starts_with(&clean.to_lowercase()) {
                    out.push(SmartCandidate {
                        display: format!("\"{fname}\" — {}", lang.pick(zh, en)),
                        replacement: format!("\"{fname}\" "),
                        continues_within_token: false,
                    });
                }
            }
            out.extend(complete_file_paths(raw_partial, false));
            out
        }
        _ => Vec::new(),
    }
}

fn complete_positional_slot(
    spec: &CommandSpec,
    pos_slot: usize,
    prior_pos_args: &[&str],
    prior_spans: &[SpanToken],
    raw_partial: &str,
    state: &CompletionState,
    lang: Lang,
) -> Vec<SmartCandidate> {
    let clean_partial = raw_partial.trim_matches('"');
    let clean_lower = clean_partial.to_lowercase();

    match spec.arg_completion {
        ArgCompletionKind::None => Vec::new(),

        // `advise [issue_id]` -> completes detected optimization issue IDs (`1`, `2`...) with full titles!
        ArgCompletionKind::AdviceIssueId => {
            if pos_slot > 0 {
                return Vec::new();
            }
            state
                .advice_items
                .iter()
                .filter(|(id, _, _)| id.starts_with(clean_partial))
                .map(|(id, zh, en)| SmartCandidate {
                    display: format!("#{id:<3} — {}", lang.pick(zh, en)),
                    replacement: format!("{id} "),
                    continues_within_token: false,
                })
                .collect()
        }

        // 1-slot keyword commands (`stats`, `lang`) -> after slot 0 is filled, stop suggesting keywords so Tab moves to flags!
        ArgCompletionKind::SubKeywords => {
            if pos_slot > 0 {
                return Vec::new();
            }
            spec.subargs
                .iter()
                .filter(|sub| sub.token.starts_with(&clean_lower))
                .map(|sub| SmartCandidate {
                    display: format!("{:<14} — {}", sub.token, sub.desc(lang)),
                    replacement: format!("{} ", sub.token),
                    continues_within_token: false,
                })
                .collect()
        }

        // `help [cmd] ['bilingual]` -> slot 0 = command name, slot >= 1 -> moves to `'bilingual`!
        ArgCompletionKind::CommandName => {
            if pos_slot > 0 {
                return Vec::new();
            }
            COMMAND_SPECS
                .iter()
                .filter(|c| c.name.starts_with(&clean_lower))
                .map(|c| SmartCandidate {
                    display: format!("{:<15} — {}", c.name, c.summary(lang)),
                    replacement: format!("{} ", c.name),
                    continues_within_token: false,
                })
                .collect()
        }

        // `context [id]`, `unload [id]`, `diff [id]` -> 1 positional slot
        ArgCompletionKind::ContextId => {
            if pos_slot > 0 {
                return Vec::new();
            }
            let prefer_other = spec.name == "diff";
            complete_context_ids(clean_partial, state, lang, prefer_other)
        }

        // `load "<file.snap>"` -> if `'synthetic` already used or slot > 0, advance straight to flags (`'replace`, `'b`)!
        ArgCompletionKind::FilePathSnap => {
            let has_synthetic = prior_spans
                .iter()
                .any(|s| s.clean.eq_ignore_ascii_case("'synthetic"));
            if pos_slot > 0 || has_synthetic {
                return Vec::new();
            }
            complete_file_paths(raw_partial, true)
        }

        // `exportcsv "<out.csv>"` -> slot 0 suggests default filename + directories
        ArgCompletionKind::FilePathAny => {
            if pos_slot > 0 {
                return Vec::new();
            }
            let mut out = Vec::new();
            if "report.csv".starts_with(&clean_lower) {
                out.push(SmartCandidate {
                    display: format!(
                        "\"report.csv\" — {}",
                        lang.pick("默认 CSV 报表文件名", "Default CSV report filename")
                    ),
                    replacement: "\"report.csv\" ".to_string(),
                    continues_within_token: false,
                });
            }
            out.extend(complete_file_paths(raw_partial, false));
            out
        }

        // `dumptype [pattern] ['fields] ['recursive]` -> slot 0 = C# type, slot >= 1 -> flags!
        ArgCompletionKind::ManagedTypeName => {
            if pos_slot > 0 {
                return Vec::new();
            }
            let mut out = Vec::new();
            for (tname, _) in &state.managed_types {
                if tname.to_lowercase().contains(&clean_lower) {
                    out.push(SmartCandidate {
                        display: tname.clone(),
                        replacement: format!("\"{tname}\" "),
                        continues_within_token: false,
                    });
                    if out.len() >= 30 {
                        break;
                    }
                }
            }
            out
        }

        // `ignorebackref <Type|#from> <Field|#to>` -> 2-step state machine (Slot 0 -> Type, Slot 1 -> Field)!
        ArgCompletionKind::IgnoreBackrefArgs => {
            let has_list_or_clear = prior_spans.iter().any(|s| {
                s.clean.eq_ignore_ascii_case("'list") || s.clean.eq_ignore_ascii_case("'clear")
            });
            if has_list_or_clear || pos_slot >= 2 {
                return Vec::new();
            }

            if pos_slot == 0 {
                let mut out = Vec::new();
                if clean_partial.starts_with('#') {
                    for (_, node_tok, desc) in &state.notable_objects {
                        if node_tok.starts_with(clean_partial) {
                            out.push(SmartCandidate {
                                display: format!("{:<10} — {desc}", node_tok),
                                replacement: format!("{node_tok} "),
                                continues_within_token: false,
                            });
                        }
                    }
                } else {
                    for (tname, fields) in &state.managed_types {
                        if !fields.is_empty() && tname.to_lowercase().contains(&clean_lower) {
                            out.push(SmartCandidate {
                                display: format!(
                                    "{:<32} — {} {}",
                                    tname,
                                    fields.len(),
                                    lang.pick("个字段", "fields")
                                ),
                                replacement: format!("\"{tname}\" "),
                                continues_within_token: false,
                            });
                            if out.len() >= 25 {
                                break;
                            }
                        }
                    }
                }
                out
            } else {
                // Slot 1: complete fields belonging to `prior_pos_args[0]`!
                let first_arg = prior_pos_args[0];
                if first_arg.starts_with('#') || clean_partial.starts_with('#') {
                    return state
                        .notable_objects
                        .iter()
                        .filter(|(_, n, _)| n.starts_with(clean_partial) && n != first_arg)
                        .map(|(_, n, desc)| SmartCandidate {
                            display: format!("{:<10} — {desc}", n),
                            replacement: format!("{n} "),
                            continues_within_token: false,
                        })
                        .collect();
                }

                let mut fields_out = Vec::new();
                for (tname, fields) in &state.managed_types {
                    if tname.contains(first_arg) {
                        for f in fields {
                            if f.to_lowercase().contains(&clean_lower)
                                && !fields_out
                                    .iter()
                                    .any(|p: &SmartCandidate| p.replacement == format!("\"{f}\" "))
                            {
                                fields_out.push(SmartCandidate {
                                    display: format!(
                                        "{:<24} — {}.{}",
                                        f,
                                        tname,
                                        f
                                    ),
                                    replacement: format!("\"{f}\" "),
                                    continues_within_token: false,
                                });
                            }
                        }
                    }
                }
                fields_out
            }
        }

        // `backtrace <target>`, `dumpobj <target>`, `heapdom [target]` -> Slot 0 = object/node, Slot >= 1 -> flags!
        ArgCompletionKind::NodeOrAddress => {
            let has_bytype = prior_spans
                .iter()
                .any(|s| s.clean.eq_ignore_ascii_case("'bytype"));
            if pos_slot > 0 || has_bytype {
                return Vec::new();
            }
            let mut out = Vec::new();
            let prefer_node_id = clean_partial.starts_with('#');
            for (addr_tok, node_tok, desc) in &state.notable_objects {
                let primary = if prefer_node_id { node_tok } else { addr_tok };
                if primary.to_lowercase().starts_with(&clean_lower) {
                    out.push(SmartCandidate {
                        display: format!("{:<14} ({:<4}) — {}", addr_tok, node_tok, desc),
                        replacement: format!("{primary} "),
                        continues_within_token: false,
                    });
                } else if !prefer_node_id && node_tok.starts_with(&clean_lower) {
                    out.push(SmartCandidate {
                        display: format!("{:<8} ({}) — {}", node_tok, addr_tok, desc),
                        replacement: format!("{node_tok} "),
                        continues_within_token: false,
                    });
                }
                if out.len() >= 25 {
                    break;
                }
            }
            out
        }

        // `dumpseg <addr> [len]`, `describe <addr>`, `find <query> ['utf16|'ptr]`
        ArgCompletionKind::RawAddress => {
            if spec.name == "dumpseg" && pos_slot == 1 {
                // Slot 1 of `dumpseg`: byte length presets!
                return ["32", "64", "128", "256", "512"]
                    .into_iter()
                    .filter(|v| v.starts_with(clean_partial))
                    .map(|v| SmartCandidate {
                        display: format!(
                            "{v:<6} — {}",
                            lang.pick("转储字节长度", "Bytes to dump")
                        ),
                        replacement: format!("{v} "),
                        continues_within_token: false,
                    })
                    .collect();
            }
            if pos_slot > 0 {
                return Vec::new();
            }

            let mut out = Vec::new();
            // For `find`, offer real heap strings first when not typing `0x`!
            if spec.name == "find" && !clean_lower.starts_with("0x") {
                for s in &state.sample_strings {
                    if s.to_lowercase().contains(&clean_lower) {
                        out.push(SmartCandidate {
                            display: format!(
                                "\"{}\" — {}",
                                s,
                                lang.pick("托管堆字符串样本", "Heap String literal")
                            ),
                            replacement: format!("\"{s}\" "),
                            continues_within_token: false,
                        });
                    }
                }
            }
            for (seg_addr, seg_desc) in &state.segment_addresses {
                if seg_addr.to_lowercase().starts_with(&clean_lower) {
                    out.push(SmartCandidate {
                        display: format!("{:<16} — {seg_desc}", seg_addr),
                        replacement: format!("{seg_addr} "),
                        continues_within_token: false,
                    });
                }
            }
            for (obj_addr, node_tok, desc) in state.notable_objects.iter().take(15) {
                if obj_addr.starts_with("0x") && obj_addr.to_lowercase().starts_with(&clean_lower) {
                    out.push(SmartCandidate {
                        display: format!("{:<16} — {node_tok} {desc}", obj_addr),
                        replacement: format!("{obj_addr} "),
                        continues_within_token: false,
                    });
                }
            }
            out
        }
    }
}

fn complete_context_ids(
    partial: &str,
    state: &CompletionState,
    lang: Lang,
    prefer_non_active: bool,
) -> Vec<SmartCandidate> {
    let mut items: Vec<(usize, &str)> = state
        .contexts
        .iter()
        .map(|(id, name)| (*id, name.as_str()))
        .collect();
    if prefer_non_active {
        items.sort_by_key(|(id, _)| usize::from(*id == state.active_context));
    }

    items
        .into_iter()
        .filter_map(|(id, name)| {
            let id_str = id.to_string();
            if !id_str.starts_with(partial) {
                return None;
            }
            let active_tag = if id == state.active_context {
                lang.pick(" [当前激活]", " [active]")
            } else {
                ""
            };
            Some(SmartCandidate {
                display: format!("{id_str:<4} — {name}{active_tag}"),
                replacement: format!("{id_str} "),
                continues_within_token: false,
            })
        })
        .collect()
}

fn complete_file_paths(raw_partial: &str, prioritize_snap: bool) -> Vec<SmartCandidate> {
    let unquoted = raw_partial.trim_start_matches('"').trim_end_matches('"');

    let (dir_part, file_prefix) = match unquoted.rfind(['/', '\\']) {
        Some(idx) => (&unquoted[..=idx], &unquoted[idx + 1..]),
        None => ("", unquoted),
    };

    let search_dir = if dir_part.is_empty() {
        Path::new(".")
    } else {
        Path::new(dir_part)
    };

    let Ok(entries) = fs::read_dir(search_dir) else {
        return Vec::new();
    };

    let mut dirs = Vec::new();
    let mut snap_files = Vec::new();
    let mut other_files = Vec::new();

    for entry in entries.flatten() {
        let fname = entry.file_name().to_string_lossy().into_owned();
        if fname.starts_with('.') && !file_prefix.starts_with('.') {
            continue;
        }
        if !fname.to_lowercase().starts_with(&file_prefix.to_lowercase()) {
            continue;
        }
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let full = format!("{dir_part}{fname}");
        if is_dir {
            dirs.push(SmartCandidate {
                display: format!("{fname}/  [DIR]"),
                replacement: format!("\"{full}/"),
                continues_within_token: true,
            });
        } else {
            let lower_f = fname.to_lowercase();
            let is_snap = lower_f.ends_with(".snap")
                || lower_f.ends_with(".omem")
                || lower_f.ends_with(".raw");
            let cand = SmartCandidate {
                display: fname,
                replacement: format!("\"{full}\" "),
                continues_within_token: false,
            };
            if is_snap {
                snap_files.push(cand);
            } else if !prioritize_snap || file_prefix.len() >= 2 {
                other_files.push(cand);
            }
        }
    }

    dirs.sort_by(|a, b| a.display.cmp(&b.display));
    snap_files.sort_by(|a, b| a.display.cmp(&b.display));
    other_files.sort_by(|a, b| a.display.cmp(&b.display));

    let mut result = Vec::new();
    result.extend(snap_files);
    result.extend(dirs);
    result.extend(other_files);
    result
}

#[derive(Debug)]
struct SpanToken {
    raw_start: usize,
    clean: String,
}

fn scan_segment_tokens(segment: &str) -> (Vec<SpanToken>, bool) {
    let mut tokens = Vec::new();
    let mut chars = segment.char_indices().peekable();
    let mut in_unclosed_quote = false;

    while let Some(&(idx, ch)) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if ch == '"' {
            chars.next();
            let mut clean = String::new();
            let mut closed = false;
            while let Some((_, c)) = chars.next() {
                if c == '\\' {
                    if let Some((_, esc)) = chars.next() {
                        clean.push(esc);
                    }
                } else if c == '"' {
                    closed = true;
                    break;
                } else {
                    clean.push(c);
                }
            }
            if !closed {
                in_unclosed_quote = true;
            }
            tokens.push(SpanToken {
                raw_start: idx,
                clean,
            });
        } else {
            let mut clean = String::new();
            while let Some(&(_, c)) = chars.peek() {
                if c.is_whitespace() || c == '"' {
                    break;
                }
                clean.push(c);
                chars.next();
            }
            tokens.push(SpanToken {
                raw_start: idx,
                clean,
            });
        }
    }

    (tokens, in_unclosed_quote)
}

pub fn last_unquoted_semicolon_offset(s: &str) -> usize {
    let mut in_quotes = false;
    let mut last_semi_end = 0;
    for (idx, c) in s.char_indices() {
        if c == '"' {
            in_quotes = !in_quotes;
        } else if c == ';' && !in_quotes {
            last_semi_end = idx + 1;
        }
    }
    last_semi_end
}

pub fn clamp_char_boundary(s: &str, mut pos: usize) -> usize {
    while pos > 0 && !s.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

/// Syntax-highlights an input line without altering character display widths.
pub fn highlight_repl_line(line: &str) -> String {
    if line.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(line.len() + 32);
    let mut chars = line.char_indices().peekable();
    let mut expect_command = true;

    while let Some(&(_, ch)) = chars.peek() {
        if ch.is_whitespace() {
            out.push(ch);
            chars.next();
            continue;
        }
        if ch == ';' {
            out.push(ch);
            chars.next();
            expect_command = true;
            continue;
        }
        if ch == '"' {
            out.push_str("\x1b[32m\"");
            chars.next();
            while let Some((_, c)) = chars.next() {
                out.push(c);
                if c == '"' {
                    break;
                }
            }
            out.push_str("\x1b[0m");
            expect_command = false;
            continue;
        }

        let mut tok = String::new();
        while let Some(&(_, c)) = chars.peek() {
            if c.is_whitespace() || c == ';' || c == '"' {
                break;
            }
            tok.push(c);
            chars.next();
        }

        if expect_command {
            if find_command_spec(&tok).is_some() {
                out.push_str("\x1b[1;36m");
                out.push_str(&tok);
                out.push_str("\x1b[0m");
            } else {
                out.push_str(&tok);
            }
            expect_command = false;
        } else if tok.starts_with('\'') {
            out.push_str("\x1b[33m");
            out.push_str(&tok);
            out.push_str("\x1b[0m");
        } else if tok.starts_with("0x") || tok.starts_with("0X") || tok.starts_with('#') {
            out.push_str("\x1b[35m");
            out.push_str(&tok);
            out.push_str("\x1b[0m");
        } else {
            out.push_str(&tok);
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repl::ReplEngine;

    #[test]
    fn sequential_forward_tab_completion_pipeline() {
        let mut engine = ReplEngine::with_lang(Lang::Zh);
        engine
            .execute_line("load 'synthetic; load 'synthetic 'b", &mut Vec::new())
            .unwrap();

        let state = Arc::new(RwLock::new(CompletionState::default()));
        state.write().unwrap().sync_from_snapshot(
            engine.lang,
            engine.active_context,
            &engine.contexts,
        );
        let completer = ReplCompleter::new(Arc::clone(&state));

        // --- Multi-step sequence 1: `back` -> `backtrace ` -> select `0x10000500 ` -> `'flags` -> `'depth ` -> `5 ` -> remaining `'flags` ---
        let mut line = "back".to_string();
        let (s1, c1) = completer.complete_input(&line, line.len());
        assert_eq!(c1.len(), 1);
        line.replace_range(s1.., &c1[0].replacement);
        assert_eq!(line, "backtrace ");

        // Next Tab on `backtrace `: suggests leaked shell & dominator nodes
        let (s2, c2) = completer.complete_input(&line, line.len());
        assert_eq!(c2[0].replacement, "0x10000500 ");
        line.replace_range(s2.., &c2[0].replacement);
        assert_eq!(line, "backtrace 0x10000500 ");

        // Next Tab AFTER target is selected: MUST NOT repeat target objects, MUST advance to `'flags`!
        let (s3, c3) = completer.complete_input(&line, line.len());
        assert!(c3.iter().all(|c| c.replacement.starts_with('\'')));
        let depth_cand = c3.iter().find(|c| c.replacement == "'depth ").unwrap();
        line.replace_range(s3.., &depth_cand.replacement);
        assert_eq!(line, "backtrace 0x10000500 'depth ");

        // Next Tab AFTER `'depth `: suggests depth numbers (`3`, `5`, `8`, `12`)!
        let (s4, c4) = completer.complete_input(&line, line.len());
        assert_eq!(c4[1].replacement, "5 ");
        line.replace_range(s4.., &c4[1].replacement);
        assert_eq!(line, "backtrace 0x10000500 'depth 5 ");

        // Next Tab AFTER `'depth 5 `: suggests ONLY remaining unused flags (`'lifelines`, `'groupstatics`, `'out`) — `'depth` is excluded!
        let (_, c5) = completer.complete_input(&line, line.len());
        assert!(c5.iter().any(|c| c.replacement == "'lifelines "));
        assert!(!c5.iter().any(|c| c.replacement == "'depth "));

        // --- Multi-step sequence 2: `ignorebackref ` -> select `"Game.BattleManager" ` -> Tab -> select `"m_LeakedEnemy" ` ---
        let mut ib_line = "ignorebackref ".to_string();
        let (is1, ic1) = completer.complete_input(&ib_line, ib_line.len());
        let bm = ic1
            .iter()
            .find(|c| c.replacement == "\"Game.BattleManager\" ")
            .unwrap();
        ib_line.replace_range(is1.., &bm.replacement);
        assert_eq!(ib_line, "ignorebackref \"Game.BattleManager\" ");

        // Next Tab automatically advances to Slot 1 (fields of BattleManager)!
        let (is2, ic2) = completer.complete_input(&ib_line, ib_line.len());
        assert!(ic2.iter().any(|c| c.replacement == "\"m_LeakedEnemy\" "));
        let fld = ic2
            .iter()
            .find(|c| c.replacement == "\"m_LeakedEnemy\" ")
            .unwrap();
        ib_line.replace_range(is2.., &fld.replacement);
        assert_eq!(
            ib_line,
            "ignorebackref \"Game.BattleManager\" \"m_LeakedEnemy\" "
        );

        // Next Tab after both Type & Field are filled: 0 redundant args!
        let (_, ic3) = completer.complete_input(&ib_line, ib_line.len());
        assert!(ic3.is_empty());

        // --- Multi-step sequence 3: `dumpseg ` -> addr -> Tab -> byte length (`32`, `64`...) ---
        let mut ds_line = "dumpseg ".to_string();
        let (ds1, dc1) = completer.complete_input(&ds_line, ds_line.len());
        ds_line.replace_range(ds1.., &dc1[0].replacement);
        let (_, dc2) = completer.complete_input(&ds_line, ds_line.len());
        assert!(dc2.iter().any(|c| c.replacement == "64 "));
    }
}
