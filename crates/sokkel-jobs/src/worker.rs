//! The worker: claims jobs, runs their handlers, keeps their leases, and
//! enqueues recurring jobs.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use sqlx::PgPool;
use sqlx::postgres::PgListener;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::Instrument;
use uuid::Uuid;

use crate::job::ContextInner;
use crate::schedule::Schedule;
use crate::store::{self, AfterFailure, Claimed, Declared};
use crate::{Backoff, Error, Job, JobContext, JobError};

type BoxFuture = Pin<Box<dyn Future<Output = Result<(), JobError>> + Send>>;
type HandlerFn<S> = Arc<dyn Fn(serde_json::Value, JobContext<S>) -> BoxFuture + Send + Sync>;
type EventHook = Arc<dyn Fn(&Event<'_>) + Send + Sync>;

/// A registered kind: how to run it and how long to wait between tries.
struct Registered<S> {
    run: HandlerFn<S>,
    backoff: Backoff,
    queue: &'static str,
}

impl<S> Clone for Registered<S> {
    fn clone(&self) -> Self {
        Registered {
            run: Arc::clone(&self.run),
            backoff: self.backoff,
            queue: self.queue,
        }
    }
}

/// The job a worker event is about.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct JobInfo {
    /// The job's id.
    pub id: Uuid,
    /// Its kind.
    pub kind: String,
    /// Its queue.
    pub queue: String,
    /// Which attempt, counting from 1.
    pub attempt: i32,
    /// How many attempts it gets.
    pub max_attempts: i32,
}

/// What a worker did with a job, for metrics. See [`Worker::on_event`].
///
/// The events of each job are also logged with `tracing`, inside a `job`
/// span with the job's `id`, `kind`, `queue` and `attempt`.
#[derive(Debug)]
#[non_exhaustive]
pub enum Event<'a> {
    /// The worker claimed the job and starts its handler.
    Started {
        /// The job.
        job: &'a JobInfo,
    },
    /// The handler succeeded and the job is done.
    Succeeded {
        /// The job.
        job: &'a JobInfo,
        /// How long the handler ran.
        elapsed: Duration,
    },
    /// The handler failed and the job is queued again.
    Retrying {
        /// The job.
        job: &'a JobInfo,
        /// How long the handler ran.
        elapsed: Duration,
        /// What went wrong.
        error: &'a str,
        /// How long until the next attempt.
        delay: Duration,
    },
    /// The handler failed on the last attempt, or gave up. The job is
    /// failed.
    Failed {
        /// The job.
        job: &'a JobInfo,
        /// How long the handler ran.
        elapsed: Duration,
        /// What went wrong.
        error: &'a str,
    },
    /// The job stopped being this worker's while it ran: it was cancelled,
    /// or its lease ran out. Its outcome is not recorded.
    LeaseLost {
        /// The job.
        job: &'a JobInfo,
    },
    /// The worker shut down before the job finished. It aborted the job
    /// and put it back in its queue.
    Released {
        /// The job.
        job: &'a JobInfo,
    },
}

impl Event<'_> {
    /// The job the event is about.
    pub fn job(&self) -> &JobInfo {
        match self {
            Event::Started { job }
            | Event::Succeeded { job, .. }
            | Event::Retrying { job, .. }
            | Event::Failed { job, .. }
            | Event::LeaseLost { job }
            | Event::Released { job } => job,
        }
    }
}

/// Runs jobs. It claims them from its queues, calls their handlers with
/// the shared state, retries failures, keeps the leases of long jobs, and
/// enqueues recurring jobs.
///
/// Build it with the pool and the state, and register the kinds that it
/// runs. Then [`run`](Worker::run) it until a shutdown signal, or
/// [`start`](Worker::start) it and keep the [`RunningWorker`]. Any number
/// of workers, in one process or many, can share the tables.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # sokkel_jobs::doc_support::with_database(|pool| async move {
/// use serde::{Deserialize, Serialize};
/// use sokkel_jobs::{Job, JobContext, JobError, Schedule, Worker};
/// use std::sync::Arc;
/// use std::sync::atomic::{AtomicU32, Ordering};
/// use std::time::Duration;
///
/// #[derive(Clone, Default)]
/// struct App {
///     sent: Arc<AtomicU32>,
/// }
///
/// #[derive(Serialize, Deserialize)]
/// struct Notify { to: String }
///
/// impl Job for Notify {
///     const KIND: &'static str = "notify";
///     type State = App;
///     async fn run(self, cx: JobContext<App>) -> Result<(), JobError> {
///         cx.state().sent.fetch_add(1, Ordering::SeqCst);
///         Ok(())
///     }
/// }
///
/// let app = App::default();
/// let worker = Worker::new(pool.clone(), app.clone())
///     .register::<Notify>()
///     .queue("default", 8)
///     .schedule("hourly-digest", Schedule::every(Duration::from_secs(3600)), Notify { to: "ops".into() })
///     .start()
///     .await?;
///
/// sokkel_jobs::enqueue(&pool, Notify { to: "ana".into() }).await?;
/// while app.sent.load(Ordering::SeqCst) < 1 {
///     tokio::time::sleep(Duration::from_millis(10)).await;
/// }
/// worker.shutdown().await?;
/// # Ok(()) }).await }
/// ```
pub struct Worker<S> {
    pool: PgPool,
    state: S,
    handlers: HashMap<&'static str, Registered<S>>,
    queues: BTreeMap<String, usize>,
    /// Declared schedules, or the name and why the job did not serialize.
    schedules: Vec<Result<Declared, (String, String)>>,
    name: String,
    lease: Duration,
    poll_interval: Duration,
    shutdown_timeout: Duration,
    on_event: Option<EventHook>,
}

impl<S> fmt::Debug for Worker<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut kinds: Vec<&str> = self.handlers.keys().copied().collect();
        kinds.sort_unstable();
        f.debug_struct("Worker")
            .field("name", &self.name)
            .field("kinds", &kinds)
            .field("queues", &self.served_queues())
            .field("lease", &self.lease)
            .field("poll_interval", &self.poll_interval)
            .field("shutdown_timeout", &self.shutdown_timeout)
            .finish_non_exhaustive()
    }
}

impl<S> Worker<S> {
    /// How many jobs of a queue run at the same time when
    /// [`queue`](Worker::queue) does not say.
    pub const DEFAULT_CONCURRENCY: usize = 4;

    /// The queues served and how many of each run at once.
    fn served_queues(&self) -> BTreeMap<String, usize> {
        let mut queues = self.queues.clone();
        for registered in self.handlers.values() {
            queues
                .entry(registered.queue.to_owned())
                .or_insert(Self::DEFAULT_CONCURRENCY);
        }
        queues
    }
}

impl<S: Clone + Send + Sync + 'static> Worker<S> {
    /// A worker on `pool`, which gives `state` to every handler. It runs
    /// nothing until kinds are [registered](Worker::register).
    pub fn new(pool: PgPool, state: S) -> Self {
        let suffix = Uuid::now_v7().simple().to_string();
        let suffix = suffix.get(suffix.len().saturating_sub(8)..).unwrap_or("");
        Worker {
            pool,
            state,
            handlers: HashMap::new(),
            queues: BTreeMap::new(),
            schedules: Vec::new(),
            name: format!("worker-{}-{suffix}", std::process::id()),
            lease: Duration::from_secs(30),
            poll_interval: Duration::from_secs(5),
            shutdown_timeout: Duration::from_secs(30),
            on_event: None,
        }
    }

    /// Run jobs of this kind. The worker serves the kind's queue
    /// ([`Job::QUEUE`]) with [`DEFAULT_CONCURRENCY`](Worker::DEFAULT_CONCURRENCY)
    /// unless [`queue`](Worker::queue) sets it.
    pub fn register<J: Job<State = S>>(mut self) -> Self {
        let run: HandlerFn<S> =
            Arc::new(|payload, cx| match serde_json::from_value::<J>(payload) {
                Ok(job) => Box::pin(job.run(cx)),
                Err(e) => {
                    let error = JobError::give_up(format!(
                        "the payload does not decode as {}: {e}",
                        J::KIND
                    ));
                    Box::pin(async move { Err(error) })
                }
            });
        self.handlers.insert(
            J::KIND,
            Registered {
                run,
                backoff: J::BACKOFF,
                queue: J::QUEUE,
            },
        );
        self
    }

    /// Serve this queue, and run at most `concurrency` of its jobs at the
    /// same time (at least one). Some jobs in it can be of kinds that this
    /// worker has not registered. They are left for a worker that has.
    pub fn queue(mut self, name: impl Into<String>, concurrency: usize) -> Self {
        self.queues.insert(name.into(), concurrency.max(1));
        self
    }

    /// Enqueue `job` on a schedule, under a name that is unique among the
    /// schedules of the database.
    ///
    /// The worker writes the schedule to the database when it starts, and
    /// replaces any schedule of the same name. If its timing changed, its
    /// next run is computed again. From then on, any running worker
    /// enqueues its runs, whether or not it declared the schedule. Each
    /// run is enqueued once, however many workers run. Runs missed while
    /// no worker was up become one run.
    ///
    /// A run is enqueued even if the previous one still runs.
    ///
    /// If you remove the call, the schedule stays. See
    /// [`admin::unschedule`](crate::admin::unschedule).
    // By value, as `enqueue` takes a job: the job is what is scheduled.
    #[allow(clippy::needless_pass_by_value)]
    pub fn schedule<J: Job>(mut self, name: impl Into<String>, schedule: Schedule, job: J) -> Self {
        let name = name.into();
        let declared = serde_json::to_value(&job)
            .map(|payload| Declared {
                name: name.clone(),
                schedule,
                kind: J::KIND,
                queue: J::QUEUE,
                payload,
                priority: J::PRIORITY,
                max_attempts: J::MAX_ATTEMPTS.max(1),
            })
            .map_err(|e| {
                (
                    name,
                    format!("a job of kind {} does not serialize: {e}", J::KIND),
                )
            });
        self.schedules.push(declared);
        self
    }

    /// The worker's name, kept on the jobs that it runs (`locked_by`). The
    /// default is `worker-<pid>-<random>`. A name must be unique among
    /// running workers.
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// How long a claimed job stays the worker's without a renewal
    /// (default 30 seconds). The worker renews the lease every third of it
    /// while the handler runs. A job whose lease runs out (its worker
    /// died) is queued again. A shorter lease finds dead workers sooner,
    /// and costs more renewals.
    pub fn lease(mut self, lease: Duration) -> Self {
        self.lease = lease.max(Duration::from_millis(30));
        self
    }

    /// How often an idle worker looks for due jobs when nothing wakes it
    /// (default 5 seconds). It is also how often it enqueues recurring
    /// jobs and takes back expired leases.
    ///
    /// `NOTIFY` wakes the worker at once for new jobs, and it sleeps until
    /// a scheduled job is due. Thus this interval is only for a lost
    /// notification.
    pub fn poll_interval(mut self, interval: Duration) -> Self {
        self.poll_interval = interval.max(Duration::from_millis(10));
        self
    }

    /// How long [`RunningWorker::shutdown`] waits for running jobs
    /// (default 30 seconds). After that, it aborts them and puts them back
    /// in their queues.
    pub fn shutdown_timeout(mut self, timeout: Duration) -> Self {
        self.shutdown_timeout = timeout;
        self
    }

    /// Call `hook` for every [`Event`]. Use it to count the jobs that
    /// start, succeed, retry and fail, and to time them. It runs on the
    /// worker's tasks, so it must be quick.
    ///
    /// ```
    /// use sokkel_jobs::{Event, Worker};
    /// use std::sync::Arc;
    /// use std::sync::atomic::{AtomicU64, Ordering};
    ///
    /// # fn build(pool: sqlx::PgPool) -> Worker<()> {
    /// let failures = Arc::new(AtomicU64::new(0));
    /// let counter = Arc::clone(&failures);
    /// Worker::new(pool, ()).on_event(move |event| {
    ///     if let Event::Failed { job, error, .. } = event {
    ///         counter.fetch_add(1, Ordering::Relaxed);
    ///         eprintln!("{} {} failed: {error}", job.kind, job.id);
    ///     }
    /// })
    /// # }
    /// ```
    pub fn on_event(mut self, hook: impl Fn(&Event<'_>) + Send + Sync + 'static) -> Self {
        self.on_event = Some(Arc::new(hook));
        self
    }

    fn shared(&self) -> Arc<Shared<S>> {
        let mut kinds: Vec<String> = self.handlers.keys().map(|k| (*k).to_owned()).collect();
        kinds.sort_unstable();
        Arc::new(Shared {
            pool: self.pool.clone(),
            state: self.state.clone(),
            handlers: self.handlers.clone(),
            kinds,
            worker: Arc::from(self.name.as_str()),
            lease: self.lease,
            poll_interval: self.poll_interval,
            on_event: self.on_event.clone(),
            stop: watch::channel(false).0,
            running: Mutex::new(HashMap::new()),
            idle: Notify::new(),
        })
    }

    async fn declare_schedules(&self) -> Result<(), Error> {
        for declared in &self.schedules {
            match declared {
                Ok(declared) => store::declare(&self.pool, declared).await?,
                Err((name, reason)) => {
                    return Err(Error::Schedule {
                        spec: name.clone(),
                        reason: reason.clone(),
                    });
                }
            }
        }
        Ok(())
    }

    /// Start the worker in the background. It writes its schedules,
    /// listens for new jobs, and runs its queues. The start fails when the
    /// database cannot be reached or a scheduled job does not serialize.
    /// After the start, a database error is logged and retried, and never
    /// stops the worker.
    pub async fn start(self) -> Result<RunningWorker, Error> {
        self.declare_schedules().await?;
        let shared = self.shared();
        let mut listener = PgListener::connect_with(&self.pool).await?;
        listener.listen(store::CHANNEL).await?;

        let queues = self.served_queues();
        let wakers: HashMap<String, Arc<Notify>> = queues
            .keys()
            .map(|q| (q.clone(), Arc::new(Notify::new())))
            .collect();
        let mut tasks = Vec::new();
        tasks.push(tokio::spawn(listen(
            Arc::clone(&shared),
            listener,
            wakers.clone(),
        )));
        tasks.push(tokio::spawn(maintain(Arc::clone(&shared))));
        for (queue, concurrency) in queues {
            let wake = wakers
                .get(&queue)
                .cloned()
                .unwrap_or_else(|| Arc::new(Notify::new()));
            tasks.push(tokio::spawn(serve_queue(
                Arc::clone(&shared),
                queue,
                concurrency,
                wake,
            )));
        }
        tracing::info!(worker = %shared.worker, kinds = ?shared.kinds, "worker started");
        Ok(RunningWorker {
            shared,
            tasks,
            shutdown_timeout: self.shutdown_timeout,
        })
    }

    /// Start, run until `signal` resolves, then shut down gracefully.
    ///
    /// A container and a service manager stop a program with SIGTERM, and
    /// a terminal stops it with Ctrl-C. Make the signal resolve for both:
    ///
    /// ```no_run
    /// # async fn run(pool: sqlx::PgPool) -> Result<(), sokkel_jobs::Error> {
    /// use sokkel_jobs::Worker;
    ///
    /// Worker::new(pool, ())
    ///     // .register::<...>()
    ///     .run(shutdown_signal())
    ///     .await
    /// # }
    ///
    /// async fn shutdown_signal() {
    ///     #[cfg(unix)]
    ///     {
    ///         use tokio::signal::unix::{SignalKind, signal};
    ///         if let Ok(mut terminate) = signal(SignalKind::terminate()) {
    ///             tokio::select! {
    ///                 _ = tokio::signal::ctrl_c() => {}
    ///                 _ = terminate.recv() => {}
    ///             }
    ///             return;
    ///         }
    ///     }
    ///     let _ = tokio::signal::ctrl_c().await;
    /// }
    /// ```
    pub async fn run(self, signal: impl Future<Output = ()> + Send) -> Result<(), Error> {
        let running = self.start().await?;
        signal.await;
        running.shutdown().await
    }

    /// Run every job that is due now, and every job that those enqueue,
    /// until none is due. Return how many ran. First, it enqueues
    /// recurring jobs that are due and takes back expired leases.
    ///
    /// It is for tests and one-off scripts. Nothing runs in the
    /// background, and a job retried for later stays queued.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # sokkel_jobs::doc_support::with_database(|pool| async move {
    /// use serde::{Deserialize, Serialize};
    /// use sokkel_jobs::{Job, JobContext, JobError, Worker};
    ///
    /// #[derive(Serialize, Deserialize)]
    /// struct Count { left: u32 }
    ///
    /// impl Job for Count {
    ///     const KIND: &'static str = "count";
    ///     type State = ();
    ///     async fn run(self, cx: JobContext<()>) -> Result<(), JobError> {
    ///         if self.left > 0 {
    ///             sokkel_jobs::enqueue(cx.pool(), Count { left: self.left - 1 }).await?;
    ///         }
    ///         Ok(())
    ///     }
    /// }
    ///
    /// sokkel_jobs::enqueue(&pool, Count { left: 2 }).await?;
    /// let ran = Worker::new(pool, ()).register::<Count>().drain().await?;
    /// assert_eq!(ran, 3);
    /// # Ok(()) }).await }
    /// ```
    pub async fn drain(&self) -> Result<usize, Error> {
        self.declare_schedules().await?;
        store::enqueue_due_schedules(&self.pool).await?;
        store::recover_expired(&self.pool).await?;
        let shared = self.shared();
        let queues = self.served_queues();
        let mut total = 0;
        loop {
            let mut claimed = 0;
            for (queue, concurrency) in &queues {
                let jobs = store::claim(
                    &shared.pool,
                    queue,
                    &shared.kinds,
                    *concurrency,
                    &shared.worker,
                    shared.lease,
                )
                .await?;
                claimed += jobs.len();
                for job in jobs {
                    spawn_job(&shared, job, None);
                }
            }
            if claimed == 0 {
                return Ok(total);
            }
            wait_idle(&shared, None).await;
            total += claimed;
        }
    }
}

/// A started worker. To stop it gracefully, call
/// [`shutdown`](RunningWorker::shutdown). If you drop it, it stops the
/// claims, but running jobs continue and finish by themselves.
pub struct RunningWorker {
    shared: Arc<dyn Stoppable>,
    tasks: Vec<JoinHandle<()>>,
    shutdown_timeout: Duration,
}

impl fmt::Debug for RunningWorker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunningWorker")
            .field("name", &self.shared.name())
            .finish_non_exhaustive()
    }
}

impl RunningWorker {
    /// The worker's name.
    pub fn name(&self) -> &str {
        self.shared.name()
    }

    /// Stop gracefully:
    ///
    /// 1. Claim nothing more.
    /// 2. Tell running handlers to stop ([`JobContext::is_stopping`]).
    /// 3. Wait for them up to the shutdown timeout.
    /// 4. Abort the rest and put them back in their queues. That attempt
    ///    does not count.
    pub async fn shutdown(mut self) -> Result<(), Error> {
        let deadline = Instant::now() + self.shutdown_timeout;
        self.shared.signal_stop();
        // The worker's own loops end at their next step; one stuck on the
        // database past the deadline is aborted.
        for mut task in self.tasks.drain(..) {
            tokio::select! {
                _ = &mut task => {}
                () = tokio::time::sleep_until(deadline) => {
                    task.abort();
                    let _ = task.await;
                }
            }
        }
        self.shared.finish(deadline).await
    }
}

impl Drop for RunningWorker {
    fn drop(&mut self) {
        self.shared.signal_stop();
    }
}

/// How long a stopping worker waits for the database to take back the
/// jobs it did not finish.
const RELEASE_TIMEOUT: Duration = Duration::from_secs(5);

/// The parts of a running worker that do not depend on its state type.
trait Stoppable: Send + Sync {
    fn name(&self) -> &str;
    fn signal_stop(&self);
    fn finish(
        &self,
        deadline: Instant,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + '_>>;
}

/// What a worker's tasks share.
struct Shared<S> {
    pool: PgPool,
    state: S,
    handlers: HashMap<&'static str, Registered<S>>,
    kinds: Vec<String>,
    worker: Arc<str>,
    lease: Duration,
    poll_interval: Duration,
    on_event: Option<EventHook>,
    /// Becomes true when the worker shuts down.
    stop: watch::Sender<bool>,
    /// The attempts running now, by their lease: one job can have two,
    /// when it was claimed again after this worker lost its lease.
    running: Mutex<HashMap<Uuid, (JobInfo, JoinHandle<()>)>>,
    /// Notified when the last running job finishes.
    idle: Notify,
}

impl<S> Shared<S> {
    fn emit(&self, event: &Event<'_>) {
        if let Some(hook) = &self.on_event {
            hook(event);
        }
    }

    fn running(&self) -> MutexGuard<'_, HashMap<Uuid, (JobInfo, JoinHandle<()>)>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_stopping(&self) -> bool {
        *self.stop.borrow()
    }
}

impl<S: Clone + Send + Sync + 'static> Stoppable for Shared<S> {
    fn name(&self) -> &str {
        &self.worker
    }

    fn signal_stop(&self) {
        self.stop.send_replace(true);
    }

    fn finish(
        &self,
        deadline: Instant,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + '_>> {
        Box::pin(async move {
            if wait_idle(self, Some(deadline)).await {
                tracing::info!(worker = %self.worker, "worker stopped");
                return Ok(());
            }
            let left: Vec<(Uuid, (JobInfo, JoinHandle<()>))> = self.running().drain().collect();
            let mut leases = Vec::with_capacity(left.len());
            let mut infos = Vec::with_capacity(left.len());
            for (lease, (info, task)) in left {
                task.abort();
                let _ = task.await;
                leases.push(lease);
                infos.push(info);
            }
            // Bounded: if the database does not answer, the jobs come back
            // when their leases run out.
            let released = if let Ok(released) =
                tokio::time::timeout(RELEASE_TIMEOUT, store::release(&self.pool, &leases)).await
            {
                released?
            } else {
                tracing::warn!(
                    jobs = leases.len(),
                    "releasing unfinished jobs timed out: they run again when their leases run out"
                );
                Vec::new()
            };
            for info in infos.iter().filter(|info| released.contains(&info.id)) {
                tracing::warn!(job = %info.id, kind = %info.kind, "released at shutdown");
                self.emit(&Event::Released { job: info });
            }
            tracing::info!(worker = %self.worker, released = released.len(), "worker stopped");
            Ok(())
        })
    }
}

/// Wait until no job runs; `false` if the deadline came first.
async fn wait_idle<S>(shared: &Shared<S>, deadline: Option<Instant>) -> bool {
    loop {
        let notified = shared.idle.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if shared.running().is_empty() {
            return true;
        }
        match deadline {
            Some(deadline) => {
                tokio::select! {
                    () = notified => {}
                    () = tokio::time::sleep_until(deadline) => return shared.running().is_empty(),
                }
            }
            None => notified.await,
        }
    }
}

/// Wait for `duration`, or until the worker stops.
async fn pause(stop: &mut watch::Receiver<bool>, duration: Duration) {
    tokio::select! {
        () = tokio::time::sleep(duration) => {}
        _ = stop.wait_for(|stop| *stop) => {}
    }
}

/// Seconds until something is due, as a wait between 10 ms and `most`.
fn wait_for(seconds: Option<f64>, most: Duration) -> Duration {
    seconds
        .and_then(|s| Duration::try_from_secs_f64(s.max(0.0)).ok())
        .unwrap_or(most)
        .clamp(Duration::from_millis(10), most)
}

/// Wake each queue when the trigger says it has a new job.
async fn listen<S>(
    shared: Arc<Shared<S>>,
    mut listener: PgListener,
    wakers: HashMap<String, Arc<Notify>>,
) {
    let mut stop = shared.stop.subscribe();
    let wake_all = || wakers.values().for_each(|w| w.notify_one());
    loop {
        let received = tokio::select! {
            _ = stop.wait_for(|stop| *stop) => return,
            received = listener.try_recv() => received,
        };
        match received {
            Ok(Some(notification)) => {
                if let Some(waker) = wakers.get(notification.payload()) {
                    waker.notify_one();
                }
            }
            // The connection dropped and will be made again; what was
            // sent meanwhile is lost, so look everywhere.
            Ok(None) => wake_all(),
            Err(e) => {
                tracing::warn!(error = %e, "listening for new jobs failed");
                pause(&mut stop, shared.poll_interval).await;
                wake_all();
            }
        }
    }
}

/// Enqueue due recurring jobs and take back expired leases, every poll
/// interval or when the next schedule is due.
async fn maintain<S>(shared: Arc<Shared<S>>) {
    let mut stop = shared.stop.subscribe();
    while !shared.is_stopping() {
        if let Err(e) = store::enqueue_due_schedules(&shared.pool).await {
            tracing::warn!(error = %e, "enqueueing recurring jobs failed");
        }
        match store::recover_expired(&shared.pool).await {
            Ok(0) => {}
            Ok(n) => tracing::warn!(jobs = n, "took back jobs whose lease expired"),
            Err(e) => tracing::warn!(error = %e, "taking back expired leases failed"),
        }
        let next = store::next_schedule_due(&shared.pool).await.ok().flatten();
        pause(&mut stop, wait_for(next, shared.poll_interval)).await;
    }
}

/// Claim and run one queue's jobs, at most `concurrency` at once.
async fn serve_queue<S: Clone + Send + Sync + 'static>(
    shared: Arc<Shared<S>>,
    queue: String,
    concurrency: usize,
    wake: Arc<Notify>,
) {
    let permits = Arc::new(Semaphore::new(concurrency));
    let mut stop = shared.stop.subscribe();
    while !shared.is_stopping() {
        let free = permits.available_permits();
        if free == 0 {
            tokio::select! {
                permit = Arc::clone(&permits).acquire_owned() => drop(permit),
                _ = stop.wait_for(|stop| *stop) => {}
            }
            continue;
        }
        match store::claim(
            &shared.pool,
            &queue,
            &shared.kinds,
            free,
            &shared.worker,
            shared.lease,
        )
        .await
        {
            Ok(jobs) => {
                let full = jobs.len() == free;
                for job in jobs {
                    let permit = Arc::clone(&permits).try_acquire_owned().ok();
                    spawn_job(&shared, job, permit);
                }
                if full {
                    continue;
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, %queue, "claiming jobs failed");
                pause(&mut stop, shared.poll_interval).await;
                continue;
            }
        }
        let next = store::next_due(&shared.pool, &queue, &shared.kinds)
            .await
            .ok()
            .flatten();
        let wait = wait_for(next, shared.poll_interval);
        tokio::select! {
            () = wake.notified() => {}
            () = tokio::time::sleep(wait) => {}
            _ = stop.wait_for(|stop| *stop) => {}
        }
    }
}

/// Run a claimed job on its own task, tracked until it finishes.
fn spawn_job<S: Clone + Send + Sync + 'static>(
    shared: &Arc<Shared<S>>,
    job: Claimed,
    permit: Option<OwnedSemaphorePermit>,
) {
    let info = JobInfo {
        id: job.id,
        kind: job.kind.clone(),
        queue: job.queue.clone(),
        attempt: job.attempt,
        max_attempts: job.max_attempts,
    };
    // Held while spawning, so the task cannot remove its entry before it
    // is there.
    let lease_id = job.lease_id;
    let mut running = shared.running();
    let task = tokio::spawn(run_job(Arc::clone(shared), job, info.clone(), permit));
    running.insert(lease_id, (info, task));
}

/// Aborts the task when dropped, so aborting a job aborts its handler.
struct AbortOnDrop(JoinHandle<Result<(), JobError>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn run_job<S: Clone + Send + Sync + 'static>(
    shared: Arc<Shared<S>>,
    job: Claimed,
    info: JobInfo,
    permit: Option<OwnedSemaphorePermit>,
) {
    let span = tracing::info_span!(
        "job",
        id = %job.id,
        kind = %job.kind,
        queue = %job.queue,
        attempt = job.attempt,
    );
    // Untracked however this task ends: finished, panicked or aborted.
    let _tracked = Tracked {
        shared: &shared,
        lease_id: job.lease_id,
    };
    attempt(&shared, &job, &info).instrument(span).await;
    drop(permit);
}

/// Removes a running attempt from its worker's list when dropped.
struct Tracked<'a, S> {
    shared: &'a Shared<S>,
    lease_id: Uuid,
}

impl<S> Drop for Tracked<'_, S> {
    fn drop(&mut self) {
        let mut running = self.shared.running();
        running.remove(&self.lease_id);
        if running.is_empty() {
            self.shared.idle.notify_waiters();
        }
    }
}

/// One attempt: the handler on its own task, the lease renewed beside it,
/// then the outcome recorded.
async fn attempt<S: Clone + Send + Sync + 'static>(
    shared: &Shared<S>,
    job: &Claimed,
    info: &JobInfo,
) {
    shared.emit(&Event::Started { job: info });
    tracing::debug!("started");
    let (job_stop, job_stop_rx) = watch::channel(false);
    let cx = JobContext::new(ContextInner {
        pool: shared.pool.clone(),
        state: shared.state.clone(),
        id: job.id,
        kind: job.kind.clone(),
        queue: job.queue.clone(),
        attempt: job.attempt,
        max_attempts: job.max_attempts,
        worker: Arc::clone(&shared.worker),
        lease_id: job.lease_id,
        worker_stop: shared.stop.subscribe(),
        job_stop: job_stop_rx,
        completed: AtomicBool::new(false),
    });
    let registered = shared.handlers.get(job.kind.as_str());
    let backoff = registered.map_or(Backoff::DEFAULT, |r| r.backoff);
    let run = registered.map(|r| Arc::clone(&r.run));
    let (payload, handler_cx) = (job.payload.clone(), cx.clone());
    // The handler's future is made inside its task, so a panic while
    // decoding the payload or building the future is caught as well.
    let future = async move {
        match run {
            Some(run) => run(payload, handler_cx).await,
            None => Err(JobError::give_up("no handler for this kind")),
        }
    };
    let mut handler = AbortOnDrop(tokio::spawn(future.in_current_span()));
    let period = shared.lease / 3;
    let mut renew = tokio::time::interval_at(Instant::now() + period, period);
    let mut held = true;
    let mut lost = false;
    let started = Instant::now();
    let result = loop {
        tokio::select! {
            result = &mut handler.0 => break result,
            _ = renew.tick(), if held => {
                match store::renew(&shared.pool, job, shared.lease).await {
                    Ok(true) => {}
                    Ok(false) => {
                        held = false;
                        // Unless the handler marked it done in a
                        // transaction it committed, it was lost.
                        if !done_by_handler(shared, &cx).await {
                            lost = true;
                            job_stop.send_replace(true);
                            tracing::warn!("the job is no longer this worker's: cancelled, or its lease ran out");
                            shared.emit(&Event::LeaseLost { job: info });
                        }
                    }
                    Err(e) => tracing::warn!(error = %e, "renewing the lease failed"),
                }
            }
        }
    };
    let elapsed = started.elapsed();
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(e) if e.is_panic() => Err(JobError::retry(format!(
            "the handler panicked: {}",
            panic_message(e.into_panic())
        ))),
        Err(_) => Err(JobError::retry("the handler was aborted")),
    };
    if !lost {
        record(shared, job, info, &cx, backoff, outcome, elapsed).await;
    }
}

/// Whether the handler marked the job done with
/// [`JobContext::complete`] in a transaction that committed.
async fn done_by_handler<S>(shared: &Shared<S>, cx: &JobContext<S>) -> bool {
    cx.completed() && store::is_done(&shared.pool, cx.id()).await.unwrap_or(false)
}

/// Record a finished attempt: done, queued again, or failed.
async fn record<S>(
    shared: &Shared<S>,
    job: &Claimed,
    info: &JobInfo,
    cx: &JobContext<S>,
    backoff: Backoff,
    outcome: Result<(), JobError>,
    elapsed: Duration,
) {
    match outcome {
        // Done here, or already by the handler's own transaction (which,
        // if it rolled back, left the job for this update).
        Ok(()) => match store::complete(&shared.pool, job.id, job.lease_id).await {
            Ok(done) if done || done_by_handler(shared, cx).await => {
                tracing::info!(?elapsed, "done");
                shared.emit(&Event::Succeeded { job: info, elapsed });
            }
            Ok(_) => {
                tracing::warn!("succeeded, but the job was no longer this worker's");
                shared.emit(&Event::LeaseLost { job: info });
            }
            Err(e) => tracing::error!(
                error = %e,
                "succeeded, but recording it failed: the job runs again when its lease runs out"
            ),
        },
        Err(error) => {
            let delay = error
                .delay()
                .unwrap_or_else(|| backoff.delay(job.id, job.attempt));
            let message = error.message();
            match store::fail(&shared.pool, job, message, error.is_give_up(), delay).await {
                Ok(AfterFailure::Retrying) => {
                    tracing::warn!(error = message, ?delay, "failed, will retry");
                    shared.emit(&Event::Retrying {
                        job: info,
                        elapsed,
                        error: message,
                        delay,
                    });
                }
                Ok(AfterFailure::Failed) => {
                    tracing::error!(error = message, "failed for good");
                    shared.emit(&Event::Failed {
                        job: info,
                        elapsed,
                        error: message,
                    });
                }
                // The handler marked it done in a transaction it committed,
                // then failed: done is what was recorded.
                Ok(AfterFailure::NotHeld) if done_by_handler(shared, cx).await => {
                    tracing::info!(?elapsed, "done");
                    shared.emit(&Event::Succeeded { job: info, elapsed });
                }
                Ok(AfterFailure::NotHeld) => {
                    tracing::warn!(
                        error = message,
                        "failed, but the job was no longer this worker's"
                    );
                    shared.emit(&Event::LeaseLost { job: info });
                }
                Err(e) => tracing::error!(
                    error = %e,
                    "failed, and recording it failed: the job runs again when its lease runs out"
                ),
            }
        }
    }
}

fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    match payload.downcast::<String>() {
        Ok(message) => *message,
        Err(payload) => payload
            .downcast_ref::<&str>()
            .map_or_else(|| "(no message)".to_owned(), |m| (*m).to_owned()),
    }
}
