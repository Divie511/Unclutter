use std::time::Duration;

const UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;
const TICKS_PER_SECOND: u64 = 10_000_000;

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Identity {
    volume: u64,
    file_id: [u8; 16],
    creation_ticks: i64,
}

impl Identity {
    pub(crate) fn new(volume: u64, file_id: [u8; 16], creation_ticks: i64) -> Option<Self> {
        if volume == 0 || file_id == [0; 16] || creation_ticks <= 0 {
            return None;
        }
        Some(Self {
            volume,
            file_id,
            creation_ticks,
        })
    }

    pub(crate) fn key(&self) -> Vec<u8> {
        let mut key = b"windows-file-v1\0".to_vec();
        key.extend(self.volume.to_le_bytes());
        key.extend(self.file_id);
        key.extend(self.creation_ticks.to_le_bytes());
        key
    }

    pub(crate) fn created_at(&self) -> Option<Duration> {
        let ticks = u64::try_from(self.creation_ticks - UNIX_EPOCH_TICKS).ok()?;
        Some(Duration::new(
            ticks / TICKS_PER_SECOND,
            ((ticks % TICKS_PER_SECOND) * 100) as u32,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_distinguishes_volumes_and_reused_ids() {
        let original = Identity::new(7, [1; 16], UNIX_EPOCH_TICKS + 1).unwrap();
        assert_eq!(original.created_at(), Some(Duration::from_nanos(100)));
        assert_ne!(
            original.key(),
            Identity::new(8, [1; 16], UNIX_EPOCH_TICKS + 1)
                .unwrap()
                .key()
        );
        assert_ne!(
            original.key(),
            Identity::new(7, [1; 16], UNIX_EPOCH_TICKS + 2)
                .unwrap()
                .key()
        );
        assert!(Identity::new(7, [0; 16], UNIX_EPOCH_TICKS).is_none());
        assert!(Identity::new(7, [1; 16], 0).is_none());
    }

    #[test]
    fn creation_before_unix_epoch_keeps_identity_evidence() {
        let file = Identity::new(7, [1; 16], UNIX_EPOCH_TICKS - 1).unwrap();
        assert!(file.created_at().is_none());
    }
}
