use std::collections::VecDeque;

/// The collector holds this behind one mutex so the revision and snapshot
/// always describe the same set of entries, including a clear or eviction.
pub(super) struct LogBuffer<T> {
    limit: usize,
    revision: u64,
    entries: VecDeque<T>,
}

impl<T: Clone> LogBuffer<T> {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            limit,
            revision: 0,
            entries: VecDeque::with_capacity(limit),
        }
    }

    pub(super) fn push(&mut self, entry: T) {
        if self.limit == 0 {
            return;
        }
        if self.entries.len() == self.limit {
            self.entries.pop_front();
        }
        self.entries.push_back(entry);
        self.revision += 1;
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.revision += 1;
    }

    pub(super) fn snapshot(&self) -> Vec<T> {
        self.entries.iter().cloned().collect()
    }

    pub(super) fn changed(&self, since: Option<u64>) -> Option<(u64, Vec<T>)> {
        (since != Some(self.revision)).then(|| (self.revision, self.snapshot()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_reads_skip_copy_and_a_full_buffer_keeps_order() {
        let mut logs = LogBuffer::new(2);
        assert_eq!(logs.changed(None), Some((0, vec![])));
        logs.push("a");
        logs.push("b");
        let (revision, entries) = logs.changed(Some(0)).unwrap();
        assert_eq!(entries, ["a", "b"]);
        assert_eq!(logs.changed(Some(revision)), None);
        logs.push("c");
        let (revision, entries) = logs.changed(Some(revision)).unwrap();
        assert_eq!(entries, ["b", "c"]);
        logs.clear();
        assert!(logs.changed(Some(revision)).unwrap().1.is_empty());
    }
}
