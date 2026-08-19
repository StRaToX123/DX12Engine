use std::{
    any::{TypeId, type_name}, collections::{HashMap, HashSet, LinkedList}, error::Error, fmt, panic::{AssertUnwindSafe, catch_unwind}, sync::{Mutex, OnceLock, atomic::{AtomicU64, Ordering}},
};

use crate::{
    core::components::{
        Component, ComponentArena, ComponentArenaError, ComponentHandle, ComponentId,
    },
    scene::{Object, ObjectId, SceneReadOnly},
};

use super::alter_scene_command::{
    AlterSceneCommandBuffer, AlterSceneCommandBundle, ComponentFieldAlteration,
    SceneCommandResource, StructuralSceneCommand,
};

pub(crate) type GameArenaChunk = (u64, f32, ComponentArena, Vec<ComponentHandle>);

static NEXT_COMPONENT_ID: AtomicU64 = AtomicU64::new(1);

pub struct ComponentId(u64);

impl ComponentId 
{
    fn New() -> Self 
    {
        Self(NEXT_COMPONENT_ID.fetch_add(1, Ordering::Relaxed))
    }

    pub fn Value(self) -> u64 
    {
        self.0
    }
}

impl fmt::Display for ComponentId 
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result 
    {
        self.0.fmt(formatter)
    }
}

struct PendingComponent {
    objectId: ObjectId,
    handle: ComponentHandle,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SceneError {
    ObjectNotFound(ObjectId),
    ComponentNotFound(ComponentId),
    ComponentTypeAlreadyExists {
        objectId: ObjectId,
        componentType: &'static str,
    },
    ComponentTypeMismatch {
        expected: &'static str,
        actual: &'static str,
    },
    ObjectPendingDeletion(ObjectId),
    ComponentPendingDeletion(ComponentId),
    CannotParentObjectToItself,
    ParentingWouldCreateCycle,
    FrameAlreadyBeingProcessed(u64),
    NoFrameBeingProcessed,
    GameThreadConfigurationMismatch,
    GameThreadAlreadyCompleted(usize),
    FrameIndexMismatch {
        expected: u64,
        actual: u64,
    },
    FrameIncomplete(usize),
    PublishedSceneNotFound(u64),
    ComponentArena(ComponentArenaError),
}

impl fmt::Display for SceneError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ObjectNotFound(id) => write!(formatter, "scene object {id} does not exist"),
            Self::ComponentNotFound(id) => write!(formatter, "scene component {id} does not exist"),
            Self::ComponentTypeAlreadyExists {
                objectId,
                componentType,
            } => write!(
                formatter,
                "scene object {objectId} already contains component type '{componentType}'"
            ),
            Self::ComponentTypeMismatch { expected, actual } => write!(
                formatter,
                "component type mismatch: expected '{expected}', found '{actual}'"
            ),
            Self::ObjectPendingDeletion(id) => {
                write!(formatter, "scene object {id} is pending deletion")
            }
            Self::ComponentPendingDeletion(id) => {
                write!(formatter, "scene component {id} is pending deletion")
            }
            Self::CannotParentObjectToItself => write!(formatter, "an object cannot parent itself"),
            Self::ParentingWouldCreateCycle => write!(
                formatter,
                "the requested parent relationship would create a cycle"
            ),
            Self::FrameAlreadyBeingProcessed(frameIndex) => {
                write!(
                    formatter,
                    "scene frame {frameIndex} is already being processed"
                )
            }
            Self::NoFrameBeingProcessed => write!(formatter, "no scene frame is being processed"),
            Self::GameThreadConfigurationMismatch => write!(
                formatter,
                "the game-thread configuration does not match the current frame"
            ),
            Self::GameThreadAlreadyCompleted(threadIndex) => write!(
                formatter,
                "game thread {threadIndex} already completed its current arena range"
            ),
            Self::FrameIndexMismatch { expected, actual } => write!(
                formatter,
                "expected scene frame {expected}, received frame {actual}"
            ),
            Self::FrameIncomplete(remaining) => {
                write!(
                    formatter,
                    "{remaining} game threads have not completed the frame"
                )
            }
            Self::PublishedSceneNotFound(frameIndex) => {
                write!(
                    formatter,
                    "published scene {frameIndex} is no longer in flight"
                )
            }
            Self::ComponentArena(error) => error.fmt(formatter),
        }
    }
}

impl Error for SceneError {}

impl From<ComponentArenaError> for SceneError {
    fn from(error: ComponentArenaError) -> Self {
        Self::ComponentArena(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SceneVersionState {
    Processing,
    Published,
}

struct SceneVersion {
    frameIndex: u64,
    deltaSeconds: f32,
    objects: Vec<Option<Object>>,
    roots: Vec<ObjectId>,
    componentLocations: HashMap<ComponentId, (ObjectId, usize)>,
    state: SceneVersionState,
    frameStarted: bool,
    expectedGameThreads: usize,
    completedGameThreads: Vec<bool>,
    commandBundles: Vec<Vec<AlterSceneCommandBundle>>,
    alteredComponents: HashSet<ComponentId>,
    readOnly: Option<SceneReadOnly>,
    renderCompleted: bool,
}

impl SceneVersion {
    fn New(frameIndex: u64) -> Self {
        Self {
            frameIndex,
            deltaSeconds: 0.0,
            objects: Vec::new(),
            roots: Vec::new(),
            componentLocations: HashMap::new(),
            state: SceneVersionState::Processing,
            frameStarted: false,
            expectedGameThreads: 0,
            completedGameThreads: Vec::new(),
            commandBundles: Vec::new(),
            alteredComponents: HashSet::new(),
            readOnly: None,
            renderCompleted: false,
        }
    }

    fn CloneForNextFrame(&self, frameIndex: u64) -> Self {
        Self {
            frameIndex,
            deltaSeconds: 0.0,
            objects: self.objects.clone(),
            roots: self.roots.clone(),
            componentLocations: self.componentLocations.clone(),
            state: SceneVersionState::Processing,
            frameStarted: false,
            expectedGameThreads: 0,
            completedGameThreads: Vec::new(),
            commandBundles: Vec::new(),
            alteredComponents: HashSet::new(),
            readOnly: None,
            renderCompleted: false,
        }
    }
}

/// Owns scene versions and the alter-scene command buffer. The list front is
/// rendered read-only state and its back is always the game-side processing tail.
pub struct SceneManager {
    scenes: LinkedList<SceneVersion>,
    nextFrameIndex: u64,
    nextObjectId: ObjectId,
    arena: ComponentArena,
    latestPublished: Option<SceneReadOnly>,
    alterSceneCommands: AlterSceneCommandBuffer,
    pendingObjects: HashMap<ObjectId, Object>,
    pendingComponents: HashMap<ComponentId, PendingComponent>,
    pendingComponentTypes: HashMap<(ObjectId, TypeId), ComponentId>,
    pendingDeleteObjects: HashSet<ObjectId>,
    pendingDeleteComponents: HashSet<ComponentId>,
}

impl Default for SceneManager {
    fn default() -> Self {
        Self::New()
    }
}

impl SceneManager {
    pub fn Instance() -> &'static Mutex<Self> {
        static MANAGER: OnceLock<Mutex<SceneManager>> = OnceLock::new();
        MANAGER.get_or_init(|| Mutex::new(SceneManager::New()))
    }

    pub fn New() -> Self {
        let mut scenes = LinkedList::new();
        scenes.push_back(SceneVersion::New(0));
        Self {
            scenes,
            nextFrameIndex: 1,
            nextObjectId: 0,
            arena: ComponentArena::default(),
            latestPublished: None,
            alterSceneCommands: AlterSceneCommandBuffer::default(),
            pendingObjects: HashMap::new(),
            pendingComponents: HashMap::new(),
            pendingComponentTypes: HashMap::new(),
            pendingDeleteObjects: HashSet::new(),
            pendingDeleteComponents: HashSet::new(),
        }
    }

    pub fn Arena(&self) -> &ComponentArena {
        &self.arena
    }

    pub fn CurrentFrameIndex(&self) -> Option<u64> {
        self.scenes
            .back()
            .filter(|scene| scene.state == SceneVersionState::Processing && scene.frameStarted)
            .map(|scene| scene.frameIndex)
    }

    pub fn SceneVersionCount(&self) -> usize {
        self.scenes.len()
    }

    pub fn PendingCommandBundleCount(&self) -> usize {
        self.alterSceneCommands.Len()
    }

    pub fn LatestPublishedScene(&self) -> Option<SceneReadOnly> {
        self.latestPublished.clone()
    }

    pub fn CreateObject(&mut self, tag: &str) -> ObjectId {
        self.RegisterObject(Object::NewInArena(tag, self.arena.clone()))
    }

    pub fn RegisterObject(&mut self, mut object: Object) -> ObjectId {
        object
            .MoveToArena(&self.arena)
            .expect("a valid standalone object can be migrated into the scene arena");
        let objectId = self.nextObjectId;
        self.nextObjectId += 1;
        object.SetId(objectId);

        let mut resources = vec![SceneCommandResource::Object(objectId)];
        for handle in object.Components() {
            let key = (objectId, handle.TypeId());
            assert!(
                self.pendingComponentTypes
                    .insert(key, handle.ID())
                    .is_none(),
                "standalone objects cannot contain duplicate component types"
            );
            resources.push(SceneCommandResource::Component(handle.ID()));
        }
        self.pendingObjects.insert(objectId, object);
        self.alterSceneCommands
            .QueueStructural(resources, StructuralSceneCommand::CreateObject(objectId));
        objectId
    }

    pub fn CreateComponent<T: Component>(
        &mut self,
        objectId: ObjectId,
        component: T,
    ) -> Result<ComponentId, SceneError> {
        self.ValidateObjectForCommand(objectId)?;
        let typeId = TypeId::of::<T>();
        if self.ObjectHasComponentType(objectId, typeId)
            || self.pendingComponentTypes.contains_key(&(objectId, typeId))
        {
            return Err(SceneError::ComponentTypeAlreadyExists {
                objectId,
                componentType: type_name::<T>(),
            });
        }

        let handle = self.arena.Insert(component);
        let componentId = handle.ID();
        self.pendingComponents
            .insert(componentId, PendingComponent { objectId, handle });
        self.pendingComponentTypes
            .insert((objectId, typeId), componentId);
        self.alterSceneCommands.QueueStructural(
            [
                SceneCommandResource::Object(objectId),
                SceneCommandResource::Component(componentId),
            ],
            StructuralSceneCommand::CreateComponent(componentId),
        );
        Ok(componentId)
    }

    pub fn AddComponent<T: Component>(
        &mut self,
        objectId: ObjectId,
        component: T,
    ) -> Result<ComponentId, SceneError> {
        self.CreateComponent(objectId, component)
    }

    pub fn DeleteObject(&mut self, objectId: ObjectId) -> Result<(), SceneError> {
        self.ValidateObjectForCommand(objectId)?;
        self.pendingDeleteObjects.insert(objectId);
        let mut resources = vec![SceneCommandResource::Object(objectId)];
        resources.extend(
            self.ComponentIdsForObject(objectId)
                .into_iter()
                .map(SceneCommandResource::Component),
        );
        self.alterSceneCommands
            .QueueStructural(resources, StructuralSceneCommand::DeleteObject(objectId));
        Ok(())
    }

    pub fn DeleteComponent(&mut self, componentId: ComponentId) -> Result<(), SceneError> {
        let (objectId, _, _) = self.ComponentDescription(componentId)?;
        if self.pendingDeleteObjects.contains(&objectId) {
            return Err(SceneError::ObjectPendingDeletion(objectId));
        }
        if !self.pendingDeleteComponents.insert(componentId) {
            return Err(SceneError::ComponentPendingDeletion(componentId));
        }
        self.alterSceneCommands.QueueStructural(
            [
                SceneCommandResource::Object(objectId),
                SceneCommandResource::Component(componentId),
            ],
            StructuralSceneCommand::DeleteComponent(componentId),
        );
        Ok(())
    }

    pub fn AlterComponentField<T, V>(
        &mut self,
        componentId: ComponentId,
        setter: fn(&mut T, V),
        value: V,
    ) -> Result<(), SceneError>
    where
        T: Component,
        V: Send + 'static,
    {
        if self.pendingDeleteComponents.contains(&componentId) {
            return Err(SceneError::ComponentPendingDeletion(componentId));
        }
        let (objectId, actualTypeId, actualTypeName) = self.ComponentDescription(componentId)?;
        if self.pendingDeleteObjects.contains(&objectId) {
            return Err(SceneError::ObjectPendingDeletion(objectId));
        }
        if actualTypeId != TypeId::of::<T>() {
            return Err(SceneError::ComponentTypeMismatch {
                expected: type_name::<T>(),
                actual: actualTypeName,
            });
        }
        self.alterSceneCommands.QueueFieldAlteration(
            [SceneCommandResource::Component(componentId)],
            ComponentFieldAlteration::New(componentId, setter, value),
        );
        Ok(())
    }

    pub fn AddChild(&mut self, parentId: ObjectId, childId: ObjectId) -> Result<(), SceneError> {
        if parentId == childId {
            return Err(SceneError::CannotParentObjectToItself);
        }
        self.ValidateObjectForCommand(parentId)?;
        self.ValidateObjectForCommand(childId)?;
        self.alterSceneCommands.QueueStructural(
            [
                SceneCommandResource::Object(parentId),
                SceneCommandResource::Object(childId),
            ],
            StructuralSceneCommand::AddChild { parentId, childId },
        );
        Ok(())
    }

    pub fn MakeRoot(&mut self, objectId: ObjectId) -> Result<(), SceneError> {
        self.ValidateObjectForCommand(objectId)?;
        self.alterSceneCommands.QueueStructural(
            [SceneCommandResource::Object(objectId)],
            StructuralSceneCommand::MakeRoot(objectId),
        );
        Ok(())
    }

    pub fn Object(&self, objectId: ObjectId) -> Option<&Object> {
        self.ProcessingTail()
            .and_then(|scene| scene.objects.get(objectId))
            .and_then(Option::as_ref)
    }

    pub fn Roots(&self) -> Vec<&Object> {
        let Some(scene) = self.ProcessingTail() else {
            return Vec::new();
        };
        scene
            .roots
            .iter()
            .filter_map(|id| scene.objects.get(*id).and_then(Option::as_ref))
            .collect()
    }

    pub fn QueryObjectsByTag(&self, tag: &str) -> Vec<&Object> {
        self.ProcessingTail()
            .into_iter()
            .flat_map(|scene| scene.objects.iter())
            .filter_map(Option::as_ref)
            .filter(|object| object.Tag() == tag)
            .collect()
    }

    pub fn FindObjectByTag(&self, tag: &str) -> Option<&Object> {
        self.ProcessingTail()?
            .objects
            .iter()
            .filter_map(Option::as_ref)
            .find(|object| object.Tag() == tag)
    }

    pub fn AllObjects(&self) -> Vec<&Object> {
        self.ProcessingTail()
            .into_iter()
            .flat_map(|scene| scene.objects.iter())
            .filter_map(Option::as_ref)
            .collect()
    }

    pub fn BeginFrame(
        &mut self,
        deltaSeconds: f32,
        gameThreadCount: usize,
    ) -> Result<u64, SceneError> {
        let gameThreadCount = gameThreadCount.max(1);
        let frameIndex = self
            .scenes
            .back()
            .filter(|scene| scene.state == SceneVersionState::Processing)
            .ok_or(SceneError::NoFrameBeingProcessed)?
            .frameIndex;
        if self
            .scenes
            .back()
            .expect("the processing scene is the list tail")
            .frameStarted
        {
            return Err(SceneError::FrameAlreadyBeingProcessed(frameIndex));
        }
        let mut commandBundles = (0..gameThreadCount).map(|_| Vec::new()).collect::<Vec<_>>();
        for bundle in self.alterSceneCommands.TakeAll() {
            let ownerThreadIndex = bundle
                .OwnerThreadIndex()
                .filter(|owner| *owner < gameThreadCount)
                .unwrap_or_else(|| bundle.BundleId() as usize % gameThreadCount);
            commandBundles[ownerThreadIndex].push(bundle);
        }
        let scene = self
            .scenes
            .back_mut()
            .filter(|scene| scene.state == SceneVersionState::Processing)
            .ok_or(SceneError::NoFrameBeingProcessed)?;
        scene.deltaSeconds = deltaSeconds;
        scene.frameStarted = true;
        scene.expectedGameThreads = gameThreadCount;
        scene.completedGameThreads = vec![false; gameThreadCount];
        scene.commandBundles = commandBundles;
        scene.alteredComponents.clear();
        Ok(scene.frameIndex)
    }

    pub(crate) fn TakeCurrentCommandBundles(
        &mut self,
        threadIndex: usize,
        gameThreadCount: usize,
    ) -> Result<(u64, Vec<AlterSceneCommandBundle>), SceneError> {
        let scene = self.ProcessingFrameMut(threadIndex, gameThreadCount)?;
        let bundles = std::mem::take(&mut scene.commandBundles[threadIndex]);
        Ok((scene.frameIndex, bundles))
    }

    pub(crate) fn ApplyStructuralCommand(
        &mut self,
        frameIndex: u64,
        command: StructuralSceneCommand,
    ) -> Result<(), SceneError> {
        self.ValidateFrameIndex(frameIndex)?;
        match command {
            StructuralSceneCommand::CreateObject(objectId) => self.ApplyCreateObject(objectId)?,
            StructuralSceneCommand::CreateComponent(componentId) => {
                self.ApplyCreateComponent(componentId)?
            }
            StructuralSceneCommand::DeleteObject(objectId) => self.ApplyDeleteObject(objectId)?,
            StructuralSceneCommand::DeleteComponent(componentId) => {
                self.ApplyDeleteComponent(componentId)?
            }
            StructuralSceneCommand::AddChild { parentId, childId } => {
                self.ApplyAddChild(parentId, childId)?
            }
            StructuralSceneCommand::MakeRoot(objectId) => self.ApplyMakeRoot(objectId)?,
        }
        self.RebuildCurrentComponentLocations();
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn ApplyStructuralCommands(
        &mut self,
        frameIndex: u64,
        bundle: &mut AlterSceneCommandBundle,
    ) -> Result<(), SceneError> {
        self.ValidateFrameIndex(frameIndex)?;
        for command in bundle.TakeStructuralCommands() {
            self.ApplyStructuralCommand(frameIndex, command)?;
        }
        Ok(())
    }

    /// Returns this thread's deterministic range from the arena's logical
    /// type-ordered component sequence, never an object-array range.
    pub(crate) fn AcquireCurrentArenaChunk(
        &self,
        threadIndex: usize,
        gameThreadCount: usize,
    ) -> Result<GameArenaChunk, SceneError> {
        let scene = self.ProcessingFrame(threadIndex, gameThreadCount)?;
        let mut components = scene
            .objects
            .iter()
            .filter_map(Option::as_ref)
            .flat_map(|object| object.Components().iter().cloned())
            .collect::<Vec<_>>();
        components.sort_by(|left, right| {
            left.TypeName()
                .cmp(right.TypeName())
                .then_with(|| left.TypeId().cmp(&right.TypeId()))
                .then_with(|| left.ID().cmp(&right.ID()))
        });
        let componentCount = components.len();
        let start = componentCount * threadIndex / gameThreadCount;
        let end = componentCount * (threadIndex + 1) / gameThreadCount;
        Ok((
            scene.frameIndex,
            scene.deltaSeconds,
            self.arena.clone(),
            components[start..end].to_vec(),
        ))
    }

    pub(crate) fn CommitPreparedArenaChunk(
        &mut self,
        frameIndex: u64,
        currentHandles: &[ComponentHandle],
    ) -> Result<(), SceneError> {
        self.ValidateFrameIndex(frameIndex)?;
        let scene = self
            .scenes
            .back_mut()
            .expect("the processing scene is the list tail");
        for handle in currentHandles {
            let (objectId, _) = scene
                .componentLocations
                .get(&handle.ID())
                .copied()
                .ok_or(SceneError::ComponentNotFound(handle.ID()))?;
            scene.objects[objectId]
                .as_mut()
                .expect("a component location points to a live object")
                .ReplaceComponentHandle(handle.clone())?;
        }
        self.RebuildCurrentComponentLocations();
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn ApplyFieldAlterations(
        &mut self,
        frameIndex: u64,
        bundle: &mut AlterSceneCommandBundle,
    ) -> Result<(), SceneError> {
        self.ValidateFrameIndex(frameIndex)?;
        for alteration in bundle.TakeFieldAlterations() {
            self.ApplyFieldAlteration(frameIndex, alteration)?;
        }
        Ok(())
    }

    pub(crate) fn ApplyFieldAlteration(
        &mut self,
        frameIndex: u64,
        alteration: ComponentFieldAlteration,
    ) -> Result<(), SceneError> {
        self.ValidateFrameIndex(frameIndex)?;
        let componentId = alteration.ComponentId();
        let Some(handle) = self.CurrentComponentHandle(componentId) else {
            // A structural deletion in this frame takes precedence.
            return Ok(());
        };
        if handle.TypeId() != alteration.ComponentTypeId() {
            return Err(SceneError::ComponentTypeMismatch {
                expected: alteration.ComponentTypeName(),
                actual: handle.TypeName(),
            });
        }
        let componentTypeName = handle.TypeName();
        catch_unwind(AssertUnwindSafe(|| alteration.Apply(&handle)))
            .map_err(|_| ComponentArenaError::ComponentFieldSetterPanicked(componentTypeName))??;
        self.scenes
            .back_mut()
            .expect("the processing scene is the list tail")
            .alteredComponents
            .insert(componentId);
        Ok(())
    }

    pub(crate) fn AlteredComponents(
        &self,
        frameIndex: u64,
        componentIds: impl IntoIterator<Item = ComponentId>,
    ) -> Result<HashSet<ComponentId>, SceneError> {
        self.ValidateFrameIndex(frameIndex)?;
        let scene = self
            .scenes
            .back()
            .expect("the processing scene is the list tail");
        Ok(componentIds
            .into_iter()
            .filter(|id| scene.alteredComponents.contains(id))
            .collect())
    }

    pub(crate) fn CompleteCurrentArenaChunk(
        &mut self,
        frameIndex: u64,
        threadIndex: usize,
    ) -> Result<(), SceneError> {
        self.ValidateFrameIndex(frameIndex)?;
        let scene = self
            .scenes
            .back_mut()
            .expect("the processing scene is the list tail");
        if threadIndex >= scene.expectedGameThreads {
            return Err(SceneError::GameThreadConfigurationMismatch);
        }
        if scene.completedGameThreads[threadIndex] {
            return Err(SceneError::GameThreadAlreadyCompleted(threadIndex));
        }
        scene.completedGameThreads[threadIndex] = true;
        Ok(())
    }

    pub fn PublishCurrentFrame(&mut self, frameIndex: u64) -> Result<SceneReadOnly, SceneError> {
        self.ValidateFrameIndex(frameIndex)?;
        let nextFrameIndex = self.nextFrameIndex;
        let (readOnly, next) = {
            let scene = self
                .scenes
                .back_mut()
                .expect("the processing scene is the list tail");
            let remaining = scene
                .completedGameThreads
                .iter()
                .filter(|completed| !**completed)
                .count();
            if remaining != 0 {
                return Err(SceneError::FrameIncomplete(remaining));
            }
            let readOnly = SceneReadOnly::FromObjects(
                scene.frameIndex,
                scene.deltaSeconds,
                scene.objects.iter().filter_map(Option::as_ref),
            )?;
            scene.state = SceneVersionState::Published;
            scene.frameStarted = false;
            scene.readOnly = Some(readOnly.clone());
            scene.renderCompleted = false;
            (readOnly, scene.CloneForNextFrame(nextFrameIndex))
        };

        self.nextFrameIndex += 1;
        self.latestPublished = Some(readOnly.clone());
        self.scenes.push_back(next);
        self.PruneRenderedScenes();
        Ok(readOnly)
    }

    pub fn AcquirePublishedScene(&self, frameIndex: u64) -> Option<SceneReadOnly> {
        self.scenes
            .iter()
            .find(|scene| {
                scene.frameIndex == frameIndex && scene.state == SceneVersionState::Published
            })
            .and_then(|scene| scene.readOnly.clone())
    }

    pub fn InFlightPublishedScenes(&self) -> Vec<u64> {
        self.scenes
            .iter()
            .filter(|scene| scene.state == SceneVersionState::Published && !scene.renderCompleted)
            .map(|scene| scene.frameIndex)
            .collect()
    }

    pub fn CompleteRenderedScene(&mut self, frameIndex: u64) -> Result<(), SceneError> {
        let scene = self
            .scenes
            .iter_mut()
            .find(|scene| {
                scene.frameIndex == frameIndex && scene.state == SceneVersionState::Published
            })
            .ok_or(SceneError::PublishedSceneNotFound(frameIndex))?;
        scene.renderCompleted = true;
        self.PruneRenderedScenes();
        Ok(())
    }

    fn ApplyCreateObject(&mut self, objectId: ObjectId) -> Result<(), SceneError> {
        let object = self
            .pendingObjects
            .remove(&objectId)
            .ok_or(SceneError::ObjectNotFound(objectId))?;
        for handle in object.Components() {
            self.pendingComponentTypes
                .remove(&(objectId, handle.TypeId()));
        }
        let scene = self.scenes.back_mut().expect("a processing scene exists");
        if scene.objects.len() <= objectId {
            scene.objects.resize_with(objectId + 1, || None);
        }
        scene.objects[objectId] = Some(object);
        if !scene.roots.contains(&objectId) {
            scene.roots.push(objectId);
        }
        Ok(())
    }

    fn ApplyCreateComponent(&mut self, componentId: ComponentId) -> Result<(), SceneError> {
        let pending = self
            .pendingComponents
            .remove(&componentId)
            .ok_or(SceneError::ComponentNotFound(componentId))?;
        self.pendingComponentTypes
            .remove(&(pending.objectId, pending.handle.TypeId()));
        self.scenes
            .back_mut()
            .and_then(|scene| scene.objects.get_mut(pending.objectId))
            .and_then(Option::as_mut)
            .ok_or(SceneError::ObjectNotFound(pending.objectId))?
            .AttachComponentHandle(pending.handle)?;
        Ok(())
    }

    fn ApplyDeleteObject(&mut self, objectId: ObjectId) -> Result<(), SceneError> {
        self.pendingDeleteObjects.remove(&objectId);
        let scene = self.scenes.back_mut().expect("a processing scene exists");
        let object = scene
            .objects
            .get_mut(objectId)
            .and_then(Option::take)
            .ok_or(SceneError::ObjectNotFound(objectId))?;
        if let Some(parentId) = object.Parent()
            && let Some(parent) = scene.objects.get_mut(parentId).and_then(Option::as_mut)
        {
            parent.RemoveChild(objectId);
        }
        for childId in object.Children() {
            if let Some(child) = scene.objects.get_mut(*childId).and_then(Option::as_mut) {
                child.SetParent(None);
                if !scene.roots.contains(childId) {
                    scene.roots.push(*childId);
                }
            }
        }
        for handle in object.Components() {
            self.pendingDeleteComponents.remove(&handle.ID());
        }
        scene.roots.retain(|rootId| *rootId != objectId);
        Ok(())
    }

    fn ApplyDeleteComponent(&mut self, componentId: ComponentId) -> Result<(), SceneError> {
        self.pendingDeleteComponents.remove(&componentId);
        let scene = self.scenes.back_mut().expect("a processing scene exists");
        let (objectId, _) = scene
            .componentLocations
            .get(&componentId)
            .copied()
            .ok_or(SceneError::ComponentNotFound(componentId))?;
        scene.objects[objectId]
            .as_mut()
            .expect("a component location points to a live object")
            .RemoveComponentHandle(componentId)
            .ok_or(SceneError::ComponentNotFound(componentId))?;
        Ok(())
    }

    fn ApplyAddChild(&mut self, parentId: ObjectId, childId: ObjectId) -> Result<(), SceneError> {
        if parentId == childId {
            return Err(SceneError::CannotParentObjectToItself);
        }
        let scene = self.scenes.back_mut().expect("a processing scene exists");
        if scene
            .objects
            .get(parentId)
            .and_then(Option::as_ref)
            .is_none()
        {
            return Err(SceneError::ObjectNotFound(parentId));
        }
        if scene
            .objects
            .get(childId)
            .and_then(Option::as_ref)
            .is_none()
        {
            return Err(SceneError::ObjectNotFound(childId));
        }
        let mut ancestor = Some(parentId);
        while let Some(id) = ancestor {
            if id == childId {
                return Err(SceneError::ParentingWouldCreateCycle);
            }
            ancestor = scene
                .objects
                .get(id)
                .and_then(Option::as_ref)
                .and_then(Object::Parent);
        }
        let previousParent = scene.objects[childId]
            .as_ref()
            .expect("validated child")
            .Parent();
        if let Some(previousParent) = previousParent
            && let Some(parent) = scene
                .objects
                .get_mut(previousParent)
                .and_then(Option::as_mut)
        {
            parent.RemoveChild(childId);
        }
        scene.objects[parentId]
            .as_mut()
            .expect("validated parent")
            .AddChild(childId);
        scene.objects[childId]
            .as_mut()
            .expect("validated child")
            .SetParent(Some(parentId));
        scene.roots.retain(|rootId| *rootId != childId);
        Ok(())
    }

    fn ApplyMakeRoot(&mut self, objectId: ObjectId) -> Result<(), SceneError> {
        let scene = self.scenes.back_mut().expect("a processing scene exists");
        let previousParent = scene
            .objects
            .get(objectId)
            .and_then(Option::as_ref)
            .ok_or(SceneError::ObjectNotFound(objectId))?
            .Parent();
        if let Some(parentId) = previousParent
            && let Some(parent) = scene.objects.get_mut(parentId).and_then(Option::as_mut)
        {
            parent.RemoveChild(objectId);
        }
        scene.objects[objectId]
            .as_mut()
            .expect("validated object")
            .SetParent(None);
        if !scene.roots.contains(&objectId) {
            scene.roots.push(objectId);
        }
        Ok(())
    }

    fn ValidateObjectForCommand(&self, objectId: ObjectId) -> Result<(), SceneError> {
        if self.pendingDeleteObjects.contains(&objectId) {
            return Err(SceneError::ObjectPendingDeletion(objectId));
        }
        if self.ObjectExists(objectId) {
            Ok(())
        } else {
            Err(SceneError::ObjectNotFound(objectId))
        }
    }

    fn ObjectExists(&self, objectId: ObjectId) -> bool {
        self.pendingObjects.contains_key(&objectId)
            || self
                .ProcessingTail()
                .and_then(|scene| scene.objects.get(objectId))
                .and_then(Option::as_ref)
                .is_some()
    }

    fn ObjectHasComponentType(&self, objectId: ObjectId, typeId: TypeId) -> bool {
        self.pendingObjects
            .get(&objectId)
            .is_some_and(|object| object.HasComponentType(typeId))
            || self
                .ProcessingTail()
                .and_then(|scene| scene.objects.get(objectId))
                .and_then(Option::as_ref)
                .is_some_and(|object| object.HasComponentType(typeId))
    }

    fn ComponentDescription(
        &self,
        componentId: ComponentId,
    ) -> Result<(ObjectId, TypeId, &'static str), SceneError> {
        if let Some(pending) = self.pendingComponents.get(&componentId) {
            return Ok((
                pending.objectId,
                pending.handle.TypeId(),
                pending.handle.TypeName(),
            ));
        }
        if let Some((objectId, object)) =
            self.pendingObjects.iter().find_map(|(objectId, object)| {
                object
                    .ComponentById(componentId)
                    .map(|_| (*objectId, object))
            })
        {
            let handle = object
                .ComponentById(componentId)
                .expect("the pending component was found");
            return Ok((objectId, handle.TypeId(), handle.TypeName()));
        }
        let scene = self
            .ProcessingTail()
            .ok_or(SceneError::ComponentNotFound(componentId))?;
        let (objectId, _) = scene
            .componentLocations
            .get(&componentId)
            .copied()
            .ok_or(SceneError::ComponentNotFound(componentId))?;
        let handle = scene.objects[objectId]
            .as_ref()
            .expect("a component location points to a live object")
            .ComponentById(componentId)
            .expect("a component location points to a live component");
        Ok((objectId, handle.TypeId(), handle.TypeName()))
    }

    fn ComponentIdsForObject(&self, objectId: ObjectId) -> Vec<ComponentId> {
        let mut componentIds = self
            .pendingObjects
            .get(&objectId)
            .into_iter()
            .flat_map(|object| object.Components())
            .map(ComponentHandle::ID)
            .collect::<Vec<_>>();
        componentIds.extend(
            self.pendingComponents
                .values()
                .filter(|pending| pending.objectId == objectId)
                .map(|pending| pending.handle.ID()),
        );
        if let Some(object) = self
            .ProcessingTail()
            .and_then(|scene| scene.objects.get(objectId))
            .and_then(Option::as_ref)
        {
            componentIds.extend(object.Components().iter().map(ComponentHandle::ID));
        }
        componentIds.sort_unstable();
        componentIds.dedup();
        componentIds
    }

    fn CurrentComponentHandle(&self, componentId: ComponentId) -> Option<ComponentHandle> {
        let scene = self.ProcessingTail()?;
        let (objectId, _) = scene.componentLocations.get(&componentId).copied()?;
        scene.objects[objectId]
            .as_ref()?
            .ComponentById(componentId)
            .cloned()
    }

    fn RebuildCurrentComponentLocations(&mut self) {
        let scene = self
            .scenes
            .back_mut()
            .expect("the processing scene is the list tail");
        scene.componentLocations.clear();
        for (objectId, object) in scene.objects.iter().enumerate() {
            let Some(object) = object else {
                continue;
            };
            for (componentIndex, handle) in object.Components().iter().enumerate() {
                scene
                    .componentLocations
                    .insert(handle.ID(), (objectId, componentIndex));
            }
        }
    }

    fn ProcessingTail(&self) -> Option<&SceneVersion> {
        self.scenes
            .back()
            .filter(|scene| scene.state == SceneVersionState::Processing)
    }

    fn ProcessingFrame(
        &self,
        threadIndex: usize,
        gameThreadCount: usize,
    ) -> Result<&SceneVersion, SceneError> {
        let scene = self
            .ProcessingTail()
            .filter(|scene| scene.frameStarted)
            .ok_or(SceneError::NoFrameBeingProcessed)?;
        if gameThreadCount != scene.expectedGameThreads || threadIndex >= gameThreadCount {
            return Err(SceneError::GameThreadConfigurationMismatch);
        }
        Ok(scene)
    }

    fn ProcessingFrameMut(
        &mut self,
        threadIndex: usize,
        gameThreadCount: usize,
    ) -> Result<&mut SceneVersion, SceneError> {
        let scene = self
            .scenes
            .back_mut()
            .filter(|scene| scene.state == SceneVersionState::Processing && scene.frameStarted)
            .ok_or(SceneError::NoFrameBeingProcessed)?;
        if gameThreadCount != scene.expectedGameThreads || threadIndex >= gameThreadCount {
            return Err(SceneError::GameThreadConfigurationMismatch);
        }
        Ok(scene)
    }

    fn ValidateFrameIndex(&self, frameIndex: u64) -> Result<(), SceneError> {
        let scene = self
            .ProcessingTail()
            .filter(|scene| scene.frameStarted)
            .ok_or(SceneError::NoFrameBeingProcessed)?;
        if scene.frameIndex == frameIndex {
            Ok(())
        } else {
            Err(SceneError::FrameIndexMismatch {
                expected: scene.frameIndex,
                actual: frameIndex,
            })
        }
    }

    fn PruneRenderedScenes(&mut self) {
        while self.scenes.len() > 1
            && self.scenes.front().is_some_and(|scene| {
                scene.state == SceneVersionState::Published && scene.renderCompleted
            })
        {
            self.scenes.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct Counter {
        value: u32,
    }

    impl Counter {
        fn SetValue(&mut self, value: u32) {
            self.value = value;
        }
    }

    impl Component for Counter {
        fn Update(&mut self, previousFrame: &Self, _deltaSeconds: f32) {
            self.value = previousFrame.value + 1;
        }

        fn Name(&self) -> &'static str {
            "Counter"
        }
    }

    fn ProcessFrame(scene: &mut SceneManager, threadCount: usize) -> SceneReadOnly {
        let frameIndex = scene.BeginFrame(0.016, threadCount).unwrap();
        let mut threadBundles = Vec::new();
        for threadIndex in 0..threadCount {
            let (_, mut bundles) = scene
                .TakeCurrentCommandBundles(threadIndex, threadCount)
                .unwrap();
            for bundle in &mut bundles {
                scene.ApplyStructuralCommands(frameIndex, bundle).unwrap();
            }
            threadBundles.push(bundles);
        }

        let mut threadComponents = Vec::new();
        for threadIndex in 0..threadCount {
            let (_, deltaSeconds, arena, previous) = scene
                .AcquireCurrentArenaChunk(threadIndex, threadCount)
                .unwrap();
            let current = arena.PrepareBatch(&previous).unwrap();
            scene
                .CommitPreparedArenaChunk(frameIndex, &current)
                .unwrap();
            threadComponents.push((threadIndex, deltaSeconds, arena, previous, current));
        }

        for bundles in &mut threadBundles {
            for bundle in bundles {
                scene.ApplyFieldAlterations(frameIndex, bundle).unwrap();
            }
        }

        for (threadIndex, deltaSeconds, arena, previous, current) in threadComponents {
            let altered = scene
                .AlteredComponents(frameIndex, current.iter().map(ComponentHandle::ID))
                .unwrap();
            for (previous, current) in previous.iter().zip(&current) {
                if altered.contains(&current.ID()) {
                    arena
                        .UpdatePreparedFromCurrent(current, deltaSeconds)
                        .unwrap();
                } else {
                    arena
                        .UpdatePrepared(current, previous, deltaSeconds)
                        .unwrap();
                }
            }
            scene
                .CompleteCurrentArenaChunk(frameIndex, threadIndex)
                .unwrap();
        }
        scene.PublishCurrentFrame(frameIndex).unwrap()
    }

    #[test]
    fn QueuedCreationAndHierarchyApplyAtFrameStart() {
        let mut scene = SceneManager::New();
        let root = scene.CreateObject("World");
        let child = scene.CreateObject("Camera");
        scene.AddChild(root, child).unwrap();
        assert!(scene.Object(root).is_none());

        let published = ProcessFrame(&mut scene, 3);
        assert_eq!(published.Object(root).unwrap().Children(), &[child]);
        assert_eq!(published.Object(child).unwrap().Parent(), Some(root));
    }

    #[test]
    fn ObjectRejectsDuplicateComponentTypesIncludingPendingOnes() {
        let mut scene = SceneManager::New();
        let objectId = scene.CreateObject("Node");
        scene
            .CreateComponent(objectId, Counter { value: 0 })
            .unwrap();
        assert!(matches!(
            scene.CreateComponent(objectId, Counter { value: 1 }),
            Err(SceneError::ComponentTypeAlreadyExists { .. })
        ));
    }

    #[test]
    fn DependentPendingCommandsShareOneBundle() {
        let mut scene = SceneManager::New();
        let objectId = scene.CreateObject("Node");
        let componentId = scene
            .CreateComponent(objectId, Counter { value: 0 })
            .unwrap();
        scene
            .AlterComponentField(componentId, Counter::SetValue, 10)
            .unwrap();
        assert_eq!(scene.PendingCommandBundleCount(), 1);
    }

    #[test]
    fn FieldAlterationOverridesThePriorFramesResultBeforeUpdating() {
        let mut scene = SceneManager::New();
        let objectId = scene.CreateObject("Node");
        let componentId = scene
            .CreateComponent(objectId, Counter { value: 0 })
            .unwrap();
        let first = ProcessFrame(&mut scene, 2);
        assert_eq!(
            first
                .Object(objectId)
                .unwrap()
                .GetComponent::<Counter>()
                .unwrap()
                .value,
            1
        );

        scene
            .AlterComponentField(componentId, Counter::SetValue, 40)
            .unwrap();
        let second = ProcessFrame(&mut scene, 2);
        assert_eq!(
            second
                .Object(objectId)
                .unwrap()
                .GetComponent::<Counter>()
                .unwrap()
                .value,
            41
        );
    }

    #[test]
    fn LatestPublishedSceneSurvivesRenderRetirement() {
        let mut scene = SceneManager::New();
        let objectId = scene.CreateObject("Node");
        scene
            .CreateComponent(objectId, Counter { value: 0 })
            .unwrap();
        let published = ProcessFrame(&mut scene, 1);
        scene.CompleteRenderedScene(published.FrameIndex()).unwrap();
        let latest = scene.LatestPublishedScene().unwrap();
        assert_eq!(latest.FrameIndex(), published.FrameIndex());
    }

    #[test]
    fn DeletionCommandsApplyBeforeArenaWorkIsSplit() {
        let mut scene = SceneManager::New();
        let objectId = scene.CreateObject("Node");
        let componentId = scene
            .CreateComponent(objectId, Counter { value: 0 })
            .unwrap();
        ProcessFrame(&mut scene, 2);
        scene.DeleteComponent(componentId).unwrap();
        let withoutComponent = ProcessFrame(&mut scene, 2);
        assert!(
            withoutComponent
                .Object(objectId)
                .unwrap()
                .GetComponent::<Counter>()
                .is_none()
        );
        scene.DeleteObject(objectId).unwrap();
        let withoutObject = ProcessFrame(&mut scene, 2);
        assert!(withoutObject.Object(objectId).is_none());
    }

    #[test]
    fn ArenaRangesArePartitionedOnlyByThreadIndex() {
        let mut scene = SceneManager::New();
        for value in 0..5 {
            let objectId = scene.CreateObject("Node");
            scene.CreateComponent(objectId, Counter { value }).unwrap();
        }
        ProcessFrame(&mut scene, 2);

        let frameIndex = scene.BeginFrame(0.016, 3).unwrap();
        for threadIndex in 0..3 {
            let (_, bundles) = scene.TakeCurrentCommandBundles(threadIndex, 3).unwrap();
            assert!(bundles.is_empty());
        }
        let ranges = (0..3)
            .map(|threadIndex| {
                scene
                    .AcquireCurrentArenaChunk(threadIndex, 3)
                    .unwrap()
                    .3
                    .into_iter()
                    .map(|handle| handle.ID())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        assert_eq!(
            ranges.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![1, 2, 2]
        );
        let flattened = ranges.into_iter().flatten().collect::<Vec<_>>();
        let mut sorted = flattened.clone();
        sorted.sort_unstable();
        assert_eq!(flattened, sorted);
        assert_eq!(scene.CurrentFrameIndex(), Some(frameIndex));
    }

    #[test]
    fn RejectedSecondBeginDoesNotDrainNextFramesCommands() {
        let mut scene = SceneManager::New();
        let frameIndex = scene.BeginFrame(0.016, 1).unwrap();
        scene.CreateObject("Queued for next frame");
        assert_eq!(
            scene.BeginFrame(0.016, 1),
            Err(SceneError::FrameAlreadyBeingProcessed(frameIndex))
        );
        assert_eq!(scene.PendingCommandBundleCount(), 1);
    }
}
