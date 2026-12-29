//! Threads as workers of the page.
//!
//! Only the page can start workers while everyone else waits, so it is asked for one when a job finds
//! none idle. Workers stay, for starting one takes a while.

use std::any::Any;
use std::collections::VecDeque;
use std::marker::PhantomData;
use std::num::NonZero;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

pub use std::thread::{current, sleep};

use super::page;

/// More workers than this cost a browser more memory than they save time.
const MOST_THREADS: usize = 8;

type Job = Box<dyn FnOnce() + Send>;
pub type Result<T> = std::result::Result<T, Box<dyn Any + Send>>;

struct Jobs {
    waiting: VecDeque<Job>,
    /// How many workers wait for a job, or are about to.
    idle: usize,
}

static JOBS: Mutex<Jobs> = Mutex::new(Jobs { waiting: VecDeque::new(), idle: 0 });
static ADDED: Condvar = Condvar::new();

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Wait for a job and do it. The workers for jobs keep calling this, and return to the browser in
/// between, for it to free what the job left behind.
pub fn work() {
    let mut jobs = lock(&JOBS);
    let job = loop {
        match jobs.waiting.pop_front() {
            Some(job) => break job,
            None => jobs = ADDED.wait(jobs).unwrap_or_else(PoisonError::into_inner),
        }
    };
    jobs.idle -= 1;
    drop(jobs);
    job();
    lock(&JOBS).idle += 1;
}

fn add(job: Job) {
    let mut jobs = lock(&JOBS);
    jobs.waiting.push_back(job);
    if jobs.waiting.len() > jobs.idle {
        jobs.idle += 1;
        page::start_worker();
    }
    drop(jobs);
    ADDED.notify_one();
}

/// Where a thread leaves its result.
pub(super) struct Slot<T> {
    result: Mutex<Option<T>>,
    done: Condvar,
}

impl<T> Slot<T> {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self { result: Mutex::new(None), done: Condvar::new() })
    }

    pub(super) fn fill(&self, result: T) {
        *lock(&self.result) = Some(result);
        self.done.notify_all();
    }

    pub(super) fn take(&self) -> T {
        let mut result = lock(&self.result);
        loop {
            match result.take() {
                Some(result) => return result,
                None => result = self.done.wait(result).unwrap_or_else(PoisonError::into_inner),
            }
        }
    }
}

pub struct JoinHandle<T>(Arc<Slot<T>>);

impl<T> JoinHandle<T> {
    /// A panic ends the whole player, so there is always a result.
    pub fn join(self) -> Result<T> {
        Ok(self.0.take())
    }

    pub fn is_finished(&self) -> bool {
        lock(&self.0.result).is_some()
    }
}

pub fn spawn<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> JoinHandle<T> {
    let slot = Slot::new();
    let filled = slot.clone();
    add(Box::new(move || filled.fill(work())));
    JoinHandle(slot)
}

pub fn available_parallelism() -> std::io::Result<NonZero<usize>> {
    let threads = page::processors().clamp(1, MOST_THREADS);
    Ok(NonZero::new(threads).unwrap_or(NonZero::<usize>::MIN))
}

pub struct Scope<'scope, 'env: 'scope> {
    running: Arc<Running>,
    scope: PhantomData<&'scope mut &'scope ()>,
    env: PhantomData<&'env mut &'env ()>,
}

#[derive(Default)]
struct Running {
    count: Mutex<usize>,
    ended: Condvar,
}

impl Running {
    fn wait(&self) {
        let mut count = lock(&self.count);
        while *count > 0 {
            count = self.ended.wait(count).unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn end(&self) {
        *lock(&self.count) -= 1;
        self.ended.notify_all();
    }
}

pub struct ScopedJoinHandle<'scope, T>(Arc<Slot<T>>, PhantomData<&'scope ()>);

impl<T> ScopedJoinHandle<'_, T> {
    pub fn join(self) -> Result<T> {
        Ok(self.0.take())
    }
}

/// Threads that may borrow, because all of them end before this returns.
pub fn scope<'env, T>(work: impl for<'scope> FnOnce(&'scope Scope<'scope, 'env>) -> T) -> T {
    let scope = Scope { running: Arc::default(), scope: PhantomData, env: PhantomData };
    // Nothing unwinds in a browser, so the wait below is always reached.
    let result = work(&scope);
    scope.running.wait();
    result
}

impl<'scope> Scope<'scope, '_> {
    pub fn spawn<T: Send + 'scope>(
        &'scope self,
        work: impl FnOnce() -> T + Send + 'scope,
    ) -> ScopedJoinHandle<'scope, T> {
        let slot = Slot::new();
        let (filled, running) = (slot.clone(), self.running.clone());
        *lock(&running.count) += 1;
        let job: Box<dyn FnOnce() + Send + 'scope> = Box::new(move || {
            filled.fill(work());
            drop(filled);
            running.end();
        });
        // SAFETY: `scope` returns only once the job has run, and until then its borrows are valid.
        let job = unsafe { std::mem::transmute::<Box<dyn FnOnce() + Send + 'scope>, Job>(job) };
        add(job);
        ScopedJoinHandle(slot, PhantomData)
    }
}
