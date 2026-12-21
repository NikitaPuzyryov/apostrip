use std::sync::Arc;
use std::thread;

use shared::{Settings, SharedBlock};

#[test]
fn seqlock_never_tears_a_group() {
    let block = Arc::new(SharedBlock::default());
    block.init();

    // The defaults do not satisfy the synthetic invariant below, so publish a
    // consistent starting point before the writer starts.
    let initial = Settings {
        comp_threshold_db: -2.0,
        comp_ratio: 2.0,
        ..Settings::default()
    };
    block.write_settings(&initial);

    let writer_block = Arc::clone(&block);
    let writer = thread::spawn(move || {
        for i in 0..200_000u32 {
            // Keep both fields inside the sanitized ranges so the invariant
            // survives the clamp in write_settings.
            let ratio = 1.0 + (i % 40) as f32;
            let settings = Settings {
                comp_threshold_db: -ratio,
                comp_ratio: ratio,
                ..Settings::default()
            };
            writer_block.write_settings(&settings);
        }
    });

    let mut failures = 0u32;
    let mut reads = 0u32;
    let mut first_bad = None;
    while !writer.is_finished() {
        let mut snapshot = Settings::default();
        if block.read_settings(&mut snapshot) {
            reads += 1;
            let sum = snapshot.comp_threshold_db + snapshot.comp_ratio;
            if sum.abs() > 1e-4 {
                failures += 1;
                if first_bad.is_none() {
                    first_bad = Some(snapshot);
                }
            }
        }
    }
    writer.join().unwrap();

    assert!(reads > 0, "reader never observed a complete snapshot");
    assert_eq!(
        failures, 0,
        "{failures} torn snapshots out of {reads} reads; first: {first_bad:?}"
    );
}

#[test]
fn block_header_round_trips() {
    let block = SharedBlock::default();
    block.init();
    assert!(block.is_valid());
    block.set_format(48_000, 2);
    assert_eq!(block.format(), (48_000, 2));
    block.bump_heartbeat();
    block.bump_heartbeat();
    assert_eq!(block.heartbeat(), 2);
}
