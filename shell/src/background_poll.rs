// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::time::{Duration, Instant};

/// Demand-driven, single-flight I/O. Dropping the client closes the worker;
/// retries are bounded without sleeping on an input/GTK caller's thread.
pub struct BackgroundPoll<T> {
    request: SyncSender<()>,
    response: Receiver<Result<T, String>>,
    in_flight: bool,
    next: Instant,
    failures: u32,
}

impl<T: Send + 'static> BackgroundPoll<T> {
    pub fn new(mut read: impl FnMut() -> Result<T, String> + Send + 'static) -> Self {
        let (request, commands) = mpsc::sync_channel(1);
        let (results, response) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            while commands.recv().is_ok() {
                if results.send(read()).is_err() {
                    break;
                }
            }
        });
        Self {
            request,
            response,
            in_flight: false,
            next: Instant::now(),
            failures: 0,
        }
    }

    pub fn start(&mut self) -> bool {
        if self.in_flight || Instant::now() < self.next {
            return false;
        }
        if self.request.try_send(()).is_err() {
            return false;
        }
        self.in_flight = true;
        true
    }

    pub fn take(&mut self) -> Option<Result<T, String>> {
        if !self.in_flight {
            return None;
        }
        let result = match self.response.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("background D-Bus worker stopped".into()),
        };
        self.in_flight = false;
        self.failures = if result.is_ok() { 0 } else { (self.failures + 1).min(3) };
        self.next = Instant::now() + Duration::from_secs(1 << self.failures);
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_io_is_single_flight_and_never_waits_on_caller() {
        let (release, wait) = mpsc::channel();
        let mut poll = BackgroundPoll::new(move || {
            wait.recv().unwrap();
            Ok(42)
        });
        let start = Instant::now();
        assert!(poll.start());
        for _ in 0..1000 {
            assert!(poll.take().is_none());
            assert!(!poll.start());
        }

        assert!(start.elapsed() < Duration::from_millis(100));
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            if let Some(result) = poll.take() {
                assert_eq!(result.unwrap(), 42);
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(!poll.start());
    }

    #[test]
    fn failures_back_off_with_one_request_and_a_bounded_retry_delay() {
        let mut poll = BackgroundPoll::<()>::new(|| Err("test bus failure".into()));
        for seconds in [2, 4, 8, 8] {
            poll.next = Instant::now();
            assert!(poll.start());
            assert!(!poll.start());
            let deadline = Instant::now() + Duration::from_secs(1);
            loop {
                if let Some(result) = poll.take() {
                    assert!(result.is_err());
                    break;
                }
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
            let remaining = poll.next.saturating_duration_since(Instant::now());
            assert!(remaining <= Duration::from_secs(seconds));
            assert!(remaining > Duration::from_secs(seconds - 1));
            assert!(!poll.start());
        }
    }
}
