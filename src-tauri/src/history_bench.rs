//! Run both history_perf_bench tests with --release -- --ignored --nocapture --test-threads=1.
//! Cold means the process caches are invalidated. The OS file cache is left alone.

use super::tests::{draft_of, entry};
use super::*;
use crate::annotations::UserAnnotation;
use std::fs;
use std::hint::black_box;
use std::time::Instant;

pub(crate) fn load(path: &Path) -> Vec<HistoryEntry> {
    load_at(path, None, true)
}

// Absolute paths in the JSONL are deterministic for the supplied fixture root.
fn generate(dir: &Path, n: usize) -> PathBuf {
    let path = dir.join("history.jsonl");
    let files = ["shot.png", "spec.md", "detail.png", "notes.md"].map(|name| {
        let path = dir.join(name);
        let is_image = name.ends_with(".png");
        let bytes: &[u8] = if is_image {
            include_bytes!("../icons/32x32.png")
        } else {
            b"# Review\nCheck the results.\n"
        };
        fs::write(&path, bytes).unwrap();
        FileAttachment {
            name: name.into(),
            path: path.display().to_string(),
            size: bytes.len() as u64,
            is_image,
        }
    });
    let markdown = format!(
        "# Review\n![shot](shot.png) [spec](spec.md)\n{}",
        "## Results\n\n```rust\nassert_eq!(actual, expected);\n```\n\n| Case | Result |\n|---|---|\n| Sample | Pass |\n\n".repeat(32)
    );
    let note = UserAnnotation {
        quote: "Review".into(),
        note: "Check the results".into(),
    };
    let project = dir.display().to_string();
    let mut bytes = Vec::new();
    for i in 0..n {
        let mut e = entry(
            &format!("e{i}"),
            &project,
            1_700_000_000_000 + (i / 4) as i64,
        );
        e.agent_kind = Some("codex".into());
        e.agent_session_id = Some(format!("s{}", i % 16));
        e.questions.push(Question::new("Ready?".into(), vec![]));
        e.message.text = "Review the change".into();
        e.answers.push(HistoryAnswer {
            user_input: Some("Looks good".into()),
            ..Default::default()
        });
        match i % 20 {
            0 => e.message.text.clone_from(&markdown),
            1 => {
                e.message.files = files.to_vec();
                e.answers[0].images = vec![files[0].path.clone(), files[2].path.clone()];
                e.answers[0].files = vec![files[1].path.clone(), files[3].path.clone()];
                e.annotations.push(note.clone());
            }
            2 | 3 => {
                e.action = ChannelAction::Cancel;
                e.answers.clear();
                let mut draft = draft_of(Some("sid:bench"), &format!("f{i}"), "In progress");
                draft.annotations.push(note.clone());
                if i % 20 == 3 {
                    draft.claimed_by = Some(format!("r{i}"));
                }
                e.draft = Some(draft);
            }
            4 => {
                e.id = format!("mac:peer:e{i}");
                e.project = "mac:peer:/sample".into();
                e.message.files.push(files[0].clone());
                e.remote = Some(RemoteRecord {
                    host_id: "peer".into(),
                    host_name: "Peer".into(),
                    host_icon: None,
                    outcome: RemoteOutcome::Answered,
                    by: None,
                    inline_assets: vec![],
                    attachment_thumbs: HashMap::new(),
                });
            }
            _ => {}
        }
        serde_json::to_writer(&mut bytes, &e).unwrap();
        bytes.push(b'\n');
    }
    fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn synthetic_history_is_repeatable_and_covers_the_workloads() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(fs::read(generate(dir.path(), 0)).unwrap().len(), 0);
    let bytes = fs::read(generate(dir.path(), 40)).unwrap();
    let path = generate(dir.path(), 40);
    assert_eq!(bytes, fs::read(&path).unwrap());
    let rows: Vec<_> = read_for_update(&path)
        .unwrap()
        .into_iter()
        .map(Result::unwrap)
        .collect();
    assert_eq!(rows.len(), 40);
    let body = &rows[0].message.text;
    assert!(rows[0].is_markdown && body.len() >= 2048);
    for fragment in [
        "# Review",
        "```rust",
        "| Case |",
        "![shot](shot.png)",
        "[spec](spec.md)",
    ] {
        assert!(body.contains(fragment));
    }
    assert_eq!(rows[0].timestamp_ms, rows[1].timestamp_ms);
    let heavy = &rows[1];
    assert_eq!(heavy.message.files.iter().filter(|f| f.is_image).count(), 2);
    assert_eq!(heavy.message.files.len(), 4);
    assert!(heavy
        .message
        .files
        .iter()
        .all(|f| Path::new(&f.path).is_file()));
    assert_eq!(heavy.answers[0].images.len(), 2);
    assert_eq!(heavy.answers[0].files.len(), 2);
    assert!(!heavy.annotations.is_empty());
    for (i, claimed) in [(2, false), (3, true)] {
        assert_eq!(rows[i].action, ChannelAction::Cancel);
        let draft = rows[i].draft.as_ref().unwrap();
        assert_eq!(draft.claimed_by.is_some(), claimed);
        assert!(!draft.annotations.is_empty() && draft.answers[0].user_input.is_some());
    }
    assert!(claim_draft_at(&path, "sid:bench", "f2", "test").is_some());
    assert!(!is_own(&rows[4]));
    assert!(rows[4].id.starts_with("mac:peer:") && rows[4].project.starts_with("mac:peer:"));
}

pub(crate) struct Fixture {
    pub n: usize,
    pub path: PathBuf,
    pub bytes: u64,
    samples: usize,
}

pub(crate) fn scales(run: impl Fn(&Fixture)) {
    println!("\nn op samples p50_us p95_us parses/op input_B payload_B");
    for (n, samples) in [(0, 50), (200, 30), (2_000, 15), (10_000, 7)] {
        let dir = tempfile::tempdir().unwrap();
        let path = generate(dir.path(), n);
        let bytes = path.metadata().unwrap().len();
        run(&Fixture {
            n,
            path: path.clone(),
            bytes,
            samples,
        });
        invalidate_snapshot(&path);
    }
}

impl Fixture {
    pub fn skip(&self, name: &str) {
        println!("{} {name} 0 n/a n/a n/a {} n/a", self.n, self.bytes);
    }

    pub fn prepare_read(&self, cold: bool) {
        if cold {
            invalidate_snapshot(&self.path);
        } else {
            snapshot_for_window(&self.path);
        }
    }

    // Payload is bytes written, or the equivalent JSONL bytes cloned by a full read.
    pub fn measure<I, O>(
        &self,
        name: &str,
        prepare: impl Fn() -> I,
        run: impl Fn(I) -> O,
        check: impl Fn(O) -> u64,
    ) -> usize {
        let mut times = Vec::with_capacity(self.samples);
        let mut parses = 0;
        let mut input = 0;
        let mut payload = 0;
        for i in 0..self.samples {
            let arg = prepare();
            if i == 0 {
                input = self.path.metadata().unwrap().len();
            }
            let before = PARSES.get();
            let start = Instant::now();
            let result = black_box(run(black_box(arg)));
            times.push(start.elapsed().as_secs_f64() * 1e6);
            parses += PARSES.get() - before;
            payload = check(result);
        }
        times.sort_by(f64::total_cmp);
        let percentile = |p: usize| times[(p * self.samples).div_ceil(100) - 1];
        println!(
            "{} {name} {} {:.2} {:.2} {:.2} {input} {payload}",
            self.n,
            self.samples,
            percentile(50),
            percentile(95),
            parses as f64 / self.samples as f64
        );
        parses
    }
}

#[test]
#[ignore = "release history baseline"]
fn history_perf_bench() {
    scales(|fixture| {
        let path = &fixture.path;
        let seed = fs::read(path).unwrap();
        let reset = |bytes: &[u8]| {
            invalidate_snapshot(path);
            fs::write(path, bytes).unwrap();
        };
        for (mode, cold) in [("cold", true), ("warm", false)] {
            let prepare = || fixture.prepare_read(cold);
            fixture.measure(
                &format!("load.{mode}"),
                prepare,
                |()| load(path),
                |rows| {
                    assert_eq!(rows.len(), fixture.n);
                    fixture.bytes
                },
            );
            fixture.measure(
                &format!("claim_miss.{mode}"),
                prepare,
                |()| claim_draft_at(path, "sid:bench", "absent", "new"),
                |draft| {
                    assert!(draft.is_none());
                    0
                },
            );
        }
        for (mode, cold) in [("cold", true), ("warm", false)] {
            let name = format!("claim_hit.{mode}");
            if fixture.n == 0 {
                fixture.skip(&name);
                continue;
            }
            fixture.measure(
                &name,
                || {
                    reset(&seed);
                    if !cold {
                        snapshot_for_window(path);
                    }
                },
                |()| claim_draft_at(path, "sid:bench", "f2", "new"),
                |draft| {
                    assert_eq!(draft.unwrap().claimed_by.as_deref(), Some("new"));
                    let len = path.metadata().unwrap().len();
                    assert!(len > fixture.bytes);
                    len
                },
            );
        }
        let limit = fixture.n.max(200);
        let append = |e| record_at(path, e, limit as u32).unwrap();
        let next = entry("new", "/sample", 1_800_000_000_000);
        let row_bytes = serde_json::to_vec(&next).unwrap().len() as u64 + 1;
        let warm_writer = || {
            let index = load_writer_index(path).unwrap();
            lock_writer_index().insert(path.clone(), index);
        };
        for (mode, cold) in [("cold", true), ("warm", false)] {
            let parses = fixture.measure(
                &format!("append.{mode}"),
                || {
                    reset(&seed);
                    if !cold {
                        warm_writer();
                    }
                    next.clone()
                },
                append,
                |()| {
                    assert_eq!(path.metadata().unwrap().len(), fixture.bytes + row_bytes);
                    row_bytes
                },
            );
            if !cold {
                assert_eq!(parses, 0, "warm appends must not reparse the store");
            }
        }
        if fixture.n == 0 {
            fixture.skip("compact.warm");
            return;
        }
        let full = fs::read(generate(
            path.parent().unwrap(),
            limit + compact_slack(limit),
        ))
        .unwrap();
        fixture.measure(
            "compact.warm",
            || {
                reset(&full);
                warm_writer();
                next.clone()
            },
            append,
            |()| {
                let bytes = fs::read(path).unwrap();
                assert_eq!(bytes.iter().filter(|&&b| b == b'\n').count(), limit);
                bytes.len() as u64
            },
        );
    });
}
