use std::collections::HashSet;
use std::num::NonZeroU16;
use std::time::Duration;

mod state;

pub use state::{
    Folder, Keep, KeptFile, Settings, State, StateResult, TrashBatch, TrashOutcome, TrashRecovery,
};

pub const DEFAULT_REVIEW_DAYS: u16 = 30;
pub const DEFAULT_KEEP_DAYS: u16 = 30;
pub const MAX_DAYS: u16 = 3650;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewFile {
    pub key: Vec<u8>,
    pub filename: String,
    pub folder: Option<Vec<u8>>,
}

pub struct FileObservation {
    pub file: Option<ReviewFile>,
    pub created_at: Option<Duration>,
}

#[derive(Default)]
pub struct ReviewQueue {
    pub files: Vec<ReviewFile>,
    pub unknown_age: usize,
    pub unknown_identity: usize,
}

pub fn build_queue(
    files: impl IntoIterator<Item = FileObservation>,
    now: Duration,
    review_days: NonZeroU16,
) -> ReviewQueue {
    let threshold = Duration::from_secs(u64::from(review_days.get()) * 86_400);
    let mut eligible = Vec::new();
    let mut unknown_age = 0;
    let mut unknown_identity = 0;

    for observation in files {
        let Some(file) = observation.file else {
            unknown_identity += 1;
            continue;
        };
        let Some(created_at) = observation.created_at.filter(|&date| date <= now) else {
            unknown_age += 1;
            continue;
        };
        if now - created_at > threshold {
            eligible.push((created_at, file));
        }
    }

    eligible.sort_unstable_by(|(left_date, left), (right_date, right)| {
        (left_date, &left.filename, &left.key).cmp(&(right_date, &right.filename, &right.key))
    });
    let mut seen = HashSet::new();
    eligible.retain(|(_, file)| seen.insert(file.key.clone()));
    ReviewQueue {
        files: eligible.into_iter().map(|(_, file)| file).collect(),
        unknown_age,
        unknown_identity,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn days(days: u64) -> Duration {
        Duration::from_secs(days * 86_400)
    }

    fn file(filename: &str, created_at: Option<Duration>) -> FileObservation {
        FileObservation {
            file: Some(ReviewFile {
                key: filename.as_bytes().to_vec(),
                filename: filename.into(),
                folder: None,
            }),
            created_at,
        }
    }

    fn names(queue: &ReviewQueue) -> Vec<&str> {
        queue
            .files
            .iter()
            .map(|file| file.filename.as_str())
            .collect()
    }

    #[test]
    fn queues_only_files_strictly_older_than_the_threshold() {
        let now = days(100);
        let files = [
            file("at cutoff", Some(days(70))),
            file("just older", Some(days(70) - Duration::from_micros(1))),
            file("newer", Some(days(71))),
        ];
        let queue = build_queue(files, now, NonZeroU16::new(DEFAULT_REVIEW_DAYS).unwrap());

        assert_eq!(names(&queue), ["just older"]);
        assert_eq!(queue.unknown_age, 0);
    }

    #[test]
    fn accepts_a_custom_threshold_and_sorts_oldest_first() {
        let files = [
            file("z.txt", Some(days(90))),
            file("recent.txt", Some(days(99))),
            file("oldest.txt", Some(days(80))),
            file("a.txt", Some(days(90))),
        ];
        let queue = build_queue(files, days(100), NonZeroU16::new(7).unwrap());

        assert_eq!(names(&queue), ["oldest.txt", "a.txt", "z.txt"]);
    }

    #[test]
    fn combines_observations_without_showing_the_same_file_twice() {
        let files = [
            file("a.txt", Some(days(20))),
            file("a.txt", Some(days(20))),
            file("b.txt", Some(days(10))),
        ];
        let queue = build_queue(files, days(100), NonZeroU16::new(7).unwrap());
        assert_eq!(names(&queue), ["b.txt", "a.txt"]);
    }

    #[test]
    fn reports_missing_and_future_dates_separately_from_the_queue() {
        let files = [file("missing", None), file("future", Some(days(101)))];
        let queue = build_queue(files, days(100), NonZeroU16::new(1).unwrap());

        assert!(names(&queue).is_empty());
        assert_eq!(queue.unknown_age, 2);
    }
}
