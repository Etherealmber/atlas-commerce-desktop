//! Deterministic, disconnected state transitions for future outbox work.
//!
//! This model is not persisted or connected to the local journal, a worker,
//! or a server. In particular, it cannot mark a mutation as delivered.

/// State of an item that has not been confirmed by a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboxState {
    Pending { attempts: u32 },
    Sending { attempts: u32 },
    RetryBackoff { attempts: u32, retry_at: u64 },
    Failed { attempts: u32 },
}

impl OutboxState {
    /// Start an attempt only when pending or the caller-supplied time reaches
    /// the retry deadline. Time is supplied by the caller for deterministic tests.
    #[must_use]
    pub fn begin(self, now: u64) -> Self {
        match self {
            Self::Pending { attempts } => Self::Sending {
                attempts: attempts.saturating_add(1),
            },
            Self::RetryBackoff { attempts, retry_at } if now >= retry_at => Self::Sending {
                attempts: attempts.saturating_add(1),
            },
            other => other,
        }
    }

    /// Record a failed attempt. The caller decides whether a failure is
    /// retryable; no network call or acknowledgement is implied.
    #[must_use]
    pub fn fail(self, now: u64, retryable: bool) -> Self {
        match self {
            Self::Sending { attempts } if retryable => {
                let exponent = attempts.saturating_sub(1).min(6);
                let delay = 5_u64.saturating_mul(1_u64 << exponent).min(300);
                Self::RetryBackoff {
                    attempts,
                    retry_at: now.saturating_add(delay),
                }
            }
            Self::Sending { attempts } => Self::Failed { attempts },
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::OutboxState;

    #[test]
    fn retry_is_deterministic_and_waits_for_deadline() {
        let pending = OutboxState::Pending { attempts: 0 };
        let sending = pending.begin(100);
        assert_eq!(sending, OutboxState::Sending { attempts: 1 });
        let retry = sending.fail(100, true);
        assert_eq!(
            retry,
            OutboxState::RetryBackoff {
                attempts: 1,
                retry_at: 105
            }
        );
        assert_eq!(retry.begin(104), retry);
        let second = retry.begin(105);
        assert_eq!(second, OutboxState::Sending { attempts: 2 });
        assert_eq!(
            second.fail(105, true),
            OutboxState::RetryBackoff {
                attempts: 2,
                retry_at: 115
            }
        );
    }

    #[test]
    fn failed_is_terminal_and_non_sending_failures_do_nothing() {
        let pending = OutboxState::Pending { attempts: 0 };
        assert_eq!(pending.fail(0, false), pending);
        let failed = pending.begin(0).fail(0, false);
        assert_eq!(failed, OutboxState::Failed { attempts: 1 });
        assert_eq!(failed.begin(u64::MAX), failed);
        assert_eq!(failed.fail(1, true), failed);
    }

    #[test]
    fn backoff_and_time_arithmetic_are_bounded() {
        let sending = OutboxState::Sending { attempts: u32::MAX };
        assert_eq!(
            sending.fail(100, true),
            OutboxState::RetryBackoff {
                attempts: u32::MAX,
                retry_at: 400
            }
        );
        assert_eq!(
            sending.fail(u64::MAX, true),
            OutboxState::RetryBackoff {
                attempts: u32::MAX,
                retry_at: u64::MAX
            }
        );
        assert_eq!(
            OutboxState::Pending { attempts: u32::MAX }.begin(0),
            sending
        );
    }
}
