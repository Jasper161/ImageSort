use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};

// One instance per connection. Once stopped it cannot admit work again.
#[derive(Default)]
pub struct SourceAccess {
    users: Mutex<AccessState>,
    fault: AtomicBool,
}

#[derive(Default)]
struct AccessState {
    stopped: bool,
    leases: usize,
}

pub struct SourceLease<'a>(&'a SourceAccess);

impl SourceAccess {
    pub fn lease(&self) -> io::Result<SourceLease<'_>> {
        let mut state = self.users.lock().unwrap();
        if state.stopped {
            return Err(disconnected());
        }
        state.leases += 1;
        Ok(SourceLease(self))
    }

    pub fn check(&self) -> io::Result<()> {
        if self.is_open() {
            Ok(())
        } else {
            Err(disconnected())
        }
    }

    pub fn is_open(&self) -> bool {
        !self.users.lock().unwrap().stopped
    }

    pub fn stop(&self) {
        self.users.lock().unwrap().stopped = true;
    }

    pub fn drained(&self) -> bool {
        self.users.lock().unwrap().leases == 0
    }

    pub fn report_fault(&self) {
        self.fault.store(true, Ordering::Relaxed);
    }

    pub fn take_fault(&self) -> bool {
        self.fault.swap(false, Ordering::Relaxed)
    }
}

impl Drop for SourceLease<'_> {
    fn drop(&mut self) {
        self.0.users.lock().unwrap().leases -= 1;
    }
}

fn disconnected() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "Source access is paused")
}

// A single permit is conservative when two sources are on different devices.
// A waiting preview wins the next slot, with periodic slots reserved for other work.
static SOURCE: Scheduler = Scheduler::new();

struct Scheduler {
    state: Mutex<State>,
    ready: Condvar,
}

struct State {
    active: bool,
    previews: usize,
    background: usize,
    speculative: usize,
    preview_streak: usize,
    normal_streak: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Priority {
    Preview,
    Background,
    Speculative,
}

struct Permit<'a>(&'a Scheduler);

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().active = false;
        self.0.ready.notify_all();
    }
}

pub fn with_permit<T>(preview: bool, operation: impl FnOnce() -> T) -> T {
    SOURCE.acquire(
        if preview {
            Priority::Preview
        } else {
            Priority::Background
        },
        operation,
    )
}

pub fn speculative<T>(operation: impl FnOnce() -> T) -> T {
    SOURCE.acquire(Priority::Speculative, operation)
}

impl Scheduler {
    const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                active: false,
                previews: 0,
                background: 0,
                speculative: 0,
                preview_streak: 0,
                normal_streak: 0,
            }),
            ready: Condvar::new(),
        }
    }

    fn acquire<T>(&self, priority: Priority, operation: impl FnOnce() -> T) -> T {
        let mut state = self.state.lock().unwrap();
        match priority {
            Priority::Preview => state.previews += 1,
            Priority::Background => state.background += 1,
            Priority::Speculative => state.speculative += 1,
        }
        let mut state = self
            .ready
            .wait_while(state, |state| {
                let next = if state.previews > 0
                    && (state.background == 0 || state.preview_streak < 4)
                {
                    Priority::Preview
                } else if state.background > 0
                    && (state.previews > 0 || state.speculative == 0 || state.normal_streak < 16)
                {
                    Priority::Background
                } else {
                    Priority::Speculative
                };
                state.active || priority != next
            })
            .unwrap();
        match priority {
            Priority::Preview => {
                state.previews -= 1;
                state.preview_streak = (state.preview_streak + 1).min(4);
            }
            Priority::Background => {
                state.background -= 1;
                state.preview_streak = 0;
                state.normal_streak = (state.normal_streak + 1).min(16);
            }
            Priority::Speculative => {
                state.speculative -= 1;
                state.normal_streak = 0;
            }
        }
        state.active = true;
        drop(state);
        let _permit = Permit(self);
        operation()
    }
}

#[test]
fn slow_source_priority() {
    use crossbeam_channel::bounded;
    use std::thread;
    use std::time::{Duration, Instant};

    // Model a 512 KiB read on a 40 MiB/s card. The in-flight read must finish.
    let read_time = Duration::from_micros(12_500);
    for copy_slot_due in [false, true] {
        let scheduler = &Scheduler::new();
        if copy_slot_due {
            for _ in 0..16 {
                scheduler.acquire(Priority::Background, || {});
            }
            for _ in 0..3 {
                scheduler.acquire(Priority::Preview, || {});
            }
        }

        let (started, active) = bounded(1);
        let (release, finish_read) = bounded(1);
        let (send_order, order) = bounded(3);
        thread::scope(|scope| {
            scope.spawn(move || {
                let priority = if copy_slot_due {
                    Priority::Preview
                } else {
                    Priority::Background
                };
                scheduler.acquire(priority, || {
                    started.send(Instant::now()).unwrap();
                    finish_read.recv_timeout(Duration::from_secs(5)).unwrap();
                });
            });
            let started = active.recv_timeout(Duration::from_secs(5)).unwrap();
            for (priority, operation) in [
                (Priority::Speculative, "prefetch"),
                (Priority::Background, "copy"),
                (Priority::Preview, "visible"),
            ] {
                let order = &send_order;
                scope.spawn(move || scheduler.acquire(priority, || order.send(operation).unwrap()));
            }

            let all_queued = loop {
                let queued = {
                    let state = scheduler.state.lock().unwrap();
                    state.previews == 1 && state.background == 1 && state.speculative == 1
                };
                if queued || started.elapsed() >= Duration::from_secs(3) {
                    break queued;
                }
                thread::yield_now();
            };
            thread::sleep(read_time.saturating_sub(started.elapsed()));
            release.send(()).unwrap();
            assert!(all_queued);
            let actual: Vec<_> = (0..3)
                .map(|_| order.recv_timeout(Duration::from_secs(5)).unwrap())
                .collect();
            let expected = if copy_slot_due {
                ["copy", "visible", "prefetch"]
            } else {
                ["visible", "copy", "prefetch"]
            };
            assert_eq!(actual, expected);
            println!("After an in-flight read: {}", actual.join(" → "));
        });
    }
}
