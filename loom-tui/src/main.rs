//! `loom-tui`: a small dashboard over the live niri state.
//!
//! The TUI is read-only except for focusing the selected window. It uses the
//! shared `loom-state` event cache, so it does not poll the compositor.

use std::io::{self, stdout};
use std::time::Duration;

use crossterm::cursor::Show;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use loom_state::{State, StateClient};
use niri_ipc::{HdrModeArg, HdrToSet, OutputAction, Request};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, Paragraph, Tabs, Wrap};
use ratatui::{Frame, Terminal};

const TABS: [&str; 3] = ["Overview", "Windows", "Outputs"];

struct App {
    state: Option<StateClient>,
    tab: usize,
    selected: usize,
    selected_output: usize,
    message: String,
    help: bool,
}

impl App {
    fn new() -> Self {
        let (state, message) = match StateClient::connect() {
            Ok(state) => (Some(state), String::new()),
            Err(err) => (None, err),
        };
        Self {
            state,
            tab: 0,
            selected: 0,
            selected_output: 0,
            message,
            help: false,
        }
    }

    fn snapshot(&self) -> State {
        self.state
            .as_ref()
            .map(StateClient::snapshot)
            .unwrap_or_default()
    }

    fn connected(&self) -> bool {
        self.state.as_ref().is_some_and(StateClient::is_connected)
    }

    fn next_tab(&mut self) {
        self.tab = (self.tab + 1) % TABS.len();
        self.selected = 0;
    }

    fn move_selection(&mut self, delta: isize, len: usize) {
        if len == 0 {
            self.selected = 0;
        } else if delta < 0 {
            self.selected = self.selected.saturating_sub(1);
        } else {
            self.selected = (self.selected + 1).min(len - 1);
        }
    }

    fn refresh_outputs(&self) {
        if let Some(state) = &self.state {
            let _ = state.refresh_outputs();
        }
    }

    /// Sends one request over the live compositor socket. The path is
    /// re-discovered on every action so a compositor restart (the socket name
    /// embeds its pid) does not leave actions pointed at a dead path.
    fn send_action(&mut self, request: Request) -> Result<(), String> {
        let Some(path) = loom_state::default_socket_path() else {
            return Err("no compositor socket discovered".to_owned());
        };
        send_request(&path, request.clone()).or_else(
            |first| match loom_state::default_socket_path() {
                Some(fresh) if fresh != path => send_request(&fresh, request),
                _ => Err(first),
            },
        )
    }

    fn focus_selected(&mut self, state: &State) {
        clamp_index(&mut self.selected, state.windows.len());
        let Some(window) = state.windows.get(self.selected) else {
            self.message = "no windows reported".to_owned();
            return;
        };
        let id = window.id;
        match self.send_action(Request::Action(niri_ipc::Action::FocusWindow { id })) {
            Ok(()) => self.message = format!("focused window {id}"),
            Err(err) => self.message = err,
        }
    }

    fn selected_output_name(&self, state: &State) -> Option<String> {
        state.outputs.keys().nth(self.selected_output).cloned()
    }

    fn close_selected(&mut self, state: &State) {
        clamp_index(&mut self.selected, state.windows.len());
        let Some(window) = state.windows.get(self.selected) else {
            self.message = "no windows reported".to_owned();
            return;
        };
        let id = window.id;
        match self.send_action(Request::Action(niri_ipc::Action::CloseWindow {
            id: Some(id),
        })) {
            Ok(()) => self.message = format!("closed window {id}"),
            Err(err) => self.message = err,
        }
    }

    fn fullscreen_selected(&mut self, state: &State) {
        clamp_index(&mut self.selected, state.windows.len());
        let Some(window) = state.windows.get(self.selected) else {
            self.message = "no windows reported".to_owned();
            return;
        };
        let id = window.id;
        match self.send_action(Request::Action(niri_ipc::Action::FullscreenWindow {
            id: Some(id),
        })) {
            Ok(()) => self.message = format!("toggled fullscreen on {id}"),
            Err(err) => self.message = err,
        }
    }

    fn cycle_hdr(&mut self) {
        self.refresh_outputs();
        let state = self.snapshot();
        clamp_index(&mut self.selected_output, state.outputs.len());
        let Some(name) = self.selected_output_name(&state) else {
            self.message = "no outputs reported".to_owned();
            return;
        };
        let Some(output) = state.outputs.get(&name) else {
            return;
        };
        let next = next_hdr_mode(output.hdr_mode);
        let request = Request::Output {
            output: name.clone(),
            action: OutputAction::Hdr {
                hdr: HdrToSet {
                    mode: next,
                    reference_luminance: output.hdr_reference_luminance,
                },
            },
        };
        match self.send_action(request) {
            Ok(()) => {
                self.refresh_outputs();
                self.message = format!("{name}: HDR {}", hdr_mode_name(next));
            }
            Err(err) => self.message = err,
        }
    }

    fn step_brightness(&mut self, up: bool) {
        self.refresh_outputs();
        let state = self.snapshot();
        clamp_index(&mut self.selected_output, state.outputs.len());
        let Some(name) = self.selected_output_name(&state) else {
            self.message = "no outputs reported".to_owned();
            return;
        };
        let Some(output) = state.outputs.get(&name) else {
            return;
        };
        if !output.hdr_active && output.hdr_mode != HdrModeArg::On {
            self.message = format!("{name}: software brightness needs HDR");
            return;
        }
        let next = next_luminance(
            output.hdr_reference_luminance.unwrap_or(203.0),
            up,
            output.hdr_peak_luminance,
        );
        let request = Request::Output {
            output: name.clone(),
            action: OutputAction::Hdr {
                hdr: HdrToSet {
                    mode: output.hdr_mode,
                    reference_luminance: Some(next),
                },
            },
        };
        match self.send_action(request) {
            Ok(()) => {
                self.refresh_outputs();
                self.message = format!("{name}: reference luminance {next}");
            }
            Err(err) => self.message = err,
        }
    }

    fn reload_config(&mut self) {
        match self.send_action(Request::Action(niri_ipc::Action::LoadConfigFile {
            path: None,
        })) {
            Ok(()) => self.message = "config reloaded".to_owned(),
            Err(err) => self.message = err,
        }
    }
}

fn clamp_index(index: &mut usize, len: usize) {
    *index = if len == 0 { 0 } else { (*index).min(len - 1) };
}

fn next_hdr_mode(mode: HdrModeArg) -> HdrModeArg {
    match mode {
        HdrModeArg::Auto => HdrModeArg::Hybrid,
        HdrModeArg::Hybrid => HdrModeArg::On,
        HdrModeArg::On => HdrModeArg::Off,
        HdrModeArg::Off => HdrModeArg::Auto,
    }
}

/// Mirrors `loom brightness`: a 5% step in whole nits, clamped to 50 cd/m²
/// and the sink's effective peak (1000 when unknown or implausibly small).
fn next_luminance(reference: f64, up: bool, peak: Option<f64>) -> f64 {
    let delta = reference * 5.0 / 100.0;
    let value = if up {
        reference + delta
    } else {
        reference - delta
    };
    let max = peak.filter(|peak| *peak > 50.0).unwrap_or(1000.0);
    value.trunc().clamp(50.0, max)
}

fn send_request(path: &std::path::Path, request: Request) -> Result<(), String> {
    let mut socket =
        niri_ipc::socket::Socket::connect_to(path).map_err(|err| format!("niri IPC: {err}"))?;
    match socket.send(request) {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(message)) => Err(message),
        Err(err) => Err(format!("niri IPC: {err}")),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => {}
        [arg] if arg == "--help" || arg == "-h" => {
            println!(
                "loom-tui\n\nA terminal dashboard for Loom.\n\n\
                 Usage: loom-tui [--help|-h] [--version|-V]\n\n\
                 Keys: q quit, Tab switch, j/k move, Enter focus window,\n\
                       x close window, f fullscreen, h cycle HDR, b/B brightness,\n\
                       r reload config, ? help"
            );
            return Ok(());
        }
        [arg] if arg == "--version" || arg == "-V" => {
            println!("loom-tui {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => {
            eprintln!("loom-tui: unexpected argument(s): {}", args.join(" "));
            std::process::exit(2);
        }
    }
    let mut app = App::new();
    enable_raw_mode()?;
    let _guard = TerminalGuard;
    let mut out = stdout();
    execute!(out, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(out);
    let mut terminal = Terminal::new(backend)?;
    run(&mut terminal, &mut app)?;
    Ok(())
}

/// Restores the terminal on normal exit, an early error, or a panic unwind.
struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(stdout(), LeaveAlternateScreen, Show);
    }
}

fn run(
    terminal: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
    app: &mut App,
) -> io::Result<()> {
    loop {
        while app
            .state
            .as_ref()
            .is_some_and(|state| state.try_recv().is_some())
        {}
        terminal.draw(|frame| ui(frame, app))?;

        if !event::poll(Duration::from_millis(100))? {
            continue;
        }
        let Event::Key(KeyEvent {
            code, modifiers, ..
        }) = event::read()?
        else {
            continue;
        };
        if modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
            return Ok(());
        }
        match code {
            KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
            KeyCode::Tab | KeyCode::Right => app.next_tab(),
            KeyCode::BackTab | KeyCode::Left => {
                app.tab = (app.tab + TABS.len() - 1) % TABS.len();
                app.selected = 0;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                let state = app.snapshot();
                let len = if app.tab == 2 {
                    state.outputs.len()
                } else {
                    state.windows.len()
                };
                if app.tab == 2 {
                    app.selected_output = (app.selected_output + 1).min(len.saturating_sub(1));
                } else {
                    app.move_selection(1, len);
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if app.tab == 2 {
                    app.selected_output = app.selected_output.saturating_sub(1);
                } else {
                    app.move_selection(-1, 1);
                }
            }
            KeyCode::Char('?') => app.help = !app.help,
            KeyCode::Enter if app.tab == 1 => {
                let state = app.snapshot();
                app.focus_selected(&state);
            }
            KeyCode::Char('x') if app.tab == 1 => {
                let state = app.snapshot();
                app.close_selected(&state);
            }
            KeyCode::Char('f') if app.tab == 1 => {
                let state = app.snapshot();
                app.fullscreen_selected(&state);
            }
            KeyCode::Char('h') if app.tab == 2 => app.cycle_hdr(),
            KeyCode::Char('b') if app.tab == 2 => app.step_brightness(true),
            KeyCode::Char('B') if app.tab == 2 => app.step_brightness(false),
            KeyCode::Char('r') => app.reload_config(),
            _ => {}
        }
    }
}

fn hdr_mode_name(mode: HdrModeArg) -> &'static str {
    match mode {
        HdrModeArg::Auto => "auto",
        HdrModeArg::Hybrid => "hybrid",
        HdrModeArg::On => "on",
        HdrModeArg::Off => "off",
    }
}

fn ui(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(3),
            Constraint::Min(5),
            Constraint::Length(1),
        ])
        .split(area);

    let title = Line::from(vec![
        Span::styled(
            " Loom ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  HDR dashboard"),
    ]);
    frame.render_widget(Paragraph::new(title), chunks[0]);

    let tabs = Tabs::new(TABS.iter().map(|tab| Line::from(*tab)))
        .select(app.tab)
        .block(Block::default().borders(Borders::ALL))
        .highlight_style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        );
    frame.render_widget(tabs, chunks[1]);

    let state = app.snapshot();
    if app.help {
        let help = "q/Esc quit   Tab/←/→ switch   j/k move   Enter focus\n\
                    x close window   f fullscreen   h cycle HDR   b/B brightness\n\
                    r reload config   ? close help";
        frame.render_widget(
            Paragraph::new(help).block(Block::default().title("Help").borders(Borders::ALL)),
            chunks[2],
        );
    } else {
        match app.tab {
            0 => overview(frame, chunks[2], &state),
            1 => windows(frame, chunks[2], &state, app.selected),
            2 => outputs(frame, chunks[2], &state, app.selected_output),
            _ => {}
        }
    }

    let status = if app.connected() {
        match app.tab {
            1 => format!(
                "{}  ·  {} windows  ·  Enter focus  x close  f fullscreen  ? help",
                app.message,
                state.windows.len()
            ),
            2 => format!(
                "{}  ·  {} outputs  ·  h HDR  b/B brightness  r reload  ? help",
                app.message,
                state.outputs.len()
            ),
            _ => format!(
                "{}  ·  {} windows  ·  q quit  Tab switch  ? help",
                app.message,
                state.windows.len()
            ),
        }
    } else {
        format!("disconnected: {}  ·  ? help", app.message)
    };
    frame.render_widget(
        Paragraph::new(status).style(Style::default().fg(if app.connected() {
            Color::DarkGray
        } else {
            Color::Red
        })),
        chunks[3],
    );
}

fn overview(frame: &mut Frame, area: Rect, state: &State) {
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(42), Constraint::Percentage(58)])
        .split(area);

    let mut lines = Vec::new();
    for (name, output) in &state.outputs {
        let active = output
            .logical
            .as_ref()
            .map(|logical| format!("{}x{}", logical.width, logical.height))
            .unwrap_or_else(|| "off".to_owned());
        lines.push(Line::from(vec![
            Span::styled(name.clone(), Style::default().add_modifier(Modifier::BOLD)),
            Span::raw(format!(
                "  {active}  HDR {} / ref {}",
                hdr_mode_name(output.hdr_mode),
                output.hdr_reference_luminance.unwrap_or(203.0)
            )),
        ]));
        for workspace in state.workspaces_on(name) {
            let marker = if workspace.is_focused {
                "●"
            } else if workspace.is_active {
                "○"
            } else {
                "·"
            };
            let label = workspace
                .name
                .clone()
                .unwrap_or_else(|| workspace.idx.to_string());
            let windows = state.windows_on(workspace.id).len();
            lines.push(Line::from(format!("  {marker} {label}  ({windows})")));
        }
    }
    if lines.is_empty() {
        lines.push(Line::from("no outputs reported yet"));
    }
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::default()
                .title("Outputs and workspaces")
                .borders(Borders::ALL),
        ),
        columns[0],
    );

    let mut windows = Vec::new();
    for window in &state.windows {
        let app = window.app_id.as_deref().unwrap_or("?");
        let title = window.title.as_deref().unwrap_or("untitled");
        windows.push(Line::from(format!(
            "{} {:>4}  {app}: {title}",
            if window.is_focused { "»" } else { " " },
            window.id
        )));
    }
    frame.render_widget(
        Paragraph::new(windows)
            .wrap(Wrap { trim: true })
            .block(Block::default().title("Windows").borders(Borders::ALL)),
        columns[1],
    );
}

fn windows(frame: &mut Frame, area: Rect, state: &State, selected: usize) {
    let items = state
        .windows
        .iter()
        .map(|window| {
            let app = window.app_id.as_deref().unwrap_or("?");
            let title = window.title.as_deref().unwrap_or("untitled");
            let ws = window
                .workspace_id
                .map(|id| id.to_string())
                .unwrap_or_else(|| "-".to_owned());
            let marker = if window.is_focused { "●" } else { " " };
            ListItem::new(format!(
                "{marker} {:>4}  ws {ws:<4}  {app}: {title}",
                window.id
            ))
        })
        .collect::<Vec<_>>();
    let list = List::new(items)
        .block(Block::default().title("Windows").borders(Borders::ALL))
        .highlight_style(
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        );
    let mut list_state = ratatui::widgets::ListState::default();
    if !state.windows.is_empty() {
        list_state.select(Some(selected.min(state.windows.len() - 1)));
    }
    frame.render_stateful_widget(list, area, &mut list_state);
}

fn outputs(frame: &mut Frame, area: Rect, state: &State, selected: usize) {
    let mut lines = Vec::new();
    for (index, (name, output)) in state.outputs.iter().enumerate() {
        lines.push(Line::from(vec![
            Span::raw(if index == selected { "» " } else { "  " }),
            Span::styled(name.clone(), Style::default().add_modifier(Modifier::BOLD)),
            Span::raw(format!(
                "  {}  HDR {}  active={}  ref={}",
                output.make,
                hdr_mode_name(output.hdr_mode),
                output.hdr_active,
                output.hdr_reference_luminance.unwrap_or(203.0)
            )),
        ]));
        if let Some(logical) = &output.logical {
            lines.push(Line::from(format!(
                "  {}x{} at {},{} scale {}",
                logical.width, logical.height, logical.x, logical.y, logical.scale
            )));
        }
        if let Some(mode) = output
            .current_mode
            .and_then(|index| output.modes.get(index))
        {
            lines.push(Line::from(format!(
                "  mode {}x{} @ {:.2} Hz",
                mode.width,
                mode.height,
                mode.refresh_rate as f64 / 1000.
            )));
        }
    }
    if lines.is_empty() {
        lines.push(Line::from("no outputs"));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .block(Block::default().title("Outputs").borders(Borders::ALL))
            .wrap(Wrap { trim: true }),
        area,
    );
}

/// Renders one frame into a test backend. Kept small and public for the tests.
#[cfg(test)]
fn render_text(app: &App, width: u16, height: u16) -> String {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|frame| ui(frame, app)).unwrap();
    let buffer = terminal.backend().buffer();
    buffer
        .content()
        .chunks(width as usize)
        .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_cycle_and_selection_is_clamped() {
        let mut app = App {
            state: None,
            tab: 0,
            selected: 0,
            selected_output: 0,
            message: String::new(),
            help: false,
        };
        app.next_tab();
        assert_eq!(app.tab, 1);
        app.move_selection(1, 2);
        assert_eq!(app.selected, 1);
        app.move_selection(1, 2);
        assert_eq!(app.selected, 1);
        app.move_selection(-1, 2);
        assert_eq!(app.selected, 0);
    }

    #[test]
    fn disconnected_dashboard_still_renders() {
        let app = App {
            state: None,
            tab: 0,
            selected: 0,
            selected_output: 0,
            message: "test".to_owned(),
            help: false,
        };
        let text = render_text(&app, 80, 20);
        assert!(text.contains("Loom"));
        assert!(text.contains("disconnected"));
    }

    #[test]
    fn focus_window_uses_a_direct_request() {
        // The action is constructed directly; no compositor is required here.
        let action = niri_ipc::Action::FocusWindow { id: 9 };
        assert_eq!(
            serde_json::to_string(&Request::Action(action)).unwrap(),
            "{\"Action\":{\"FocusWindow\":{\"id\":9}}}"
        );
    }

    #[test]
    fn hdr_cycle_wraps_through_all_modes() {
        let mut mode = HdrModeArg::Auto;
        for expected in [
            HdrModeArg::Hybrid,
            HdrModeArg::On,
            HdrModeArg::Off,
            HdrModeArg::Auto,
        ] {
            mode = next_hdr_mode(mode);
            assert_eq!(mode, expected);
        }
    }

    #[test]
    fn luminance_steps_five_percent_and_clamps_to_peak() {
        assert_eq!(next_luminance(200.0, true, None), 210.0);
        assert_eq!(next_luminance(200.0, false, None), 190.0);
        assert_eq!(next_luminance(200.0, true, Some(205.0)), 205.0);
        assert_eq!(next_luminance(50.0, false, Some(600.0)), 50.0);
        assert_eq!(next_luminance(990.0, true, None), 1000.0);
        // An implausibly low peak is ignored, matching `loom brightness`.
        assert_eq!(next_luminance(200.0, false, Some(30.0)), 190.0);
    }

    #[test]
    fn selection_indices_clamp_to_current_list() {
        let mut selected = 5;
        clamp_index(&mut selected, 3);
        assert_eq!(selected, 2);
        clamp_index(&mut selected, 0);
        assert_eq!(selected, 0);
    }
}
