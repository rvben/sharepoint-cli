use ratatui::backend::TestBackend;

use super::*;
use crate::graph::drives::{File, Folder};

fn site(id: &str, name: &str, url: &str) -> Site {
    Site {
        id: id.into(),
        display_name: name.into(),
        web_url: url.into(),
    }
}

fn marketing() -> Site {
    site(
        "site-m",
        "Marketing",
        "https://contoso.sharepoint.com/sites/Marketing",
    )
}

fn drive(id: &str, name: &str) -> Drive {
    Drive {
        id: id.into(),
        name: name.into(),
        drive_type: "documentLibrary".into(),
        root_folder: Some(format!("/sites/Marketing/{name}")),
        web_url: None,
    }
}

fn item(id: &str, name: &str, folder: bool) -> DriveItem {
    DriveItem {
        id: id.into(),
        name: name.into(),
        size: Some(if folder { 0 } else { 2048 }),
        etag: None,
        web_url: Some(format!(
            "https://contoso.sharepoint.com/sites/Marketing/{name}"
        )),
        created: Some("2026-11-01T09:00:00Z".into()),
        modified: Some("2026-11-02T10:30:00Z".into()),
        parent_reference: None,
        folder: folder.then_some(Folder {}),
        file: (!folder).then(File::default),
        root: None,
        download_url: None,
    }
}

fn app_at(location: Location) -> App {
    App::new(
        "simulator",
        BackendKind::Rest,
        false,
        PathBuf::from("/work"),
        location,
    )
}

fn press(app: &mut App, code: KeyCode) -> Action {
    app.key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, KeyCode::Char(c));
    }
}

fn listing(rows: Vec<Row>, fetched: &str, next: Option<&str>) -> Listing {
    Listing {
        total: None,
        rows,
        next: next.map(Into::into),
        fetched: fetched.into(),
    }
}

/// Complete the request an action asked for with `rows`, as the event loop
/// would.
fn answer(app: &mut App, action: Action, rows: Vec<Row>) {
    let Action::Fetch(request) = action else {
        panic!("expected a fetch, got {action:?}");
    };
    app.start_request(&request);
    let fetched = format!("{}#{}", app.location.key(), rows.len());
    app.complete(&request, Ok(listing(rows, &fetched, None)));
}

fn folder_rows(folder: &str, entries: &[(&str, &str, bool)]) -> Vec<Row> {
    entries
        .iter()
        .map(|(id, name, is_folder)| Row::Item {
            item: Box::new(item(id, name, *is_folder)),
            path: Some(child_path(folder, name)),
        })
        .collect()
}

fn selected_name(app: &App) -> String {
    app.selected_row()
        .map(|r| r.name().to_string())
        .unwrap_or_default()
}

fn documents_root(app: &mut App) {
    let sites = vec![
        Row::Site(site(
            "site-e",
            "Engineering",
            "https://contoso.sharepoint.com/sites/Engineering",
        )),
        Row::Site(marketing()),
    ];
    let first = app.first_request();
    answer(app, Action::Fetch(first), sites);
    press(app, KeyCode::Char('j'));
    let open_site = press(app, KeyCode::Enter);
    answer(
        app,
        open_site,
        vec![
            Row::Library(drive("drive-a", "Archive")),
            Row::Library(drive("drive-d", "Documents")),
        ],
    );
    press(app, KeyCode::Down);
    let open_library = press(app, KeyCode::Enter);
    answer(
        app,
        open_library,
        folder_rows(
            "",
            &[
                ("f-empty", "Empty", true),
                ("f-plans", "Plans", true),
                ("i-hello", "hello.txt", false),
            ],
        ),
    );
}

#[test]
fn drilling_down_and_back_restores_each_selection() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    assert_eq!(app.location.key(), "folder:drive-d:");

    press(&mut app, KeyCode::Char('j'));
    assert_eq!(selected_name(&app), "Plans");
    let open = press(&mut app, KeyCode::Enter);
    answer(
        &mut app,
        open,
        folder_rows("/Plans", &[("i-q4", "Q4 plan.txt", false)]),
    );
    assert_eq!(app.location.key(), "folder:drive-d:/Plans");
    assert_eq!(app.notice, "1 item");
    let Some(Row::Item { path, .. }) = app.selected_row() else {
        panic!("expected an item");
    };
    assert_eq!(path.as_deref(), Some("/Plans/Q4 plan.txt"));

    let back = press(&mut app, KeyCode::Esc);
    answer(
        &mut app,
        back,
        folder_rows(
            "",
            &[
                ("f-empty", "Empty", true),
                ("f-plans", "Plans", true),
                ("i-hello", "hello.txt", false),
            ],
        ),
    );
    assert_eq!(selected_name(&app), "Plans");

    let back = press(&mut app, KeyCode::Left);
    answer(
        &mut app,
        back,
        vec![
            Row::Library(drive("drive-a", "Archive")),
            Row::Library(drive("drive-d", "Documents")),
        ],
    );
    assert!(matches!(app.location, Location::Libraries { .. }));
    assert_eq!(selected_name(&app), "Documents");

    let back = press(&mut app, KeyCode::Backspace);
    answer(
        &mut app,
        back,
        vec![
            Row::Site(site(
                "site-e",
                "Engineering",
                "https://contoso.sharepoint.com/sites/Engineering",
            )),
            Row::Site(marketing()),
        ],
    );
    assert_eq!(selected_name(&app), "Marketing");
    assert!(matches!(press(&mut app, KeyCode::Esc), Action::None));
}

#[test]
fn going_up_from_a_deep_link_selects_the_folder_it_came_from() {
    let mut app = app_at(Location::Folder {
        site: marketing(),
        drive: drive("drive-d", "Documents"),
        path: "/A/B".into(),
    });
    let first = app.first_request();
    answer(&mut app, Action::Fetch(first), Vec::new());
    let back = press(&mut app, KeyCode::Esc);
    answer(
        &mut app,
        back,
        folder_rows("/A", &[("x", "Another", true), ("b", "B", true)]),
    );
    assert_eq!(app.location.key(), "folder:drive-d:/A");
    assert_eq!(selected_name(&app), "B");
}

#[test]
fn a_file_reference_preselects_the_file_in_its_folder() {
    let mut app = app_at(Location::Folder {
        site: marketing(),
        drive: drive("drive-d", "Documents"),
        path: "/Plans".into(),
    });
    app.pending_select = Some(Wanted::Path("/Plans/b.txt".into()));
    let first = app.first_request();
    answer(
        &mut app,
        Action::Fetch(first),
        folder_rows("/Plans", &[("a", "a.txt", false), ("b", "b.txt", false)]),
    );
    assert_eq!(selected_name(&app), "b.txt");
}

/// A linked file further down a large folder is fetched page by page until it
/// turns up, and is matched by id however the link spelled its name.
#[test]
fn a_linked_file_on_a_later_page_is_found_and_selected() {
    let mut app = app_at(Location::Folder {
        site: marketing(),
        drive: drive("drive-d", "Documents"),
        path: "/Plans".into(),
    });
    app.pending_select = Some(Wanted::Id("i-late".into()));
    let first = app.first_request();
    app.start_request(&first);
    let more = app
        .complete(
            &first,
            Ok(listing(
                folder_rows("/Plans", &[("a", "a.txt", false), ("b", "b.txt", false)]),
                "page-1",
                Some("page-2"),
            )),
        )
        .expect("keeps looking on the next page");
    let Request::List { page, .. } = &more;
    assert_eq!(page.as_deref(), Some("page-2"));

    app.start_request(&more);
    let done = app.complete(
        &more,
        Ok(listing(
            folder_rows("/Plans", &[("i-late", "Late Report.TXT", false)]),
            "page-2",
            Some("page-3"),
        )),
    );
    assert!(done.is_none(), "found: no further pages are fetched");
    assert_eq!(selected_name(&app), "Late Report.TXT");
    assert!(app.pending_select.is_none());
}

/// Until the linked file turns up, the first row is only where the cursor
/// rests: a key that acts on a row must not act on it.
#[test]
fn row_actions_wait_for_the_linked_file() {
    let mut app = app_at(Location::Folder {
        site: marketing(),
        drive: drive("drive-d", "Documents"),
        path: "/Plans".into(),
    });
    app.pending_select = Some(Wanted::Id("wanted".into()));
    let first = app.first_request();
    app.start_request(&first);
    let more = app
        .complete(
            &first,
            Ok(listing(
                folder_rows("/Plans", &[("t", "target.txt", false)]),
                "page-1",
                Some("page-2"),
            )),
        )
        .expect("keeps looking on the next page");
    for code in [
        KeyCode::Char('d'),
        KeyCode::Enter,
        KeyCode::Right,
        KeyCode::Char('l'),
        KeyCode::Char('o'),
        KeyCode::Char('y'),
    ] {
        assert!(matches!(press(&mut app, code), Action::None), "{code:?}");
        assert!(matches!(app.overlay, Overlay::None), "{code:?}");
        assert_eq!(app.notice, STILL_LOOKING, "{code:?}");
    }
    let screen = render(&mut app, 100, 24);
    assert!(screen.contains("Looking for the row to select"), "{screen}");

    app.start_request(&more);
    app.complete(
        &more,
        Ok(listing(
            folder_rows("/Plans", &[("wanted", "wanted.txt", false)]),
            "page-2",
            None,
        )),
    );
    press(&mut app, KeyCode::Char('d'));
    let Overlay::Input {
        kind: InputKind::Download(plan),
        ..
    } = &app.overlay
    else {
        panic!("expected the download prompt, got {:?}", app.overlay);
    };
    assert_eq!(plan.name, "wanted.txt");
}

/// SharePoint accepts a path in any case, so going back from a folder linked
/// as `/plans` stops at `Plans` on the first page.
#[test]
fn back_finds_a_folder_linked_in_another_case() {
    let mut app = app_at(Location::Folder {
        site: marketing(),
        drive: drive("drive-d", "Documents"),
        path: "/plans".into(),
    });
    let back = press(&mut app, KeyCode::Esc);
    let Action::Fetch(request) = back else {
        panic!("expected a fetch, got {back:?}");
    };
    app.start_request(&request);
    let more = app.complete(
        &request,
        Ok(listing(
            folder_rows("", &[("a", "Archive", true), ("p", "Plans", true)]),
            "root-1",
            Some("root-2"),
        )),
    );
    assert!(more.is_none(), "found on the first page: {more:?}");
    assert_eq!(selected_name(&app), "Plans");
}

fn plans() -> Location {
    Location::Folder {
        site: marketing(),
        drive: drive("drive-d", "Documents"),
        path: "/Plans".into(),
    }
}

fn plans_page(page: usize) -> Vec<Row> {
    folder_rows(
        "/Plans",
        &[
            (&format!("p{page}-a"), &format!("p{page}-a.txt"), false),
            (&format!("p{page}-b"), &format!("p{page}-b"), true),
        ],
    )
}

/// Load `pages` pages of /Plans the way the user does: the first page, then
/// `n` for each further one. More pages always remain.
fn load_plans_pages(app: &mut App, pages: usize) {
    let first = app.first_request();
    app.start_request(&first);
    app.complete(&first, Ok(listing(plans_page(1), "page-1", Some("page-2"))));
    load_more_plans(app, pages);
}

/// Load the pages of /Plans after those already loaded, up to `pages`.
fn load_more_plans(app: &mut App, pages: usize) {
    for page in app.pages_loaded + 1..=pages {
        let Action::Fetch(request) = press(app, KeyCode::Char('n')) else {
            panic!("expected a fetch");
        };
        app.start_request(&request);
        let next = format!("page-{}", page + 1);
        app.complete(
            &request,
            Ok(listing(
                plans_page(page),
                &format!("page-{page}"),
                Some(&next),
            )),
        );
    }
}

/// Answer a first-page request, then every follow-up request the app makes,
/// from `pages`; returns how many pages were read.
fn reload_plans(app: &mut App, request: Request, pages: &[Vec<Row>]) -> usize {
    let mut request = Some(request);
    let mut read = 0;
    while let Some(current) = request.take() {
        app.start_request(&current);
        let rows = pages[read].clone();
        read += 1;
        let next = format!("page-{}", read + 1);
        request = app.complete(
            &current,
            Ok(listing(rows, &format!("again-{read}"), Some(&next))),
        );
    }
    read
}

#[test]
fn a_reload_keeps_a_row_selected_from_a_later_page() {
    let mut app = app_at(plans());
    load_plans_pages(&mut app, 3);
    app.selected = app
        .rows
        .iter()
        .position(|r| r.name() == "p3-a.txt")
        .unwrap();
    let Action::Fetch(reload) = press(&mut app, KeyCode::Char('r')) else {
        panic!("expected a fetch");
    };
    let pages = [plans_page(1), plans_page(2), plans_page(3), plans_page(4)];
    assert_eq!(reload_plans(&mut app, reload, &pages), 3);
    assert_eq!(selected_name(&app), "p3-a.txt");
}

/// A second reload while the first is still paging toward the selected row
/// starts again with the whole page budget, not what the first one left.
#[test]
fn a_reload_during_a_reload_still_finds_the_selected_row() {
    // Reloads once, stopping after two pages as if the third were still on
    // its way, then reloads again.
    fn reload_twice() -> (App, Request) {
        let mut app = app_at(plans());
        load_plans_pages(&mut app, 3);
        app.selected = app
            .rows
            .iter()
            .position(|r| r.name() == "p3-a.txt")
            .unwrap();
        let Action::Fetch(mut request) = press(&mut app, KeyCode::Char('r')) else {
            panic!("expected a fetch");
        };
        for page in 1..=2 {
            app.start_request(&request);
            request = app
                .complete(
                    &request,
                    Ok(listing(
                        plans_page(page),
                        &format!("again-{page}"),
                        Some(&format!("page-{}", page + 1)),
                    )),
                )
                .expect("still looking for the selected row");
        }
        let Action::Fetch(again) = press(&mut app, KeyCode::Char('r')) else {
            panic!("expected a fetch");
        };
        (app, again)
    }

    let (mut app, again) = reload_twice();
    let pages = [plans_page(1), plans_page(2), plans_page(3), plans_page(4)];
    assert_eq!(reload_plans(&mut app, again, &pages), 3);
    assert_eq!(selected_name(&app), "p3-a.txt");

    // A row that has gone is still looked for on three pages only.
    let (mut app, again) = reload_twice();
    let pages = [plans_page(1), plans_page(2), plans_page(5), plans_page(6)];
    assert_eq!(reload_plans(&mut app, again, &pages), 3);
    assert_eq!(selected_name(&app), "p1-a.txt");
    assert!(app.pending_select.is_none());
}

#[test]
fn a_reload_reads_no_more_pages_than_were_loaded() {
    let mut app = app_at(plans());
    load_plans_pages(&mut app, 3);
    app.selected = app
        .rows
        .iter()
        .position(|r| r.name() == "p3-a.txt")
        .unwrap();
    let Action::Fetch(reload) = press(&mut app, KeyCode::Char('r')) else {
        panic!("expected a fetch");
    };
    // The row has gone: three pages are read, not the rest of the library.
    let pages = [plans_page(1), plans_page(2), plans_page(5), plans_page(3)];
    assert_eq!(reload_plans(&mut app, reload, &pages), 3);
    assert_eq!(selected_name(&app), "p1-a.txt");
    assert!(app.pending_select.is_none());

    // A single loaded page reads a single page.
    let mut app = app_at(plans());
    load_plans_pages(&mut app, 1);
    app.selected = 1;
    let Action::Fetch(reload) = press(&mut app, KeyCode::Char('r')) else {
        panic!("expected a fetch");
    };
    assert_eq!(
        reload_plans(&mut app, reload, &[plans_page(5), plans_page(1)]),
        1
    );
}

/// A shortcut is its key alone: with Ctrl or Alt held it does nothing, so a
/// terminal or multiplexer binding cannot open, download or quit by accident.
#[test]
fn shortcuts_ignore_keys_with_ctrl_or_alt() {
    let mut app = app_at(plans());
    load_plans_pages(&mut app, 1);
    app.selected = app.rows.iter().position(|r| r.name() == "p1-b").unwrap();
    for modifiers in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
        for code in [
            KeyCode::Char('l'),
            KeyCode::Enter,
            KeyCode::Char('q'),
            KeyCode::Char('d'),
            KeyCode::Char('r'),
            KeyCode::Char('?'),
        ] {
            let action = app.key(KeyEvent::new(code, modifiers));
            assert!(matches!(action, Action::None), "{modifiers:?} {code:?}");
            assert!(
                matches!(app.overlay, Overlay::None),
                "{modifiers:?} {code:?}"
            );
        }
    }
    assert_eq!(app.location.key(), plans().key());
    // Shift is part of the character, so G still goes to the last row.
    app.key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT));
    assert_eq!(selected_name(&app), "p1-b");
    app.key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    assert_eq!(selected_name(&app), "p1-a.txt");
}

/// Leaving before the remembered row turns up keeps it remembered, so the
/// next visit looks for it again.
#[test]
fn leaving_while_a_row_is_restored_keeps_it_remembered() {
    let mut app = app_at(plans());
    load_plans_pages(&mut app, 2);
    app.selected = app.rows.iter().position(|r| r.name() == "p2-b").unwrap();
    let into = press(&mut app, KeyCode::Enter);
    answer(&mut app, into, Vec::new());
    let Action::Fetch(back) = press(&mut app, KeyCode::Esc) else {
        panic!("expected a fetch");
    };
    // Page one comes back; the user leaves before page two does.
    app.start_request(&back);
    app.complete(&back, Ok(listing(plans_page(1), "again-1", Some("page-2"))))
        .expect("looks on the next page");
    let up = press(&mut app, KeyCode::Esc);
    answer(&mut app, up, folder_rows("", &[("plans", "Plans", true)]));
    assert_eq!(selected_name(&app), "Plans");
    let Action::Fetch(again) = press(&mut app, KeyCode::Enter) else {
        panic!("expected a fetch");
    };
    let pages = [plans_page(1), plans_page(2), plans_page(3)];
    assert_eq!(reload_plans(&mut app, again, &pages), 2);
    assert_eq!(selected_name(&app), "p2-b");
}

/// A refresh looks again for the row selected when it was asked for; leaving
/// before that row turns up remembers it, not one from an earlier visit.
#[test]
fn leaving_during_a_refresh_remembers_the_row_selected_before_it() {
    let mut app = app_at(plans());
    load_plans_pages(&mut app, 3);
    // An earlier visit remembered p2-b.
    app.selected = app.rows.iter().position(|r| r.name() == "p2-b").unwrap();
    let into = press(&mut app, KeyCode::Enter);
    answer(&mut app, into, Vec::new());
    let Action::Fetch(back) = press(&mut app, KeyCode::Esc) else {
        panic!("expected a fetch");
    };
    let pages = [plans_page(1), plans_page(2), plans_page(3)];
    reload_plans(&mut app, back, &pages);
    load_more_plans(&mut app, 3);
    app.selected = app
        .rows
        .iter()
        .position(|r| r.name() == "p3-a.txt")
        .unwrap();
    let Action::Fetch(refresh) = press(&mut app, KeyCode::Char('r')) else {
        panic!("expected a fetch");
    };
    app.start_request(&refresh);
    app.complete(
        &refresh,
        Ok(listing(plans_page(1), "fresh-1", Some("page-2"))),
    )
    .expect("looks on the next page");
    let up = press(&mut app, KeyCode::Esc);
    answer(&mut app, up, folder_rows("", &[("plans", "Plans", true)]));
    let Action::Fetch(again) = press(&mut app, KeyCode::Enter) else {
        panic!("expected a fetch");
    };
    assert_eq!(reload_plans(&mut app, again, &pages), 3);
    assert_eq!(selected_name(&app), "p3-a.txt");
}

/// A folder opened from search results is the one selected on the way back
/// to its parent, not the row selected there when the search began.
#[test]
fn coming_back_from_a_search_result_selects_the_folder_left() {
    let mut app = app_at(plans());
    load_plans_pages(&mut app, 1);
    assert_eq!(selected_name(&app), "p1-a.txt");
    press(&mut app, KeyCode::Char('/'));
    type_text(&mut app, "p1");
    let Action::Fetch(search) = press(&mut app, KeyCode::Enter) else {
        panic!("expected a search");
    };
    let mut found = item("p1-b", "p1-b", true);
    found.parent_reference = Some(crate::graph::drives::ParentReference {
        path: "/drives/drive-d/root:/Plans".into(),
        drive_id: Some("drive-d".into()),
    });
    let rows = vec![Row::Item {
        path: known_full_path(&found, "drive-d"),
        item: Box::new(found),
    }];
    answer(&mut app, Action::Fetch(search), rows);
    let Action::Fetch(into) = press(&mut app, KeyCode::Enter) else {
        panic!("expected a fetch");
    };
    assert_eq!(key_of(&into), "folder:drive-d:/Plans/p1-b");
    answer(&mut app, Action::Fetch(into), Vec::new());
    let Action::Fetch(back) = press(&mut app, KeyCode::Esc) else {
        panic!("expected a fetch");
    };
    assert_eq!(key_of(&back), plans().key());
    let pages = [plans_page(1), plans_page(2)];
    assert_eq!(reload_plans(&mut app, back, &pages), 1);
    assert_eq!(selected_name(&app), "p1-b");
}

#[test]
fn coming_back_finds_the_folder_left_from_a_later_page() {
    let mut app = app_at(plans());
    load_plans_pages(&mut app, 2);
    app.selected = app.rows.iter().position(|r| r.name() == "p2-b").unwrap();
    let into = press(&mut app, KeyCode::Enter);
    answer(&mut app, into, Vec::new());
    let Action::Fetch(back) = press(&mut app, KeyCode::Esc) else {
        panic!("expected a fetch");
    };
    let pages = [plans_page(1), plans_page(2), plans_page(3)];
    assert_eq!(reload_plans(&mut app, back, &pages), 2);
    assert_eq!(selected_name(&app), "p2-b");
}

#[test]
fn moving_the_cursor_stops_restoring_a_selection() {
    let mut app = app_at(plans());
    load_plans_pages(&mut app, 3);
    app.selected = app
        .rows
        .iter()
        .position(|r| r.name() == "p3-a.txt")
        .unwrap();
    let Action::Fetch(reload) = press(&mut app, KeyCode::Char('r')) else {
        panic!("expected a fetch");
    };
    app.start_request(&reload);
    let more = app.complete(
        &reload,
        Ok(listing(plans_page(1), "again-1", Some("page-2"))),
    );
    let more = more.expect("looks on the next page");
    press(&mut app, KeyCode::Down);
    assert_eq!(selected_name(&app), "p1-b");
    app.start_request(&more);
    let done = app.complete(&more, Ok(listing(plans_page(2), "again-2", Some("page-3"))));
    assert!(
        done.is_none(),
        "the user chose a row; no more pages are read"
    );
    assert_eq!(selected_name(&app), "p1-b");
}

#[test]
fn a_linked_file_that_never_turns_up_stops_the_search() {
    let mut app = app_at(Location::Folder {
        site: marketing(),
        drive: drive("drive-d", "Documents"),
        path: "/Plans".into(),
    });
    app.pending_select = Some(Wanted::Id("gone".into()));
    let first = app.first_request();
    let done = app.complete(
        &first,
        Ok(listing(
            folder_rows("/Plans", &[("a", "a.txt", false)]),
            "page-1",
            None,
        )),
    );
    assert!(done.is_none());
    assert!(app.pending_select.is_none());
    assert_eq!(selected_name(&app), "a.txt");
    assert!(app.notice.ends_with(NOT_FOUND), "{}", app.notice);
    // A page the user asks for later does not jump the selection.
    assert!(matches!(press(&mut app, KeyCode::Char('n')), Action::None));
}

/// A page SharePoint sends twice ends the search for the linked file, so the
/// loaded rows can be used again. A URL that differs only in its fragment,
/// which is never sent, is the same page.
#[test]
fn a_linked_file_search_ends_when_paging_repeats() {
    let pages = [
        ("page-1", "page-1"),
        (
            "https://graph.example/v1.0/drives/d/children?$skiptoken=1#one",
            "https://graph.example/v1.0/drives/d/children?$skiptoken=1#two",
        ),
    ];
    for (fetched, again) in pages {
        let mut app = app_at(Location::Folder {
            site: marketing(),
            drive: drive("drive-d", "Documents"),
            path: "/Plans".into(),
        });
        let rows = || folder_rows("/Plans", &[("a", "a.txt", false)]);
        app.pending_select = Some(Wanted::Id("gone".into()));
        let first = app.first_request();
        let second = app
            .complete(&first, Ok(listing(rows(), fetched, Some("next"))))
            .expect("the search goes on to the next page");
        assert!(app.selected_row().is_none(), "still looking");
        let repeated = Ok(listing(rows(), again, Some("next")));
        assert!(app.complete(&second, repeated).is_none(), "{again}");
        assert!(app.pending_select.is_none(), "{again}");
        assert!(app.error.is_some(), "{again}");
        assert_eq!(selected_name(&app), "a.txt");
        assert!(app.notice.ends_with(NOT_FOUND), "{}", app.notice);
        assert!(matches!(press(&mut app, KeyCode::Char('d')), Action::None));
        assert!(
            matches!(app.overlay, Overlay::Input { .. }),
            "{:?}",
            app.overlay
        );
    }
}

/// A later page that fails keeps the linked file wanted, and `r` asks for
/// that page again rather than starting over, so the file still turns up
/// and actions apply to it, not to whichever row was first.
#[test]
fn a_retry_after_a_failed_later_page_still_selects_the_linked_file() {
    let mut app = app_at(Location::Folder {
        site: marketing(),
        drive: drive("drive-d", "Documents"),
        path: "/Plans".into(),
    });
    app.pending_select = Some(Wanted::Id("b".into()));
    let first = app.first_request();
    let second = app
        .complete(
            &first,
            Ok(listing(
                folder_rows("/Plans", &[("a", "a.txt", false)]),
                "page-1",
                Some("page-2"),
            )),
        )
        .expect("the search goes on to the next page");
    assert!(
        app.complete(&second, Err(crate::error::CliError::Http("boom".into())))
            .is_none()
    );
    assert!(app.selected_row().is_none(), "still looking for b.txt");
    let Action::Fetch(retry) = press(&mut app, KeyCode::Char('r')) else {
        panic!("expected a retry");
    };
    assert_eq!(page_of(&retry), Some("page-2"), "the failed page again");
    assert_eq!(key_of(&retry), key_of(&second));
    // Pressed again before the retry answers, `r` still asks for that page.
    let Action::Fetch(retry) = press(&mut app, KeyCode::Char('r')) else {
        panic!("expected a retry");
    };
    assert_eq!(page_of(&retry), Some("page-2"), "the failed page again");
    assert!(app.error.is_none());
    assert!(
        app.complete(
            &retry,
            Ok(listing(
                folder_rows("/Plans", &[("b", "b.txt", false)]),
                "page-2",
                None,
            )),
        )
        .is_none()
    );
    assert_eq!(selected_name(&app), "b.txt");
    assert!(app.pending_select.is_none());
    assert!(matches!(press(&mut app, KeyCode::Char('d')), Action::None));
    let Overlay::Input { text, .. } = &app.overlay else {
        panic!("expected the Save As prompt, got {:?}", app.overlay);
    };
    assert!(text.ends_with("b.txt"), "{text}");
    // Once a page has loaded, `r` reloads from the first page again.
    app.overlay = Overlay::None;
    let Action::Fetch(reload) = press(&mut app, KeyCode::Char('r')) else {
        panic!("expected a reload");
    };
    assert_eq!(page_of(&reload), None);
    assert_eq!(key_of(&reload), key_of(&first));
}

/// A failed page that loads some other way (`n`) is no longer what `r`
/// retries, and neither is one from a place the user has left.
#[test]
fn r_retries_only_a_failure_that_still_stands() {
    let folder = Location::Folder {
        site: marketing(),
        drive: drive("drive-d", "Documents"),
        path: "/Plans".into(),
    };
    let fail_second_page = |app: &mut App| {
        let first = app.first_request();
        let rows = folder_rows("/Plans", &[("a", "a.txt", false)]);
        let auto = app.complete(&first, Ok(listing(rows, "page-1", Some("page-2"))));
        assert!(auto.is_none(), "nothing to look for, so no automatic page");
        let Action::Fetch(second) = press(app, KeyCode::Char('n')) else {
            panic!("expected the next page");
        };
        app.complete(&second, Err(crate::error::CliError::Http("boom".into())));
    };

    let mut app = app_at(folder.clone());
    fail_second_page(&mut app);
    let Action::Fetch(again) = press(&mut app, KeyCode::Char('n')) else {
        panic!("expected the next page");
    };
    app.complete(
        &again,
        Ok(listing(
            folder_rows("/Plans", &[("b", "b.txt", false)]),
            "page-2",
            None,
        )),
    );
    let Action::Fetch(reload) = press(&mut app, KeyCode::Char('r')) else {
        panic!("expected a reload");
    };
    assert_eq!(page_of(&reload), None, "reloads from the first page");

    let mut app = app_at(folder);
    fail_second_page(&mut app);
    let Action::Fetch(home) = press(&mut app, KeyCode::Char('b')) else {
        panic!("expected the site list");
    };
    let Action::Fetch(reload) = press(&mut app, KeyCode::Char('r')) else {
        panic!("expected a reload");
    };
    assert_eq!(key_of(&reload), key_of(&home), "reloads where the user is");
    assert_eq!(page_of(&reload), None);
}

/// A failed first page keeps the linked file wanted, so a retry finds it.
#[test]
fn a_retry_after_a_failed_first_page_still_selects_the_linked_file() {
    let mut app = app_at(Location::Folder {
        site: marketing(),
        drive: drive("drive-d", "Documents"),
        path: "/Plans".into(),
    });
    app.pending_select = Some(Wanted::Id("b".into()));
    let first = app.first_request();
    assert!(
        app.complete(&first, Err(crate::error::CliError::Http("boom".into())))
            .is_none()
    );
    let Action::Fetch(retry) = press(&mut app, KeyCode::Char('r')) else {
        panic!("expected a retry");
    };
    app.complete(
        &retry,
        Ok(listing(
            folder_rows("/Plans", &[("a", "a.txt", false), ("b", "b.txt", false)]),
            "page-1",
            None,
        )),
    );
    assert_eq!(selected_name(&app), "b.txt");
}

/// Until a first page has loaded, nothing says the listing is complete.
#[test]
fn more_is_not_reported_loaded_before_a_first_page_arrives() {
    let mut app = app_at(Location::Folder {
        site: marketing(),
        drive: drive("drive-d", "Documents"),
        path: "/Plans".into(),
    });
    let first = app.first_request();
    app.start_request(&first);
    assert!(matches!(press(&mut app, KeyCode::Char('n')), Action::None));
    assert_eq!(app.notice, "Loading…", "still loading");

    app.complete(&first, Err(crate::error::CliError::Http("boom".into())));
    assert!(matches!(press(&mut app, KeyCode::Char('n')), Action::None));
    assert_eq!(app.notice, RETRY, "the failure stays the message");

    let Action::Fetch(retry) = press(&mut app, KeyCode::Char('r')) else {
        panic!("expected a retry");
    };
    app.start_request(&retry);
    app.complete(
        &retry,
        Ok(listing(
            folder_rows("/Plans", &[("a", "a.txt", false)]),
            "page-1",
            None,
        )),
    );
    press(&mut app, KeyCode::Char('n'));
    assert_eq!(app.notice, "Everything here is loaded");
}

#[test]
fn file_search_is_scoped_to_the_folder_and_returns_to_it() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('j'));
    let open = press(&mut app, KeyCode::Enter);
    answer(
        &mut app,
        open,
        folder_rows("/Plans", &[("i-q4", "Q4 plan.txt", false)]),
    );

    press(&mut app, KeyCode::Char('/'));
    type_text(&mut app, "plan");
    let search = press(&mut app, KeyCode::Enter);
    assert_eq!(app.location.key(), "search:drive-d:/Plans:plan");
    assert_eq!(app.location.heading(), "SEARCH RESULTS");

    let mut found = item("i-q4", "Q4 plan.txt", false);
    found.parent_reference = Some(crate::graph::drives::ParentReference {
        path: "/drives/drive-d/root:/Plans".into(),
        drive_id: Some("drive-d".into()),
    });
    let Action::Fetch(request) = search else {
        panic!("expected a fetch");
    };
    app.complete(
        &request,
        Ok(listing(
            vec![Row::Item {
                path: known_full_path(&found, "drive-d"),
                item: Box::new(found),
            }],
            "search-page-1",
            None,
        )),
    );
    let Some(Row::Item { path, .. }) = app.selected_row() else {
        panic!("expected a result");
    };
    assert_eq!(path.as_deref(), Some("/Plans/Q4 plan.txt"));

    // A refined search keeps the same origin.
    press(&mut app, KeyCode::Char('/'));
    type_text(&mut app, "q4");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.location.key(), "search:drive-d:/Plans:q4");

    let Action::Fetch(Request::List { location, .. }) = press(&mut app, KeyCode::Esc) else {
        panic!("expected a fetch");
    };
    assert_eq!(location.key(), "folder:drive-d:/Plans");
}

#[test]
fn site_search_and_its_way_back() {
    let mut app = app_at(Location::home());
    press(&mut app, KeyCode::Char('/'));
    type_text(&mut app, "mark");
    let Action::Fetch(Request::List { location, page }) = press(&mut app, KeyCode::Enter) else {
        panic!("expected a fetch");
    };
    assert_eq!(location.key(), "sites:mark");
    assert!(page.is_none());
    let Action::Fetch(Request::List { location, .. }) = press(&mut app, KeyCode::Esc) else {
        panic!("expected a fetch");
    };
    assert_eq!(location.key(), "sites:");
}

fn key_of(request: &Request) -> String {
    let Request::List { location, .. } = request;
    location.key()
}

fn page_of(request: &Request) -> Option<&str> {
    let Request::List { page, .. } = request;
    page.as_deref()
}

/// A site opened from search results returns to those results, with the
/// site selected again, even after going into one of its libraries.
#[test]
fn a_site_opened_from_a_search_goes_back_to_the_results() {
    let mut app = app_at(Location::home());
    press(&mut app, KeyCode::Char('/'));
    type_text(&mut app, "mark");
    let Action::Fetch(results) = press(&mut app, KeyCode::Enter) else {
        panic!("expected a fetch");
    };
    let other = Site {
        id: "site-other".into(),
        display_name: "Market research".into(),
        web_url: "https://contoso.sharepoint.com/sites/Research".into(),
    };
    let rows = vec![Row::Site(other.clone()), Row::Site(marketing())];
    app.complete(&results, Ok(listing(rows.clone(), "sites-1", None)));
    press(&mut app, KeyCode::Down);
    let Action::Fetch(libraries) = press(&mut app, KeyCode::Enter) else {
        panic!("expected a fetch");
    };
    let libs = vec![Row::Library(drive("drive-d", "Documents"))];
    app.complete(&libraries, Ok(listing(libs.clone(), "libs-1", None)));
    let Action::Fetch(folder) = press(&mut app, KeyCode::Enter) else {
        panic!("expected a fetch");
    };
    assert_eq!(key_of(&folder), "folder:drive-d:");
    let Action::Fetch(libraries) = press(&mut app, KeyCode::Esc) else {
        panic!("expected a fetch");
    };
    app.complete(&libraries, Ok(listing(libs, "libs-1", None)));

    let Action::Fetch(back) = press(&mut app, KeyCode::Esc) else {
        panic!("expected a fetch");
    };
    assert_eq!(key_of(&back), "sites:mark");
    app.complete(&back, Ok(listing(rows, "sites-1", None)));
    assert!(matches!(app.selected_row(), Some(Row::Site(s)) if s.id == marketing().id));

    // From the results, Esc goes on to the plain site list.
    let Action::Fetch(home) = press(&mut app, KeyCode::Esc) else {
        panic!("expected a fetch");
    };
    assert_eq!(key_of(&home), "sites:");
}

/// `b` goes straight to the plain site list and forgets the search.
#[test]
fn b_forgets_the_site_search() {
    let mut app = app_at(Location::Sites {
        query: Some("mark".into()),
    });
    let first = app.first_request();
    app.complete(
        &first,
        Ok(listing(vec![Row::Site(marketing())], "s-1", None)),
    );
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char('b'));
    app.navigate(Location::Libraries { site: marketing() });
    let Action::Fetch(back) = press(&mut app, KeyCode::Esc) else {
        panic!("expected a fetch");
    };
    assert_eq!(key_of(&back), "sites:");
}

#[test]
fn an_empty_search_does_nothing() {
    let mut app = app_at(Location::home());
    press(&mut app, KeyCode::Char('/'));
    type_text(&mut app, "   ");
    assert!(matches!(press(&mut app, KeyCode::Enter), Action::None));
    assert_eq!(app.location.key(), "sites:");
}

#[test]
fn search_in_the_library_list_explains_instead_of_prompting() {
    let mut app = app_at(Location::Libraries { site: marketing() });
    press(&mut app, KeyCode::Char('/'));
    assert!(matches!(app.overlay, Overlay::None));
    assert!(app.notice.contains("Open a library"));
}

#[test]
fn a_repeated_page_stops_paging_without_duplicating_rows() {
    let mut app = app_at(Location::home());
    let first = app.first_request();
    app.complete(
        &first,
        Ok(listing(
            vec![Row::Site(marketing())],
            "page-1",
            Some("page-2"),
        )),
    );
    let more = press(&mut app, KeyCode::Char('n'));
    let Action::Fetch(request) = more else {
        panic!("expected a fetch");
    };
    let Request::List { page, .. } = &request;
    assert_eq!(page.as_deref(), Some("page-2"));
    app.complete(
        &request,
        Ok(listing(
            vec![Row::Site(marketing())],
            "page-1",
            Some("page-2"),
        )),
    );
    assert_eq!(app.rows.len(), 1);
    assert!(app.next.is_none());
    assert!(app.error.as_deref().unwrap_or("").contains("already sent"));

    // A refresh starts a new walk, so the first page is accepted again.
    app.start_request(&first);
    app.complete(
        &first,
        Ok(listing(vec![Row::Site(marketing())], "page-1", None)),
    );
    assert!(app.error.is_none());
}

#[test]
fn a_second_page_appends_and_skips_rows_already_shown() {
    let mut app = app_at(Location::home());
    let first = app.first_request();
    app.complete(
        &first,
        Ok(listing(
            vec![Row::Site(marketing())],
            "page-1",
            Some("page-2"),
        )),
    );
    let Action::Fetch(request) = press(&mut app, KeyCode::Char('n')) else {
        panic!("expected a fetch");
    };
    let engineering = site(
        "site-e",
        "Engineering",
        "https://contoso.sharepoint.com/sites/Engineering",
    );
    app.complete(
        &request,
        Ok(listing(
            vec![Row::Site(marketing()), Row::Site(engineering)],
            "page-2",
            None,
        )),
    );
    let names: Vec<_> = app.rows.iter().map(|r| r.name().to_string()).collect();
    assert_eq!(names, ["Marketing", "Engineering"]);
    assert!(matches!(press(&mut app, KeyCode::Char('n')), Action::None));
    assert!(app.notice.contains("Everything"));
}

/// REST search can return results without an id. Those rows are told apart
/// by their address, and a row with neither is never taken for another.
#[test]
fn rows_without_an_id_are_kept_apart_by_their_address() {
    let mut app = app_at(Location::Folder {
        site: marketing(),
        drive: drive("drive-d", "Documents"),
        path: "/Plans".into(),
    });
    let first = app.first_request();
    app.complete(
        &first,
        Ok(listing(
            folder_rows("/Plans", &[("", "a.txt", false), ("x", "b.txt", false)]),
            "page-1",
            Some("page-2"),
        )),
    );
    let Action::Fetch(request) = press(&mut app, KeyCode::Char('n')) else {
        panic!("expected a fetch");
    };
    let mut rows = folder_rows(
        "/Plans",
        &[
            ("", "c.txt", false),
            ("", "a.txt", false),
            ("x", "b.txt", false),
            ("", "anon-1.txt", false),
            ("", "anon-2.txt", false),
        ],
    );
    for row in &mut rows[3..] {
        let Row::Item { item, .. } = row else {
            unreachable!()
        };
        item.web_url = None;
    }
    app.complete(&request, Ok(listing(rows.clone(), "page-2", None)));
    let names: Vec<_> = app.rows.iter().map(|r| r.name().to_string()).collect();
    assert_eq!(
        names,
        ["a.txt", "b.txt", "c.txt", "anon-1.txt", "anon-2.txt"]
    );

    // An id-less row stays selected across a reload, by its address.
    app.selected = 2;
    let Action::Fetch(reload) = press(&mut app, KeyCode::Char('r')) else {
        panic!("expected a fetch");
    };
    app.start_request(&reload);
    let mut reloaded = folder_rows("/Plans", &[("", "a.txt", false), ("", "c.txt", false)]);
    reloaded.extend(rows[3..].iter().cloned());
    app.complete(&reload, Ok(listing(reloaded, "page-1b", None)));
    assert_eq!(selected_name(&app), "c.txt");

    // A row with no id and no address is not remembered as any other.
    app.selected = 3;
    assert_eq!(selected_name(&app), "anon-2.txt");
    let Action::Fetch(reload) = press(&mut app, KeyCode::Char('r')) else {
        panic!("expected a fetch");
    };
    app.start_request(&reload);
    app.complete(&reload, Ok(listing(app.rows.clone(), "page-1c", None)));
    assert_eq!(selected_name(&app), "a.txt");
}

#[test]
fn a_response_for_a_location_already_left_is_ignored() {
    let mut app = app_at(Location::home());
    let stale = app.first_request();
    app.navigate(Location::Libraries { site: marketing() });
    app.complete(&stale, Ok(listing(vec![Row::Site(marketing())], "p", None)));
    assert!(app.rows.is_empty());
}

#[test]
fn a_failed_request_reports_and_keeps_the_view() {
    let mut app = app_at(Location::home());
    let first = app.first_request();
    app.complete(&first, Err(CliError::Auth("session expired".into())));
    assert!(app.error.as_deref().unwrap().contains("session expired"));
    assert!(matches!(
        press(&mut app, KeyCode::Char('r')),
        Action::Fetch(_)
    ));
    assert!(app.error.is_none());
}

#[test]
fn filter_narrows_rows_and_esc_clears_it_before_going_back() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('f'));
    type_text(&mut app, "HELLO");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.filter, "HELLO");
    assert_eq!(app.visible_indices(), [2]);
    assert_eq!(selected_name(&app), "hello.txt");

    assert!(matches!(press(&mut app, KeyCode::Esc), Action::None));
    assert!(app.filter.is_empty());
    assert_eq!(app.visible_indices().len(), 3);
    assert_eq!(app.location.key(), "folder:drive-d:");
}

#[test]
fn moving_skips_filtered_rows_and_clamps_at_the_ends() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    app.filter = "e".into(); // Empty, hello.txt
    app.select_first_visible();
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(selected_name(&app), "hello.txt");
    press(&mut app, KeyCode::PageDown);
    assert_eq!(selected_name(&app), "hello.txt");
    press(&mut app, KeyCode::Char('g'));
    assert_eq!(selected_name(&app), "Empty");
    press(&mut app, KeyCode::End);
    assert_eq!(selected_name(&app), "hello.txt");
}

/// With every loaded row filtered out, the page that brings in matches
/// selects the first of them, so Enter and ↓ act on what is shown.
#[test]
fn a_page_that_brings_in_the_first_match_selects_it() {
    let mut app = app_at(Location::Folder {
        site: marketing(),
        drive: drive("drive-d", "Documents"),
        path: String::new(),
    });
    let first = app.first_request();
    let page_1 = folder_rows("", &[("i1", "notes.txt", false)]);
    app.complete(&first, Ok(listing(page_1, "page-1", Some("page-2"))));
    press(&mut app, KeyCode::Char('f'));
    type_text(&mut app, "report");
    press(&mut app, KeyCode::Enter);
    assert!(app.visible_indices().is_empty());

    let Action::Fetch(more) = press(&mut app, KeyCode::Char('n')) else {
        panic!("expected a fetch");
    };
    let page_2 = folder_rows(
        "",
        &[("i2", "report-1.pdf", false), ("i3", "report-2.pdf", false)],
    );
    app.complete(&more, Ok(listing(page_2, "page-2", None)));
    assert_eq!(selected_name(&app), "report-1.pdf");
    press(&mut app, KeyCode::Down);
    assert_eq!(selected_name(&app), "report-2.pdf");
}

#[test]
fn enter_on_a_file_toggles_the_full_detail_view() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('G'));
    assert!(matches!(press(&mut app, KeyCode::Enter), Action::None));
    assert!(app.detail_full);
    assert!(matches!(press(&mut app, KeyCode::Esc), Action::None));
    assert!(!app.detail_full);
    assert_eq!(app.location.key(), "folder:drive-d:");
}

#[test]
fn download_prompts_with_the_file_name_and_resolves_the_destination() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('G'));
    press(&mut app, KeyCode::Char('d'));
    let Overlay::Input {
        kind: InputKind::Download(plan),
        text,
    } = &app.overlay
    else {
        panic!("expected the save prompt");
    };
    assert_eq!(text, "hello.txt");
    assert_eq!(plan.path, "/hello.txt");
    assert_eq!(plan.drive.name, "Documents");

    press(&mut app, KeyCode::Char('u'));
    let Action::Download { plan, dest } = press(&mut app, KeyCode::Enter) else {
        panic!("expected a download");
    };
    assert_eq!(dest, PathBuf::from("/work/hello.txtu"));
    assert_eq!(plan.name, "hello.txt");
}

#[test]
fn an_empty_save_path_keeps_the_prompt_open() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('G'));
    press(&mut app, KeyCode::Char('d'));
    app.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert!(matches!(press(&mut app, KeyCode::Enter), Action::None));
    assert!(matches!(
        app.overlay,
        Overlay::Input {
            kind: InputKind::Download(_),
            ..
        }
    ));
    assert!(matches!(press(&mut app, KeyCode::Esc), Action::None));
    assert!(matches!(app.overlay, Overlay::None));
}

/// Spaces around a search or filter are not part of what is looked for.
#[test]
fn search_and_filter_ignore_surrounding_spaces() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('f'));
    app.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_text(&mut app, " hello ");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.filter, "hello");

    press(&mut app, KeyCode::Char('/'));
    type_text(&mut app, "  plan ");
    assert!(matches!(press(&mut app, KeyCode::Enter), Action::Fetch(_)));
    assert_eq!(app.location.key(), "search:drive-d::plan");
}

/// A file name may begin or end with a space, so the Save As path is used
/// as typed; only a path of nothing but spaces is refused.
#[test]
fn the_save_path_is_used_as_typed() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('G'));
    press(&mut app, KeyCode::Char('d'));
    app.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_text(&mut app, "   ");
    assert!(matches!(press(&mut app, KeyCode::Enter), Action::None));
    let Overlay::Input {
        kind: InputKind::Download(_),
        text,
    } = &app.overlay
    else {
        panic!("expected the prompt to stay open, got {:?}", app.overlay);
    };
    assert_eq!(text, "   ", "what was typed stays to edit");

    app.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_text(&mut app, " notes.txt ");
    let Action::Download { dest, .. } = press(&mut app, KeyCode::Enter) else {
        panic!("expected a download");
    };
    assert_eq!(dest, PathBuf::from("/work/ notes.txt "));
}

#[test]
fn an_existing_destination_keeps_the_prompt_open() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("hello.txt"), b"mine").unwrap();
    let mut app = app_at(Location::home());
    app.cwd = dir.path().to_path_buf();
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('G'));
    press(&mut app, KeyCode::Char('d'));
    assert!(matches!(press(&mut app, KeyCode::Enter), Action::None));
    assert_eq!(app.notice, "Already exists, choose another name: hello.txt");
    let Overlay::Input { text, .. } = &app.overlay else {
        panic!("expected the prompt to stay open");
    };
    assert_eq!(text, "hello.txt");

    type_text(&mut app, ".2");
    let Action::Download { dest, .. } = press(&mut app, KeyCode::Enter) else {
        panic!("expected a download");
    };
    assert_eq!(dest, dir.path().join("hello.txt.2"));
    assert_eq!(
        std::fs::read(dir.path().join("hello.txt")).unwrap(),
        b"mine"
    );
}

#[test]
fn download_refuses_folders_and_rows_outside_a_library() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('g'));
    press(&mut app, KeyCode::Char('d'));
    assert!(matches!(app.overlay, Overlay::None));
    assert!(app.notice.contains("Select a file"));

    let mut sites = app_at(Location::home());
    let first = sites.first_request();
    answer(
        &mut sites,
        Action::Fetch(first),
        vec![Row::Site(marketing())],
    );
    press(&mut sites, KeyCode::Char('d'));
    assert!(matches!(sites.overlay, Overlay::None));
}

#[test]
fn quitting_during_a_download_needs_y_to_confirm() {
    let mut app = app_at(Location::home());
    app.download = Some(DownloadStatus {
        name: "big.bin".into(),
        size: Some(10),
        progress: Arc::new(AtomicU64::new(0)),
    });
    // A listing error from earlier must not hide the confirmation.
    app.error = Some("Listing failed".into());
    assert!(matches!(press(&mut app, KeyCode::Char('q')), Action::None));
    let screen = render(&mut app, 100, 20);
    assert!(
        screen.contains("y quits and cancels the running download"),
        "{screen}"
    );
    // A held q repeats as more presses of q: they keep asking, never confirm.
    for _ in 0..5 {
        assert!(matches!(press(&mut app, KeyCode::Char('q')), Action::None));
    }
    let screen = render(&mut app, 100, 20);
    assert!(
        screen.contains("y quits and cancels the running download"),
        "{screen}"
    );
    // At the narrowest size that still draws the list, the key and what it
    // does survive the cut.
    let screen = render(&mut app, 20, 20);
    assert!(screen.contains("y quits and"), "{screen}");
    // y with a modifier is another key: it keeps the download.
    let ctrl_y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL);
    assert!(matches!(app.key(ctrl_y), Action::None));
    assert!(!app.quit_armed);
    assert!(matches!(press(&mut app, KeyCode::Char('q')), Action::None));
    assert!(matches!(press(&mut app, KeyCode::Char('y')), Action::Quit));

    // Any other key disarms it, and the confirmation goes with it; y then
    // copies a reference again instead of quitting.
    assert!(matches!(press(&mut app, KeyCode::Char('q')), Action::None));
    press(&mut app, KeyCode::Char('j'));
    let screen = render(&mut app, 100, 20);
    assert!(!screen.contains("y quits"), "{screen}");
    assert!(!matches!(press(&mut app, KeyCode::Char('y')), Action::Quit));

    // Ctrl+C always quits.
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(matches!(app.key(ctrl_c), Action::Quit));

    app.download = None;
    app.overlay = Overlay::None;
    assert!(matches!(press(&mut app, KeyCode::Char('q')), Action::Quit));
}

/// The key that answers no to the quit question does only that: Esc keeps
/// the folder open and j keeps the selection where it was.
#[test]
fn declining_to_quit_does_nothing_else() {
    let mut app = app_at(plans());
    load_plans_pages(&mut app, 1);
    app.download = Some(DownloadStatus {
        name: "big.bin".into(),
        size: Some(10),
        progress: Arc::new(AtomicU64::new(0)),
    });
    for key in [KeyCode::Esc, KeyCode::Char('j'), KeyCode::Enter] {
        assert!(matches!(press(&mut app, KeyCode::Char('q')), Action::None));
        assert!(matches!(press(&mut app, key), Action::None), "{key:?}");
        assert!(!app.quit_armed, "{key:?}");
        assert_eq!(app.location.key(), plans().key(), "{key:?}");
        assert_eq!(selected_name(&app), "p1-a.txt", "{key:?}");
        assert!(matches!(app.overlay, Overlay::None), "{key:?}");
    }
    // Once answered, keys act again.
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(selected_name(&app), "p1-b");
}

/// A download that ends while the quit question is open leaves the question
/// open: the `y` that answers it quits, and never copies a reference instead.
#[test]
fn a_download_ending_while_quit_is_asked_keeps_the_question() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('G'));
    for (answer, quits) in [(KeyCode::Char('y'), true), (KeyCode::Char('j'), false)] {
        app.download = Some(DownloadStatus {
            name: "big.bin".into(),
            size: Some(10),
            progress: Arc::new(AtomicU64::new(0)),
        });
        assert!(matches!(press(&mut app, KeyCode::Char('q')), Action::None));
        app.download_finished("big.bin", Path::new("/work/big.bin"), Ok(10));
        let screen = render(&mut app, 100, 20);
        assert!(screen.contains("Saved 10 B to /work/big.bin"), "{screen}");
        assert!(
            screen.contains("y quits; the download has ended"),
            "{screen}"
        );
        assert!(!screen.contains("cancels the running download"), "{screen}");
        let screen = render(&mut app, 18, 6);
        assert!(screen.contains("y quits;"), "{screen}");
        assert_eq!(matches!(press(&mut app, answer), Action::Quit), quits);
        assert!(!app.quit_armed);
    }
    let screen = render(&mut app, 100, 20);
    assert!(!screen.contains("y quits"), "{screen}");
}

/// Below the minimum size only a warning is drawn, so keys must not act on
/// a prompt or row the user cannot see; q still quits.
#[test]
fn a_terminal_too_small_to_draw_only_quits() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('G'));
    assert!(matches!(press(&mut app, KeyCode::Char('d')), Action::None));
    assert!(matches!(
        app.overlay,
        Overlay::Input {
            kind: InputKind::Download(_),
            ..
        }
    ));
    let screen = render(&mut app, 15, 6);
    assert!(screen.contains("Terminal too"), "{screen}");
    // The hidden download prompt neither takes text nor confirms.
    app.paste("x");
    press(&mut app, KeyCode::Char('z'));
    assert!(matches!(press(&mut app, KeyCode::Enter), Action::None));
    assert!(matches!(press(&mut app, KeyCode::Esc), Action::None));
    let alt_q = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::ALT);
    assert!(matches!(app.key(alt_q), Action::None));

    // Back at a usable size, the prompt is as it was.
    render(&mut app, 100, 24);
    let Overlay::Input { text, .. } = &app.overlay else {
        panic!("the prompt is still open: {:?}", app.overlay);
    };
    assert_eq!(text, "hello.txt");
    let Action::Download { .. } = press(&mut app, KeyCode::Enter) else {
        panic!("expected the download to start");
    };

    // While a download runs, the warning carries the quit confirmation.
    app.download = Some(DownloadStatus {
        name: "hello.txt".into(),
        size: Some(37),
        progress: Arc::new(AtomicU64::new(0)),
    });
    render(&mut app, 15, 6);
    assert!(matches!(press(&mut app, KeyCode::Char('q')), Action::None));
    let screen = render(&mut app, 15, 6);
    assert!(screen.contains("y quits and"), "{screen}");
    assert!(matches!(press(&mut app, KeyCode::Char('q')), Action::None));
    assert!(matches!(press(&mut app, KeyCode::Char('y')), Action::Quit));
}

#[test]
fn a_finished_download_reports_where_it_went() {
    let mut app = app_at(Location::home());
    app.download = Some(DownloadStatus {
        name: "a.txt".into(),
        size: Some(3),
        progress: Arc::new(AtomicU64::new(3)),
    });
    app.notice = "3 items".into();
    app.error = Some("Listing failed".into());
    app.download_finished("a.txt", Path::new("/work/a.txt"), Ok(3));
    assert!(app.download.is_none());
    assert_eq!(
        app.download_outcome,
        Some(Ok("Saved 3 B to /work/a.txt".into()))
    );
    // The outcome does not replace what the listing reported.
    assert_eq!(app.notice, "3 items");
    assert_eq!(app.error.as_deref(), Some("Listing failed"));

    app.download_finished(
        "a.txt",
        Path::new("/work/a.txt"),
        Err(CliError::Conflict("'/work/a.txt' already exists".into())),
    );
    let Some(Err(failure)) = &app.download_outcome else {
        panic!("expected a failure");
    };
    assert!(failure.contains("already exists"), "{failure}");
    assert_eq!(app.error.as_deref(), Some("Listing failed"));

    // A listing that completes meanwhile keeps the outcome on screen.
    let first = app.first_request();
    app.start_request(&first);
    answer(&mut app, Action::Fetch(first), vec![Row::Site(marketing())]);
    assert!(app.download_outcome.is_some());
    assert_eq!(app.notice, "1 site");
    let text = render(&mut app, 100, 30);
    assert!(text.contains("Download failed: "), "{text}");
    assert!(text.contains("1 site"), "{text}");

    // The next key press clears it.
    press(&mut app, KeyCode::Char('j'));
    assert!(app.download_outcome.is_none());
}

/// A download that ends while a panel covers the footer is still reported
/// once the panel closes: the key that closes it does not dismiss the
/// outcome nobody has seen.
#[test]
fn a_download_outcome_outlasts_the_panel_that_hid_it() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('G'));
    assert!(matches!(
        press(&mut app, KeyCode::Char('y')),
        Action::Copy(_)
    ));
    assert!(matches!(app.overlay, Overlay::Reference { .. }));
    app.download_finished(
        "a.txt",
        Path::new("/work/a.txt"),
        Err(CliError::Http("connection reset".into())),
    );
    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.overlay, Overlay::None));
    let text = render(&mut app, 100, 30);
    assert!(text.contains("Download failed: "), "{text}");
    press(&mut app, KeyCode::Char('k'));
    assert!(
        app.download_outcome.is_none(),
        "a key in the main view clears it"
    );
}

/// A failed download says why before naming the file, so a long name cannot
/// push the reason off the footer.
#[test]
fn a_download_failure_shows_its_reason_whatever_the_name() {
    let mut app = app_at(Location::home());
    let name = format!("{}.bin", "A".repeat(114));
    app.download_finished(
        &name,
        &Path::new("/work").join(&name),
        Err(CliError::Http("connection reset".into())),
    );
    let text = render(&mut app, 100, 30);
    assert!(text.contains("Download failed: connection reset"), "{text}");
}

#[test]
fn paste_goes_into_the_prompt_without_control_characters() {
    let mut app = app_at(Location::home());
    press(&mut app, KeyCode::Char('/'));
    app.paste("quarterly\nplan\t");
    let Overlay::Input { text, .. } = &app.overlay else {
        panic!("expected the prompt");
    };
    assert_eq!(text, "quarterlyplan");
    // Outside a prompt, paste does nothing.
    let mut idle = app_at(Location::home());
    idle.paste("x");
    assert!(matches!(idle.overlay, Overlay::None));
}

#[test]
fn input_is_capped() {
    let mut app = app_at(Location::home());
    press(&mut app, KeyCode::Char('/'));
    app.paste(&"x".repeat(INPUT_LIMIT + 50));
    press(&mut app, KeyCode::Char('y'));
    let Overlay::Input { text, .. } = &app.overlay else {
        panic!("expected the prompt");
    };
    assert_eq!(text.chars().count(), INPUT_LIMIT);
}

#[test]
fn references_parse_back_to_the_same_location() {
    let site = marketing();
    let docs = drive("drive-d", "Shared Documents");
    for path in [
        "",
        "/hello.txt",
        "/Plans/Q4 plan.txt",
        "/O'Brien #1 %.txt",
        "/a%20b/ü.txt",
    ] {
        let reference = cli_reference(&site, Some(&docs), path).expect(path);
        let parsed = parse(&reference, false).unwrap();
        assert_eq!(
            parsed.site,
            SiteRef::Url(site.web_url.clone()),
            "{reference}"
        );
        assert_eq!(
            parsed.library.as_deref(),
            Some("Shared Documents"),
            "{reference}"
        );
        assert_eq!(parsed.path, path, "{reference}");
    }
    assert_eq!(
        cli_reference(&site, Some(&docs), "/O'Brien #1 %.txt").unwrap(),
        "https://contoso.sharepoint.com/sites/Marketing/Shared%20Documents/O%27Brien%20%231%20%25.txt"
    );
    assert_eq!(
        cli_reference(&site, None, "").unwrap(),
        "https://contoso.sharepoint.com/sites/Marketing"
    );
}

/// A copied reference names the library by its URL segment where the
/// service reports one, since a URL reference resolves that first.
#[test]
fn a_reference_uses_the_librarys_url_name() {
    let site = marketing();
    let docs = Drive {
        root_folder: Some("/sites/Marketing/Shared Documents".into()),
        ..drive("drive-d", "Documents")
    };
    assert_eq!(
        cli_reference(&site, Some(&docs), "/a b.txt").as_deref(),
        Some("https://contoso.sharepoint.com/sites/Marketing/Shared%20Documents/a%20b.txt")
    );
}

/// A library rooted deeper than one segment below its site goes into the
/// reference with its whole address, and one not below the site has none.
#[test]
fn a_reference_carries_the_librarys_whole_address() {
    let site = marketing();
    let regional = Drive {
        root_folder: Some("/sites/Marketing/Archive/Regional".into()),
        ..drive("drive-r", "Regional")
    };
    assert_eq!(
        cli_reference(&site, Some(&regional), "/a.txt").as_deref(),
        Some("https://contoso.sharepoint.com/sites/Marketing/Archive/Regional/a.txt")
    );
    let elsewhere = Drive {
        root_folder: Some("/sites/Other/Documents".into()),
        ..drive("drive-o", "Documents")
    };
    assert_eq!(cli_reference(&site, Some(&elsewhere), "/a.txt"), None);
}

/// SharePoint percent-encodes a site URL with non-ASCII characters, while a
/// parsed reference carries the decoded path; both name the same site.
#[test]
fn a_percent_encoded_site_url_has_a_reference() {
    let cafe = site(
        "cafe",
        "Café",
        "https://contoso.sharepoint.com/sites/Caf%C3%A9",
    );
    let docs = Drive {
        root_folder: Some("/sites/Café/Documents".into()),
        ..drive("d", "Documents")
    };
    assert_eq!(
        cli_reference(&cafe, None, "").as_deref(),
        Some("https://contoso.sharepoint.com/sites/Caf%C3%A9")
    );
    assert_eq!(
        cli_reference(&cafe, Some(&docs), "").as_deref(),
        Some("https://contoso.sharepoint.com/sites/Caf%C3%A9/Documents")
    );
    assert_eq!(
        cli_reference(&cafe, Some(&docs), "/menu.txt").as_deref(),
        Some("https://contoso.sharepoint.com/sites/Caf%C3%A9/Documents/menu.txt")
    );
}

/// Without the library's URL segment there is no safe reference: its title
/// in a URL resolves first to a library whose URL segment it is, so `y`
/// says why rather than copy a link to another library.
#[test]
fn a_library_without_an_address_has_no_reference() {
    let reports = Drive {
        root_folder: None,
        web_url: None,
        ..drive("drive-r", "Reports")
    };
    assert!(cli_reference(&marketing(), Some(&reports), "").is_none());
    assert!(cli_reference(&marketing(), Some(&reports), "/a.txt").is_none());

    let mut app = app_at(Location::Libraries { site: marketing() });
    let first = app.first_request();
    answer(
        &mut app,
        Action::Fetch(first),
        vec![Row::Library(reports.clone())],
    );
    assert!(matches!(press(&mut app, KeyCode::Char('y')), Action::None));
    assert_eq!(app.notice, NO_LIBRARY_ADDRESS);

    let mut app = app_at(Location::Folder {
        site: marketing(),
        drive: reports,
        path: String::new(),
    });
    let first = app.first_request();
    answer(
        &mut app,
        Action::Fetch(first),
        folder_rows("", &[("a", "a.txt", false)]),
    );
    assert!(app.reference().is_none());
    assert!(matches!(press(&mut app, KeyCode::Char('y')), Action::None));
    assert_eq!(app.notice, NO_LIBRARY_ADDRESS);
}

/// The tenant root site and its subsites have references for their
/// libraries and items too: the lookup walks a URL's segments into subsites.
#[test]
fn root_sites_and_subsites_have_references_for_their_contents() {
    let root = site("root", "Contoso", "https://contoso.sharepoint.com/");
    let regional = site(
        "regional",
        "Regional",
        "https://contoso.sharepoint.com/sites/Marketing/Regional%20Office",
    );
    let nested = site(
        "nested",
        "Nested",
        "https://contoso.sharepoint.com/Archive/2024",
    );
    // Each site's Documents library lives at `Shared Documents` below it.
    let documents_of = |site: &Site| {
        let url = percent_decode(site.web_url.trim_end_matches('/'));
        let path = url.split_once(".com").unwrap().1;
        Drive {
            root_folder: Some(format!("{path}/Shared Documents")),
            ..drive("d", "Documents")
        }
    };
    let documents = documents_of(&root);
    for (site, expected) in [
        (&root, "https://contoso.sharepoint.com"),
        (
            &regional,
            "https://contoso.sharepoint.com/sites/Marketing/Regional%20Office",
        ),
        (&nested, "https://contoso.sharepoint.com/Archive/2024"),
    ] {
        assert_eq!(cli_reference(site, None, "").as_deref(), Some(expected));
        for path in ["", "/Plans/Q4 plan.txt"] {
            let reference = cli_reference(site, Some(&documents_of(site)), path).expect(path);
            assert_eq!(
                reference,
                format!("{expected}/Shared%20Documents{}", path.replace(' ', "%20"))
            );
            // Parsed, it starts at the site its path starts at; the lookup
            // walks the rest, whose segments are the site's, the library's
            // and the path's.
            let parsed = parse(&reference, false).unwrap();
            let SiteRef::Url(start) = &parsed.site else {
                panic!("{reference}");
            };
            let walked = format!(
                "{start}/{}{}",
                parsed.library.as_deref().unwrap(),
                parsed.path
            );
            assert_eq!(
                walked,
                format!(
                    "{}/Shared Documents{path}",
                    percent_decode(site.web_url.trim_end_matches('/'))
                ),
                "{reference}"
            );
        }
    }

    let mut app = app_at(Location::Libraries { site: root });
    let first = app.first_request();
    answer(
        &mut app,
        Action::Fetch(first),
        vec![Row::Library(documents)],
    );
    assert!(matches!(
        press(&mut app, KeyCode::Char('y')),
        Action::Copy(reference)
            if reference == "https://contoso.sharepoint.com/Shared%20Documents"
    ));
}

/// A reference only counts when its parsed segments are the location's: a
/// site whose path starts below another site's walks from there, and one the
/// parser would place elsewhere has none.
#[test]
fn a_reference_that_parses_elsewhere_is_not_handed_out() {
    let docs = Drive {
        root_folder: Some("/sites/Marketing/Shared Documents".into()),
        ..drive("d", "Documents")
    };
    // A library's view page opens the library root, not the item.
    assert!(cli_reference(&marketing(), Some(&docs), "/Forms/AllItems.aspx").is_none());
    assert!(cli_reference(&marketing(), Some(&docs), "/Forms/Sub/AllItems.aspx").is_some());
    assert!(cli_reference(&marketing(), Some(&docs), "/Plans/Forms/AllItems.aspx").is_some());

    let mut app = app_at(Location::Folder {
        site: marketing(),
        drive: docs,
        path: "/Forms".into(),
    });
    let first = app.first_request();
    answer(
        &mut app,
        Action::Fetch(first),
        folder_rows("/Forms", &[("v", "AllItems.aspx", false)]),
    );
    assert!(matches!(press(&mut app, KeyCode::Char('y')), Action::None));
    assert_eq!(app.notice, NO_REFERENCE);
}

/// A search result without a parent path has no known location: nothing
/// that needs its path may guess the library root instead.
#[test]
fn unplaced_search_results_refuse_path_actions() {
    let mut app = app_at(Location::Search {
        site: marketing(),
        drive: drive("drive-d", "Documents"),
        folder: String::new(),
        query: "plan".into(),
    });
    let first = app.first_request();
    let mut file = item("i-f", "plan.txt", false);
    file.web_url = Some("https://contoso.sharepoint.com/sites/Marketing/plan.txt".into());
    let folder = item("i-d", "Plans", true);
    let rows = [file, folder]
        .into_iter()
        .map(|item| Row::Item {
            path: known_full_path(&item, "drive-d"),
            item: Box::new(item),
        })
        .collect();
    answer(&mut app, Action::Fetch(first), rows);

    assert!(matches!(press(&mut app, KeyCode::Char('d')), Action::None));
    assert!(matches!(app.overlay, Overlay::None));
    assert_eq!(app.notice, UNPLACED);
    app.notice.clear();
    assert!(matches!(press(&mut app, KeyCode::Char('y')), Action::None));
    assert_eq!(app.notice, UNPLACED);
    // The web address does not depend on the path.
    assert!(matches!(
        press(&mut app, KeyCode::Char('o')),
        Action::Open(_)
    ));

    press(&mut app, KeyCode::Down);
    app.notice.clear();
    assert!(matches!(press(&mut app, KeyCode::Enter), Action::None));
    assert_eq!(app.notice, UNPLACED);
    assert_eq!(app.location.key(), "search:drive-d::plan");
}

#[test]
fn copy_and_open_use_the_selected_row() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('G'));
    let Action::Copy(reference) = press(&mut app, KeyCode::Char('y')) else {
        panic!("expected a copy");
    };
    assert_eq!(
        reference,
        "https://contoso.sharepoint.com/sites/Marketing/Documents/hello.txt"
    );
    // The reference overlay takes the next key to close.
    assert!(matches!(press(&mut app, KeyCode::Esc), Action::None));
    let Action::Open(url) = press(&mut app, KeyCode::Char('o')) else {
        panic!("expected an open");
    };
    assert_eq!(
        url,
        "https://contoso.sharepoint.com/sites/Marketing/hello.txt"
    );

    let mut libraries = app_at(Location::Libraries { site: marketing() });
    let first = libraries.first_request();
    answer(
        &mut libraries,
        Action::Fetch(first),
        vec![Row::Library(drive("drive-d", "Documents"))],
    );
    assert!(matches!(
        press(&mut libraries, KeyCode::Char('o')),
        Action::None
    ));
    let Action::Copy(reference) = press(&mut libraries, KeyCode::Char('y')) else {
        panic!("expected a copy");
    };
    assert_eq!(
        reference,
        "https://contoso.sharepoint.com/sites/Marketing/Documents"
    );
}

#[test]
fn a_copied_reference_is_shown_whole_on_a_narrow_terminal() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('G'));
    let Action::Copy(reference) = press(&mut app, KeyCode::Char('y')) else {
        panic!("expected a copy");
    };
    let screen = render(&mut app, 40, 20);
    // The reference wraps over whole rows with no border cells, so joining
    // the rows gives it back unbroken.
    let joined: String = screen.lines().map(str::trim_end).collect();
    assert!(joined.contains(&reference), "{screen}");
    // OSC 52 gets no reply, so nothing may claim the copy succeeded.
    assert!(!screen.contains("Copied"), "{screen}");
    assert!(screen.contains("select the text above"), "{screen}");
    assert!(screen.contains("press p"), "{screen}");

    assert!(matches!(press(&mut app, KeyCode::Char('x')), Action::None));
    assert!(matches!(app.overlay, Overlay::None));
    assert!(!render(&mut app, 40, 20).contains("CLI REFERENCE"));
}

/// A drawn panel breaks a wrapped reference into separate rows, so `p`
/// prints it outside the browser, where it wraps as one line; the panel
/// closes behind it.
#[test]
fn p_prints_the_reference_where_it_selects_whole() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('G'));
    let Action::Copy(reference) = press(&mut app, KeyCode::Char('y')) else {
        panic!("expected a copy");
    };
    let Action::Reveal(revealed) = press(&mut app, KeyCode::Char('p')) else {
        panic!("expected the reference to be printed");
    };
    assert_eq!(revealed, reference);
    assert!(matches!(app.overlay, Overlay::None));

    // Ctrl+P is not `p`: it closes the panel like any other key.
    press(&mut app, KeyCode::Char('y'));
    let ctrl = app.key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
    assert!(matches!(ctrl, Action::None));
    assert!(matches!(app.overlay, Overlay::None));
    // Outside the panel `p` does nothing.
    assert!(matches!(press(&mut app, KeyCode::Char('p')), Action::None));
}

/// A reference taller than the terminal scrolls, so all of it can be read.
#[test]
fn a_reference_taller_than_the_terminal_scrolls() {
    let mut app = app_at(Location::home());
    let text = format!(
        "https://contoso.sharepoint.com/sites/Marketing/Documents/{}.txt",
        "é".repeat(400)
    );
    app.overlay = Overlay::Reference {
        text: text.clone(),
        scroll: 0,
    };
    let screen = render(&mut app, 40, 12);
    assert!(screen.contains("https://contoso"), "{screen}");
    assert!(!screen.contains(".txt"), "{screen}");
    assert!(screen.contains("scrolls"), "{screen}");

    // Scrolling past the end stops at the end, where the rest shows.
    for _ in 0..100 {
        assert!(matches!(press(&mut app, KeyCode::Down), Action::None));
    }
    let end = render(&mut app, 40, 12);
    assert!(end.contains(".txt"), "{end}");
    assert!(end.contains("select the text above"), "{end}");
    assert!(!end.contains("https://contoso"), "{end}");
    // One step back up moves the view at once.
    press(&mut app, KeyCode::Char('k'));
    assert_ne!(render(&mut app, 40, 12), end);
    for _ in 0..100 {
        press(&mut app, KeyCode::Up);
    }
    assert!(render(&mut app, 40, 12).contains("https://contoso"));

    assert!(matches!(press(&mut app, KeyCode::Esc), Action::None));
    assert!(matches!(app.overlay, Overlay::None));
}

/// Help taller than the terminal scrolls, so every key can be read at the
/// smallest size the browser draws in.
#[test]
fn help_taller_than_the_terminal_scrolls() {
    let mut app = app_at(Location::home());
    press(&mut app, KeyCode::Char('?'));
    let top = render(&mut app, 80, 8);
    assert!(top.contains("move"), "{top}");
    assert!(!top.contains("ctrl-c"), "{top}");
    assert!(top.contains("scrolls"), "{top}");

    // Scrolling past the end stops at the end, where the last key shows.
    for _ in 0..100 {
        assert!(matches!(press(&mut app, KeyCode::Down), Action::None));
    }
    let end = render(&mut app, 80, 8);
    assert!(end.contains("ctrl-c"), "{end}");
    assert!(end.contains("copy a reference"), "{end}");
    assert!(!end.contains("first / last"), "{end}");
    // One step back up moves the view at once.
    press(&mut app, KeyCode::Char('k'));
    assert_ne!(render(&mut app, 80, 8), end);
    for _ in 0..100 {
        press(&mut app, KeyCode::Up);
    }
    assert_eq!(render(&mut app, 80, 8), top);

    // Any other key closes it without acting.
    assert!(matches!(press(&mut app, KeyCode::Char('q')), Action::None));
    assert!(matches!(app.overlay, Overlay::None));

    // In a narrow terminal the lines wrap, and the end is still reached.
    press(&mut app, KeyCode::Char('?'));
    for _ in 0..100 {
        press(&mut app, KeyCode::Down);
    }
    let narrow = render(&mut app, 30, 8);
    assert!(narrow.contains("quit"), "{narrow}");
    press(&mut app, KeyCode::Esc);

    // Help that fits says only that a key closes it.
    press(&mut app, KeyCode::Char('?'));
    let whole = render(&mut app, 80, 24);
    assert!(
        whole.contains("move") && whole.contains("ctrl-c"),
        "{whole}"
    );
    assert!(!whole.contains("scrolls"), "{whole}");
}

/// A site list that loads empty says so, even under the warning that sent
/// the browser there; a listing that fails says `r` retries it.
#[test]
fn an_empty_list_is_not_reported_as_a_failure() {
    let mut app = app_at(Location::home());
    // As at startup: the site list is on its way when the warning is set.
    let first = app.first_request();
    app.start_request(&first);
    app.error = Some("The default site could not be opened".into());
    app.complete(&first, Ok(listing(Vec::new(), "sites-1", None)));
    let screen = render(&mut app, 80, 20);
    assert!(screen.contains("Nothing here"), "{screen}");
    assert!(!screen.contains("Could not load"), "{screen}");
    assert!(screen.contains("default site could not"), "{screen}");

    let Action::Fetch(reload) = press(&mut app, KeyCode::Char('r')) else {
        panic!("expected a fetch");
    };
    app.start_request(&reload);
    app.complete(&reload, Err(crate::error::CliError::Http("boom".into())));
    let screen = render(&mut app, 80, 20);
    assert!(screen.contains("Could not load · r retries"), "{screen}");
}

#[test]
fn destinations_resolve_against_the_start_folder_and_home() {
    let cwd = Path::new("/work");
    assert_eq!(
        resolve_destination(cwd, "a.txt"),
        PathBuf::from("/work/a.txt")
    );
    assert_eq!(
        resolve_destination(cwd, "sub/a.txt"),
        PathBuf::from("/work/sub/a.txt")
    );
    assert_eq!(
        resolve_destination(cwd, "/tmp/a.txt"),
        PathBuf::from("/tmp/a.txt")
    );
    let home = dirs::home_dir().unwrap();
    assert_eq!(resolve_destination(cwd, "~/a.txt"), home.join("a.txt"));
    // More slashes after `~/` stay inside home; they never make the rest
    // an absolute path.
    assert_eq!(
        resolve_destination(cwd, "~//Downloads/a.txt"),
        home.join("Downloads/a.txt")
    );
    assert_eq!(resolve_destination(cwd, "~///"), home);
    assert_eq!(
        resolve_destination(cwd, "~a.txt"),
        PathBuf::from("/work/~a.txt")
    );
}

#[test]
fn sizes_are_human_readable() {
    assert_eq!(human_size(0), "0 B");
    assert_eq!(human_size(1023), "1023 B");
    assert_eq!(human_size(1024), "1.0 KB");
    assert_eq!(human_size(1536), "1.5 KB");
    assert_eq!(human_size(5 * 1024 * 1024), "5.0 MB");
    assert_eq!(
        human_size(3 * 1024 * 1024 * 1024 * 1024 * 1024),
        "3072.0 TB"
    );
}

#[test]
fn parent_paths() {
    assert_eq!(parent_path("/A/B"), "/A");
    assert_eq!(parent_path("/A"), "");
    assert_eq!(child_path("", "A"), "/A");
    assert_eq!(child_path("/A", "B"), "/A/B");
}

fn render(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| view::draw(frame, app)).unwrap();
    let buffer = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            out.push_str(buffer[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

#[test]
fn renders_at_wide_medium_narrow_and_tiny_sizes() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('G'));

    let wide = render(&mut app, 120, 32);
    assert!(wide.contains("Marketing  /  Documents"), "{wide}");
    assert!(wide.contains("hello.txt"));
    assert!(wide.contains("2.0 KB"));
    assert!(wide.contains("DETAILS"));
    assert!(wide.contains("Reference"), "{wide}");
    assert!(wide.contains("simulator · rest"));

    let medium = render(&mut app, 80, 24);
    assert!(medium.contains("FILES"));
    assert!(medium.contains("DETAILS"), "{medium}");

    let narrow = render(&mut app, 50, 14);
    assert!(narrow.contains("hello.txt"));
    assert!(!narrow.contains("DETAILS"));

    let tiny = render(&mut app, 12, 4);
    assert!(tiny.contains("Terminal"));
    for (w, h) in [(1, 1), (20, 8), (21, 9), (99, 19), (100, 9), (74, 19)] {
        render(&mut app, w, h);
    }
}

#[test]
fn renders_overlays_and_full_details() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('?'));
    let help = render(&mut app, 80, 24);
    assert!(help.contains("KEYS"));
    // Any key closes help without acting.
    assert!(matches!(press(&mut app, KeyCode::Char('q')), Action::None));
    assert!(matches!(app.overlay, Overlay::None));

    press(&mut app, KeyCode::Char('G'));
    press(&mut app, KeyCode::Char('d'));
    let prompt = render(&mut app, 80, 24);
    assert!(prompt.contains("SAVE AS"));
    assert!(prompt.contains("hello.txt▏"));
    press(&mut app, KeyCode::Esc);

    press(&mut app, KeyCode::Enter);
    let full = render(&mut app, 60, 12);
    assert!(full.contains("Esc closes"));
    press(&mut app, KeyCode::PageDown);
    assert!(app.detail_scroll <= app.detail_max_scroll);
    render(&mut app, 60, 12);
}

#[test]
fn renders_download_progress() {
    let mut app = app_at(Location::home());
    app.download = Some(DownloadStatus {
        name: "big.bin".into(),
        size: Some(4 * 1024 * 1024),
        progress: Arc::new(AtomicU64::new(1024 * 1024)),
    });
    let screen = render(&mut app, 100, 20);
    assert!(screen.contains("big.bin 1.0 MB / 4.0 MB (25%)"), "{screen}");

    // A long name is cut so that the progress still shows.
    let long = "a-very-long-file-name-that-goes-on-and-on-and-on.bin";
    app.download.as_mut().unwrap().name = long.into();
    let screen = render(&mut app, 65, 20);
    assert!(!screen.contains(long), "{screen}");
    assert!(
        screen
            .lines()
            .any(|l| l.contains(" ↓ a-very-long-") && l.contains("… 1.0 MB / 4.0 MB (25%)")),
        "{screen}"
    );
}

#[test]
fn an_unknown_size_is_never_shown_as_zero() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    press(&mut app, KeyCode::Char('G'));
    let Some(Row::Item { item, .. }) = app.rows.get_mut(app.selected) else {
        panic!("expected an item");
    };
    item.size = None;
    let screen = render(&mut app, 120, 32);
    assert!(screen.contains("size unknown"), "{screen}");
    assert!(
        screen
            .lines()
            .any(|l| l.contains("Size") && l.contains("unknown") && !l.contains("bytes")),
        "{screen}"
    );
    assert!(!screen.contains("0 B"), "{screen}");

    app.download = Some(DownloadStatus {
        name: "big.bin".into(),
        size: None,
        progress: Arc::new(AtomicU64::new(1024 * 1024)),
    });
    let screen = render(&mut app, 120, 32);
    assert!(screen.contains("big.bin 1.0 MB "), "{screen}");
    assert!(!screen.contains('%'), "{screen}");
}

#[test]
fn never_shows_download_urls_or_control_characters() {
    let mut app = app_at(Location::home());
    documents_root(&mut app);
    let Row::Item { item, .. } = &mut app.rows[2] else {
        panic!("expected an item");
    };
    item.download_url = Some("https://example.com/download?tempauth=SECRET".into());
    item.name = "evil\x1b[31m.txt".into();
    press(&mut app, KeyCode::Char('G'));
    press(&mut app, KeyCode::Enter);
    for (w, h) in [(120, 32), (60, 20)] {
        let screen = render(&mut app, w, h);
        assert!(!screen.contains("SECRET"), "{screen}");
        assert!(!screen.contains('\x1b'));
        assert!(screen.contains("evil [31m.txt"));
    }
}

/// Leaving the browser mid-download drops the transfer, and with it the staged
/// file and the directories created for it: nothing is left behind.
#[tokio::test]
async fn a_dropped_download_leaves_nothing_behind() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/drives/drive-d/root:/big.bin:/content"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(vec![0u8; 1024])
                .set_delay(Duration::from_secs(30)),
        )
        .mount(&server)
        .await;
    let state = tempfile::tempdir().unwrap();
    let backend = Arc::new(graph_backend(&server, state.path()));
    let out = tempfile::tempdir().unwrap();
    let download = spawn_download(
        &backend,
        DownloadPlan {
            site: marketing(),
            drive: drive("drive-d", "Documents"),
            path: "/big.bin".into(),
            name: "big.bin".into(),
            size: Some(1024),
        },
        out.path().join("new/deeper/big.bin"),
    );

    // Wait until the transfer is staged and the request is in flight.
    let entries = || std::fs::read_dir(out.path()).unwrap().count();
    let staged = || std::fs::read_dir(out.path().join("new/deeper")).map_or(0, |dir| dir.count());
    let started = std::time::Instant::now();
    while staged() == 0 || server.received_requests().await.unwrap().is_empty() {
        assert!(started.elapsed() < Duration::from_secs(10), "never staged");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!download.task.is_finished());

    drop(download);
    let started = std::time::Instant::now();
    while entries() != 0 {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "a partial file or a created directory stayed behind"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Moving the selection within the rows in view does not scroll the list:
/// the rows shown stay put until the selection leaves them.
#[test]
fn the_list_scrolls_only_when_the_selection_leaves_the_view() {
    let mut app = app_at(Location::home());
    let sites = (1..=30)
        .map(|n| {
            Row::Site(site(
                &format!("site-{n}"),
                &format!("Team {n:02}"),
                &format!("https://contoso.sharepoint.com/sites/Team{n:02}"),
            ))
        })
        .collect();
    let first = app.first_request();
    answer(&mut app, Action::Fetch(first), sites);

    press(&mut app, KeyCode::Char('G'));
    let end = render(&mut app, 60, 12);
    assert!(end.contains("Team 30"), "{end}");
    let top = (1..=30)
        .find(|n| end.contains(&format!("Team {n:02}")))
        .unwrap();
    press(&mut app, KeyCode::Up);
    let up = render(&mut app, 60, 12);
    assert_eq!(selected_name(&app), "Team 29");
    assert!(up.contains("Team 30"), "{up}");
    assert!(up.contains(&format!("Team {top:02}")), "{up}");
    assert!(!up.contains(&format!("Team {:02}", top - 1)), "{up}");

    // Leaving the top of the view scrolls by one row.
    for _ in 0..(30 - top) {
        press(&mut app, KeyCode::Up);
    }
    assert_eq!(selected_name(&app), format!("Team {:02}", top - 1));
    let past = render(&mut app, 60, 12);
    assert!(past.contains(&format!("Team {:02}", top - 1)), "{past}");
    assert!(!past.contains("Team 30"), "{past}");

    // A filter that leaves fewer rows than the old offset still fills the
    // view instead of showing its last row alone.
    press(&mut app, KeyCode::Char('G'));
    render(&mut app, 60, 12);
    press(&mut app, KeyCode::Char('f'));
    type_text(&mut app, "Team 0");
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char('G'));
    let filtered = render(&mut app, 60, 12);
    assert_eq!(selected_name(&app), "Team 09");
    for n in 5..=9 {
        assert!(filtered.contains(&format!("Team {n:02}")), "{filtered}");
    }

    // Another listing starts at its top.
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.list_offset, 0);
}

/// Text is fitted by terminal columns: a wide character takes two.
#[test]
fn wide_characters_are_fitted_by_column() {
    let name = format!("{}.xlsx", "報告書".repeat(10));

    // The save prompt keeps the end of the name and the cursor in view.
    let mut app = app_at(Location::home());
    app.overlay = Overlay::Input {
        kind: InputKind::Search,
        text: name.clone(),
    };
    let screen = render(&mut app, 40, 12);
    assert!(screen.contains(".xlsx▏"), "{screen}");

    // A long name in the list is cut with a visible ellipsis.
    let mut app = app_at(Location::Folder {
        site: marketing(),
        drive: drive("drive-d", "Documents"),
        path: "/Plans".into(),
    });
    let first = app.first_request();
    app.complete(
        &first,
        Ok(listing(
            folder_rows("/Plans", &[("w", name.as_str(), false)]),
            "page-1",
            None,
        )),
    );
    let screen = render(&mut app, 60, 16);
    let row = screen
        .lines()
        .find(|line| line.contains('報'))
        .unwrap_or_else(|| panic!("the row is drawn: {screen}"));
    assert!(row.contains('…'), "{screen}");

    // A size note shows whole or not at all, at any width.
    let short = format!("{}.txt", "報告書".repeat(4));
    let first = app.first_request();
    app.complete(
        &first,
        Ok(listing(
            folder_rows("/Plans", &[("s", short.as_str(), false)]),
            "page-1",
            None,
        )),
    );
    for width in 40..=100 {
        let screen = render(&mut app, width, 16);
        let row = screen
            .lines()
            .find(|line| line.contains('報'))
            .unwrap_or_else(|| panic!("the row is drawn: {screen}"));
        assert!(
            row.contains("2.0 KB") || !row.contains("2.0"),
            "width {width}: {screen}"
        );
    }
}

/// A Graph-backed configuration pointed at `server`.
fn graph_config(server: &wiremock::MockServer) -> crate::config::ResolvedConfig {
    crate::config::ResolvedConfig {
        profile_name: "default".into(),
        tenant_id: Some("t".into()),
        client_id: Some("c".into()),
        default_site: None,
        read_only: true,
        site_aliases: Default::default(),
        graph_endpoint: server.uri(),
        login_endpoint: "https://login.example".into(),
        debug_http: false,
        access_token_override: Some("FAKE".into()),
        refresh_token_seed: None,
        backend: BackendKind::Graph,
        rest: Default::default(),
    }
}

fn graph_backend(server: &wiremock::MockServer, state: &std::path::Path) -> Backend {
    Backend::Graph(crate::graph::GraphClient::new(
        crate::auth::AuthContext::new(graph_config(server), state.join("tokens.json")),
    ))
}

/// The tenant's root site URL opens that site's libraries.
#[tokio::test]
async fn a_tenant_root_url_starts_at_the_root_sites_libraries() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/sites/contoso.sharepoint.com"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "site-root",
            "displayName": "Communication site",
            "webUrl": "https://contoso.sharepoint.com"
        })))
        .mount(&server)
        .await;
    let state = tempfile::tempdir().unwrap();
    let rt = crate::cli::Runtime {
        out: crate::output::OutputConfig {
            json: false,
            quiet: true,
        },
        cfg: graph_config(&server),
        config_file: Default::default(),
        config_path: state.path().join("config.toml"),
        cache_path: state.path().join("tokens.json"),
        session_path: state.path().join("session.json"),
    };
    let backend = graph_backend(&server, state.path());

    let (location, wanted, notice) =
        start_location(&rt, &backend, Some("https://contoso.sharepoint.com/"))
            .await
            .unwrap();
    match location {
        Location::Libraries { site } => assert_eq!(site.id, "site-root"),
        _ => panic!("expected the root site's libraries"),
    }
    assert!(wanted.is_none());
    assert!(notice.is_none());
}
