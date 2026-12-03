//! Interactive browser for sites, libraries, folders and files, backed by the
//! same profile, backend and session as the other commands.
//!
//! The workspace only reads from SharePoint. Its one local effect is saving a
//! downloaded file, which goes through the same no-clobber staging as
//! `files download`.

mod view;

use std::collections::{HashMap, HashSet};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use base64::Engine as _;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::cursor::Show;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use tokio::task::JoinHandle;

use crate::backend::{Backend, Located};
use crate::cli::Runtime;
use crate::config::BackendKind;
use crate::error::{CliError, Result};
use crate::graph::drives::{Drive, DriveItem, encode_path_segments, known_full_path};
use crate::graph::sites::Site;
use crate::reference::{SiteRef, is_view_page, parse, percent_decode};

/// Rows a page-up/page-down key moves the selection by.
const PAGE_STEP: isize = 10;
/// Longest text the single-line input accepts, in characters.
const INPUT_LIMIT: usize = 1024;

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> Result<Self> {
        enable_raw_mode()?;
        let guard = Self;
        execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste)?;
        Ok(guard)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            DisableBracketedPaste,
            LeaveAlternateScreen,
            Show
        );
    }
}

/// Where the browser is. Folder and search paths are library-relative:
/// `""` for the library root, otherwise `/A/B`.
#[derive(Clone, Debug)]
enum Location {
    Sites {
        query: Option<String>,
    },
    Libraries {
        site: Site,
    },
    Folder {
        site: Site,
        drive: Drive,
        path: String,
    },
    Search {
        site: Site,
        drive: Drive,
        folder: String,
        query: String,
    },
}

impl Location {
    fn home() -> Self {
        Self::Sites { query: None }
    }

    /// Identity used to match responses to the current view and to remember
    /// the selection per view.
    fn key(&self) -> String {
        match self {
            Self::Sites { query } => format!("sites:{}", query.as_deref().unwrap_or("")),
            Self::Libraries { site } => format!("libraries:{}", site.id),
            Self::Folder { drive, path, .. } => format!("folder:{}:{path}", drive.id),
            Self::Search {
                drive,
                folder,
                query,
                ..
            } => format!("search:{}:{folder}:{query}", drive.id),
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Sites { query: None } => "Sites".into(),
            Self::Sites { query: Some(q) } => format!("Sites  ·  search \"{q}\""),
            Self::Libraries { site } => site_name(site).into(),
            Self::Folder { site, drive, path } => {
                format!("{}  /  {}{path}", site_name(site), drive.name)
            }
            Self::Search {
                site,
                drive,
                folder,
                query,
            } => format!(
                "{}  /  {}{folder}  ·  search \"{query}\"",
                site_name(site),
                drive.name
            ),
        }
    }

    fn heading(&self) -> &'static str {
        match self {
            Self::Sites { .. } => "SITES",
            Self::Libraries { .. } => "LIBRARIES",
            Self::Folder { .. } => "FILES",
            Self::Search { .. } => "SEARCH RESULTS",
        }
    }

    /// What the rows here are called, for a count of `n`.
    fn noun(&self, n: usize) -> &'static str {
        let (one, many) = match self {
            Self::Sites { .. } => ("site", "sites"),
            Self::Libraries { .. } => ("library", "libraries"),
            Self::Folder { .. } => ("item", "items"),
            Self::Search { .. } => ("result", "results"),
        };
        if n == 1 { one } else { many }
    }

    /// The location Esc returns to, unless a search remembers its origin.
    fn parent(&self) -> Option<Self> {
        match self {
            Self::Sites { query: None } => None,
            Self::Sites { query: Some(_) } => Some(Self::home()),
            Self::Libraries { .. } => Some(Self::home()),
            Self::Folder { site, drive, path } => Some(if path.is_empty() {
                Self::Libraries { site: site.clone() }
            } else {
                Self::Folder {
                    site: site.clone(),
                    drive: drive.clone(),
                    path: parent_path(path).to_string(),
                }
            }),
            Self::Search {
                site,
                drive,
                folder,
                ..
            } => Some(Self::Folder {
                site: site.clone(),
                drive: drive.clone(),
                path: folder.clone(),
            }),
        }
    }
}

fn site_name(site: &Site) -> &str {
    if site.display_name.is_empty() {
        &site.web_url
    } else {
        &site.display_name
    }
}

/// `"/A/B"` → `"/A"`, `"/A"` → `""`.
fn parent_path(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn child_path(folder: &str, name: &str) -> String {
    format!("{folder}/{name}")
}

/// Shown while a key that acts on a row waits for the row to select.
const STILL_LOOKING: &str = "Still looking for the row to select · ↑/↓ picks another";
/// Added to the listing notice when the row to select never turned up.
const NOT_FOUND: &str = "the row to select is not here";
/// The key comes first, so a narrow terminal that cuts the line still shows it.
const QUIT_WHILE_DOWNLOADING: &str =
    "y quits and cancels the running download · any other key keeps it";
/// The same question once the download it was asked for has ended: the
/// answer still decides, so a `y` meant for it never acts as another key.
const QUIT_AFTER_DOWNLOAD: &str = "y quits; the download has ended · any other key stays";

/// The notice after a listing request fails; `r` sends it again.
const RETRY: &str = "Request failed · r to retry";

/// Why a search result without a known folder cannot be opened, downloaded
/// or referenced.
const UNPLACED: &str = "The service did not say which folder this result is in";
const NO_LIBRARY_ADDRESS: &str =
    "No CLI reference for this row: the service did not give the library's address";
/// Why a row whose reference would lead elsewhere has none: a library's view
/// page, `/Forms/<view>.aspx`, reads as the library root.
const NO_REFERENCE: &str = "No CLI reference for this row: a reference would open another location";

#[derive(Clone, Debug)]
enum Row {
    Site(Site),
    Library(Drive),
    /// `path` is library-relative, e.g. `/Plans/Q4 plan.txt`, or `None` for a
    /// search result the service returned without its folder.
    /// Boxed: a drive item is several times the size of the other variants.
    Item {
        item: Box<DriveItem>,
        path: Option<String>,
    },
}

impl Row {
    /// What tells this row apart from the others in its listing: the
    /// service's id, or the row's address when the service sent no id (a
    /// REST search result without one). `None` when neither is known; such
    /// a row matches nothing, not even another row like it.
    fn identity(&self) -> Option<&str> {
        let (id, address) = match self {
            Self::Site(site) => (&site.id, Some(site.web_url.as_str())),
            Self::Library(drive) => (&drive.id, drive.root_folder.as_deref()),
            Self::Item { item, .. } => (&item.id, item.web_url.as_deref()),
        };
        Some(id.as_str())
            .filter(|id| !id.is_empty())
            .or_else(|| address.filter(|address| !address.is_empty()))
    }

    fn name(&self) -> &str {
        match self {
            Self::Site(site) => site_name(site),
            Self::Library(drive) => &drive.name,
            Self::Item { item, .. } => &item.name,
        }
    }

    fn is_file(&self) -> bool {
        matches!(self, Self::Item { item, .. } if item.folder.is_none())
    }
}

#[derive(Clone, Debug)]
enum Request {
    /// `page` is a continuation URL from the previous response; `None` loads
    /// the first page and replaces the rows.
    List {
        location: Location,
        page: Option<String>,
    },
}

#[derive(Debug)]
struct Listing {
    rows: Vec<Row>,
    next: Option<String>,
    /// The page actually fetched; a repeat means the service is looping.
    fetched: String,
    total: Option<usize>,
}

struct Job {
    request: Request,
    task: JoinHandle<Result<Listing>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A file transfer chosen in the download prompt.
#[derive(Clone, Debug)]
struct DownloadPlan {
    site: Site,
    drive: Drive,
    path: String,
    name: String,
    size: Option<u64>,
}

struct Download {
    name: String,
    dest: PathBuf,
    size: Option<u64>,
    progress: Arc<AtomicU64>,
    task: JoinHandle<Result<u64>>,
}

impl Drop for Download {
    fn drop(&mut self) {
        // Aborting drops the staged temporary file, so no partial file remains.
        self.task.abort();
    }
}

#[derive(Clone, Debug)]
enum InputKind {
    Search,
    Filter,
    Download(Box<DownloadPlan>),
}

#[derive(Debug)]
enum Overlay {
    None,
    /// The key list; `scroll` is the first wrapped line shown, for a
    /// terminal too short to show it whole.
    Help {
        scroll: u16,
    },
    Input {
        kind: InputKind,
        text: String,
    },
    /// The CLI reference `y` sent to the clipboard, shown whole so it can be
    /// read or selected where the terminal ignores the clipboard request.
    /// `scroll` is the first wrapped line shown, for a reference taller than
    /// the terminal.
    Reference {
        text: String,
        scroll: u16,
    },
}

/// The scroll position a key moves a scrolling panel to, or `None` for a
/// key that closes it. The view keeps the position within the text.
fn scrolled(scroll: u16, key: KeyCode) -> Option<u16> {
    match key {
        KeyCode::Up | KeyCode::Char('k') => Some(scroll.saturating_sub(1)),
        KeyCode::Down | KeyCode::Char('j') => Some(scroll.saturating_add(1)),
        _ => None,
    }
}

#[derive(Debug)]
enum Action {
    None,
    Fetch(Request),
    Download {
        plan: DownloadPlan,
        dest: PathBuf,
    },
    Open(String),
    Copy(String),
    /// Print the reference outside the browser, where the terminal wraps it
    /// as one line that selects and copies whole.
    Reveal(String),
    Quit,
}

struct App {
    profile: String,
    backend: &'static str,
    color: bool,
    cwd: PathBuf,
    location: Location,
    /// Where Esc returns to from a search, so it goes back to the folder or
    /// site list the search started from.
    return_to: Option<Location>,
    /// The site search the current site was opened from, so Esc from its
    /// library list goes back to those results rather than the plain list.
    site_search: Option<String>,
    rows: Vec<Row>,
    /// The identities of `rows`, so a later page drops a row already listed
    /// without comparing it with every row loaded before it.
    row_ids: HashSet<String>,
    selected: usize,
    /// The first visible row the list showed last, kept so the list scrolls
    /// only when the selection leaves the rows in view.
    list_offset: usize,
    filter: String,
    total: Option<usize>,
    next: Option<String>,
    seen_pages: HashSet<String>,
    /// Per location left: the row selected there, so coming back selects it
    /// again.
    selections: HashMap<String, Remembered>,
    /// Pages of the current location loaded so far.
    pages_loaded: usize,
    /// Row to select once it turns up in the current location's listing.
    pending_select: Option<Wanted>,
    /// How many more pages to read looking for `pending_select`; `None`
    /// reads to the end (a linked file, which the user has not seen yet).
    pending_pages: Option<usize>,
    /// The page budget the search for `pending_select` started with, so a
    /// reload that restarts it from the first page gets the whole budget again.
    pending_budget: Option<usize>,
    /// The listing request that last failed, which `r` sends again: a later
    /// page is retried where it failed rather than from the first page.
    failed: Option<Request>,
    loading: bool,
    detail_full: bool,
    detail_scroll: u16,
    detail_max_scroll: u16,
    notice: String,
    error: Option<String>,
    overlay: Overlay,
    download: Option<DownloadStatus>,
    /// How the last download ended, shown until the next key press. Kept
    /// apart from `notice` and `error`, which listings overwrite.
    download_outcome: Option<std::result::Result<String, String>>,
    quit_armed: bool,
    /// The last frame was too small to draw anything but a warning; set by
    /// the view. Keys then do nothing but quit, since no prompt, row or
    /// confirmation they would act on is visible.
    too_small: bool,
}

/// What the view shows about a running download.
#[derive(Clone, Debug)]
struct DownloadStatus {
    name: String,
    /// `None` when the service did not report the file's size.
    size: Option<u64>,
    progress: Arc<AtomicU64>,
}

impl App {
    fn new(
        profile: &str,
        backend: BackendKind,
        color: bool,
        cwd: PathBuf,
        start: Location,
    ) -> Self {
        Self {
            profile: profile.to_string(),
            backend: match backend {
                BackendKind::Graph => "graph",
                BackendKind::Rest => "rest",
            },
            color,
            cwd,
            location: start,
            return_to: None,
            site_search: None,
            rows: Vec::new(),
            row_ids: HashSet::new(),
            selected: 0,
            list_offset: 0,
            filter: String::new(),
            total: None,
            next: None,
            seen_pages: HashSet::new(),
            selections: HashMap::new(),
            pages_loaded: 0,
            pending_select: None,
            pending_pages: None,
            pending_budget: None,
            failed: None,
            loading: false,
            detail_full: false,
            detail_scroll: 0,
            detail_max_scroll: 0,
            notice: "Press ? for keys".into(),
            error: None,
            overlay: Overlay::None,
            download: None,
            download_outcome: None,
            quit_armed: false,
            too_small: false,
        }
    }

    fn first_request(&self) -> Request {
        Request::List {
            location: self.location.clone(),
            page: None,
        }
    }

    /// The row actions apply to. None while the browser is still looking for
    /// the row to select (a linked file, where the user was), so a key
    /// pressed before it turns up cannot act on whichever row is first.
    fn selected_row(&self) -> Option<&Row> {
        if self.pending_select.is_some() {
            return None;
        }
        self.visible_indices()
            .contains(&self.selected)
            .then(|| self.rows.get(self.selected))
            .flatten()
    }

    fn visible_indices(&self) -> Vec<usize> {
        let needle = self.filter.to_lowercase();
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| needle.is_empty() || row.name().to_lowercase().contains(&needle))
            .map(|(i, _)| i)
            .collect()
    }

    fn move_selection(&mut self, delta: isize) {
        let visible = self.visible_indices();
        if visible.is_empty() {
            return;
        }
        let current = visible
            .iter()
            .position(|i| *i == self.selected)
            .unwrap_or(0);
        let next = (current as isize + delta).clamp(0, visible.len() as isize - 1) as usize;
        // The user has chosen a row; stop looking for the one to restore.
        self.clear_pending();
        if self.selected != visible[next] {
            self.selected = visible[next];
            self.detail_scroll = 0;
        }
    }

    fn clear_pending(&mut self) {
        self.pending_select = None;
        self.pending_pages = None;
        self.pending_budget = None;
    }

    fn select_first_visible(&mut self) {
        if let Some(first) = self.visible_indices().first() {
            self.selected = *first;
        }
        self.detail_scroll = 0;
    }

    /// Remembers the selected row for this location, or forgets what was
    /// remembered when no row is selected or it cannot be told apart.
    fn remember_selection(&mut self) {
        let remembered = self.selected_row().and_then(|row| {
            Some(Remembered {
                identity: row.identity()?.to_string(),
                path: match row {
                    Row::Item { path, .. } => path.clone(),
                    _ => None,
                },
                pages: self.pages_loaded,
            })
        });
        match remembered {
            Some(remembered) => {
                self.selections.insert(self.location.key(), remembered);
            }
            None => {
                self.selections.remove(&self.location.key());
            }
        }
    }

    fn navigate(&mut self, location: Location) -> Action {
        // While a row is still being restored, the one remembered here
        // stands: leaving before it turns up does not forget it.
        if self.pending_select.is_none() {
            self.remember_selection();
        }
        self.location = location;
        self.rows.clear();
        self.row_ids.clear();
        self.selected = 0;
        self.list_offset = 0;
        self.filter.clear();
        self.total = None;
        self.next = None;
        self.detail_full = false;
        self.detail_scroll = 0;
        self.error = None;
        self.pages_loaded = 0;
        self.failed = None;
        self.clear_pending();
        Action::Fetch(self.first_request())
    }

    fn back(&mut self) -> Action {
        if matches!(self.location, Location::Search { .. })
            && let Some(origin) = self.return_to.take()
        {
            return self.navigate(origin);
        }
        if matches!(self.location, Location::Libraries { .. })
            && let Some(query) = self.site_search.take()
        {
            return self.navigate(Location::Sites { query: Some(query) });
        }
        // A parent folder remembers which child the user came from.
        let came_from = match &self.location {
            Location::Folder { drive, path, .. } if !path.is_empty() => {
                let parent = parent_path(path);
                Some((format!("folder:{}:{parent}", drive.id), path.clone()))
            }
            _ => None,
        };
        let Some(parent) = self.location.parent() else {
            return Action::None;
        };
        let action = self.navigate(parent);
        // What the parent remembers is the folder left, unless that folder
        // was opened some other way (from search results, say).
        if let Some((key, child)) = came_from {
            let remembers_child = self
                .selections
                .get(&key)
                .is_some_and(|remembered| remembered.path.as_deref() == Some(child.as_str()));
            if !remembers_child {
                self.selections.remove(&key);
                self.pending_select = Some(Wanted::Path(child));
            }
        }
        action
    }

    fn enter(&mut self) -> Action {
        let Some(row) = self.selected_row().cloned() else {
            return Action::None;
        };
        match (&self.location, row) {
            (Location::Sites { query }, Row::Site(site)) => {
                self.site_search = query.clone();
                self.navigate(Location::Libraries { site })
            }
            (Location::Libraries { site }, Row::Library(drive)) => {
                let site = site.clone();
                self.navigate(Location::Folder {
                    site,
                    drive,
                    path: String::new(),
                })
            }
            (
                Location::Folder { site, drive, .. } | Location::Search { site, drive, .. },
                Row::Item {
                    item,
                    path: Some(path),
                },
            ) if item.folder.is_some() => {
                let (site, drive) = (site.clone(), drive.clone());
                self.return_to = None;
                self.navigate(Location::Folder { site, drive, path })
            }
            (_, Row::Item { item, path: None }) if item.folder.is_some() => {
                self.notice = UNPLACED.into();
                Action::None
            }
            (_, Row::Item { .. }) => {
                self.detail_full = true;
                self.detail_scroll = 0;
                Action::None
            }
            _ => Action::None,
        }
    }

    /// Library and site of the current view, when it is inside a library.
    fn library(&self) -> Option<(&Site, &Drive)> {
        match &self.location {
            Location::Folder { site, drive, .. } | Location::Search { site, drive, .. } => {
                Some((site, drive))
            }
            _ => None,
        }
    }

    fn start_search(&mut self) {
        match self.location {
            Location::Sites { .. } | Location::Folder { .. } | Location::Search { .. } => {
                self.overlay = Overlay::Input {
                    kind: InputKind::Search,
                    text: String::new(),
                };
            }
            Location::Libraries { .. } => {
                self.notice = "Open a library to search its files".into();
            }
        }
    }

    fn search(&mut self, query: String) -> Action {
        let location = match &self.location {
            Location::Sites { .. } => Location::Sites { query: Some(query) },
            Location::Folder { site, drive, path } => {
                self.return_to = Some(self.location.clone());
                Location::Search {
                    site: site.clone(),
                    drive: drive.clone(),
                    folder: path.clone(),
                    query,
                }
            }
            Location::Search {
                site,
                drive,
                folder,
                ..
            } => Location::Search {
                site: site.clone(),
                drive: drive.clone(),
                folder: folder.clone(),
                query,
            },
            Location::Libraries { .. } => return Action::None,
        };
        self.navigate(location)
    }

    fn start_download(&mut self) {
        if self.download.is_some() {
            self.notice = "A download is already running".into();
            return;
        }
        let plan = match (self.library(), self.selected_row()) {
            (
                Some((site, drive)),
                Some(
                    row @ Row::Item {
                        item,
                        path: Some(path),
                    },
                ),
            ) if row.is_file() => DownloadPlan {
                site: site.clone(),
                drive: drive.clone(),
                path: path.clone(),
                name: item.name.clone(),
                size: item.size,
            },
            (_, Some(Row::Item { path: None, .. })) => {
                self.notice = UNPLACED.into();
                return;
            }
            _ => {
                self.notice = "Select a file to download".into();
                return;
            }
        };
        self.overlay = Overlay::Input {
            text: plan.name.clone(),
            kind: InputKind::Download(Box::new(plan)),
        };
    }

    fn reference(&self) -> Option<String> {
        let row = self.selected_row()?;
        match (row, &self.location) {
            (Row::Site(site), _) => cli_reference(site, None, ""),
            (Row::Library(drive), Location::Libraries { site }) => {
                cli_reference(site, Some(drive), "")
            }
            (Row::Item { path, .. }, _) => {
                let (site, drive) = self.library()?;
                cli_reference(site, Some(drive), path.as_deref()?)
            }
            _ => None,
        }
    }

    fn web_url(&self) -> Option<String> {
        match self.selected_row()? {
            Row::Site(site) => Some(site.web_url.clone()),
            Row::Library(_) => None,
            Row::Item { item, .. } => item.web_url.clone(),
        }
    }

    fn submit_input(&mut self, kind: InputKind, text: String) -> Action {
        match kind {
            InputKind::Filter => {
                // Filtering picks a new row; stop looking for the old one.
                self.clear_pending();
                self.filter = text.trim().to_string();
                self.select_first_visible();
                Action::None
            }
            InputKind::Search if text.trim().is_empty() => Action::None,
            InputKind::Search => self.search(text.trim().to_string()),
            InputKind::Download(plan) if text.trim().is_empty() => {
                self.overlay = Overlay::Input {
                    kind: InputKind::Download(plan),
                    text,
                };
                Action::None
            }
            // A file name may start or end with a space, so the destination
            // is used as typed.
            InputKind::Download(plan) => {
                let dest = resolve_destination(&self.cwd, &text);
                // Saving never replaces a file; ask for another name here.
                // The no-clobber save still guards a file created meanwhile.
                if dest.symlink_metadata().is_ok() {
                    self.notice = format!("Already exists, choose another name: {text}");
                    self.overlay = Overlay::Input {
                        kind: InputKind::Download(plan),
                        text,
                    };
                    return Action::None;
                }
                Action::Download { plan: *plan, dest }
            }
        }
    }

    /// `q`: quits, but while a download runs it asks first, and only `y`
    /// confirms. A held `q` repeats as more presses of `q`, so `q` itself
    /// must not confirm.
    fn quit(&mut self) -> Action {
        if self.download.is_some() {
            // The view shows the confirmation while this is set.
            self.quit_armed = true;
            Action::None
        } else {
            Action::Quit
        }
    }

    /// The quit confirmation shown while `quit_armed` is set.
    fn quit_prompt(&self) -> &'static str {
        if self.download.is_some() {
            QUIT_WHILE_DOWNLOADING
        } else {
            QUIT_AFTER_DOWNLOAD
        }
    }

    fn key(&mut self, key: KeyEvent) -> Action {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return Action::Quit;
        }
        // A shortcut is its key alone; Ctrl or Alt makes it another key.
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        if std::mem::take(&mut self.quit_armed) {
            return match key.code {
                KeyCode::Char('y') if plain => Action::Quit,
                // A held q repeats as more presses of q: they keep asking.
                KeyCode::Char('q') if plain => {
                    self.quit_armed = true;
                    Action::None
                }
                // Any other key answers no, and does nothing else.
                _ => Action::None,
            };
        }
        if self.too_small {
            return match key.code {
                KeyCode::Char('q') if plain => self.quit(),
                _ => Action::None,
            };
        }
        match std::mem::replace(&mut self.overlay, Overlay::None) {
            Overlay::Help { scroll } => {
                if let Some(scroll) = scrolled(scroll, key.code) {
                    self.overlay = Overlay::Help { scroll };
                }
                return Action::None;
            }
            Overlay::Reference { text, scroll } => {
                if plain && key.code == KeyCode::Char('p') {
                    return Action::Reveal(text);
                }
                if let Some(scroll) = scrolled(scroll, key.code) {
                    self.overlay = Overlay::Reference { text, scroll };
                }
                return Action::None;
            }
            Overlay::Input { kind, mut text } => {
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Enter => return self.submit_input(kind, text),
                    KeyCode::Backspace => {
                        text.pop();
                        self.overlay = Overlay::Input { kind, text };
                    }
                    KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        self.overlay = Overlay::Input {
                            kind,
                            text: String::new(),
                        };
                    }
                    KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        if text.chars().count() < INPUT_LIMIT {
                            text.push(c);
                        }
                        self.overlay = Overlay::Input { kind, text };
                    }
                    _ => self.overlay = Overlay::Input { kind, text },
                }
                return Action::None;
            }
            Overlay::None => {}
        }
        if !plain {
            return Action::None;
        }
        // The footer shows a finished download until a key is pressed in
        // the main view; a panel can cover it, so a key that only closes
        // one keeps it.
        self.download_outcome = None;
        let acts_on_row = matches!(
            key.code,
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l' | 'd' | 'o' | 'y')
        );
        if acts_on_row && self.pending_select.is_some() {
            self.notice = STILL_LOOKING.into();
            return Action::None;
        }
        match key.code {
            KeyCode::Char('q') => self.quit(),
            KeyCode::Char('?') => {
                self.overlay = Overlay::Help { scroll: 0 };
                Action::None
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.move_selection(1);
                Action::None
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.move_selection(-1);
                Action::None
            }
            KeyCode::PageDown if self.detail_full => {
                self.detail_scroll = self
                    .detail_scroll
                    .saturating_add(8)
                    .min(self.detail_max_scroll);
                Action::None
            }
            KeyCode::PageUp if self.detail_full => {
                self.detail_scroll = self.detail_scroll.saturating_sub(8);
                Action::None
            }
            KeyCode::PageDown => {
                self.move_selection(PAGE_STEP);
                Action::None
            }
            KeyCode::PageUp => {
                self.move_selection(-PAGE_STEP);
                Action::None
            }
            KeyCode::Home | KeyCode::Char('g') => {
                self.move_selection(isize::MIN / 2);
                Action::None
            }
            KeyCode::End | KeyCode::Char('G') => {
                self.move_selection(isize::MAX / 2);
                Action::None
            }
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => self.enter(),
            KeyCode::Esc | KeyCode::Left | KeyCode::Backspace | KeyCode::Char('h') => {
                if self.detail_full {
                    self.detail_full = false;
                    Action::None
                } else if !self.filter.is_empty() {
                    self.filter.clear();
                    Action::None
                } else {
                    self.back()
                }
            }
            KeyCode::Char('b') => {
                self.return_to = None;
                self.site_search = None;
                self.navigate(Location::home())
            }
            KeyCode::Char('r') => {
                self.error = None;
                // Kept until a page loads, so pressing again while the retry
                // is on its way still asks for the page that failed.
                let request = self.failed.clone();
                Action::Fetch(request.unwrap_or_else(|| self.first_request()))
            }
            KeyCode::Char('n') => match (&self.next, self.loading) {
                (Some(next), false) => Action::Fetch(Request::List {
                    location: self.location.clone(),
                    page: Some(next.clone()),
                }),
                // Nothing is known to be complete until a page has loaded.
                (_, true) => Action::None,
                (None, false) if self.failed.is_some() => {
                    self.notice = RETRY.into();
                    Action::None
                }
                (None, false) => {
                    self.notice = "Everything here is loaded".into();
                    Action::None
                }
            },
            KeyCode::Char('/') => {
                self.start_search();
                Action::None
            }
            KeyCode::Char('f') => {
                self.overlay = Overlay::Input {
                    kind: InputKind::Filter,
                    text: self.filter.clone(),
                };
                Action::None
            }
            KeyCode::Char('d') => {
                self.start_download();
                Action::None
            }
            KeyCode::Char('o') => match self.web_url() {
                Some(url) => Action::Open(url),
                None => {
                    self.notice = "No web address for this row".into();
                    Action::None
                }
            },
            KeyCode::Char('y') => match self.reference() {
                Some(reference) => {
                    self.overlay = Overlay::Reference {
                        text: reference.clone(),
                        scroll: 0,
                    };
                    Action::Copy(reference)
                }
                None => {
                    let drive = match self.selected_row() {
                        Some(Row::Library(drive)) => Some(drive),
                        Some(Row::Item { .. }) => self.library().map(|(_, drive)| drive),
                        _ => None,
                    };
                    let unaddressed = drive.is_some_and(|drive| drive.root_path().is_none());
                    self.notice = match self.selected_row() {
                        Some(Row::Item { path: None, .. }) => UNPLACED.into(),
                        Some(_) if unaddressed => NO_LIBRARY_ADDRESS.into(),
                        Some(_) => NO_REFERENCE.into(),
                        None => "Nothing selected".into(),
                    };
                    Action::None
                }
            },
            _ => Action::None,
        }
    }

    fn paste(&mut self, pasted: &str) {
        if self.too_small {
            return;
        }
        if let Overlay::Input { text, .. } = &mut self.overlay {
            let room = INPUT_LIMIT.saturating_sub(text.chars().count());
            text.extend(pasted.chars().filter(|c| !c.is_control()).take(room));
        }
    }

    fn start_request(&mut self, request: &Request) {
        self.loading = true;
        self.error = None;
        self.notice = match request {
            Request::List { page: None, .. } => "Loading…".into(),
            Request::List { page: Some(_), .. } => "Loading more…".into(),
        };
    }

    /// Apply a finished listing. Returns the next page to fetch while the row
    /// to select (a linked file, the folder the user came back from) has not
    /// turned up yet.
    fn complete(&mut self, request: &Request, result: Result<Listing>) -> Option<Request> {
        self.loading = false;
        let Request::List { location, page } = request;
        if location.key() != self.location.key() {
            return None;
        }
        let listing = match result {
            Ok(listing) => listing,
            Err(err) => {
                self.error = Some(err.to_string());
                self.notice = RETRY.into();
                // The row to select stays wanted, so the retry goes on
                // looking for it from the page that failed.
                self.failed = Some(request.clone());
                return None;
            }
        };
        self.failed = None;
        if page.is_none() {
            self.seen_pages.clear();
        }
        // A page is the same page whatever fragment its URL carries.
        let fetched = crate::pagination::page_key(&listing.fetched)
            .unwrap_or_else(|| listing.fetched.clone());
        if !self.seen_pages.insert(fetched) {
            self.next = None;
            self.error = Some("SharePoint returned a page it already sent".into());
            self.notice = "Stopped loading more".into();
            if self.pending_select.is_some() {
                self.clear_pending();
                self.notice.push_str(" · ");
                self.notice.push_str(NOT_FOUND);
            }
            return None;
        }
        // Set when the row to select was looked for and not found.
        let mut lost = false;
        if page.is_none() {
            let keep = self
                .selected_row()
                .and_then(Row::identity)
                .map(str::to_string);
            // The row selected before a reload is the one to come back to,
            // even if the user leaves before the reload finds it again; one
            // that cannot be remembered leaves nothing remembered.
            if self.pending_select.is_none() && self.selected_row().is_some() {
                self.remember_selection();
            }
            self.rows.clear();
            self.selected = 0;
            // A row from a later page is looked for on as many pages as were
            // loaded when it was selected, so a row that is gone does not
            // page through the whole library.
            let target = match self.pending_select.take() {
                Some(wanted) => Some((wanted, self.pending_budget.take())),
                None => keep
                    .map(|identity| (Wanted::Id(identity), Some(self.pages_loaded)))
                    .or_else(|| {
                        self.selections.get(&location.key()).map(|remembered| {
                            (
                                Wanted::Id(remembered.identity.clone()),
                                Some(remembered.pages),
                            )
                        })
                    }),
            };
            self.rows = listing.rows;
            self.row_ids = self
                .rows
                .iter()
                .filter_map(Row::identity)
                .map(str::to_string)
                .collect();
            self.pages_loaded = 1;
            if let Some((wanted, pages)) = target {
                match self.rows.iter().position(|row| wanted.matches(row)) {
                    Some(index) => self.selected = index,
                    None => match pages {
                        Some(0 | 1) => lost = true,
                        pages => {
                            self.pending_select = Some(wanted);
                            self.pending_budget = pages;
                            self.pending_pages = pages.map(|pages| pages - 1);
                        }
                    },
                }
            }
            if !self.visible_indices().contains(&self.selected) {
                self.select_first_visible();
            }
        } else {
            for row in listing.rows {
                // A row without an identity is never taken for another.
                let new = row
                    .identity()
                    .is_none_or(|id| self.row_ids.insert(id.to_string()));
                if new {
                    self.rows.push(row);
                }
            }
            self.pages_loaded += 1;
            if let Some(index) = self
                .pending_select
                .as_ref()
                .and_then(|w| self.rows.iter().position(|row| w.matches(row)))
            {
                self.clear_pending();
                self.selected = index;
            } else if let Some(pages) = &mut self.pending_pages {
                *pages = pages.saturating_sub(1);
                if *pages == 0 {
                    self.clear_pending();
                    lost = true;
                }
            }
            // A filter can hide every row loaded so far; once a page brings
            // in a match, select it rather than stay on a hidden row.
            if self.pending_select.is_none() && !self.visible_indices().contains(&self.selected) {
                self.select_first_visible();
            }
        }
        self.total = listing.total;
        self.next = listing.next;
        if self.next.is_none() && self.pending_select.is_some() {
            self.clear_pending();
            lost = true;
        }
        let count = self.rows.len();
        let noun = location.noun(count);
        self.notice = match (self.total, &self.next) {
            (_, Some(_)) => format!("{count} {noun} loaded · n loads more"),
            (Some(total), None) if total != count => {
                format!("{count} of {total} {} loaded", location.noun(total))
            }
            _ => format!("{count} {noun}"),
        };
        if lost {
            self.notice.push_str(" · ");
            self.notice.push_str(NOT_FOUND);
        }
        let next = self
            .next
            .clone()
            .filter(|_| self.pending_select.is_some())?;
        Some(Request::List {
            location: location.clone(),
            page: Some(next),
        })
    }

    fn download_started(&mut self, download: &Download) {
        self.download = Some(DownloadStatus {
            name: download.name.clone(),
            size: download.size,
            progress: download.progress.clone(),
        });
        self.download_outcome = None;
    }

    fn download_finished(&mut self, name: &str, dest: &Path, result: Result<u64>) {
        self.download = None;
        // What happened comes first: the footer cuts a long line at its end.
        self.download_outcome = Some(match result {
            Ok(bytes) => Ok(format!("Saved {} to {}", human_size(bytes), dest.display())),
            Err(err) => Err(format!("Download failed: {err} · {name}")),
        });
    }
}

/// The row selected in a location left: its identity, its path when it is
/// an item, and how many pages were loaded, so coming back can find a row
/// from a later page.
#[derive(Debug)]
struct Remembered {
    identity: String,
    path: Option<String>,
    pages: usize,
}

/// The row a location selects once it is loaded.
#[derive(Clone, Debug)]
enum Wanted {
    /// A row's identity, see `Row::identity`.
    Id(String),
    Path(String),
}

impl Wanted {
    fn matches(&self, row: &Row) -> bool {
        match (self, row) {
            (Self::Id(id), row) => row.identity() == Some(id.as_str()),
            // SharePoint paths ignore case, and a reference may spell one
            // differently from the listing.
            (
                Self::Path(wanted),
                Row::Item {
                    path: Some(path), ..
                },
            ) => path.to_lowercase() == wanted.to_lowercase(),
            _ => false,
        }
    }
}

/// A reference the other commands accept for this site, library or item, or
/// `None` when the reference would not lead back here.
///
/// The reference is the site's URL with the path of the library's root
/// below the site and the path after it. Parsed, it names the site its path starts at, and the
/// lookup walks the segments after that into subsites and then the library
/// (`Backend::locate`), so it leads back here when its segments are this
/// location's segments.
fn cli_reference(site: &Site, drive: Option<&Drive>, path: &str) -> Option<String> {
    let site_url = site.web_url.trim_end_matches('/');
    let mut reference = site_url.to_string();
    // The library goes in as its address, which a URL reference matches
    // first. Its title is no substitute: in a URL it can name the library
    // at that address.
    let library = match drive {
        Some(drive) => Some(drive.path_on_site(&site.web_url)?),
        None => None,
    };
    if let Some(library) = &library {
        reference.push('/');
        reference.push_str(&encode_path_segments(library));
        reference.push_str(&encode_path_segments(path));
    }
    // Only hand out a reference that parses back to this exact location;
    // the lookup reads a library's view page as the library root.
    if library.is_some() && is_view_page(path) {
        return None;
    }
    let parsed = parse(&reference, false).ok()?;
    let SiteRef::Url(parsed_site) = &parsed.site else {
        return None;
    };
    let segments = |path: &str| -> Vec<String> {
        path.split('/')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    };
    // Site URLs compare decoded and in any case, as SharePoint matches them.
    let site_key = |url: &str| segments(&percent_decode(url).to_lowercase());
    let (parsed_site, site_url) = (site_key(parsed_site), site_key(site_url));
    // The walk steps from the parsed site into subsites; past this site, the
    // library and path have to come out as they went in.
    let walked = parsed.library.iter().cloned().chain(segments(&parsed.path));
    let walked: Vec<String> = parsed_site.iter().cloned().chain(walked).collect();
    let (walked_site, walked_rest) = walked.split_at_checked(site_url.len())?;
    let walked_site: Vec<String> = walked_site.iter().map(|s| s.to_lowercase()).collect();
    let expected_rest: Vec<String> = library
        .iter()
        .flat_map(|library| segments(library))
        .chain(segments(path))
        .collect();
    (site_url.starts_with(&parsed_site) && walked_site == site_url && walked_rest == expected_rest)
        .then_some(reference)
}

/// Destination for a download: `~/` expands to the home directory and a
/// relative path is taken from the directory the TUI started in.
fn resolve_destination(cwd: &Path, text: &str) -> PathBuf {
    let expanded = match text.strip_prefix("~/") {
        // `~//a` is `~/a`: a rest that starts with `/` would replace home.
        Some(rest) => dirs::home_dir().map(|home| home.join(rest.trim_start_matches('/'))),
        None => None,
    }
    .unwrap_or_else(|| PathBuf::from(text));
    if expanded.is_absolute() {
        expanded
    } else {
        cwd.join(expanded)
    }
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

async fn fetch(backend: &Backend, location: Location, page: Option<String>) -> Result<Listing> {
    let page = page.as_deref();
    Ok(match location {
        Location::Sites { query } => {
            let res = backend.list_sites(query.as_deref(), page).await?;
            Listing {
                rows: res.items.into_iter().map(Row::Site).collect(),
                next: res.next_url,
                fetched: res.fetched_url,
                total: None,
            }
        }
        Location::Libraries { site } => {
            let drives = backend.list_drives(&site).await?;
            Listing {
                total: Some(drives.len()),
                rows: drives.into_iter().map(Row::Library).collect(),
                next: None,
                fetched: format!("libraries:{}", site.id),
            }
        }
        Location::Folder { site, drive, path } => {
            let res = backend.list_children(&site, &drive, &path, page).await?;
            Listing {
                rows: res
                    .items
                    .into_iter()
                    .map(|item| Row::Item {
                        path: Some(child_path(&path, &item.name)),
                        item: Box::new(item),
                    })
                    .collect(),
                next: res.next_url,
                fetched: res.fetched_url,
                total: res.folder_total,
            }
        }
        Location::Search {
            drive,
            folder,
            query,
            ..
        } => {
            let res = backend.search(&drive, &folder, &query, page).await?;
            Listing {
                rows: res
                    .items
                    .into_iter()
                    .map(|item| Row::Item {
                        path: known_full_path(&item, &drive.id),
                        item: Box::new(item),
                    })
                    .collect(),
                next: res.next_url,
                fetched: res.fetched_url,
                total: None,
            }
        }
    })
}

/// Resolve the start location before the terminal switches to the TUI, so a
/// bad reference or a sign-in problem reports like any other command.
///
/// Returns the location, the row to select there, and a message when the
/// configured default site could not be opened (the TUI then starts at the
/// site list instead).
async fn start_location(
    rt: &Runtime,
    backend: &Backend,
    reference: Option<&str>,
) -> Result<(Location, Option<Wanted>, Option<String>)> {
    let Some(reference) = reference else {
        if rt.cfg.default_site.is_none() {
            return Ok((Location::home(), None, None));
        }
        return Ok(
            match backend
                .resolve_site(
                    &SiteRef::Default,
                    &rt.cfg.site_aliases,
                    rt.cfg.default_site.as_deref(),
                )
                .await
            {
                Ok(site) => (Location::Libraries { site }, None, None),
                Err(err) => (
                    Location::home(),
                    None,
                    Some(format!("Could not open the default site: {err}")),
                ),
            },
        );
    };
    let parsed = parse(reference, rt.cfg.default_site.is_some())?;
    let Located { site, drive, path } = backend
        .locate(
            &parsed,
            &rt.cfg.site_aliases,
            rt.cfg.default_site.as_deref(),
        )
        .await?;
    let Some(drive) = drive else {
        return Ok((Location::Libraries { site }, None, None));
    };
    if path.is_empty() {
        return Ok((
            Location::Folder {
                site,
                drive,
                path: String::new(),
            },
            None,
            None,
        ));
    }
    let item = backend.get_item(&site, &drive, &path).await?;
    Ok(if item.folder.is_some() {
        (Location::Folder { site, drive, path }, None, None)
    } else {
        let folder = parent_path(&path).to_string();
        (
            Location::Folder {
                site,
                drive,
                path: folder,
            },
            // By identity: the reference may differ in case from the listing.
            Row::Item {
                item: Box::new(item),
                path: None,
            }
            .identity()
            .map(|identity| Wanted::Id(identity.to_string())),
            None,
        )
    })
}

fn spawn_list(backend: &Arc<Backend>, request: Request, app: &mut App) -> Job {
    app.start_request(&request);
    let backend = backend.clone();
    let Request::List { location, page } = request.clone();
    let task = tokio::spawn(async move { fetch(&backend, location, page).await });
    Job { request, task }
}

fn spawn_download(backend: &Arc<Backend>, plan: DownloadPlan, dest: PathBuf) -> Download {
    let backend = backend.clone();
    let progress = Arc::new(AtomicU64::new(0));
    let counter = progress.clone();
    let target = dest.clone();
    let DownloadPlan {
        site,
        drive,
        path,
        name,
        size,
    } = plan;
    let task = tokio::spawn(async move {
        crate::commands::files::save_download(
            &backend,
            &site,
            &drive,
            &path,
            &target,
            false,
            Some(counter),
        )
        .await
    });
    Download {
        name,
        dest,
        size,
        progress,
        task,
    }
}

/// Ask the terminal to put `text` on the clipboard (OSC 52). Terminals that do
/// not support it ignore the sequence without telling us, so the reference
/// overlay shows the text as well.
fn copy_to_terminal_clipboard(text: &str) -> io::Result<()> {
    let encoded = base64::engine::general_purpose::STANDARD.encode(text);
    let mut out = io::stdout();
    write!(out, "\x1b]52;c;{encoded}\x07")?;
    out.flush()
}

/// Leaves the browser's screen and prints `reference` on a line of its own.
/// Printed rather than drawn, it wraps the way the terminal wraps any long
/// line, so selecting it copies it whole where a drawn panel would break it
/// into separate rows.
fn reveal(reference: &str) -> io::Result<()> {
    let mut out = io::stdout();
    execute!(out, LeaveAlternateScreen)?;
    // Raw mode leaves line feeds without a carriage return.
    write!(out, "\r\n{}\r\n\r\n{REVEALED}\r\n", view::safe(reference))?;
    out.flush()
}

/// What follows a reference printed outside the browser.
const REVEALED: &str = "Select the reference above. Any key returns to the browser.";

/// A receiver that yields the name of the first termination signal (SIGTERM,
/// SIGHUP, SIGINT) the process gets. Handling them replaces the default of
/// dying mid-frame with the terminal still raw. A Ctrl+C typed in the browser
/// arrives as a key, since raw mode turns signal keys off; SIGINT comes from
/// another process.
#[cfg(unix)]
fn stop_signals() -> Result<tokio::sync::oneshot::Receiver<&'static str>> {
    use tokio::signal::unix::{SignalKind, signal};
    let listen = |kind| {
        signal(kind).map_err(|e| CliError::Other(format!("listen for termination signals: {e}")))
    };
    let mut term = listen(SignalKind::terminate())?;
    let mut hangup = listen(SignalKind::hangup())?;
    let mut interrupt = listen(SignalKind::interrupt())?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let name = tokio::select! {
            _ = term.recv() => "SIGTERM",
            _ = hangup.recv() => "SIGHUP",
            _ = interrupt.recv() => "SIGINT",
        };
        let _ = tx.send(name);
    });
    Ok(rx)
}

#[cfg(not(unix))]
fn stop_signals() -> Result<tokio::sync::oneshot::Receiver<&'static str>> {
    // No termination signals to handle; a closed receiver never yields one.
    Ok(tokio::sync::oneshot::channel().1)
}

/// Why the browser ends when its terminal goes away.
const TERMINAL_CLOSED: &str = "the terminal closed";

/// The terminal the browser reads keys from, watched for hanging up.
///
/// Once a terminal has hung up, every read from it returns at once with
/// nothing, and crossterm's reader retries such reads forever: asked for
/// input, it never returns, and the browser would spin a core with nobody
/// left to see it. So the browser asks crossterm for input only after this
/// says the terminal is still there, and asks it without waiting.
#[cfg(unix)]
struct Keyboard(std::os::fd::OwnedFd);

#[cfg(unix)]
impl Keyboard {
    /// The descriptor crossterm reads: standard input, which the command
    /// requires to be a terminal.
    fn open() -> Result<Self> {
        use std::os::fd::AsFd as _;
        io::stdin()
            .as_fd()
            .try_clone_to_owned()
            .map(Self)
            .map_err(|e| CliError::Other(format!("open the terminal: {e}")))
    }

    /// Waits up to `timeout` for a key to read, and says whether the terminal
    /// hung up instead. A terminal reports a hang-up only to a wait for
    /// input, so this returns early while keys wait to be read.
    fn hung_up(&self, timeout: Duration) -> io::Result<bool> {
        use std::os::fd::AsRawFd as _;
        let mut watch = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let millis = libc::c_int::try_from(timeout.as_millis()).unwrap_or(libc::c_int::MAX);
        // A hang-up comes with SIGHUP, which interrupts the wait: asking
        // again sees the hang-up instead of handing a dead terminal to
        // crossterm.
        while unsafe { libc::poll(&mut watch, 1, millis) } < 0 {
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
        Ok(watch.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0)
    }

    /// Ends the process if the terminal hangs up and the browser has not
    /// ended on its own a moment later. The browser notices a hang-up before
    /// each read; one that comes between that check and crossterm's read
    /// leaves the browser inside crossterm for good, and only this ends it.
    /// Nothing is left to restore on a terminal that is gone.
    fn end_if_stuck_after_hang_up(self) {
        const GRACE: Duration = Duration::from_secs(2);
        // Keys the browser has yet to read keep the terminal ready; pausing
        // leaves them to it instead of waking for them again and again.
        const PAUSE: Duration = Duration::from_millis(250);
        std::thread::spawn(move || {
            loop {
                match self.hung_up(Duration::from_secs(1)) {
                    Ok(true) => break,
                    Ok(false) => std::thread::sleep(PAUSE),
                    Err(_) => return,
                }
            }
            std::thread::sleep(GRACE);
            std::process::exit(crate::error::exit_code_for(&CliError::Other(
                TERMINAL_CLOSED.into(),
            )));
        });
    }
}

/// Standard input replaced, while the browser runs, by a handle of its own
/// on the same terminal that never blocks a read.
///
/// crossterm reads standard input until what it has read parses as a whole
/// event. On a blocking handle, an escape sequence or a paste the terminal
/// has only begun to send keeps it inside a read until the rest arrives,
/// and the browser stops drawing and ignores termination signals meanwhile.
/// Standard input usually shares its handle with standard output and the
/// shell, so it is not switched to non-blocking itself: writes to the
/// screen could then fail, and the shell would inherit the switch if the
/// browser died before switching back.
#[cfg(unix)]
struct OwnInput {
    /// Standard input as it was, put back when the browser ends.
    saved: std::os::fd::OwnedFd,
}

#[cfg(unix)]
impl OwnInput {
    fn install() -> Result<Self> {
        use std::os::fd::{AsFd as _, AsRawFd as _};
        use std::os::unix::ffi::OsStrExt as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        let fail = |e: io::Error| CliError::Other(format!("open the terminal: {e}"));
        let stdin = io::stdin();
        let mut name = [0 as libc::c_char; 256];
        let rc =
            unsafe { libc::ttyname_r(stdin.as_fd().as_raw_fd(), name.as_mut_ptr(), name.len()) };
        if rc != 0 {
            return Err(fail(io::Error::from_raw_os_error(rc)));
        }
        let path = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) };
        let path = std::ffi::OsStr::from_bytes(path.to_bytes());
        // Not made the controlling terminal of a process that has none.
        let own = std::fs::File::options()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(path)
            .map_err(fail)?;
        let saved = stdin.as_fd().try_clone_to_owned().map_err(fail)?;
        if unsafe { libc::dup2(own.as_raw_fd(), libc::STDIN_FILENO) } < 0 {
            return Err(fail(io::Error::last_os_error()));
        }
        Ok(Self { saved })
    }
}

#[cfg(unix)]
impl Drop for OwnInput {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd as _;
        unsafe { libc::dup2(self.saved.as_raw_fd(), libc::STDIN_FILENO) };
    }
}

/// Without crossterm's reader loop to guard against, input is waited for
/// through crossterm itself.
#[cfg(not(unix))]
struct Keyboard;

#[cfg(not(unix))]
impl Keyboard {
    fn open() -> Result<Self> {
        Ok(Self)
    }

    fn hung_up(&self, timeout: Duration) -> io::Result<bool> {
        event::poll(timeout).map(|_| false)
    }

    fn end_if_stuck_after_hang_up(self) {}
}

pub(crate) async fn run(rt: &Runtime, reference: Option<&str>) -> Result<()> {
    let backend = Backend::from_runtime(rt)?;
    rt.out.print_message("Opening SharePoint…");
    let (start, select, start_error) = start_location(rt, &backend, reference).await?;
    let backend = Arc::new(backend);
    let color = crate::output::use_color() && std::env::var("TERM").as_deref() != Ok("dumb");
    let cwd = std::env::current_dir()
        .map_err(|e| CliError::Other(format!("read the current directory: {e}")))?;
    let mut app = App::new(&rt.cfg.profile_name, rt.cfg.backend, color, cwd, start);
    app.pending_select = select;

    // Installed before raw mode, so a termination request always unwinds
    // through the terminal guard instead of leaving the terminal raw.
    let mut stop = stop_signals()?;
    // Before anything reads the terminal, and put back after the guard has
    // restored it.
    #[cfg(unix)]
    let _input = OwnInput::install()?;
    let keyboard = Keyboard::open()?;
    Keyboard::open()?.end_if_stuck_after_hang_up();
    let _guard = TerminalGuard::enter()?;
    // Never dropped: the guard shows the cursor again, and ratatui's drop
    // reports failing to do so with a print that panics once the terminal
    // is gone, turning a closed terminal into a crash.
    let mut terminal =
        std::mem::ManuallyDrop::new(Terminal::new(CrosstermBackend::new(io::stdout()))?);
    let mut job = Some(spawn_list(&backend, app.first_request(), &mut app));
    if let Some(message) = start_error {
        app.error = Some(message);
    }
    let mut download: Option<Download> = None;
    let mut dirty = true;
    // While a reference is printed outside the browser, nothing is drawn and
    // the next key returns to the browser.
    let mut revealed = false;
    // The download progress last drawn: a transfer redraws the screen only
    // when what the footer shows of it changes.
    let mut drawn_progress = None;
    // Whether crossterm had no event at the last ask: only then is it worth
    // waiting for the terminal, since an earlier read can leave events behind.
    let mut drained = true;
    loop {
        if let Ok(signal) = stop.try_recv() {
            return Err(CliError::Other(format!("stopped by {signal}")));
        }
        if job.as_ref().is_some_and(|j| j.task.is_finished()) {
            let mut done = job.take().expect("checked above");
            let result = (&mut done.task)
                .await
                .unwrap_or_else(|e| Err(CliError::Other(format!("request stopped: {e}"))));
            if let Some(more) = app.complete(&done.request, result) {
                job = Some(spawn_list(&backend, more, &mut app));
            }
            dirty = true;
        }
        if download.as_ref().is_some_and(|d| d.task.is_finished()) {
            let mut done = download.take().expect("checked above");
            let result = (&mut done.task)
                .await
                .unwrap_or_else(|e| Err(CliError::Other(format!("download stopped: {e}"))));
            app.download_finished(&done.name, &done.dest, result);
            dirty = true;
        }
        let progress = app.download.as_ref().map(view::progress_text);
        if !revealed && (dirty || progress != drawn_progress) {
            terminal.draw(|frame| view::draw(frame, &mut app))?;
            dirty = false;
            drawn_progress = progress;
        }
        let wait = if drained {
            Duration::from_millis(40)
        } else {
            Duration::ZERO
        };
        if keyboard.hung_up(wait)? {
            return Err(CliError::Other(TERMINAL_CLOSED.into()));
        }
        drained = !event::poll(Duration::ZERO)?;
        if !drained {
            dirty = true;
            let event = event::read()?;
            if revealed {
                if let Event::Key(key) = event
                    && key.kind == KeyEventKind::Press
                {
                    execute!(io::stdout(), EnterAlternateScreen)?;
                    terminal.clear()?;
                    revealed = false;
                }
                continue;
            }
            let action = match event {
                Event::Key(key)
                    if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) =>
                {
                    app.key(key)
                }
                Event::Paste(text) => {
                    app.paste(&text);
                    Action::None
                }
                _ => Action::None,
            };
            match action {
                Action::None => {}
                Action::Quit => break,
                Action::Fetch(request) => {
                    drop(job.take());
                    job = Some(spawn_list(&backend, request, &mut app));
                }
                Action::Download { plan, dest } => {
                    let started = spawn_download(&backend, plan, dest);
                    app.download_started(&started);
                    download = Some(started);
                }
                Action::Open(url) => match open::that_detached(&url) {
                    Ok(()) => app.notice = "Opened in your browser".into(),
                    Err(e) => app.error = Some(format!("Could not open the browser: {e}")),
                },
                Action::Copy(reference) => {
                    if let Err(e) = copy_to_terminal_clipboard(&reference) {
                        app.error = Some(format!("Could not copy: {e}"));
                    }
                }
                Action::Reveal(reference) => {
                    reveal(&reference)?;
                    revealed = true;
                }
            }
        }
        tokio::task::yield_now().await;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
