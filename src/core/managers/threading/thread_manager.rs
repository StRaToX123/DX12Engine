

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SendError, Sender};
use std::sync::{Arc, OnceLock, RwLock, RwLockWriteGuard};
use std::thread::{self, JoinHandle};
use btreemultimap::BTreeMultiMap;

use super::{WorkerThread, ThreadCommand};

struct WorkerRef
{
    name: String,
    commandSender: Sender<Box<dyn ThreadCommand>>,
    joinHandle: JoinHandle<()>,
}

impl WorkerRef
{
    fn New(
        name: &str,
        commandSender: Sender<Box<dyn ThreadCommand>>,
        joinHandle: JoinHandle<()>,
    ) -> Self
    {
        Self { name: name.to_string(), commandSender, joinHandle }
    }

    /// Drops every sender so each worker's `recv` loop ends, then blocks until all join.
    fn Shutdown(&mut self)
    {
        drop(self.commandSender.clone());
        self.joinHandle.join().expect(format!("ThreadManager failed to join the thread {}", self.name).as_str());
    }
}

pub type ThreadIndex = usize;

/// A thread sync barrier is placed between each phase of command execution. This allows for commands to be executed in a specific order, and for commands to be executed in parallel within a phase.
enum ThreadCommandExecutionPhase
{
    BeforeComponentUpdate = 100,
    DuringComponentUpdate = 500,
    AfterComponentUpdate = 750, 
    ExecuteLast = 1000,
}



type WorkerThreadPoolIndex = usize;

static NEXT_COMMAND_ID: AtomicU64 = AtomicU64::new(1);
type ThreadCommandTypeId = std::any::TypeId;

struct ThreadManagerInner
{
    workerThreadPool: Vec<WorkerRef>,
    availableWorkersQueue: RwLock<VecDeque<WorkerThreadPoolIndex>>,
    pendingCommandMap: RwLock<BTreeMultiMap<ThreadCommandExecutionPhase, Box<dyn ThreadCommand>>>
}

pub struct ThreadManager
{
    inner: Arc<ThreadManagerInner>,
}

impl ThreadManager
{
    pub fn Instance() -> &'static ThreadManager
    {
        static MANAGER: OnceLock<ThreadManager> = OnceLock::new();
        MANAGER.get_or_init(|| {
            let maxParallelism = thread::available_parallelism()
                .map(usize::from)
                .expect("Thread Manager failed to determine the maximum parallelism");

            maxParallelism
                .ge(&(1 as usize))
                .expect("Thread Manager requires at least more then one thread");

            let workerThreadCount = maxParallelism - 1;

            let threadManager = ThreadManager {
                inner: Arc::new(ThreadManagerInner {
                    workerThreadPool: || -> Vec<WorkerRef> {
                        let mut threadsRefs = Vec::with_capacity(workerThreadCount);
                        for i in 0..workerThreadCount 
                        {
                            let name = format!("Worker Thread {}", i);
                            let (commandSender, commandReceiver) = mpsc::channel::<Box<dyn ThreadCommand>>();
                            let joinHandle = thread::Builder::new()
                                .name(name.clone())
                                .spawn(move || {
                                    let workerThread = WorkerThread::New(
                                        name.clone(),
                                        i,
                                        commandReceiver,
                                    );

                                    workerThread.Run();
                                })
                                .expect(format!("Thread Manager failed to spawn worker thread {}", name).as_str());

                            threadsRefs.push(WorkerRef::New(
                                &name,
                                commandSender,
                                joinHandle,
                            ));
                        }
                    
                        threadsRefs
                    }(),
                    availableWorkersQueue: RwLock::new((0..workerThreadCount).collect()),
                    pendingCommandMap: RwLock::new(HashMap::new()),
                }),
            };

            threadManager
        })
    }

    pub fn GetNumberOfWorkerThreads(&self) -> usize
    {
        self.inner.workerThreadPool.len()
    }

    pub fn ShutDown(&self)
    {
        for threadRef in &self.inner.workerThreadPool
        {
            todo!("Make sure to distribute a shutdown command to all worker threads before joining them");
            threadRef.Join();
        }
    }

    pub(crate) fn GetMutPendingCommandMap(&self) -> RwLockWriteGuard<HashMap<ThreadCommandTypeId, Box<dyn ThreadCommand>>>
    {
        self.inner.pendingCommandMap.write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Should be called once per frame.
    /// Dispatches pending commands to the appropriate worker threads.
    pub(crate) fn Update()
    {

    }
}