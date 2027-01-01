//! GPUI's headless dispatcher runs file preparation on the test thread.
//! Measure the work in that frame. A second parse has a different cache state.
use std::cell::Cell;
use std::time::{Duration, Instant};

thread_local! {
    static FILE_WORK: Cell<Option<Duration>> = const { Cell::new(None) };
}

/// Only for the single-threaded frames benchmark.
#[doc(hidden)]
pub fn time_file_work<T>(frame: impl FnOnce() -> T) -> (T, Duration) {
    struct Reset(Option<Duration>);
    impl Drop for Reset {
        fn drop(&mut self) {
            FILE_WORK.set(self.0);
        }
    }
    let _reset = Reset(FILE_WORK.replace(Some(Duration::ZERO)));
    (frame(), FILE_WORK.get().expect("active timer"))
}

pub(super) fn prepare<T>(work: impl FnOnce() -> T) -> T {
    let Some(total) = FILE_WORK.get() else {
        return work();
    };
    let start = Instant::now();
    let result = work();
    FILE_WORK.set(Some(total + start.elapsed()));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_preparation_during_the_measured_frame_counts() {
        let (_, elapsed) = time_file_work(|| {
            prepare(|| std::thread::sleep(Duration::from_millis(1)));
            let (_, empty) = time_file_work(|| {});
            assert_eq!(empty, Duration::ZERO);
        });
        assert!(elapsed >= Duration::from_millis(1));
        assert_eq!(FILE_WORK.get(), None);
    }
}
