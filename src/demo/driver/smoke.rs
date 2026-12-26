//! Run the same command and reply checks against Kit's test Session and native stdin.
#![expect(
    clippy::expect_used,
    reason = "Each driver command must return a JSON reply with the requested window data"
)]

use std::time::{Duration, Instant};

use serde_json::Value;

#[derive(Clone, Copy)]
#[expect(
    clippy::redundant_pub_crate,
    reason = "The driver and its test harness share the smoke protocol without exporting it"
)]
pub(crate) enum Fixture {
    Promo,
    Demo,
    PagingList,
    PagingGrid,
}

struct Driver<F>(F);

impl<F: FnMut(&str) -> String> Driver<F> {
    fn send(&mut self, line: &str) -> Value {
        let raw = (self.0)(line);
        let reply: Value = serde_json::from_str(&raw).expect("one JSON reply per command");
        assert_eq!(reply["ok"], true, "{line}: {raw}");
        reply
    }

    fn wait_for(&mut self, query: &str, ready: impl Fn(&Value) -> bool) -> Value {
        let mut reply = self.send(query);
        for _ in 0..120 {
            if ready(&reply) {
                return reply;
            }
            self.send("frame");
            reply = self.send(query);
        }
        assert!(ready(&reply), "timed out waiting for {query}: {reply}");
        reply
    }

    fn windows(&mut self, count: usize) -> Vec<u64> {
        let reply = self.wait_for("windows", |r| {
            r["windows"]
                .as_array()
                .is_some_and(|windows| windows.len() == count)
        });
        reply["windows"]
            .as_array()
            .expect("window list")
            .iter()
            .map(|w| {
                assert_eq!(w["denied"], false, "{w}");
                w["id"].as_u64().expect("window id")
            })
            .collect()
    }

    fn target(&mut self, id: u64) {
        assert_eq!(self.send(&format!("target {id}"))["id"], id);
    }

    fn find(&mut self, selector: &str) -> Value {
        let reply = self.wait_for(&format!("find {selector}"), |r| {
            r["count"] == 1 && r["elements"][0]["visible"] == true
        });
        assert_eq!(reply["elements"].as_array().expect("elements").len(), 1);
        reply["elements"][0].clone()
    }

    fn check_paging(&mut self, mut main: u64, grid: bool, capture: bool) {
        use ropy_core::repository::{ContentType, content_hash};

        let viewport = if grid {
            "id:records-grid-scroll"
        } else {
            "id:records-list"
        };
        let record = |row: u64| {
            format!(
                "id:record-{}",
                content_hash(&row.to_string(), &ContentType::Text)
            )
        };
        self.find("id:demo-ready");
        let first = self.wait_for("find role:listitem within=demo-ready", |r| {
            r["elements"]
                .as_array()
                .is_some_and(|items| items.iter().any(|e| e["selected"] == true))
        });
        let card = first["elements"]
            .as_array()
            .expect("initial rows")
            .iter()
            .find(|e| e["selected"] == true)
            .expect("selection")["path"]
            .as_array()
            .and_then(|p| p.last())
            .and_then(Value::as_str)
            .expect("first id");
        for cycle in 0..2 {
            let view = self.find(viewport);
            let coord = |key: &str| view["bounds"][key].as_f64().expect("viewport coordinate");
            // The trailing gutter is one rem outside the tracked viewport.
            let x = coord("x") + coord("width") + 8.;
            let from = coord("y") + 24.;
            let to = coord("y") + coord("height") - 1.;
            self.send(&format!("scroll {viewport} 0 -48 pixel"));
            self.send(&format!("drag {x} {from} {x} {to} steps=3"));
            self.find(&record(100));
            if cycle == 0 {
                let last = record(235);
                for _ in 0..96 {
                    self.send(&format!("scroll {viewport} 0 -1200 pixel"));
                    if self.send(&format!("find {last}"))["elements"][0]["visible"] == true {
                        break;
                    }
                }
                self.find(&last);
                if capture {
                    self.screenshot("history-tail");
                }
            }
            self.send("key ropy_reopen");
            // No target accepts frame requests between a close and the new window.
            let old = main;
            let deadline = Instant::now() + Duration::from_secs(5);
            for attempt in 0..120 {
                let reply = self.send("windows");
                if let Some(windows) = reply["windows"].as_array()
                    && let [one] = windows.as_slice()
                    && let Some(id) = one["id"].as_u64()
                    && id != old
                {
                    main = id;
                    break;
                }
                if attempt + 1 == 120 || Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            assert_ne!(main, old, "the popup did not reopen");
            self.target(main);
            self.find(viewport);
            assert_eq!(self.find(&format!("id:{card}"))["selected"], true);
        }
        if capture {
            self.screenshot("history-reopened");
        }
    }

    fn check_demo_panels(&mut self, capture: bool) {
        self.find("id:demo-ready");
        self.find("id:records-list");
        self.send("click id:help-button");
        self.find("id:help-content");
        self.send("click id:customize-shortcuts");
        self.find("id:shortcuts-apply");
        self.send("click id:shortcuts-back");
        self.find("id:customize-shortcuts");
        self.send("key escape");
        self.send("click id:about-button");
        assert_eq!(self.find("id:github-button")["disabled"], true);
        self.send("key escape");

        self.send("click id:settings-button");
        let theme = self.find("id:theme-select")["value"].clone();
        self.send("click id:theme-select");
        assert_eq!(self.find("id:theme-select")["expanded"], true);
        self.find("id:customize-themes");
        self.send("click id:customize-themes");
        self.find("id:themes-content");
        self.send("click id:theme-choice-ropy-dark");
        assert_eq!(self.find("id:theme-choice-ropy-dark")["selected"], true);
        self.send("click id:theme-use");
        self.send("click id:themes-back");
        assert_ne!(self.find("id:theme-select")["value"], theme);

        let layout = self.find("id:layout-select")["value"].clone();
        self.send("click id:layout-select");
        self.send("key down enter");
        assert_ne!(self.find("id:layout-select")["value"], layout);
        self.send("scroll id:settings-content 0 -12 line");
        self.find("id:space-preview-toggle");
        for enabled in [false, true] {
            self.send("click id:space-preview-toggle");
            assert_eq!(self.find("id:space-preview-toggle")["checked"], enabled);
        }
        self.send("scroll id:settings-content 0 -40 line");
        self.find("id:max-storage-input");
        self.check_storage_limits(capture);
        self.send("click id:cancel-button");
        self.find("id:records-grid-scroll");
    }

    fn check_storage_limits(&mut self, capture: bool) {
        self.send("click id:max-storage-input");
        self.send("type 999999");
        self.send("key enter");
        let invalid = self.find("id:max-storage-input");
        assert_eq!(invalid["focused"], true);
        assert_eq!(invalid["value"], "999999");
        assert_eq!(self.find("id:max-storage-save-button")["disabled"], true);
        if capture {
            self.screenshot("invalid-limit");
        }
        self.send("key secondary-a");
        self.send("type 80");
        assert_ne!(self.find("id:max-storage-save-button")["disabled"], true);
        self.send("key enter");
        assert_eq!(self.find("id:max-storage-input")["value"], "");
    }

    fn search_demo(&mut self) -> Value {
        self.send("click id:history-search");
        self.send("type PRINTLN");
        self.find("role:listitem within=demo-ready");
        self.send("click id:search-case-sensitive-btn");
        assert_eq!(self.find("id:search-case-sensitive-btn")["checked"], true);
        self.wait_for("find role:listitem within=demo-ready", |r| r["count"] == 0);
        self.send("click id:history-search");
        self.send("key secondary-a");
        self.send("type println");
        assert_eq!(self.find("id:history-search")["value"], "println");
        self.send("key enter");
        self.find("role:listitem within=demo-ready")
    }

    fn screenshot(&mut self, name: &str) {
        let reply = self.send(&format!("screenshot {name}.png"));
        for axis in ["width", "height"] {
            assert!(reply[axis].as_u64().is_some_and(|n| n > 0), "{reply}");
        }
    }
}

#[expect(
    clippy::redundant_pub_crate,
    reason = "The driver and its test harness share the smoke protocol without exporting it"
)]
pub(crate) fn run(fixture: Fixture, capture: bool, send: impl FnMut(&str) -> String) {
    let mut driver = Driver(send);
    // Window titles may be empty on Linux. Use live ids and verify the content.
    let main = driver.windows(1)[0];
    driver.target(main);
    let record = match fixture {
        Fixture::PagingList | Fixture::PagingGrid => {
            driver.check_paging(main, matches!(fixture, Fixture::PagingGrid), capture);
            return;
        }
        Fixture::Promo => {
            assert_eq!(driver.find("id:record-1")["selected"], true);
            driver.send("key down down");
            driver.find("id:record-3")
        }
        Fixture::Demo => {
            driver.check_demo_panels(capture);
            driver.search_demo()
        }
    };
    assert_eq!(record["selected"], true, "{record}");
    let card = record["path"]
        .as_array()
        .and_then(|path| path.last())
        .and_then(Value::as_str)
        .expect("selected record id");
    assert!(card.starts_with("record-"), "{card}");
    if capture {
        driver.screenshot("main");
    }

    driver.send("key ropy_space_down");
    let windows = driver.windows(2);
    assert!(windows.contains(&main), "main popup was replaced");
    let preview = windows.into_iter().find(|id| *id != main).expect("preview");
    driver.target(preview);
    if matches!(fixture, Fixture::Demo) {
        driver.find(&format!("id:preview-{card}"));
    }
    let line = driver.find("id:preview-line-0");
    assert!(
        line["label"]
            .as_str()
            .is_some_and(|text| text.contains("println")),
        "{line}"
    );
    if capture {
        driver.screenshot("preview");
    }
    driver.target(main);
    driver.send("key ropy_space_up");
    assert_eq!(driver.windows(1), [main]);
    assert_eq!(driver.find(&format!("id:{card}"))["selected"], true);
}
