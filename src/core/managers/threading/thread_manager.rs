

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SendError, Sender};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};

use super::{WorkerThread, ThreadCommand};

struct ThreadRef
{
    commandReceiver: Receiver<Box<dyn ThreadCommand>>,
    commandSender: Sender<Box<dyn ThreadCommand>>,
    joinHandle: JoinHandle<()>
}

impl ThreadRef
{
    fn New<T: WorkerThread + Send + 'static>(
        name: &str,
        commandReceiver: Receiver<Box<dyn ThreadCommand>>,
        commandSender: Sender<Box<dyn ThreadCommand>>,
        joinHandle: JoinHandle<()>,
    ) -> Self
    {
        Self { commandReceiver, commandSender, joinHandle }
    }

    /// Drops every sender so each worker's `recv` loop ends, then blocks until all join.
    fn Shutdown(&mut self)
    {
        drop(self.commandSender.clone());
        self.joinHandle.join().expect(format!("ThreadManager failed to join the thread {}", name).as_str());
    }
}

struct ThreadManagerInner
{
    workerThreadPool: Vec<ThreadRef>
}

pub struct ThreadManager
{
    inner: Arc<ThreadManagerInner>,
}

impl ThreadManager
{
    pub fn Instance() -> &'static Self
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
                    workerThreadPool: || -> Vec<ThreadRef> {
                        let mut thradRefs = Vec::with_capacity(workerThreadCount);
                        for i in 0..workerThreadCount 
                        {
                            let name = format!("Worker Thread {}", i);
                            let (commandSender, commandReceiver) = mpsc::channel::<Box<dyn ThreadCommand>>();
                            let joinHandle = thread::Builder::new()
                                .name(name.clone())
                                .spawn(move || {
                                    let workerThread = WorkerThread::New(commandReceiver);
                                    workerThread.Run();
                                })
                                .expect("ThreadManager failed to spawn the worker thread");

                            thradRefs.push(ThreadRef::New(&name, commandReceiver, commandSender, joinHandle));
                        }

                        thradRefs
                    }(),
                }),
            };
            
            threadManager
        })
    }

    /// Queues `command` on the next available game worker.
    pub fn DispatchToGameThread(
        &self,
        command: Box<dyn ThreadCommand>,
    ) -> Result<(), SendError<Box<dyn ThreadCommand>>>
    {
        self.inner.gameThreadPool.Dispatch(command)
    }

    /// Queues `command` on the next available render worker.
    pub fn DispatchToRenderThread(
        &self,

        command: Box<dyn ThreadCommand>,
    ) -> Result<(), SendError<Box<dyn ThreadCommand>>>
    {
        self.inner.renderThreadPool.Dispatch(command)
    }
}