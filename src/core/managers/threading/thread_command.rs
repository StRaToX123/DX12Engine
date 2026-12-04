use std::{any::TypeId, marker::PhantomData, ops::{ControlFlow, Deref}};
use crate::core::managers::{memory_pool::{EntryHandle, MemoryPoolManager}, threading::{ThreadManager, ThreadIndex}};

/// A single unit of work queued onto a [`WorkerThread`](super::worker_thread::WorkerThread),
/// consumed and run exactly once.
pub trait ThreadCommand: Send + Sync
{
    fn Name(&self) -> &str;
    fn Run(self: Box<Self>) -> ControlFlow<()>;
}

///////////////////////////////////////
//////// ThreadCommandShutDown ////////
///////////////////////////////////////

pub struct ThreadCommandShutdown;

impl ThreadCommand for ThreadCommandShutdown
{
    fn Name(&self) -> &str
    {
        "ThreadCommandShutdown"
    }

    /// Returns `Break` to tell the owning thread's run loop to exit after this command.
    fn Run(self: Box<Self>) -> ControlFlow<()>
    {
        ControlFlow::Break(())
    }
}

/////////////////////////////////////////////////
//////// ThreadCommandSplittableWorkload ////////
/////////////////////////////////////////////////

/// For a ThreadCommandSplittableWorkload you set the WorkloadEntryDataType, which should be a struct of data that needs to be processed by any thread.
/// Using the ProcessChunk method a thread can process a split chunk of all recorded WorkloadEntryDataType entries. Each time we call the New method, we supply an instance of WorkloadEntryDataType. These instances are recorded into the 
/// MemoryPoolManager while a single SplittableWorkloadCommand is scheduled to run inside the ThreadManager. Once the ThreadManager hands out the command to a worker thread.
/// The base ThreadCommand::Run method runs, fetches all the WorkloadEntryDataType entries that were recorded, splits them up into bundles and generates 
/// 
pub trait ThreadCommandSplittableWorkload: Send + Sync + 'static
{
    /// Type of a single workload
    type WorkloadEntryDataType: 'static;
    /// Getter function that can return a chunk of ['WorkloadEntryDataType'] for a single thread to process
    type WorkloadChunkPerThreadGetter: Fn(ThreadIndex) -> ;
    fn Name(&self) -> &str;
    fn ProcessWorkload(self: Box<Self>, workload: Self::WorkloadEntryDataType) -> ControlFlow<()>;
}

// trait ThreadCommandSplittableWorkloadBaseFunctionality: ThreadCommandSplittableWorkload 
// {
//     fn New(self, workloadEntry: Self::WorkloadEntryDataType);
// }

// A blanket `impl<T: ThreadCommandSplittableWorkload> ThreadCommand for T` would overlap with
// the equivalent blanket impl for `ThreadCommandOverwriteLatest` below (or any other blanket impls 
// for an override of a ThreadCommand. Rust can't prove no type implements multiple of these traits). Wrapping in a 
// distinct type sidesteps the overlap and forces callers to pick
// exactly one of the two traits before a command type becomes usable as `Box<dyn ThreadCommand>`.
// Long story short Command structs are concrete implementations of a trait that overides the base ThreadCommand trait.
// Otherwise when implementing base ThreadCommand functionality, if we only write impl ThreadCommand for all types that 
// implement its parent trait, we would run into trait overlap issues.
pub struct SplittableWorkloadCommand<T: ThreadCommandSplittableWorkload>(pub T);

// impl<T: ThreadCommandSplittableWorkload> ThreadCommandSplittableWorkloadBaseFunctionality for T 
// {
//     // Takes `self` by value (not `&self`) because it must move an owned `Self` into the
//     // `SplittableWorkloadCommand` wrapper below — you can't move a value out of a `&self` reference.
//     fn New(self, workloadEntry: Self::WorkloadEntryDataType)
//     { 
//         let mut pendingCommandMap = ThreadManager::Instance().GetMutPendingCommandMap();
//         match pendingCommandMap.entry(TypeId::of::<T>())
//         {
//             std::collections::hash_map::Entry::Occupied(occupied_entry) => {
//                 // Do nothing for now
//             }

//             std::collections::hash_map::Entry::Vacant(vacant_entry) => {
//                 vacant_entry.insert(Box::new(SplittableWorkloadCommand(self)));
//             }
//         }

//         MemoryPoolManager::Instance().Insert(vec!(workloadEntry));
//     }
// }

impl<T: ThreadCommandSplittableWorkload> ThreadCommand for SplittableWorkloadCommand<T>
{
    fn Name(&self) -> &str 
    {
        ThreadCommandSplittableWorkload::Name(&self.0)
    }

    fn Run(self: Box<Self>) -> ControlFlow<()> 
    { 
        let memoryPoolManager = MemoryPoolManager::Instance();
        // Decide how many chunks we will be making
        let numberOfWorkerThreads = ThreadManager::Instance().GetNumberOfWorkerThreads();

        


        let mut workloadDataChunk: Vec<&T::WorkloadEntryDataType> = Vec::new();

        SplittableWorkloadProcessSingleChunkCommand::New(workloadDataChunk, Box::new(move |partialWorkloadData| {
            ThreadCommandSplittableWorkload::ProcessPartial(&self.0, partialWorkloadData)
        }));


        ControlFlow::Continue(()) 
    }
}

/// Actually processes a single chunk of the workload.
/// Created by ThreadCommandSplittableWorkload blanket implementation.
/// Automatically inserted by ThreadCommandSplittableWorkload into the thread manager pending command map.
struct SplittableWorkloadProcessSingleChunkCommand<WorkloadDataType>
{
    workloadDataChunk: Vec<EntryHandle>,
    processPartialFunc: Box<dyn FnOnce(Vec<EntryHandle>) -> ControlFlow<()>>,
}

impl<WorkloadDataType> SplittableWrkoloadProcessSingleChunkCommand<WorkloadDataType>
{
    pub fn New(workloadDataChunk: Vec<EntryHandle>, processPartialFunc: Box<dyn FnOnce(Vec<EntryHandle>) -> ControlFlow<()>>) -> Self
    {
        Self {
            workloadDataChunk,
            processPartialFunc,
        }
    }
}

impl<WorkloadDataType> ThreadCommand for SplittableWorkloadProcessSingleChunkCommand<WorkloadDataType>
{
    fn Name(&self) -> &str 
    {
        "SplittableWorkloadProcessSingleChunkCommand"
    }

    fn Run(self: Box<Self>) -> ControlFlow<()> 
    { 
        (self.processPartialFunc)(self.workloadDataChunk);
        ControlFlow::Continue(())
    }
}

//////////////////////////////////////////////
//////// ThreadCommandOverwriteLatest ////////
//////////////////////////////////////////////
 
pub trait ThreadCommandOverwriteLatest: Send + Sync
{
    fn Name(&self) -> &str;
    fn Run(self: Box<Self>) -> ControlFlow<()>;
}

trait ThreadCommandOverwriteLatestBaseFunctionality: ThreadCommandOverwriteLatest 
{
    fn New(self);
}

pub struct OverwriteLatestCommand<T: ThreadCommandOverwriteLatest>(pub T);

impl<T: ThreadCommandOverwriteLatest> ThreadCommandOverwriteLatestBaseFunctionality for T 
{
    fn New(self)
    { 
        let mut pendingCommandMap = ThreadManager::Instance().GetMutPendingCommandMap();
        pendingCommandMap.insert(TypeId::of::<T>(), Box::new(OverwriteLatestCommand(self)));
    }
}

// See `SplittableWorkloadCommand` above for why this is a wrapper instead of a blanket impl on `T`.
impl<T: ThreadCommandOverwriteLatest> ThreadCommand for OverwriteLatestCommand<T>
{
    fn Name(&self) -> &str 
    {
        ThreadCommandOverwriteLatest::Name(&self.0)
    }

    fn Run(self: Box<Self>) -> ControlFlow<()> 
    { 
        ThreadCommandOverwriteLatest::Run(Box::new(self.0))
    }
}


