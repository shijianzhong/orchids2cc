use crate::{proxy, AppState, Config, Stats};
use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph},
    Frame, Terminal,
};
use std::io;

#[derive(PartialEq, Clone)]
enum InputMode {
    Normal,
    EditUrl,
    EditPort,
    EditToken,
    EditProjectId,
    EditUserId,
}

struct TuiApp {
    state: AppState,
    input_mode: InputMode,
    input_buffer: String,
    server_running: bool,
    logs: Vec<String>,
    selected_field: usize,
}

impl TuiApp {
    fn new(state: AppState) -> Self {
        Self {
            state,
            input_mode: InputMode::Normal,
            input_buffer: String::new(),
            server_running: false,
            logs: vec!["Press 's' to start server, 'q' to quit".to_string()],
            selected_field: 0,
        }
    }

    fn add_log(&mut self, msg: String) {
        self.logs.push(msg);
        if self.logs.len() > 100 {
            self.logs.remove(0);
        }
    }
}

pub async fn run_tui(state: AppState) -> Result<(), Box<dyn std::error::Error>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = TuiApp::new(state.clone());

    let result = run_app(&mut terminal, &mut app).await;

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;

    result
}

async fn run_app<B: ratatui::backend::Backend>(
    terminal: &mut Terminal<B>,
    app: &mut TuiApp,
) -> Result<(), Box<dyn std::error::Error>> {
    loop {
        let config = app.state.config.lock().await.clone();
        let stats = app.state.stats.lock().await.clone();

        terminal.draw(|f| ui(f, app, &config, &stats))?;

        if event::poll(std::time::Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                if key.kind != KeyEventKind::Press {
                    continue;
                }

                match app.input_mode.clone() {
                    InputMode::Normal => match key.code {
                        KeyCode::Char('q') => return Ok(()),
                        KeyCode::Char('s') if !app.server_running => {
                            let state = app.state.clone();
                            app.server_running = true;
                            let port = state.config.lock().await.listen_port;
                            app.add_log(format!("Starting server on port {}...", port));
                            
                            tokio::spawn(async move {
                                if let Err(e) = proxy::run_server(state).await {
                                    eprintln!("Server error: {}", e);
                                }
                            });
                            app.add_log("Server started!".to_string());
                        }
                        KeyCode::Up | KeyCode::Char('k') => {
                            if app.selected_field > 0 {
                                app.selected_field -= 1;
                            }
                        }
                        KeyCode::Down | KeyCode::Char('j') => {
                            if app.selected_field < 4 {
                                app.selected_field += 1;
                            }
                        }
                        KeyCode::Enter | KeyCode::Char('e') if !app.server_running => {
                            let config = app.state.config.lock().await;
                            app.input_buffer = match app.selected_field {
                                0 => config.orchids_url.clone(),
                                1 => config.listen_port.to_string(),
                                2 => config.orchids_token.clone(),
                                3 => config.project_id.clone(),
                                4 => config.user_id.clone(),
                                _ => String::new(),
                            };
                            app.input_mode = match app.selected_field {
                                0 => InputMode::EditUrl,
                                1 => InputMode::EditPort,
                                2 => InputMode::EditToken,
                                3 => InputMode::EditProjectId,
                                4 => InputMode::EditUserId,
                                _ => InputMode::Normal,
                            };
                        }
                        _ => {}
                    },
                    _ => match key.code {
                        KeyCode::Esc => {
                            app.input_mode = InputMode::Normal;
                            app.input_buffer.clear();
                        }
                        KeyCode::Enter => {
                            let log_msg: Option<String>;
                            {
                                let mut config = app.state.config.lock().await;
                                log_msg = match app.input_mode {
                                    InputMode::EditUrl => {
                                        config.orchids_url = app.input_buffer.clone();
                                        Some(format!("URL updated to: {}", app.input_buffer))
                                    }
                                    InputMode::EditPort => {
                                        if let Ok(port) = app.input_buffer.parse() {
                                            config.listen_port = port;
                                            Some(format!("Port updated to: {}", port))
                                        } else {
                                            None
                                        }
                                    }
                                    InputMode::EditToken => {
                                        config.orchids_token = app.input_buffer.clone();
                                        Some("Token updated".to_string())
                                    }
                                    InputMode::EditProjectId => {
                                        config.project_id = app.input_buffer.clone();
                                        Some(format!("Project ID updated to: {}", app.input_buffer))
                                    }
                                    InputMode::EditUserId => {
                                        config.user_id = app.input_buffer.clone();
                                        Some(format!("User ID updated to: {}", app.input_buffer))
                                    }
                                    _ => None,
                                };
                            }
                            if let Some(msg) = log_msg {
                                app.add_log(msg);
                            }
                            app.input_mode = InputMode::Normal;
                            app.input_buffer.clear();
                        }
                        KeyCode::Char(c) => {
                            app.input_buffer.push(c);
                        }
                        KeyCode::Backspace => {
                            app.input_buffer.pop();
                        }
                        _ => {}
                    },
                }
            }
        }
    }
}

fn ui(f: &mut Frame, app: &TuiApp, config: &Config, stats: &Stats) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(12),
            Constraint::Length(6),
            Constraint::Min(5),
            Constraint::Length(3),
        ])
        .split(f.area());

    let title = Paragraph::new(vec![Line::from(vec![
        Span::styled(
            " Orchids2CC ",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" - Proxy orchids.app to Claude Code"),
    ])])
    .block(Block::default().borders(Borders::ALL));
    f.render_widget(title, chunks[0]);

    let config_items: Vec<ListItem> = vec![
        ListItem::new(Line::from(vec![
            Span::styled(
                if app.selected_field == 0 { "▶ " } else { "  " },
                Style::default().fg(Color::Yellow),
            ),
            Span::raw("Orchids URL: "),
            Span::styled(&config.orchids_url, Style::default().fg(Color::Green)),
        ])),
        ListItem::new(Line::from(vec![
            Span::styled(
                if app.selected_field == 1 { "▶ " } else { "  " },
                Style::default().fg(Color::Yellow),
            ),
            Span::raw("Listen Port: "),
            Span::styled(
                config.listen_port.to_string(),
                Style::default().fg(Color::Green),
            ),
        ])),
        ListItem::new(Line::from(vec![
            Span::styled(
                if app.selected_field == 2 { "▶ " } else { "  " },
                Style::default().fg(Color::Yellow),
            ),
            Span::raw("Token: "),
            Span::styled(
                if config.orchids_token.is_empty() {
                    "(not set)".to_string()
                } else {
                    format!("{}...", &config.orchids_token.chars().take(20).collect::<String>())
                },
                Style::default().fg(if config.orchids_token.is_empty() {
                    Color::Red
                } else {
                    Color::Green
                }),
            ),
        ])),
        ListItem::new(Line::from(vec![
            Span::styled(
                if app.selected_field == 3 { "▶ " } else { "  " },
                Style::default().fg(Color::Yellow),
            ),
            Span::raw("Project ID: "),
            Span::styled(
                if config.project_id.is_empty() {
                    "(not set)".to_string()
                } else {
                    config.project_id.clone()
                },
                Style::default().fg(if config.project_id.is_empty() {
                    Color::Red
                } else {
                    Color::Green
                }),
            ),
        ])),
        ListItem::new(Line::from(vec![
            Span::styled(
                if app.selected_field == 4 { "▶ " } else { "  " },
                Style::default().fg(Color::Yellow),
            ),
            Span::raw("User ID: "),
            Span::styled(
                if config.user_id.is_empty() {
                    "(not set)".to_string()
                } else {
                    config.user_id.clone()
                },
                Style::default().fg(if config.user_id.is_empty() {
                    Color::Red
                } else {
                    Color::Green
                }),
            ),
        ])),
    ];

    let config_block = List::new(config_items).block(
        Block::default()
            .title(" Configuration (↑↓ to select, Enter to edit) ")
            .borders(Borders::ALL),
    );
    f.render_widget(config_block, chunks[1]);

    let stats_text = vec![
        Line::from(vec![
            Span::raw("Status: "),
            Span::styled(
                if app.server_running { "● Running" } else { "○ Stopped" },
                Style::default().fg(if app.server_running {
                    Color::Green
                } else {
                    Color::Gray
                }),
            ),
        ]),
        Line::from(format!("Total Requests: {}", stats.total_requests)),
        Line::from(format!("Active Requests: {}", stats.active_requests)),
        Line::from(format!("Errors: {}", stats.errors)),
    ];
    let stats_block = Paragraph::new(stats_text)
        .block(Block::default().title(" Statistics ").borders(Borders::ALL));
    f.render_widget(stats_block, chunks[2]);

    let logs: Vec<ListItem> = app
        .logs
        .iter()
        .rev()
        .take(10)
        .map(|l| ListItem::new(Span::raw(l)))
        .collect();
    let logs_block = List::new(logs).block(Block::default().title(" Logs ").borders(Borders::ALL));
    f.render_widget(logs_block, chunks[3]);

    let help = if app.server_running {
        "q: Quit"
    } else {
        "s: Start Server | e/Enter: Edit | q: Quit"
    };
    let help_block = Paragraph::new(help)
        .style(Style::default().fg(Color::DarkGray))
        .block(Block::default().borders(Borders::ALL));
    f.render_widget(help_block, chunks[4]);

    if app.input_mode != InputMode::Normal {
        let popup_area = centered_rect(60, 20, f.area());
        f.render_widget(Clear, popup_area);

        let title = match app.input_mode {
            InputMode::EditUrl => "Edit Orchids URL",
            InputMode::EditPort => "Edit Listen Port",
            InputMode::EditToken => "Edit Token",
            InputMode::EditProjectId => "Edit Project ID",
            InputMode::EditUserId => "Edit User ID",
            _ => "",
        };

        let input = Paragraph::new(app.input_buffer.as_str())
            .style(Style::default().fg(Color::Yellow))
            .block(
                Block::default()
                    .title(title)
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::Cyan)),
            );
        f.render_widget(input, popup_area);
    }
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}
