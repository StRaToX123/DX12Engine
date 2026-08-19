use std::{
    any::type_name,
    cell::{Cell, RefCell},
    collections::VecDeque,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Barrier, Mutex,
        mpsc::{self, SyncSender},
    },
    thread::{self, JoinHandle},
};

use crate::core::{
    components::{ComponentArenaError, ComponentHandle},
    managers::SceneManager,
};

pub type GameThreadCommandResult = Result<(), String>;
pub(crate) type GameThreadCompletionSender = SyncSender<GameThreadCommandResult>;
pub type BoxedGameThreadCommand = Box<dyn GameThreadCommand>;

thread_local! {
    static CURRENT_GAME_THREAD_INDEX: Cell<Option<usize>> = const { Cell::new(None) };
    static CURRENT_GAME_THREAD_QUEUE: RefCell<Option<GameThreadCommandQueue>> = const { RefCell::new(None) };
}

/// A unit of work which can run on any persistent game thread.
///
/// `Execute` consumes the command. A recurring command explicitly queues a new
/// instance through `context` before returning. Commands queued while a frame is
/// executing are deliberately held for the following frame.
pub trait GameThreadCommand: Send + 'static {
    fn Execute(self: Box<Self>, context: &mut GameThreadContext) -> GameThreadCommandResult;

    fn Name(&self) -> &'static str {
        type_name::<Self>()
    }
}

#[derive(Clone, Default)]
struct GameThreadCommandQueue {
    commands: Arc<Mutex<VecDeque<BoxedGameThreadCommand>>>,
}

impl GameThreadCommandQueue {
    fn Push<C: GameThreadCommand>(&self, command: C) -> Result<(), String> {
        self.PushBoxed(Box::new(command))
    }

    fn PushBoxed(&self, command: BoxedGameThreadCommand) -> Result<(), String> {
        self.commands
            .lock()
            .map_err(|_| "the game-thread command queue is poisoned".to_string())?
            .push_back(command);
        Ok(())
    }

    fn Len(&self) -> Result<usize, String> {
        self.commands
            .lock()
            .map(|commands| commands.len())
            .map_err(|_| "the game-thread command queue is poisoned".to_string())
    }

    fn Pop(&self) -> Result<Option<BoxedGameThreadCommand>, String> {
        self.commands
            .lock()
            .map(|mut commands| commands.pop_front())
            .map_err(|_| "the game-thread command queue is poisoned".to_string())
    }
}

/// Information and queue access for a command running on a game thread.
pub struct GameThreadContext {
    threadIndex: usize,
    gameThreadCount: usize,
    frameBarrier: Arc<Barrier>,
    commandQueue: GameThreadCommandQueue,
}

impl GameThreadContext {
    pub fn ThreadIndex(&self) -> usize {
        self.threadIndex
    }

    pub fn GameThreadCount(&self) -> usize {
        self.gameThreadCount
    }

    /// Queues work on this same worker. It becomes eligible on the next frame
    /// when called from a command which is already executing.
    pub fn QueueCommand<C: GameThreadCommand>(&self, command: C) -> Result<(), String> {
        self.commandQueue.Push(command)
    }

    pub fn QueueBoxedCommand(&self, command: BoxedGameThreadCommand) -> Result<(), String> {
        self.commandQueue.PushBoxed(command)
    }

    fn ExecuteCommand(&mut self, command: BoxedGameThreadCommand) -> GameThreadCommandResult {
        let commandName = command.Name();
        catch_unwind(AssertUnwindSafe(|| command.Execute(self)))
            .map_err(|_| format!("game-thread command '{commandName}' panicked"))?
    }

    fn WaitForFramePeers(&self) {
        self.frameBarrier.wait();
    }
}

/// Returns the stable index of the game thread currently executing the caller.
/// Calls made outside a game thread return `None`.
pub fn CurrentGameThreadIndex() -> Option<usize> {
    CURRENT_GAME_THREAD_INDEX.with(Cell::get)
}

/// Queues a command onto the exact game thread executing the caller.
///
/// This is intended for components, managers, and third-party libraries whose
/// public API cannot conveniently carry a `GameThreadContext` parameter.
pub fn QueueGameThreadCommand<C: GameThreadCommand>(command: C) -> Result<(), String> {
    CURRENT_GAME_THREAD_QUEUE.with(|queue| {
        queue
            .borrow()
            .as_ref()
            .ok_or_else(|| "the caller is not running on a game thread".to_string())?
            .Push(command)
    })
}

/// Type-erased counterpart to `QueueGameThreadCommand`.
pub fn QueueBoxedGameThreadCommand(command: BoxedGameThreadCommand) -> Result<(), String> {
    CURRENT_GAME_THREAD_QUEUE.with(|queue| {
        queue
            .borrow()
            .as_ref()
            .ok_or_else(|| "the caller is not running on a game thread".to_string())?
            .PushBoxed(command)
    })
}

enum GameThreadControl {
    Configure {
        threadIndex: usize,
        gameThreadCount: usize,
        frameBarrier: Arc<Barrier>,
    },
    ExecuteFrame {
        completionSender: GameThreadCompletionSender,
    },
    Shutdown,
}

/// A persistent worker which executes a bounded queue of generic commands once
/// per application frame.
pub struct GameThread {
    commandSender: SyncSender<GameThreadControl>,
    commandQueue: GameThreadCommandQueue,
    joinHandle: Option<JoinHandle<()>>,
}

impl GameThread {
    pub(crate) fn New(workerNumber: usize) -> Result<Self, String> {
        let (commandSender, commandReceiver) = mpsc::sync_channel(1);
        let commandQueue = GameThreadCommandQueue::default();
        let workerQueue = commandQueue.clone();
        let joinHandle = thread::Builder::new()
            .name(format!("DX12Engine Game Thread {workerNumber}"))
            .spawn(move || GameThreadLoop(commandReceiver, workerQueue))
            .map_err(|error| format!("failed to spawn game thread {workerNumber}: {error}"))?;
        Ok(Self {
            commandSender,
            commandQueue,
            joinHandle: Some(joinHandle),
        })
    }

    pub(crate) fn Configure(
        &self,
        threadIndex: usize,
        gameThreadCount: usize,
        frameBarrier: Arc<Barrier>,
    ) -> Result<(), String> {
        self.commandSender
            .send(GameThreadControl::Configure {
                threadIndex,
                gameThreadCount,
                frameBarrier,
            })
            .map_err(|_| "the game thread stopped before it could be configured".to_string())
    }

    /// Adds a generic command to this worker's queue.
    pub fn QueueCommand<C: GameThreadCommand>(&self, command: C) -> Result<(), String> {
        self.commandQueue.Push(command)
    }

    pub fn QueueBoxedCommand(&self, command: BoxedGameThreadCommand) -> Result<(), String> {
        self.commandQueue.PushBoxed(command)
    }

    pub(crate) fn ProcessCurrentFrame(
        &self,
        completionSender: GameThreadCompletionSender,
    ) -> Result<(), String> {
        self.commandSender
            .send(GameThreadControl::ExecuteFrame { completionSender })
            .map_err(|_| "the game thread stopped before receiving frame work".to_string())
    }
}

impl Drop for GameThread {
    fn drop(&mut self) {
        let _ = self.commandSender.send(GameThreadControl::Shutdown);
        if let Some(joinHandle) = self.joinHandle.take() {
            let _ = joinHandle.join();
        }
    }
}

fn GameThreadLoop(
    commandReceiver: mpsc::Receiver<GameThreadControl>,
    commandQueue: GameThreadCommandQueue,
) {
    let mut configuration = None;

    while let Ok(control) = commandReceiver.recv() {
        match control {
            GameThreadControl::Configure {
                threadIndex,
                gameThreadCount,
                frameBarrier,
            } => {
                configuration = Some((threadIndex, gameThreadCount.max(1), frameBarrier));
                CURRENT_GAME_THREAD_INDEX.with(|current| current.set(Some(threadIndex)));
                CURRENT_GAME_THREAD_QUEUE
                    .with(|current| current.replace(Some(commandQueue.clone())));
            }
            GameThreadControl::ExecuteFrame { completionSender } => {
                let result = configuration
                    .as_ref()
                    .ok_or_else(|| "the game thread was not configured".to_string())
                    .and_then(|(threadIndex, gameThreadCount, frameBarrier)| {
                        let mut context = GameThreadContext {
                            threadIndex: *threadIndex,
                            gameThreadCount: *gameThreadCount,
                            frameBarrier: Arc::clone(frameBarrier),
                            commandQueue: commandQueue.clone(),
                        };
                        ExecuteFrameCommands(&mut context)
                    });
                let _ = completionSender.send(result);
            }
            GameThreadControl::Shutdown => break,
        }
    }

    CURRENT_GAME_THREAD_INDEX.with(|current| current.set(None));
    CURRENT_GAME_THREAD_QUEUE.with(|current| current.replace(None));
}

fn ExecuteFrameCommands(context: &mut GameThreadContext) -> GameThreadCommandResult {
    // This fixed count is the frame boundary for the queue. In particular, a
    // command which queues itself cannot execute twice in the same frame.
    let commandCount = context.commandQueue.Len()?;
    let mut firstError = None;
    for _ in 0..commandCount {
        let Some(command) = context.commandQueue.Pop()? else {
            break;
        };
        if let Err(error) = context.ExecuteCommand(command)
            && firstError.is_none()
        {
            firstError = Some(error);
        }
    }
    firstError.map_or(Ok(()), Err)
}

/// Recurring per-worker scene command. Each instance processes the deterministic
/// arena range belonging to its worker and queues its successor for the next frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessSceneComponentsCommand;

impl GameThreadCommand for ProcessSceneComponentsCommand {
    fn Execute(self: Box<Self>, context: &mut GameThreadContext) -> GameThreadCommandResult {
        let result = ProcessCurrentArenaRange(context).map(|_| ());
        let requeueResult = context.QueueCommand(*self);
        result.and(requeueResult)
    }
}

fn ProcessCurrentArenaRange(context: &mut GameThreadContext) -> Result<u64, String> {
    let threadIndex = context.ThreadIndex();
    let gameThreadCount = context.GameThreadCount();
    let mut firstError = None;
    let mut frameIndex = None;
    let mut bundles = Vec::new();

    match SceneManager::Instance()
        .lock()
        .map_err(|_| "the scene manager mutex is poisoned".to_string())
        .and_then(|mut scene| {
            scene
                .TakeCurrentCommandBundles(threadIndex, gameThreadCount)
                .map_err(|error| error.to_string())
        }) {
        Ok((acquiredFrame, acquiredBundles)) => {
            frameIndex = Some(acquiredFrame);
            bundles = acquiredBundles;
        }
        Err(error) => firstError = Some(error),
    }

    for bundle in &mut bundles {
        if firstError.is_some() {
            break;
        }
        for command in bundle.TakeStructuralCommands() {
            if let Err(error) = context.ExecuteCommand(Box::new(command)) {
                firstError = Some(error);
                break;
            }
        }
    }

    // Every structural command must complete before any thread calculates its
    // deterministic range from the now-stable active component arrays.
    context.WaitForFramePeers();

    let mut deltaSeconds = 0.0;
    let mut arena = None;
    let mut previousHandles = Vec::new();
    let mut currentHandles = Vec::new();
    if firstError.is_none() {
        let preparation = SceneManager::Instance()
            .lock()
            .map_err(|_| "the scene manager mutex is poisoned".to_string())
            .and_then(|scene| {
                scene
                    .AcquireCurrentArenaChunk(threadIndex, gameThreadCount)
                    .map_err(|error| error.to_string())
            })
            .and_then(|(acquiredFrame, acquiredDelta, acquiredArena, previous)| {
                let current = acquiredArena
                    .PrepareBatch(&previous)
                    .map_err(|error| error.to_string())?;
                Ok((
                    acquiredFrame,
                    acquiredDelta,
                    acquiredArena,
                    previous,
                    current,
                ))
            });

        match preparation {
            Ok((acquiredFrame, acquiredDelta, acquiredArena, previous, current)) => {
                if frameIndex != Some(acquiredFrame) {
                    firstError = Some(format!(
                        "arena range belongs to frame {acquiredFrame}, expected {:?}",
                        frameIndex
                    ));
                } else if let Err(error) = SceneManager::Instance()
                    .lock()
                    .map_err(|_| "the scene manager mutex is poisoned".to_string())
                    .and_then(|mut scene| {
                        scene
                            .CommitPreparedArenaChunk(acquiredFrame, &current)
                            .map_err(|error| error.to_string())
                    })
                {
                    firstError = Some(error);
                } else {
                    deltaSeconds = acquiredDelta;
                    arena = Some(acquiredArena);
                    previousHandles = previous;
                    currentHandles = current;
                }
            }
            Err(error) => firstError = Some(error),
        }
    }

    // Field setters target the freshly cloned writable entries.
    context.WaitForFramePeers();

    for bundle in &mut bundles {
        if firstError.is_some() {
            break;
        }
        for command in bundle.TakeFieldAlterations() {
            if let Err(error) = context.ExecuteCommand(Box::new(command)) {
                firstError = Some(error);
                break;
            }
        }
    }

    // No component may update until every beginning-of-frame setter is visible.
    context.WaitForFramePeers();

    if firstError.is_none() {
        let frameIndex = frameIndex.expect("a successful worker acquired a frame");
        let arena = arena.expect("a successful worker acquired the component arena");
        let alteredComponents = SceneManager::Instance()
            .lock()
            .map_err(|_| "the scene manager mutex is poisoned".to_string())?
            .AlteredComponents(frameIndex, currentHandles.iter().map(ComponentHandle::ID))
            .map_err(|error| error.to_string())?;

        for (previous, current) in previousHandles.iter().zip(&currentHandles) {
            let componentTypeName = current.TypeName();
            let result = catch_unwind(AssertUnwindSafe(|| {
                if alteredComponents.contains(&current.ID()) {
                    arena.UpdatePreparedFromCurrent(current, deltaSeconds)
                } else {
                    arena.UpdatePrepared(current, previous, deltaSeconds)
                }
            }))
            .map_err(|_| ComponentArenaError::ComponentUpdatePanicked(componentTypeName))
            .and_then(|result| result)
            .map_err(|error| error.to_string());
            if let Err(error) = result {
                firstError = Some(error);
                break;
            }
        }

        if firstError.is_none()
            && let Err(error) = SceneManager::Instance()
                .lock()
                .map_err(|_| "the scene manager mutex is poisoned".to_string())
                .and_then(|mut scene| {
                    scene
                        .CompleteCurrentArenaChunk(frameIndex, threadIndex)
                        .map_err(|error| error.to_string())
                })
        {
            firstError = Some(error);
        }
    }

    match (firstError, frameIndex) {
        (Some(error), _) => Err(error),
        (None, Some(frameIndex)) => Ok(frameIndex),
        (None, None) => Err("the game thread did not acquire a scene frame".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{core::components::Component, scene::SceneReadOnly};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct RecurringCounterCommand {
        executions: Arc<AtomicUsize>,
    }

    impl GameThreadCommand for RecurringCounterCommand {
        fn Execute(self: Box<Self>, _context: &mut GameThreadContext) -> GameThreadCommandResult {
            self.executions.fetch_add(1, Ordering::SeqCst);
            QueueGameThreadCommand(Self {
                executions: Arc::clone(&self.executions),
            })
        }
    }

    #[test]
    fn SelfQueuedGenericCommandRunsOnlyOncePerFrame() {
        let worker = GameThread::New(0).unwrap();
        worker.Configure(0, 1, Arc::new(Barrier::new(1))).unwrap();
        let executions = Arc::new(AtomicUsize::new(0));
        worker
            .QueueCommand(RecurringCounterCommand {
                executions: Arc::clone(&executions),
            })
            .unwrap();

        for expected in 1..=3 {
            let (sender, receiver) = mpsc::sync_channel(1);
            worker.ProcessCurrentFrame(sender).unwrap();
            receiver.recv().unwrap().unwrap();
            assert_eq!(executions.load(Ordering::SeqCst), expected);
        }
    }

    #[derive(Clone)]
    struct ThreadCounter {
        value: u32,
        setterThread: Option<Arc<AtomicUsize>>,
    }

    impl ThreadCounter {
        fn SetValue(&mut self, value: u32) {
            self.value = value;
            if let Some(setterThread) = &self.setterThread {
                setterThread.store(
                    CurrentGameThreadIndex().expect("the setter runs on a game thread"),
                    Ordering::SeqCst,
                );
            }
        }
    }

    impl Component for ThreadCounter {
        fn Update(&mut self, previousFrame: &Self, _deltaSeconds: f32) {
            self.value = previousFrame.value + 1;
        }

        fn Name(&self) -> &'static str {
            "ThreadCounter"
        }
    }

    #[derive(Clone)]
    struct FieldCommander {
        targetId: crate::core::components::ComponentId,
        commandQueued: bool,
        commandThread: Arc<AtomicUsize>,
    }

    impl Component for FieldCommander {
        fn Update(&mut self, previousFrame: &Self, _deltaSeconds: f32) {
            self.commandQueued = previousFrame.commandQueued;
            if !self.commandQueued {
                self.commandThread.store(
                    CurrentGameThreadIndex().expect("the component runs on a game thread"),
                    Ordering::SeqCst,
                );
                SceneManager::Instance()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .AlterComponentField(self.targetId, ThreadCounter::SetValue, 100)
                    .unwrap();
                self.commandQueued = true;
            }
        }

        fn Name(&self) -> &'static str {
            "FieldCommander"
        }
    }

    #[test]
    fn PersistentGameThreadsProcessDeterministicArenaRanges() {
        const THREAD_COUNT: usize = 4;
        let commandThread = Arc::new(AtomicUsize::new(usize::MAX));
        let setterThread = Arc::new(AtomicUsize::new(usize::MAX));
        let (objectIds, targetId) = {
            let mut scene = SceneManager::Instance()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut targetId = None;
            let objectIds = (0..16)
                .map(|value| {
                    let objectId = scene.CreateObject("game-thread-test");
                    let componentId = scene
                        .CreateComponent(
                            objectId,
                            ThreadCounter {
                                value,
                                setterThread: (value == 0).then(|| Arc::clone(&setterThread)),
                            },
                        )
                        .unwrap();
                    if value == 0 {
                        targetId = Some(componentId);
                    }
                    objectId
                })
                .collect::<Vec<_>>();
            let targetId = targetId.expect("the first counter was created");
            let commander = scene.CreateObject("field-commander");
            scene
                .CreateComponent(
                    commander,
                    FieldCommander {
                        targetId,
                        commandQueued: false,
                        commandThread: Arc::clone(&commandThread),
                    },
                )
                .unwrap();
            (objectIds, targetId)
        };

        let gameThreads = (0..THREAD_COUNT)
            .map(|workerNumber| GameThread::New(workerNumber).unwrap())
            .collect::<Vec<_>>();
        let frameBarrier = Arc::new(Barrier::new(THREAD_COUNT));
        for (threadIndex, gameThread) in gameThreads.iter().enumerate() {
            gameThread
                .Configure(threadIndex, THREAD_COUNT, Arc::clone(&frameBarrier))
                .unwrap();
            gameThread
                .QueueCommand(ProcessSceneComponentsCommand)
                .unwrap();
        }

        let frameIndex = SceneManager::Instance()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .BeginFrame(0.016, THREAD_COUNT)
            .unwrap();
        let (completionSender, completionReceiver) = mpsc::sync_channel(THREAD_COUNT);
        for gameThread in &gameThreads {
            gameThread
                .ProcessCurrentFrame(completionSender.clone())
                .unwrap();
        }
        drop(completionSender);
        for _ in 0..THREAD_COUNT {
            completionReceiver.recv().unwrap().unwrap();
        }

        let published: SceneReadOnly = SceneManager::Instance()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .PublishCurrentFrame(frameIndex)
            .unwrap();
        for (value, objectId) in objectIds.into_iter().enumerate() {
            assert_eq!(
                published
                    .Object(objectId)
                    .unwrap()
                    .GetComponent::<ThreadCounter>()
                    .unwrap()
                    .value,
                value as u32 + 1
            );
        }

        let secondFrameIndex = SceneManager::Instance()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .BeginFrame(0.016, THREAD_COUNT)
            .unwrap();
        let (completionSender, completionReceiver) = mpsc::sync_channel(THREAD_COUNT);
        for gameThread in &gameThreads {
            gameThread
                .ProcessCurrentFrame(completionSender.clone())
                .unwrap();
        }
        drop(completionSender);
        for _ in 0..THREAD_COUNT {
            completionReceiver.recv().unwrap().unwrap();
        }
        let secondPublished = SceneManager::Instance()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .PublishCurrentFrame(secondFrameIndex)
            .unwrap();
        let targetObject = secondPublished
            .Objects()
            .find(|object| object.ComponentId::<ThreadCounter>() == Some(targetId))
            .expect("the target object remains in the scene");
        assert_eq!(
            targetObject.GetComponent::<ThreadCounter>().unwrap().value,
            101
        );
        assert_eq!(
            setterThread.load(Ordering::SeqCst),
            commandThread.load(Ordering::SeqCst),
            "an alter-scene command must execute on the worker which queued it"
        );
    }
}
