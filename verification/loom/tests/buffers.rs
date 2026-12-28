use loom::model::Builder;
use loom::sync::atomic::{AtomicUsize, Ordering};
use loom::sync::Arc;
use loom::thread;
use plc_rt_loom::spsc;
use plc_rt_loom::triple_buffer::{triple_buffer, triple_buffer_of};

fn model(f: impl Fn() + Sync + Send + 'static) {
    let mut builder = Builder::new();
    builder.preemption_bound = Some(2);
    builder.check(f);
}

#[test]
fn spsc_concurrent_fifo_and_wraparound() {
    model(|| {
        let (mut tx, mut rx) = spsc::channel::<usize, 2>();

        let producer = thread::spawn(move || {
            let mut pushed = Vec::new();
            for value in 1..=4 {
                if tx.try_push(value).is_ok() {
                    pushed.push(value);
                }
            }
            pushed
        });

        let mut received = Vec::new();
        for _ in 0..4 {
            if let Some(value) = rx.try_pop() {
                received.push(value);
            }
        }

        let pushed = producer.join().unwrap();
        while let Some(value) = rx.try_pop() {
            received.push(value);
        }

        assert_eq!(received, pushed);
        assert_eq!(rx.try_pop(), None);
    });
}

#[test]
fn spsc_drop_remaining_items_without_leak_or_double_drop() {
    struct Tracked(Arc<AtomicUsize>);
    impl Drop for Tracked {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    model(|| {
        let drops = Arc::new(AtomicUsize::new(0));
        let (mut tx, mut rx) = spsc::channel::<Tracked, 2>();
        let d_prod = Arc::clone(&drops);

        let producer = thread::spawn(move || {
            for _ in 0..2 {
                let _ = tx.try_push(Tracked(Arc::clone(&d_prod)));
            }
        });

        let _ = rx.try_pop();
        drop(rx);
        producer.join().unwrap();
        assert_eq!(drops.load(Ordering::Relaxed), 2);
    });
}

#[test]
fn triple_buffer_never_observes_torn_or_older_snapshot() {
    model(|| {
        let (mut writer, mut reader) = triple_buffer([0u32; 2]);

        let producer = thread::spawn(move || {
            writer.publish([1, 1]);
            writer.publish([2, 2]);
            writer.publish([3, 3]);
        });

        let mut last = 0u32;
        for _ in 0..3 {
            let pair = reader.read_with(|slot| *slot);
            assert_eq!(pair[0], pair[1], "observed torn snapshot: {pair:?}");
            assert!(
                pair[0] >= last,
                "snapshot went backwards: {last} -> {}",
                pair[0]
            );
            last = pair[0];
        }

        producer.join().unwrap();
        let final_pair = reader.read_with(|slot| *slot);
        assert_eq!(final_pair, [3, 3]);
    });
}

#[test]
fn triple_buffer_in_place_reuse_has_no_data_race() {
    model(|| {
        let slot = || vec![0u32; 4].into_boxed_slice();
        let (mut writer, mut reader) = triple_buffer_of([slot(), slot(), slot()]);

        let producer = thread::spawn(move || {
            for value in 1..=3 {
                writer.write_with(|buf| buf.fill(value));
            }
        });

        let mut last = 0u32;
        for _ in 0..3 {
            let first = reader.read_with(|buf| {
                assert!(buf.iter().all(|&v| v == buf[0]), "torn slice: {buf:?}");
                buf[0]
            });
            assert!(first >= last);
            last = first;
        }

        producer.join().unwrap();
        reader.read_with(|buf| assert_eq!(&**buf, &[3, 3, 3, 3]));
    });
}
