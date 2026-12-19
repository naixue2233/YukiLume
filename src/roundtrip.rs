//! Run on Windows x64 with profiling privileges:
//! cargo test --release roundtrip::live_capture -- --ignored --nocapture

use crate::{
    core, files,
    model::{BATCH, Cell, Table, View, page_at},
    physical,
    snapshot::{Snapshot, Timed, now},
};
use std::{fs, sync::Arc, time::Instant};

#[test]
#[ignore = "live Windows memory and mapped-file scans, requires profiling privilege"]
fn live_capture() {
    let started = Instant::now();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("完整快照.ratlas");
    let mut source = Snapshot::default();
    source.update(core::sample().unwrap());
    source.physical = Some(Arc::new(Timed {
        at: now(),
        data: physical::capture().unwrap(),
    }));
    source.files = Some(Arc::new(Timed {
        at: now(),
        data: files::scan().unwrap(),
    }));
    let captured = started.elapsed();

    source.save(&path).unwrap();
    let loaded = Snapshot::open(&path).unwrap();
    // This compares every serialized field, including file and per-process
    // metrics, without printing private paths on a mismatch. Page tags are
    // stored separately from the JSON payload and need a separate check.
    assert!(serde_json::to_vec(&source).unwrap() == serde_json::to_vec(&loaded).unwrap());
    let p = &loaded.physical.as_ref().unwrap().data;
    assert_eq!(p.warning, None);
    assert!(!p.pages.is_empty());
    assert!(p.pages == source.physical.as_ref().unwrap().data.pages);
    assert_eq!(
        p.pages.len() as u64,
        p.ranges.iter().map(|r| r.pages).sum::<u64>()
    );
    let mut counts = [[0u64; 8]; 16];
    for &tag in &p.pages {
        counts[physical::usage(tag)][physical::list(tag)] += 1;
    }
    assert_eq!(counts, p.counts);
    let last = p.pages.len() - 1;
    assert_eq!(page_at(p, p.address(last).unwrap()), Some(last));
    let final_batch = Table::build(View::Pages, &loaded, None, last / BATCH);
    assert_eq!(final_batch.rows.len(), last % BATCH + 1);

    let f = &loaded.files.as_ref().unwrap().data;
    assert!(f.scanned > 0 && f.partial <= f.scanned && !f.files.is_empty());
    let mut mappings = 0;
    for file in &f.files {
        assert!(!file.path.is_empty() && !file.processes.is_empty());
        mappings += file.processes.len();
        let mut totals = (0, 0, 0);
        for m in &file.processes {
            assert!(m.pid != 0 && m.views > 0 && !m.name.is_empty());
            assert!(m.shared <= m.resident && m.resident <= m.mapped);
            totals.0 += m.mapped;
            totals.1 += m.resident;
            totals.2 += m.shared;
        }
        assert_eq!((file.mapped, file.resident, file.shared), totals);
    }

    let used_types = counts
        .iter()
        .filter(|row| row.iter().any(|&n| n > 0))
        .count();
    let mut exported = 0;
    for (view, column, expected) in [
        (View::Overview, 1, None),
        (View::Processes, 2, Some(loaded.system.processes.len())),
        (View::Priority, 1, Some(8)),
        (View::Usage, 1, Some(used_types)),
        (View::Pages, 1, Some(BATCH.min(p.pages.len()))),
        (View::Ranges, 2, Some(p.ranges.len())),
        (View::Files, 1, Some(f.files.len())),
        (View::Details, 3, Some(mappings)),
    ] {
        let table = Table::build(view, &loaded, None, 0);
        let order = table.order("", (column, true), None);
        assert!(
            !order.is_empty() && order.len() == table.rows.len(),
            "{view:?}"
        );
        if let Some(n) = expected {
            assert_eq!(order.len(), n, "{view:?}");
        }
        let metric = |index: usize| match table.rows[index][column] {
            Cell::Bytes(n) | Cell::LowerBound(n) | Cell::Count(n) => n,
            Cell::Unknown => 0,
            _ => panic!("unexpected sort column for {view:?}"),
        };
        assert!(
            order
                .windows(2)
                .all(|pair| metric(pair[0]) >= metric(pair[1]))
        );
        if view == View::Details {
            let file = &f.files[0];
            let subset = table.order("", view.sort(), Some(&file.path));
            assert_eq!(subset.len(), file.processes.len());
        }
        let csv = dir.path().join(format!("{}.csv", view.title()));
        table.export(&order, &csv).unwrap();
        let text = fs::read_to_string(csv).unwrap();
        assert!(text.starts_with('\u{feff}') && text.ends_with("\r\n"));
        assert_eq!(text.matches("\r\n").count(), order.len() + 1, "{view:?}");
        exported += order.len();
    }
    eprintln!(
        "Capture {captured:?}, {} pages, {} ranges, {} files, {mappings} mappings, {} snapshot bytes, {exported} rows in 8 CSVs, total {:?}",
        p.pages.len(),
        p.ranges.len(),
        f.files.len(),
        fs::metadata(path).unwrap().len(),
        started.elapsed(),
    );
}
