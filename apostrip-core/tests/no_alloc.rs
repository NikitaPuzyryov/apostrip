//! Proves the DSP path does not allocate, including `set_config`.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use apostrip_core::*;

thread_local! {
    static MEASURE: Cell<bool> = const { Cell::new(false) };
}

static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);

struct CountingAllocator;

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if MEASURE.with(|m| m.get()) {
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if MEASURE.with(|m| m.get()) {
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if MEASURE.with(|m| m.get()) {
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc_zeroed(layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn exercise(sample_rate: u32, channels: usize) {
    let mut processor = Processor::new(ProcessorConfig {
        sample_rate,
        channels,
        ..ProcessorConfig::default()
    });
    let frames = 480;
    let input: Vec<f32> = (0..frames * channels)
        .map(|i| 0.2 * ((i as f32) * 0.05).sin())
        .collect();
    let mut output = vec![0.0f32; frames * channels];

    processor.process(&input, &mut output);

    // Every knob moves during the measurement; none may allocate.
    let mut config = processor.config();
    config.lim.lookahead_ms = 15.0;
    config.gate.lookahead_ms = 12.0;
    config.comp.lookahead_ms = 4.0;
    config.lim.mode = 7;
    config.lim.alr = true;
    config.hpf.slope = 4;
    config.hpf.mode = HpfMode::LinkwitzRiley;

    MEASURE.with(|m| m.set(true));

    for iteration in 0..100 {
        processor.set_config(&config);
        processor.process(&input, &mut output);
        processor.reset();
        if iteration == 50 {
            config.lim.mode = 3;
            config.hpf.mode = HpfMode::Butterworth;
            config.lim.alr = false;
        }
    }

    MEASURE.with(|m| m.set(false));
    let count = ALLOCATIONS.swap(0, Ordering::Relaxed);
    assert_eq!(
        count, 0,
        "{sample_rate} Hz / {channels} ch: DSP path allocated {count} times"
    );
}

#[test]
fn process_does_not_allocate() {
    exercise(48_000, 1);
    exercise(48_000, 2);
}

#[test]
fn no_allocation_at_all_rates() {
    exercise(44_100, 1);
    exercise(44_100, 2);
    exercise(96_000, 2);
}
