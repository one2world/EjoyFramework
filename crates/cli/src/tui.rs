use crate::i18n::Lang;
use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, Gauge, List, ListItem, Paragraph, Row, Table, TableState, Tabs, Wrap,
};
use ratatui::{Frame, Terminal};
use std::io;
use std::time::Duration;
use unity_analysis::advisor::{OptimizationReport, Priority};
use unity_analysis::diff::{compare_snapshots, SnapshotDiffReport};
use unity_analysis::dominator::DominatorNodeSummary;
use unity_analysis::unity_views::{
    format_bytes, format_signed_bytes, IssueSeverity, LeakedShellEntry, PotentialDuplicateGroup,
    SummaryReport, UnityObjectTypeGroup,
};
use unity_analysis::AnalyzedSnapshot;

const TAB_TITLES_EN: [&str; 7] = [
    "1:★Advisor",
    "2:Summary",
    "3:Unity Objects",
    "4:Dominators",
    "5:Leaks & Dups",
    "6:All Memory",
    "7:Diff",
];

const TAB_TITLES_ZH: [&str; 7] = [
    "1:★优化顾问",
    "2:总览与诊断",
    "3:Unity 对象",
    "4:支配树与托管堆",
    "5:泄漏壳与重复资产",
    "6:全部内存区域",
    "7:双快照对比",
];

struct TuiApp {
    snap: AnalyzedSnapshot,
    advisor: OptimizationReport,
    summary: SummaryReport,
    unity_groups: Vec<UnityObjectTypeGroup>,
    top_doms: Vec<DominatorNodeSummary>,
    leaks: Vec<LeakedShellEntry>,
    duplicates: Vec<PotentialDuplicateGroup>,
    diff: Option<SnapshotDiffReport>,

    lang: Lang,
    tab: usize,
    cursor: [usize; 7],
    filter_mode: bool,
    filter_text: String,
}

impl TuiApp {
    fn new(snap: AnalyzedSnapshot, compare: Option<AnalyzedSnapshot>, lang: Lang) -> Self {
        let advisor = snap.advise(compare.as_ref());
        let summary = snap.summary();
        let unity_groups = snap.unity_objects();
        let top_doms = snap.dominator.top_dominators(&snap.graph, &snap.raw, 300);
        let leaks = snap.leaked_shells();
        let duplicates = snap.potential_duplicates();
        let diff = compare.as_ref().map(|b| compare_snapshots(&snap, b));

        Self {
            snap,
            advisor,
            summary,
            unity_groups,
            top_doms,
            leaks,
            duplicates,
            diff,
            lang,
            tab: 0,
            cursor: [0; 7],
            filter_mode: false,
            filter_text: String::new(),
        }
    }

    fn matches_filter(&self, text: &str) -> bool {
        if self.filter_text.is_empty() {
            true
        } else {
            text.to_lowercase()
                .contains(&self.filter_text.to_lowercase())
        }
    }

    fn current_list_len(&self) -> usize {
        match self.tab {
            0 => self.advisor.actions.len(),
            1 => self.summary.categories.len(),
            2 => self
                .unity_groups
                .iter()
                .filter(|g| self.matches_filter(&g.type_name))
                .count(),
            3 => self
                .top_doms
                .iter()
                .filter(|d| self.matches_filter(&d.name))
                .count(),
            4 => self.leaks.len() + self.duplicates.len(),
            5 => self.snap.raw.system_regions.len() + self.snap.raw.native_allocators.len(),
            6 => self
                .diff
                .as_ref()
                .map(|d| d.managed_types.len())
                .unwrap_or(0),
            _ => 0,
        }
    }

    fn jump_from_selected_advice(&mut self) {
        let Some(act) = self.advisor.actions.get(self.cursor[0]) else {
            return;
        };
        if let Some(target_nid) = act.primary_node_id {
            self.filter_text.clear();
            if let Some(pos) = self.top_doms.iter().position(|d| d.node_id == target_nid) {
                self.tab = 3; // Dominators & Inspector tab
                self.cursor[3] = pos;
                return;
            }
        }
        if act.category.contains("Duplication") {
            self.tab = 4; // Leaks & Duplicates tab
        } else if act.category.contains("Regression") {
            self.tab = 6; // Diff tab
        } else {
            self.tab = 1; // Summary tab
        }
    }

    fn move_cursor(&mut self, delta: isize) {
        let len = self.current_list_len();
        if len == 0 {
            self.cursor[self.tab] = 0;
            return;
        }
        let cur = self.cursor[self.tab] as isize;
        let next = (cur + delta).clamp(0, len as isize - 1) as usize;
        self.cursor[self.tab] = next;
    }
}

pub fn run_tui(
    snap: AnalyzedSnapshot,
    compare: Option<AnalyzedSnapshot>,
    lang: Lang,
) -> Result<()> {
    struct RestoreTerminal;
    impl Drop for RestoreTerminal {
        fn drop(&mut self) {
            let _ = disable_raw_mode();
            let _ = execute!(io::stdout(), LeaveAlternateScreen, crossterm::cursor::Show);
        }
    }
    enable_raw_mode()?;
    let _restore = RestoreTerminal;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = TuiApp::new(snap, compare, lang);
    event_loop(&mut terminal, &mut app)
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut TuiApp,
) -> Result<()> {
    loop {
        terminal.draw(|f| draw_ui(f, app))?;

        if event::poll(Duration::from_millis(120))? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Release {
                    continue;
                }
                if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                    return Ok(());
                }
                if app.filter_mode {
                    match key.code {
                        KeyCode::Enter | KeyCode::Esc => app.filter_mode = false,
                        KeyCode::Backspace => {
                            app.filter_text.pop();
                            app.cursor[app.tab] = 0;
                        }
                        KeyCode::Char(c) => {
                            app.filter_text.push(c);
                            app.cursor[app.tab] = 0;
                        }
                        _ => {}
                    }
                    continue;
                }

                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => break,
                    KeyCode::Char('l') | KeyCode::Char('L') => {
                        app.lang = app.lang.toggle();
                    }
                    KeyCode::Char('/') => {
                        app.filter_mode = true;
                    }
                    KeyCode::Char('c') => {
                        app.filter_text.clear();
                    }
                    KeyCode::Enter if app.tab == 0 => {
                        app.jump_from_selected_advice();
                    }
                    KeyCode::Char('1') => app.tab = 0,
                    KeyCode::Char('2') => app.tab = 1,
                    KeyCode::Char('3') => app.tab = 2,
                    KeyCode::Char('4') => app.tab = 3,
                    KeyCode::Char('5') => app.tab = 4,
                    KeyCode::Char('6') => app.tab = 5,
                    KeyCode::Char('7') => app.tab = 6,
                    KeyCode::Tab | KeyCode::Right => app.tab = (app.tab + 1) % TAB_TITLES_EN.len(),
                    KeyCode::BackTab | KeyCode::Left => {
                        app.tab = (app.tab + TAB_TITLES_EN.len() - 1) % TAB_TITLES_EN.len()
                    }
                    KeyCode::Down | KeyCode::Char('j') => app.move_cursor(1),
                    KeyCode::Up | KeyCode::Char('k') => app.move_cursor(-1),
                    KeyCode::PageDown => app.move_cursor(10),
                    KeyCode::PageUp => app.move_cursor(-10),
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

fn draw_ui(f: &mut Frame, app: &TuiApp) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(10),
            Constraint::Length(2),
        ])
        .split(f.area());

    let tab_labels = match app.lang {
        Lang::Zh => &TAB_TITLES_ZH,
        Lang::En => &TAB_TITLES_EN,
    };
    let titles: Vec<Line> = tab_labels.iter().map(|t| Line::from(*t)).collect();
    let tabs = Tabs::new(titles)
        .select(app.tab)
        .block(Block::default().borders(Borders::ALL).title(format!(
            " Unity Memory Profiler (Rust) — {} [Unity {} | {} | v{} | {}] ",
            app.summary.product_name,
            app.summary.unity_version,
            app.summary.platform,
            app.summary.format_version,
            app.lang.display_name()
        )))
        .highlight_style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        );
    f.render_widget(tabs, chunks[0]);

    match app.tab {
        0 => draw_advisor_tab(f, app, chunks[1]),
        1 => draw_summary_tab(f, app, chunks[1]),
        2 => draw_unity_objects_tab(f, app, chunks[1]),
        3 => draw_dominators_tab(f, app, chunks[1]),
        4 => draw_leaks_tab(f, app, chunks[1]),
        5 => draw_all_memory_tab(f, app, chunks[1]),
        6 => draw_diff_tab(f, app, chunks[1]),
        _ => {}
    }

    let footer_text = if app.filter_mode {
        match app.lang {
            Lang::Zh => format!(" 过滤输入 > {}_   (按 Enter/Esc 完成)", app.filter_text),
            Lang::En => format!(" FILTER > {}_   (Press Enter/Esc to finish)", app.filter_text),
        }
    } else if !app.filter_text.is_empty() {
        match app.lang {
            Lang::Zh => format!(
                " 当前过滤: '{}' (按 'c' 清除, '/' 编辑) | [1-7/Tab] 切换面板 | [j/k] 选择 | [L] 中/英切换 | [q] 退出",
                app.filter_text
            ),
            Lang::En => format!(
                " Active Filter: '{}' ('c' clear, '/' edit) | [1-7/Tab] Views | [j/k] Select | [L] 中文/EN | [q] Quit",
                app.filter_text
            ),
        }
    } else {
        app.lang
            .pick(
                " [1-7 / Tab] 切换视图 | [↑/↓] 选择问题/对象 | [Enter] 在顾问页一键跳转罪魁祸首对象 | [/] 搜索 | [L] 中/英 | [q] 退出",
                " [1-7 / Tab] Views | [↑/↓] Select | [Enter] Jump to Culprit from Advisor | [/] Filter | [L] ZH/EN | [q] Quit",
            )
            .to_string()
    };
    let footer = Paragraph::new(footer_text).style(
        Style::default()
            .bg(if app.filter_mode {
                Color::Blue
            } else {
                Color::DarkGray
            })
            .fg(Color::White),
    );
    f.render_widget(footer, chunks[2]);
}

fn draw_advisor_tab(f: &mut Frame, app: &TuiApp, area: Rect) {
    let vert = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(5), Constraint::Min(10)])
        .split(area);

    let adv = &app.advisor;
    let score_color = if adv.health_score >= 85 {
        Color::Green
    } else if adv.health_score >= 65 {
        Color::Yellow
    } else {
        Color::LightRed
    };

    let top_banner = Paragraph::new(vec![
        Line::from(vec![
            Span::styled(
                format!(
                    " {}: {}/100 [{}]   |   {}: {} ({:.1}%)",
                    app.lang.pick("内存健康分", "Health Score"),
                    adv.health_score,
                    adv.grade,
                    app.lang.pick("预计可优化节省", "Est. Potential Savings"),
                    format_bytes(adv.total_estimated_savings_bytes),
                    adv.savings_ratio_percent
                ),
                Style::default()
                    .fg(score_color)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(format!(
            " {}",
            app.lang
                .pick(&adv.executive_summary_zh, &adv.executive_summary_en)
        )),
    ])
    .wrap(Wrap { trim: false })
    .block(Block::default().borders(Borders::ALL).title(app.lang.pick(
        " ★ 智能内存体检与优化行动总览（按收益优先级排序） ",
        " ★ Automated Memory Audit & Optimization Roadmap ",
    )));
    f.render_widget(top_banner, vert[0]);

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(46), Constraint::Percentage(54)])
        .split(vert[1]);

    let sel = app.cursor[0].min(adv.actions.len().saturating_sub(1));
    let rows: Vec<Row> = adv
        .actions
        .iter()
        .enumerate()
        .map(|(i, act)| {
            let p_color = match act.priority {
                Priority::P0Critical => Color::LightRed,
                Priority::P1High => Color::Yellow,
                Priority::P2Medium => Color::Cyan,
                Priority::P3Info => Color::Gray,
            };
            let badge = match app.lang {
                Lang::Zh => act.priority.badge(),
                Lang::En => act.priority.badge_en(),
            };
            let title = app.lang.pick(&act.title_zh, &act.title_en);
            let row_style = if i == sel {
                Style::default()
                    .bg(Color::DarkGray)
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(p_color)
            };
            Row::new(vec![
                Cell::from(format!("#{} {}", act.id, badge)),
                Cell::from(format_bytes(act.estimated_savings_bytes)),
                Cell::from(title.to_string()),
            ])
            .style(row_style)
        })
        .collect();

    let action_table = Table::new(
        rows,
        [
            Constraint::Length(14),
            Constraint::Length(12),
            Constraint::Min(24),
        ],
    )
    .header(
        Row::new(vec![
            app.lang.pick("优先级", "Priority"),
            app.lang.pick("预计节省", "Est. Save"),
            app.lang.pick("优化项标题 (按 Enter 一键下钻)", "Action Item (Enter to Jump)"),
        ])
        .style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
    )
    .block(Block::default().borders(Borders::ALL).title(app.lang.pick(
        " 优化行动清单 (Action Plan) ",
        " Prioritized Optimizations ",
    )));
    let mut adv_state = TableState::default().with_selected(Some(sel));
    f.render_stateful_widget(action_table, cols[0], &mut adv_state);

    let mut detail_lines: Vec<Line> = Vec::new();
    if let Some(act) = adv.actions.get(sel) {
        let title = app.lang.pick(&act.title_zh, &act.title_en);
        detail_lines.push(Line::from(Span::styled(
            format!("#{} {} ({})", act.id, title, act.category),
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        )));
        detail_lines.push(Line::from(""));
        detail_lines.push(Line::from(Span::styled(
            app.lang.pick("【问题原理剖析】", "[Root-Cause Analysis]"),
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        )));
        detail_lines.push(Line::from(format!(
            "  {}",
            app.lang.pick(&act.summary_zh, &act.summary_en)
        )));
        detail_lines.push(Line::from(""));

        detail_lines.push(Line::from(Span::styled(
            app.lang
                .pick("【定位证据与罪魁祸首对象】", "[Culprit Objects & Evidence]"),
            Style::default()
                .fg(Color::LightRed)
                .add_modifier(Modifier::BOLD),
        )));
        for ev in &act.evidence {
            detail_lines.push(Line::from(format!("  • {ev}")));
        }
        detail_lines.push(Line::from(""));

        detail_lines.push(Line::from(Span::styled(
            app.lang
                .pick("【Unity 落地修复步骤】", "[Actionable Fix Steps in Unity]"),
            Style::default().fg(Color::Green).add_modifier(Modifier::BOLD),
        )));
        let steps = match app.lang {
            Lang::Zh => &act.fix_steps_zh,
            Lang::En => &act.fix_steps_en,
        };
        for (idx, st) in steps.iter().enumerate() {
            detail_lines.push(Line::from(format!("  {}. {st}", idx + 1)));
        }

        if !act.drilldown_commands.is_empty() {
            detail_lines.push(Line::from(""));
            detail_lines.push(Line::from(Span::styled(
                app.lang.pick(
                    "【REPL 继续深挖命令 / 按 Enter 直接跳转检视】",
                    "[REPL Drill-Down Commands / Press Enter to Jump]",
                ),
                Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD),
            )));
            for cmd in &act.drilldown_commands {
                detail_lines.push(Line::from(format!("  $ {cmd}")));
            }
        }
    }

    let detail_pane = Paragraph::new(detail_lines)
        .wrap(Wrap { trim: false })
        .block(Block::default().borders(Borders::ALL).title(app.lang.pick(
            " 根因证据与 Unity 修复指南 (Fix Guide) ",
            " Evidence & Step-by-Step Unity Fix Guide ",
        )));
    f.render_widget(detail_pane, cols[1]);
}

fn draw_summary_tab(f: &mut Frame, app: &TuiApp, area: Rect) {
    let vert = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4),
            Constraint::Percentage(50),
            Constraint::Percentage(50),
        ])
        .split(area);

    let ratio = if app.summary.total_committed > 0 {
        (app.summary.total_resident as f64 / app.summary.total_committed as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let gauge = Gauge::default()
        .block(Block::default().borders(Borders::ALL).title(format!(
            " Process Memory — Committed: {} | Resident: {} | Managed Objects: {} | Native Objects: {} ",
            format_bytes(app.summary.total_committed),
            format_bytes(app.summary.total_resident),
            app.summary.managed_objects_count,
            app.summary.native_objects_count
        )))
        .gauge_style(Style::default().fg(Color::Green))
        .ratio(ratio)
        .label(format!(
            "Resident {:.1}% ({} / {})",
            ratio * 100.0,
            format_bytes(app.summary.total_resident),
            format_bytes(app.summary.total_committed)
        ));
    f.render_widget(gauge, vert[0]);

    let rows: Vec<Row> = app
        .summary
        .categories
        .iter()
        .enumerate()
        .map(|(idx, c)| {
            let style = if idx == app.cursor[1] {
                Style::default().bg(Color::DarkGray).fg(Color::Cyan)
            } else {
                Style::default()
            };
            Row::new(vec![
                Cell::from(c.category.clone()),
                Cell::from(format_bytes(c.committed_bytes)),
                Cell::from(format_bytes(c.resident_bytes)),
                Cell::from(c.description.clone()),
            ])
            .style(style)
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Length(24),
            Constraint::Length(14),
            Constraint::Length(14),
            Constraint::Min(20),
        ],
    )
    .header(
        Row::new(vec![
            app.lang.pick("内存分类", "Category"),
            app.lang.pick("提交 (Committed)", "Committed"),
            app.lang.pick("驻留 (Resident)", "Resident"),
            app.lang.pick("说明", "Description"),
        ])
        .style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
    )
    .block(Block::default().borders(Borders::ALL).title(
        app.lang.pick(
            " 内存全景分类 (Unity 1.1.12 Categories) ",
            " Memory Breakdown (Unity 1.1.12 Categories) ",
        ),
    ));
    f.render_widget(table, vert[1]);

    let issue_items: Vec<ListItem> = if app.summary.issues.is_empty() {
        vec![ListItem::new(
            app.lang
                .pick("未检测到内存异常问题。", "No memory issues detected."),
        )]
    } else {
        app.summary
            .issues
            .iter()
            .map(|iss| {
                let color = match iss.severity {
                    IssueSeverity::High => Color::Red,
                    IssueSeverity::Warning => Color::Yellow,
                    IssueSeverity::Info => Color::Cyan,
                };
                ListItem::new(vec![
                    Line::from(vec![
                        Span::styled(
                            format!("[{:?}] ", iss.severity),
                            Style::default().fg(color).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(&iss.title, Style::default().add_modifier(Modifier::BOLD)),
                    ]),
                    Line::from(format!("    {}", iss.details)),
                ])
            })
            .collect()
    };
    let issues_list = List::new(issue_items).block(Block::default().borders(Borders::ALL).title(
        app.lang.pick(
            " 诊断问题与内存泄漏告警 (Top Issues) ",
            " Top Snapshot Diagnostics & Leak Warnings ",
        ),
    ));
    f.render_widget(issues_list, vert[2]);
}

fn draw_unity_objects_tab(f: &mut Frame, app: &TuiApp, area: Rect) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
        .split(area);

    let filtered: Vec<&UnityObjectTypeGroup> = app
        .unity_groups
        .iter()
        .filter(|g| app.matches_filter(&g.type_name))
        .collect();
    let sel = app.cursor[2].min(filtered.len().saturating_sub(1));

    let rows: Vec<Row> = filtered
        .iter()
        .enumerate()
        .map(|(i, g)| {
            let st = if i == sel {
                Style::default().bg(Color::DarkGray).fg(Color::Cyan)
            } else {
                Style::default()
            };
            Row::new(vec![
                Cell::from(g.type_name.clone()),
                Cell::from(format!("{}", g.count)),
                Cell::from(format_bytes(g.native_size)),
                Cell::from(format_bytes(g.managed_size)),
                Cell::from(format_bytes(g.total_size)),
            ])
            .style(st)
        })
        .collect();

    let left_table = Table::new(
        rows,
        [
            Constraint::Min(24),
            Constraint::Length(7),
            Constraint::Length(12),
            Constraint::Length(12),
            Constraint::Length(12),
        ],
    )
    .header(
        Row::new(vec![
            app.lang.pick("Unity 类型", "Unity Type"),
            app.lang.pick("数量", "Count"),
            "Native",
            "Managed",
            app.lang.pick("总计", "Total"),
        ])
        .style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
    )
    .block(Block::default().borders(Borders::ALL).title(
        app.lang.pick(
            " Unity 对象分类统计 (Unity Objects by Type) ",
            " Unity Objects by Type ",
        ),
    ));
    let mut uo_state = TableState::default().with_selected(Some(sel));
    f.render_stateful_widget(left_table, cols[0], &mut uo_state);

    let mut detail_rows = Vec::new();
    if let Some(group) = filtered.get(sel) {
        for it in group.items.iter().take(40) {
            detail_rows.push(Row::new(vec![
                Cell::from(it.name.clone()),
                Cell::from(format!("{}", it.instance_id)),
                Cell::from(format_bytes(it.total_size)),
                Cell::from(it.metadata_summary.clone().unwrap_or_default()),
            ]));
        }
    }
    let right_table = Table::new(
        detail_rows,
        [
            Constraint::Length(22),
            Constraint::Length(8),
            Constraint::Length(12),
            Constraint::Min(18),
        ],
    )
    .header(
        Row::new(vec!["Object Name", "InstID", "Total Size", "v15 Metadata"])
            .style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
    )
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(" Instances & Asset Metadata "),
    );
    f.render_widget(right_table, cols[1]);
}

fn draw_dominators_tab(f: &mut Frame, app: &TuiApp, area: Rect) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(56), Constraint::Percentage(44)])
        .split(area);

    let filtered: Vec<&DominatorNodeSummary> = app
        .top_doms
        .iter()
        .filter(|d| app.matches_filter(&d.name))
        .collect();
    let sel = app.cursor[3].min(filtered.len().saturating_sub(1));

    let rows: Vec<Row> = filtered
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let is_leaked = app
                .snap
                .managed_index_for_node(d.node_id)
                .is_some_and(|mi| app.snap.graph.managed_objects[mi].is_leaked_shell);
            let st = if i == sel {
                Style::default().bg(Color::DarkGray).fg(Color::Cyan)
            } else if is_leaked {
                Style::default().fg(Color::Red)
            } else {
                Style::default()
            };
            Row::new(vec![
                Cell::from(format!("#{}", d.node_id)),
                Cell::from(d.name.clone()),
                Cell::from(format_bytes(d.retained_size)),
                Cell::from(format_bytes(d.shallow_size)),
                Cell::from(format!("{}", d.dominated_count)),
            ])
            .style(st)
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Length(7),
            Constraint::Min(26),
            Constraint::Length(12),
            Constraint::Length(12),
            Constraint::Length(7),
        ],
    )
    .header(
        Row::new(vec![
            app.lang.pick("节点", "Node"),
            app.lang.pick("对象 / 根节点", "Object / Root"),
            app.lang.pick("保留大小", "Retained"),
            app.lang.pick("自身大小", "Shallow"),
            app.lang.pick("支配数", "Doms"),
        ])
        .style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
    )
    .block(Block::default().borders(Borders::ALL).title(
        app.lang.pick(
            " 支配树节点排行 (按 Retained Size 降序) ",
            " Heap Dominators (Sorted by Retained Size) ",
        ),
    ));
    let mut dom_state = TableState::default().with_selected(Some(sel));
    f.render_stateful_widget(table, cols[0], &mut dom_state);

    // Right Pane: Live Object Fields + Lifeline Backtrace to Root!
    let mut lines: Vec<Line> = Vec::new();
    if let Some(selected) = filtered.get(sel) {
        lines.push(Line::from(Span::styled(
            format!("Selected Node #{}: {}", selected.node_id, selected.name),
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(format!(
            "Retained: {} | Shallow: {} | Dominated Subgraph: {} nodes",
            format_bytes(selected.retained_size),
            format_bytes(selected.shallow_size),
            selected.dominated_count
        )));
        lines.push(Line::from(""));

        if let Some(m_idx) = app.snap.managed_index_for_node(selected.node_id) {
            if let Some(details) = app.snap.inspect_managed_object(m_idx) {
                lines.push(Line::from(Span::styled(
                    "Instance Fields (dumpobj):",
                    Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                )));
                for fld in details.fields.iter().take(12) {
                    lines.push(Line::from(format!(
                        "  +0x{:02X} {}: {}",
                        fld.offset, fld.name, fld.value
                    )));
                }
                lines.push(Line::from(""));
            }
        }

        if let Some(bt) = app.snap.backtrace(selected.node_id, 6, false) {
            lines.push(Line::from(Span::styled(
                "Lifeline Dominators (Paths to Root):",
                Style::default().fg(Color::Green).add_modifier(Modifier::BOLD),
            )));
            for (idx, step) in bt.lifeline_dominators.iter().enumerate() {
                let arrow = step
                    .edge_to_next
                    .as_deref()
                    .map(|e| format!(" --[{e}]-->"))
                    .unwrap_or_default();
                lines.push(Line::from(format!(
                    "{}#{} {}{arrow}",
                    " ".repeat(idx),
                    step.node_id,
                    step.node_name
                )));
            }
        }
    }

    let inspector = Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Object Inspector & Paths to Root "),
        );
    f.render_widget(inspector, cols[1]);
}

fn draw_selection(f: &mut Frame, table: Table<'_>, area: Rect, index: Option<usize>) {
    let mut state = TableState::default().with_selected(index);
    let table = table.row_highlight_style(Style::default().add_modifier(Modifier::REVERSED));
    f.render_stateful_widget(table, area, &mut state);
}

fn draw_leaks_tab(f: &mut Frame, app: &TuiApp, area: Rect) {
    let vert = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
        .split(area);

    let leak_rows: Vec<Row> = app
        .leaks
        .iter()
        .map(|l| {
            Row::new(vec![
                Cell::from(format!("#{} (0x{:X})", l.node_id, l.address)),
                Cell::from(l.managed_type.clone()),
                Cell::from(format_bytes(l.shallow_size)),
                Cell::from(format_bytes(l.retained_size)),
                Cell::from(l.shortest_retaining_path.clone()),
            ])
            .style(Style::default().fg(Color::LightRed))
        })
        .collect();

    let leak_table = Table::new(
        leak_rows,
        [
            Constraint::Length(20),
            Constraint::Length(26),
            Constraint::Length(12),
            Constraint::Length(12),
            Constraint::Min(30),
        ],
    )
    .header(
        Row::new(vec![
            "Node / Address",
            "Managed Shell Type",
            "Shallow",
            "Retained",
            "Shortest Retaining Reference Chain",
        ])
        .style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
    )
    .block(Block::default().borders(Borders::ALL).title(format!(
        " Leaked Managed Shells ({}) — Destroyed C++ Objects Still Referenced in C# ",
        app.leaks.len()
    )));
    let cursor = app.cursor[4];
    let split = app.leaks.len();
    draw_selection(f, leak_table, vert[0], (cursor < split).then_some(cursor));

    let dup_rows: Vec<Row> = app
        .duplicates
        .iter()
        .map(|d| {
            Row::new(vec![
                Cell::from(d.native_type.clone()),
                Cell::from(d.object_name.clone()),
                Cell::from(format!("{}", d.count)),
                Cell::from(format_bytes(d.each_size)),
                Cell::from(format_bytes(d.wasted_bytes)),
                Cell::from(format!("{:?}", d.instance_ids)),
            ])
        })
        .collect();
    let dup_table = Table::new(
        dup_rows,
        [
            Constraint::Length(18),
            Constraint::Length(24),
            Constraint::Length(7),
            Constraint::Length(12),
            Constraint::Length(14),
            Constraint::Min(18),
        ],
    )
    .header(
        Row::new(vec![
            "Native Type",
            "Object Name",
            "Copies",
            "Each Size",
            "Wasted RAM",
            "Instance IDs",
        ])
        .style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
    )
    .block(Block::default().borders(Borders::ALL).title(format!(
        " Potential Duplicate Assets ({}) ",
        app.duplicates.len()
    )));
    draw_selection(f, dup_table, vert[1], cursor.checked_sub(split));
}

fn draw_all_memory_tab(f: &mut Frame, app: &TuiApp, area: Rect) {
    let vert = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
        .split(area);

    let sys_rows: Vec<Row> = app
        .snap
        .raw
        .system_regions
        .iter()
        .map(|r| {
            Row::new(vec![
                Cell::from(format!("0x{:016X}", r.address)),
                Cell::from(r.name.clone()),
                Cell::from(format!("{:?}", r.memory_type)),
                Cell::from(format_bytes(r.size)),
                Cell::from(format_bytes(r.resident)),
            ])
        })
        .collect();
    let sys_title = if let Some(rp) = &app.snap.raw.resident_pages {
        format!(
            " OS System Memory Regions (v16/v17 — PageSize: {} B, Resident Pages: {}) ",
            rp.page_size,
            rp.resident_page_count()
        )
    } else {
        " OS System Memory Regions ".to_string()
    };
    let sys_table = Table::new(
        sys_rows,
        [
            Constraint::Length(20),
            Constraint::Min(24),
            Constraint::Length(12),
            Constraint::Length(14),
            Constraint::Length(14),
        ],
    )
    .header(
        Row::new(vec!["Base Address", "Region Name", "Type", "Committed", "Resident"])
            .style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
    )
    .block(Block::default().borders(Borders::ALL).title(sys_title));
    let cursor = app.cursor[5];
    let split = app.snap.raw.system_regions.len();
    draw_selection(f, sys_table, vert[0], (cursor < split).then_some(cursor));

    let alloc_rows: Vec<Row> = app
        .snap
        .raw
        .native_allocators
        .iter()
        .map(|a| {
            Row::new(vec![
                Cell::from(a.name.clone()),
                Cell::from(format_bytes(a.used_size)),
                Cell::from(format_bytes(a.reserved_size)),
                Cell::from(format_bytes(a.peak_used_size)),
                Cell::from(format!("{}", a.allocation_count)),
            ])
        })
        .collect();
    let alloc_table = Table::new(
        alloc_rows,
        [
            Constraint::Min(24),
            Constraint::Length(14),
            Constraint::Length(14),
            Constraint::Length(14),
            Constraint::Length(12),
        ],
    )
    .header(
        Row::new(vec!["Native Allocator", "Used", "Reserved", "Peak Used", "Alloc Count"])
            .style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
    )
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(" Unity Native Allocators (v14) "),
    );
    draw_selection(f, alloc_table, vert[1], cursor.checked_sub(split));
}

fn draw_diff_tab(f: &mut Frame, app: &TuiApp, area: Rect) {
    let Some(diff) = &app.diff else {
        let p = Paragraph::new(
            "No comparison snapshot loaded.\nLaunch with `unity-profiler tui snapshot_a.snap --compare snapshot_b.snap` or `unity-profiler tui --demo` to compare two snapshots side-by-side.",
        )
        .block(Block::default().borders(Borders::ALL).title(" Snapshot Comparison "));
        f.render_widget(p, area);
        return;
    };

    let vert = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
        .split(area);

    let cat_rows: Vec<Row> = diff
        .categories
        .iter()
        .map(|c| {
            let color = if c.delta_bytes > 0 {
                Color::LightRed
            } else if c.delta_bytes < 0 {
                Color::LightGreen
            } else {
                Color::White
            };
            Row::new(vec![
                Cell::from(c.category.clone()),
                Cell::from(format_bytes(c.bytes_a)),
                Cell::from(format_bytes(c.bytes_b)),
                Cell::from(format_signed_bytes(c.delta_bytes)).style(Style::default().fg(color)),
            ])
        })
        .collect();

    let cat_table = Table::new(
        cat_rows,
        [
            Constraint::Min(24),
            Constraint::Length(16),
            Constraint::Length(16),
            Constraint::Length(16),
        ],
    )
    .header(
        Row::new(vec!["Category", "Snapshot A", "Snapshot B", "Delta"])
            .style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
    )
    .block(Block::default().borders(Borders::ALL).title(format!(
        " Category Diff: {}  ==>  {} (Total Delta: {}) ",
        diff.snapshot_a_name,
        diff.snapshot_b_name,
        format_signed_bytes(diff.delta_committed)
    )));
    f.render_widget(cat_table, vert[0]);

    let mt_rows: Vec<Row> = diff
        .managed_types
        .iter()
        .map(|t| {
            let color = if t.delta_retained > 0 {
                Color::LightRed
            } else if t.delta_retained < 0 {
                Color::LightGreen
            } else {
                Color::White
            };
            Row::new(vec![
                Cell::from(t.type_name.clone()),
                Cell::from(format!("{:+}", t.delta_count)),
                Cell::from(format_bytes(t.retained_a)),
                Cell::from(format_bytes(t.retained_b)),
                Cell::from(format_signed_bytes(t.delta_retained)).style(Style::default().fg(color)),
            ])
        })
        .collect();

    let mt_table = Table::new(
        mt_rows,
        [
            Constraint::Min(28),
            Constraint::Length(10),
            Constraint::Length(14),
            Constraint::Length(14),
            Constraint::Length(16),
        ],
    )
    .header(
        Row::new(vec![
            "Type Name",
            "Count Δ",
            "Retained A",
            "Retained B",
            "Retained Δ",
        ])
        .style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
    )
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(" Retained Size Diff by Unified Type "),
    );
    draw_selection(f, mt_table, vert[1], Some(app.cursor[6]));
}
