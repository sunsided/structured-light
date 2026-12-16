//! Spreads per-pixel work over the processor cores.

use std::thread;

/// Computes `work(index)` for every index below `count`, in parallel, keeping the order.
///
/// # Panics
///
/// Propagates a panic of `work`.
pub fn map<T: Send>(count: usize, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let workers = thread::available_parallelism().map_or(1, usize::from);
    let chunk = count.div_ceil(workers).max(1);
    let work = &work;

    thread::scope(|scope| {
        let handles: Vec<_> = (0..count)
            .step_by(chunk)
            .map(|start| {
                let range = start..(start + chunk).min(count);
                scope.spawn(move || range.map(work).collect::<Vec<T>>())
            })
            .collect();

        handles
            .into_iter()
            .flat_map(|handle| handle.join().expect("a worker thread panicked"))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    /// Results arrive in index order, including for an empty input.
    #[test]
    fn keeps_order() {
        assert_eq!(
            super::map(1000, |index| index * 2),
            (0..1000).map(|index| index * 2).collect::<Vec<_>>()
        );
        assert_eq!(super::map(0, |index| index), Vec::<usize>::new());
    }
}
