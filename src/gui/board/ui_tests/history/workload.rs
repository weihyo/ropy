//! Manual, fixed-input diagnostic. Run alone: RSS includes the whole test process.
use super::*;
use std::time::Instant;

#[cfg(unix)]
fn rss_kib() -> Option<u64> {
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()?;
    std::str::from_utf8(&output.stdout)
        .ok()?
        .trim()
        .parse()
        .ok()
}

#[cfg(not(unix))]
const fn rss_kib() -> Option<u64> {
    None
}

#[gpui_kit::test]
#[ignore = "manual long-distance headless history and memory diagnostic"]
#[expect(
    clippy::print_stdout,
    reason = "manual diagnostic reports samples to the caller"
)]
fn test_history_long_scroll_workload(cx: &mut TestAppContext) {
    let f = fixture_with_size(cx, LayoutMode::List, 100_000);
    let sample = |cx: &TestAppContext, label: &str, start: Instant| {
        let elapsed = start.elapsed();
        let (rows, summaries) = cx.read(|cx| {
            let b = f.board.read(cx);
            let count = crate::utils::read_or_recover(&b.records).len();
            (b.filtered_record_len(), count)
        });
        println!(
            "{label:10} {elapsed:10.2?} rows={rows} summaries={summaries} scans/reads={:?} rss_KiB={:?}",
            f.repo.history_read_counts(),
            rss_kib()
        );
    };
    sample(cx, "start", Instant::now());
    for target in [500, 1_000, 10_000, 100_000] {
        let start = Instant::now();
        f.load_through(cx, target);
        f.check_window(cx, target - 100);
        sample(cx, "forward", start);
    }
    let start = Instant::now();
    f.jump(cx, 100);
    f.check_window(cx, 100);
    assert_eq!(f.repo.history_read_counts(), (1, 100_500));
    sample(cx, "reverse", start);
    f.jump(cx, 0);
    f.repo.save_text("new head".into()).unwrap();
    let start = Instant::now();
    cx.update(|cx| {
        f.board
            .update(cx, |b, cx| b.refresh_records_from_repository(cx));
    });
    cx.run_until_parked();
    cx.update_window(f.handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(f.board.read(cx).filtered_record_len(), 100);
        assert!(window.find(("record", f.ids[0])).visible());
    })
    .unwrap();
    assert_eq!(f.repo.history_read_counts(), (2, 100_600));
    sample(cx, "refresh", start);
    let start = Instant::now();
    cx.update(|cx| f.board.update(cx, |b, _| b.suspend_history()));
    cx.run_until_parked();
    sample(cx, "hidden", start);
}

type BoardMeasureAction =
    dyn Fn(&mut RopyBoard, &mut gpui_kit::Window, &mut gpui_kit::Context<'_, RopyBoard>);

fn run_reopen_workload_checks(
    repo: &ClipboardRepository,
    cx: &mut TestAppContext,
    measure: &dyn Fn(&str, &mut TestAppContext, &BoardMeasureAction) -> usize,
) {
    assert_eq!(measure("hidden", cx, &|b, _, _| b.suspend_history()), 100);
    let before_hit = repo.history_read_counts();
    assert_eq!(
        measure("reopen-hit", cx, &|b, w, cx| b.activate_popup(w, cx)),
        100
    );
    assert_eq!(
        repo.history_read_counts(),
        before_hit,
        "warm cache hit must perform zero scans and zero reads"
    );
    assert_eq!(
        measure("reopen-next", cx, &|b, _, cx| b.advance_history(cx)),
        200
    );
    assert_eq!(
        repo.history_read_counts(),
        (before_hit.0, before_hit.1 + 100),
        "continuation after cache hit must read only page 2"
    );
    assert_eq!(measure("hidden-2", cx, &|b, _, _| b.suspend_history()), 100);
    let before_miss = repo.history_read_counts();
    repo.save_text("hidden-capture".into()).unwrap();
    assert_eq!(
        measure("reopen-miss", cx, &|b, w, cx| b.activate_popup(w, cx)),
        100
    );
    assert_eq!(
        repo.history_read_counts(),
        (before_miss.0 + 1, before_miss.1 + 100),
        "hidden capture reopen must perform one scan and one first-page read"
    );
}

#[gpui_kit::test]
#[ignore = "manual redb paging and headless board measurements"]
#[expect(
    clippy::print_stdout,
    reason = "manual workload reports samples to the caller"
)]
fn test_history_fixed_paging_workload(cx: &mut TestAppContext) {
    for count in [200, 10_000, 100_000] {
        let dir = tempfile::tempdir().unwrap();
        let mut repo =
            ClipboardRepository::open(&dir.path().join("history.redb"), dir.path().join("images"))
                .unwrap();
        let start = chrono::DateTime::from_timestamp(1_700_000_000, 0)
            .unwrap()
            .with_timezone(&chrono::Local);
        repo.seed_history_fixture((0..count).map(|ix| {
            let content = if ix == 0 {
                "unique-tail".to_owned()
            } else {
                format!("row {ix:06} {}", "x".repeat(128))
            };
            let id = crate::repository::content_hash(&content, &ContentType::Text);
            ClipboardRecord::new(
                id,
                content,
                start + chrono::Duration::seconds(ix),
                ContentType::Text,
            )
        }))
        .unwrap();
        let repo = Arc::new(repo);
        let mut settings = Settings::default();
        settings.storage.max_storage_records = 100_000;
        let (handle, board, _) = open_board_with_settings(cx, vec![], settings);
        cx.simulate_window_resize(handle, size(px(440.), px(550.)));
        cx.update(|cx| cx.set_global(GlobalRepository::new(Some(repo.clone()))));
        let measure = |name: &str, cx: &mut TestAppContext, action: &BoardMeasureAction| {
            let (scans, reads) = repo.history_read_counts();
            let started = Instant::now();
            cx.update_window(handle, |_, window, cx| {
                board.update(cx, |b, cx| action(b, window, cx));
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                .unwrap();
            let elapsed = started.elapsed();
            let (after_scans, after_reads) = repo.history_read_counts();
            let rows = cx.read(|cx| board.read(cx).filtered_record_len());
            println!(
                "{count:6} {name:12} {elapsed:10.2?} rows={rows} scans={} reads={} rss_KiB={:?}",
                after_scans - scans,
                after_reads - reads,
                rss_kib()
            );
            rows
        };
        assert_eq!(
            measure("first", cx, &|b, _, cx| b
                .refresh_records_from_repository(cx)),
            100
        );
        assert_eq!(measure("next", cx, &|b, _, cx| b.advance_history(cx)), 200);
        assert_eq!(repo.history_read_counts(), (1, 200));
        cx.update(|cx| {
            board.update(cx, |b, _| {
                b.selected_index = 180;
                b.reveal_selected_record();
            });
        });
        repo.save_text("head".into()).unwrap();
        assert_eq!(
            measure("refresh", cx, &|b, _, cx| b
                .refresh_records_from_repository(cx)),
            200
        );
        run_reopen_workload_checks(&repo, cx, &measure);
        for (query, expected) in [("unique-tail", 1), ("absent", 0)] {
            assert_eq!(
                measure(query, cx, &move |b, w, cx| {
                    b.search_input
                        .update(cx, |input, cx| input.set_value(query, w, cx));
                }),
                expected
            );
        }
        assert_eq!(repo.history_read_counts().0, 3);
        cx.update_window(handle, |_, window, _| window.remove_window())
            .unwrap();
        cx.update(|cx| cx.set_global(GlobalRepository::new(None)));
        cx.run_until_parked();
    }
}
