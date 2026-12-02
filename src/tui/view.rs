//! Drawing. Everything here reads `App`; the only state it writes back is the
//! detail pane's scroll limit, which depends on the terminal size.

use std::sync::atomic::Ordering;

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::{App, DownloadStatus, InputKind, Overlay, Row, human_size, site_name};

struct Theme {
    ink: Color,
    muted: Color,
    edge: Color,
    accent: Color,
    selected: Color,
    bg: Color,
    error: Color,
    color: bool,
}

impl Theme {
    fn new(color: bool) -> Self {
        if color {
            Self {
                ink: Color::Rgb(230, 240, 240),
                muted: Color::Rgb(150, 175, 178),
                edge: Color::Rgb(50, 80, 84),
                accent: Color::Rgb(90, 200, 200),
                selected: Color::Rgb(20, 70, 74),
                bg: Color::Rgb(14, 28, 30),
                error: Color::Rgb(240, 120, 110),
                color,
            }
        } else {
            Self {
                ink: Color::Reset,
                muted: Color::Reset,
                edge: Color::Reset,
                accent: Color::Reset,
                selected: Color::Reset,
                bg: Color::Reset,
                error: Color::Reset,
                color,
            }
        }
    }

    fn base(&self) -> Style {
        Style::default().fg(self.ink).bg(self.bg)
    }

    fn muted(&self) -> Style {
        Style::default().fg(self.muted)
    }

    fn accent(&self) -> Style {
        let style = Style::default().fg(self.accent);
        if self.color {
            style
        } else {
            style.add_modifier(Modifier::BOLD)
        }
    }

    fn error(&self) -> Style {
        let style = Style::default().fg(self.error);
        if self.color {
            style
        } else {
            style.add_modifier(Modifier::BOLD)
        }
    }

    fn highlight(&self) -> Style {
        if self.color {
            Style::default()
                .bg(self.selected)
                .fg(self.ink)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().add_modifier(Modifier::REVERSED)
        }
    }

    fn block(&self, title: &str, focused: bool) -> Block<'static> {
        let edge = if focused { self.accent } else { self.edge };
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(edge))
            .title(Span::styled(format!(" {title} "), self.accent()))
    }
}

/// Server text can carry control characters; never let them reach the
/// terminal.
pub(super) fn safe(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// The number of terminal columns `text` takes (a wide character takes two).
fn cols(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// The longest run of `chars` that fits in `width` columns.
fn take_cols(chars: impl Iterator<Item = char>, width: usize) -> Vec<char> {
    let mut used = 0;
    chars
        .take_while(|c| {
            used += UnicodeWidthChar::width(*c).unwrap_or(0);
            used <= width
        })
        .collect()
}

/// Shorten `text` to `width` columns, ending in `…` when cut.
fn fit(text: &str, width: usize) -> String {
    if cols(text) <= width {
        return text.to_string();
    }
    if width == 0 {
        return String::new();
    }
    let mut out: String = take_cols(text.chars(), width - 1).into_iter().collect();
    out.push('…');
    out
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

pub(super) fn draw(frame: &mut Frame, app: &mut App) {
    let theme = Theme::new(app.color);
    let area = frame.area();
    frame.render_widget(Block::default().style(theme.base()), area);
    app.too_small = area.width < 20 || area.height < 8;
    if app.too_small {
        let text = if app.quit_armed {
            app.quit_prompt()
        } else {
            "Terminal too small · q quits"
        };
        let text = Paragraph::new(text)
            .style(theme.base())
            .wrap(Wrap { trim: true });
        frame.render_widget(text, area);
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(3),
            Constraint::Length(2),
        ])
        .split(area);
    draw_header(frame, app, &theme, rows[0]);
    draw_body(frame, app, &theme, rows[1]);
    draw_footer(frame, app, &theme, rows[2]);

    match &mut app.overlay {
        Overlay::None => {}
        Overlay::Help { scroll } => draw_help(frame, &theme, area, scroll),
        Overlay::Input { kind, text } => draw_input(frame, &theme, area, kind, text),
        Overlay::Reference { text, scroll } => draw_reference(frame, &theme, area, text, scroll),
    }
}

fn draw_header(frame: &mut Frame, app: &App, theme: &Theme, area: Rect) {
    let width = area.width as usize;
    let right = format!("{} · {}", app.profile, app.backend);
    let title = "SharePoint";
    let gap = width.saturating_sub(cols(title) + cols(&right) + 2);
    let top = if gap > 0 {
        Line::from(vec![
            Span::styled(format!(" {title}"), theme.accent()),
            Span::raw(" ".repeat(gap)),
            Span::styled(format!("{} ", safe(&right)), theme.muted()),
        ])
    } else {
        Line::from(Span::styled(format!(" {title}"), theme.accent()))
    };
    let crumb = fit(&safe(&app.location.label()), width.saturating_sub(2));
    let lines = vec![
        top,
        Line::from(Span::styled(
            format!(" {crumb}"),
            Style::default().fg(theme.ink),
        )),
    ];
    let block = Block::default()
        .borders(Borders::BOTTOM)
        .border_style(Style::default().fg(theme.edge));
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_body(frame: &mut Frame, app: &mut App, theme: &Theme, area: Rect) {
    if app.detail_full {
        draw_detail(frame, app, theme, area, true);
        return;
    }
    if area.width >= 100 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
            .split(area);
        draw_list(frame, app, theme, cols[0]);
        draw_detail(frame, app, theme, cols[1], false);
    } else if area.width >= 74 && area.height >= 19 {
        let parts = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(6), Constraint::Length(9)])
            .split(area);
        draw_list(frame, app, theme, parts[0]);
        draw_detail(frame, app, theme, parts[1], false);
    } else {
        draw_list(frame, app, theme, area);
    }
}

fn row_label(row: &Row) -> (String, String) {
    match row {
        Row::Site(site) => ("◆".into(), safe(site_name(site))),
        Row::Library(drive) => ("▤".into(), safe(&drive.name)),
        Row::Item { item, .. } if item.folder.is_some() => {
            ("▸".into(), format!("{}/", safe(&item.name)))
        }
        Row::Item { item, .. } => (" ".into(), safe(&item.name)),
    }
}

fn row_note(row: &Row) -> String {
    match row {
        Row::Site(site) => safe(&site.web_url),
        Row::Library(drive) => safe(&drive.drive_type),
        Row::Item { item, .. } if item.folder.is_some() => String::new(),
        Row::Item { item, .. } => item.size.map_or_else(|| "size unknown".into(), human_size),
    }
}

fn draw_list(frame: &mut Frame, app: &mut App, theme: &Theme, area: Rect) {
    let visible = app.visible_indices();
    let mut title = app.location.heading().to_string();
    if !app.filter.is_empty() {
        title = format!("{title} · filter \"{}\"", safe(&app.filter));
    }
    let block = theme.block(&title, true);
    let inner_width = area.width.saturating_sub(4) as usize;

    if visible.is_empty() {
        let text = if app.loading {
            "Loading…"
        } else if !app.filter.is_empty() {
            "Nothing matches the filter · Esc clears it"
        } else if app.failed.is_some() {
            // Only this listing's own failure: a warning from opening the
            // browser (a default site that would not open) is not one.
            "Could not load · r retries"
        } else {
            "Nothing here"
        };
        frame.render_widget(
            Paragraph::new(Span::styled(text, theme.muted()))
                .block(block)
                .wrap(Wrap { trim: true }),
            area,
        );
        return;
    }

    // The first row shown carries over from the last frame, so moving the
    // selection within the rows in view does not scroll the list. It never
    // leaves rows unused below the last one, as after a filter or a resize.
    // No highlight while the row to select is still being looked for: the
    // cursor row is not the one actions would apply to.
    let height = usize::from(block.inner(area).height);
    let selected = if app.pending_select.is_none() {
        visible.iter().position(|i| *i == app.selected)
    } else {
        None
    };
    let mut offset = app.list_offset.min(visible.len().saturating_sub(height));
    if let Some(at) = selected {
        if at < offset {
            offset = at;
        } else if height > 0 && at >= offset + height {
            offset = at + 1 - height;
        }
    }
    app.list_offset = offset;
    // Only the rows in view are built: a large folder costs no more to draw.
    let items: Vec<ListItem> = visible[offset..]
        .iter()
        .take(height)
        .map(|&i| {
            let (icon, name) = row_label(&app.rows[i]);
            let note = row_note(&app.rows[i]);
            let note_width = cols(&note);
            // The name takes priority; the note shows only when it fits.
            let room = inner_width.saturating_sub(2);
            let (name, note) = if note_width > 0 && cols(&name) + note_width + 2 <= room {
                let gap = room - cols(&name) - note_width;
                (name, format!("{}{note}", " ".repeat(gap)))
            } else {
                (fit(&name, room), String::new())
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!("{icon} "), theme.accent()),
                Span::raw(name),
                Span::styled(note, theme.muted()),
            ]))
        })
        .collect();
    let mut state = ListState::default().with_selected(selected.map(|at| at - offset));
    let list = List::new(items)
        .block(block)
        .highlight_style(theme.highlight());
    frame.render_stateful_widget(list, area, &mut state);
}

fn field<'a>(theme: &Theme, label: &'a str, value: String) -> Line<'a> {
    Line::from(vec![
        Span::styled(format!("{label:<10}"), theme.muted()),
        Span::raw(value),
    ])
}

fn detail_lines(app: &App, theme: &Theme) -> Vec<Line<'static>> {
    let Some(row) = app.selected_row() else {
        let text = if app.pending_select.is_some() {
            "Looking for the row to select · ↑/↓ picks another"
        } else {
            "Nothing selected"
        };
        return vec![Line::from(Span::styled(text, theme.muted()))];
    };
    let mut lines = vec![
        Line::from(Span::styled(safe(row.name()), theme.accent())),
        Line::from(""),
    ];
    match row {
        Row::Site(site) => {
            lines.push(field(theme, "Kind", "site".into()));
            lines.push(field(theme, "URL", safe(&site.web_url)));
            lines.push(field(theme, "Id", safe(&site.id)));
        }
        Row::Library(drive) => {
            lines.push(field(theme, "Kind", "library".into()));
            if !drive.drive_type.is_empty() {
                lines.push(field(theme, "Type", safe(&drive.drive_type)));
            }
            lines.push(field(theme, "Id", safe(&drive.id)));
        }
        Row::Item { item, path } => {
            let folder = item.folder.is_some();
            lines.push(field(
                theme,
                "Kind",
                if folder { "folder" } else { "file" }.into(),
            ));
            if !folder {
                let size = match item.size {
                    Some(bytes) => format!("{} ({bytes} bytes)", human_size(bytes)),
                    None => "unknown".into(),
                };
                lines.push(field(theme, "Size", size));
            }
            if let Some(modified) = &item.modified {
                lines.push(field(theme, "Modified", safe(modified)));
            }
            if let Some(created) = &item.created {
                lines.push(field(theme, "Created", safe(created)));
            }
            lines.push(field(
                theme,
                "Path",
                path.as_deref().map_or_else(|| "unknown".into(), safe),
            ));
            if let Some((site, drive)) = app.library() {
                lines.push(field(theme, "Library", safe(&drive.name)));
                lines.push(field(theme, "Site", safe(site_name(site))));
            }
            if let Some(url) = &item.web_url {
                lines.push(field(theme, "Web", safe(url)));
            }
        }
    }
    if let Some(reference) = app.reference() {
        lines.push(field(theme, "Reference", safe(&reference)));
    }
    lines.push(Line::from(""));
    let hint = match row {
        Row::Item { item, .. } if item.folder.is_none() => "d download · o open · y copy reference",
        Row::Library(_) => "Enter opens · y copy reference",
        _ => "Enter opens · o open · y copy reference",
    };
    lines.push(Line::from(Span::styled(hint, theme.muted())));
    lines
}

fn draw_detail(frame: &mut Frame, app: &mut App, theme: &Theme, area: Rect, full: bool) {
    let lines = detail_lines(app, theme);
    let title = if full {
        "DETAILS · Esc closes"
    } else {
        "DETAILS"
    };
    let block = theme.block(title, full);
    let inner = block.inner(area);
    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    let height = paragraph.line_count(inner.width) as u16;
    if full {
        app.detail_max_scroll = height.saturating_sub(inner.height);
        app.detail_scroll = app.detail_scroll.min(app.detail_max_scroll);
    }
    let scroll = if full { app.detail_scroll } else { 0 };
    frame.render_widget(paragraph.block(block).scroll((scroll, 0)), area);
}

/// How far a download has come, as the footer shows it.
pub(super) fn progress_text(dl: &DownloadStatus) -> String {
    let done = dl.progress.load(Ordering::Relaxed);
    // Without a known, non-zero total there is no fraction to show.
    match dl.size.filter(|&total| total > 0) {
        Some(total) => format!(
            "{} / {} ({}%)",
            human_size(done),
            human_size(total),
            u128::from(done.min(total)) * 100 / u128::from(total)
        ),
        None => human_size(done),
    }
}

fn draw_footer(frame: &mut Frame, app: &App, theme: &Theme, area: Rect) {
    let width = area.width as usize;
    let status = if let Some(dl) = &app.download {
        let progress = progress_text(dl);
        // The progress keeps its room; a long name gives way to it.
        let room = width.saturating_sub(4);
        let name = fit(&safe(&dl.name), room.saturating_sub(cols(&progress) + 1));
        Line::from(vec![
            Span::styled(" ↓ ", theme.accent()),
            Span::raw(fit(&format!("{name} {progress}"), room)),
        ])
    } else if let Some(outcome) = &app.download_outcome {
        let (text, style) = match outcome {
            Ok(text) => (text, theme.accent()),
            Err(text) => (text, theme.error()),
        };
        Line::from(Span::styled(
            format!(" {}", fit(&safe(text), width.saturating_sub(2))),
            style,
        ))
    } else {
        Line::from(Span::styled(
            format!(" {}", fit(&safe(&app.notice), width.saturating_sub(2))),
            theme.muted(),
        ))
    };
    let download_line = app.download.is_some() || app.download_outcome.is_some();
    let second = match &app.error {
        // Asked for by the last key press, so it outranks an older error.
        _ if app.quit_armed => Line::from(Span::styled(
            format!(" {}", fit(app.quit_prompt(), width.saturating_sub(2))),
            theme.accent(),
        )),
        Some(error) => Line::from(Span::styled(
            format!(" {}", fit(&safe(error), width.saturating_sub(2))),
            theme.error(),
        )),
        None if download_line => Line::from(Span::styled(
            format!(" {}", fit(&safe(&app.notice), width.saturating_sub(2))),
            theme.muted(),
        )),
        None => Line::from(Span::styled(
            fit(
                " ↵ open · esc back · / search · f filter · d download · o browser · y copy · ? help · q quit",
                width,
            ),
            theme.muted(),
        )),
    };
    frame.render_widget(Paragraph::new(vec![status, second]), area);
}

const HELP: &[(&str, &str)] = &[
    ("↑ ↓  j k", "move"),
    ("PgUp PgDn", "move by 10 (scroll details when open)"),
    ("g G  Home End", "first / last"),
    ("↵  →  l", "open site, library or folder; file details"),
    ("esc  ←  h", "close details, clear filter, or go back"),
    ("/", "search sites, or files in this folder"),
    ("f", "filter the loaded rows"),
    ("n", "load more"),
    ("r", "refresh"),
    ("b", "back to the site list"),
    ("d", "download the selected file"),
    ("o", "open in the browser"),
    ("y", "copy a reference the CLI accepts"),
    ("q  ctrl-c", "quit"),
];

/// The key list in a bordered panel. Too tall for the terminal, it scrolls;
/// `scroll` is kept within the text.
fn draw_help(frame: &mut Frame, theme: &Theme, area: Rect, scroll: &mut u16) {
    let lines: Vec<Line> = HELP
        .iter()
        .map(|(keys, what)| {
            Line::from(vec![
                Span::styled(format!("{keys:<15}"), theme.accent()),
                Span::raw(*what),
            ])
        })
        .collect();
    let paragraph = Paragraph::new(lines)
        .style(theme.base())
        .wrap(Wrap { trim: false });
    let width = area.width.min(64);
    // The border takes a column on each side and a row above and below.
    let lines = u16::try_from(paragraph.line_count(width.saturating_sub(2))).unwrap_or(u16::MAX);
    let rect = centered(area, width, lines.saturating_add(2));
    let overflow = lines.saturating_sub(rect.height.saturating_sub(2));
    *scroll = (*scroll).min(overflow);
    let title = if overflow > 0 {
        "KEYS · ↑/↓ scrolls · any other key closes"
    } else {
        "KEYS · any key closes"
    };
    frame.render_widget(Clear, rect);
    frame.render_widget(
        paragraph
            .scroll((*scroll, 0))
            .block(theme.block(title, true)),
        rect,
    );
}

/// The whole reference, wrapped across the full width with no side borders,
/// so a terminal selection picks up nothing but the text. Taller than the
/// terminal, it scrolls; `scroll` is kept within the text.
fn draw_reference(frame: &mut Frame, theme: &Theme, area: Rect, reference: &str, scroll: &mut u16) {
    let lines = vec![
        Line::from(safe(reference)),
        Line::default(),
        Line::from(Span::styled(
            "Sent to the clipboard through the terminal (OSC 52). If your terminal \
             does not support that, select the text above, or press p to print it \
             on a line of its own, which selects whole where it wraps here.",
            theme.muted(),
        )),
    ];
    let paragraph = Paragraph::new(lines)
        .style(theme.base())
        .wrap(Wrap { trim: false });
    let lines = u16::try_from(paragraph.line_count(area.width)).unwrap_or(u16::MAX);
    let rect = centered(area, area.width, lines.saturating_add(2));
    let overflow = lines.saturating_sub(rect.height.saturating_sub(2));
    *scroll = (*scroll).min(overflow);
    let title = if overflow > 0 {
        "CLI REFERENCE · ↑/↓ scrolls · any other key closes"
    } else {
        "CLI REFERENCE · any key closes"
    };
    frame.render_widget(Clear, rect);
    frame.render_widget(
        paragraph.scroll((*scroll, 0)).block(
            theme
                .block(title, true)
                .borders(Borders::TOP | Borders::BOTTOM),
        ),
        rect,
    );
}

fn draw_input(frame: &mut Frame, theme: &Theme, area: Rect, kind: &InputKind, text: &str) {
    let (title, hint) = match kind {
        InputKind::Search => ("SEARCH", "↵ search · esc cancel"),
        InputKind::Filter => ("FILTER", "↵ apply · empty clears · esc cancel"),
        InputKind::Download(_) => (
            "SAVE AS",
            "↵ save · relative to the start folder · ~/ for home · esc cancel",
        ),
    };
    let rect = centered(area, 72, 5);
    let width = rect.width.saturating_sub(4) as usize;
    // Keep the end of long input in view, where the cursor is, leaving a
    // column for the cursor.
    let shown: String = {
        let mut tail = take_cols(safe(text).chars().rev(), width.saturating_sub(1));
        tail.reverse();
        tail.into_iter().collect()
    };
    let lines = vec![
        Line::from(vec![Span::raw(shown), Span::styled("▏", theme.accent())]),
        Line::from(Span::styled(fit(hint, width), theme.muted())),
    ];
    frame.render_widget(Clear, rect);
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme.base())
            .block(theme.block(title, true)),
        rect,
    );
}
