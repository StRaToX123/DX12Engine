use std::{
    any::{TypeId, type_name},
    collections::{HashMap, HashSet},
};

use crate::core::components::{Component, ComponentArenaError, ComponentHandle, ComponentId};
use crate::game_thread::{
    CurrentGameThreadIndex, GameThreadCommand, GameThreadCommandResult, GameThreadContext,
};
use crate::scene::ObjectId;

use super::SceneManager;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum SceneCommandResource {
    Object(ObjectId),
    Component(ComponentId),
}

pub(crate) enum StructuralSceneCommand {
    CreateObject(ObjectId),
    CreateComponent(ComponentId),
    DeleteObject(ObjectId),
    DeleteComponent(ComponentId),
    AddChild {
        parentId: ObjectId,
        childId: ObjectId,
    },
    MakeRoot(ObjectId),
}

impl GameThreadCommand for StructuralSceneCommand {
    fn Execute(self: Box<Self>, _context: &mut GameThreadContext) -> GameThreadCommandResult {
        let mut scene = SceneManager::Instance()
            .lock()
            .map_err(|_| "the scene manager mutex is poisoned".to_string())?;
        let frameIndex = scene
            .CurrentFrameIndex()
            .ok_or_else(|| "no scene frame is being processed".to_string())?;
        scene
            .ApplyStructuralCommand(frameIndex, *self)
            .map_err(|error| error.to_string())
    }
}

type ErasedFieldSetter =
    Box<dyn FnOnce(&ComponentHandle) -> Result<(), ComponentArenaError> + Send>;

pub(crate) struct ComponentFieldAlteration {
    componentId: ComponentId,
    componentTypeId: TypeId,
    componentTypeName: &'static str,
    setter: Option<ErasedFieldSetter>,
}

impl ComponentFieldAlteration {
    pub(crate) fn New<T, V>(componentId: ComponentId, setter: fn(&mut T, V), value: V) -> Self
    where
        T: Component,
        V: Send + 'static,
    {
        Self {
            componentId,
            componentTypeId: TypeId::of::<T>(),
            componentTypeName: type_name::<T>(),
            setter: Some(Box::new(move |handle| {
                let mut component = handle.Write::<T>()?;
                setter(&mut component, value);
                Ok(())
            })),
        }
    }

    pub(crate) fn ComponentId(&self) -> ComponentId {
        self.componentId
    }

    pub(crate) fn ComponentTypeId(&self) -> TypeId {
        self.componentTypeId
    }

    pub(crate) fn ComponentTypeName(&self) -> &'static str {
        self.componentTypeName
    }

    pub(crate) fn Apply(mut self, handle: &ComponentHandle) -> Result<(), ComponentArenaError> {
        self.setter
            .take()
            .expect("a field alteration is applied only once")(handle)
    }
}

impl GameThreadCommand for ComponentFieldAlteration {
    fn Execute(self: Box<Self>, _context: &mut GameThreadContext) -> GameThreadCommandResult {
        let mut scene = SceneManager::Instance()
            .lock()
            .map_err(|_| "the scene manager mutex is poisoned".to_string())?;
        let frameIndex = scene
            .CurrentFrameIndex()
            .ok_or_else(|| "no scene frame is being processed".to_string())?;
        scene
            .ApplyFieldAlteration(frameIndex, *self)
            .map_err(|error| error.to_string())
    }
}

pub(crate) struct AlterSceneCommandBundle {
    bundleId: u64,
    ownerThreadIndex: Option<usize>,
    resources: HashSet<SceneCommandResource>,
    structuralCommands: Vec<StructuralSceneCommand>,
    fieldAlterations: Vec<ComponentFieldAlteration>,
}

impl AlterSceneCommandBundle {
    fn New(bundleId: u64, ownerThreadIndex: Option<usize>) -> Self {
        Self {
            bundleId,
            ownerThreadIndex,
            resources: HashSet::new(),
            structuralCommands: Vec::new(),
            fieldAlterations: Vec::new(),
        }
    }

    pub(crate) fn BundleId(&self) -> u64 {
        self.bundleId
    }

    pub(crate) fn OwnerThreadIndex(&self) -> Option<usize> {
        self.ownerThreadIndex
    }

    pub(crate) fn TakeStructuralCommands(&mut self) -> Vec<StructuralSceneCommand> {
        std::mem::take(&mut self.structuralCommands)
    }

    pub(crate) fn TakeFieldAlterations(&mut self) -> Vec<ComponentFieldAlteration> {
        std::mem::take(&mut self.fieldAlterations)
    }
}

#[derive(Default)]
pub(crate) struct AlterSceneCommandBuffer {
    bundles: Vec<AlterSceneCommandBundle>,
    resourceOwners: HashMap<SceneCommandResource, u64>,
    nextBundleId: u64,
}

impl AlterSceneCommandBuffer {
    pub(crate) fn QueueStructural(
        &mut self,
        resources: impl IntoIterator<Item = SceneCommandResource>,
        command: StructuralSceneCommand,
    ) {
        let bundle = self.BundleFor(resources, CurrentGameThreadIndex());
        bundle.structuralCommands.push(command);
    }

    pub(crate) fn QueueFieldAlteration(
        &mut self,
        resources: impl IntoIterator<Item = SceneCommandResource>,
        alteration: ComponentFieldAlteration,
    ) {
        let bundle = self.BundleFor(resources, CurrentGameThreadIndex());
        bundle.fieldAlterations.push(alteration);
    }

    pub(crate) fn TakeAll(&mut self) -> Vec<AlterSceneCommandBundle> {
        self.resourceOwners.clear();
        let mut bundles = std::mem::take(&mut self.bundles);
        bundles.sort_by_key(|bundle| bundle.bundleId);
        bundles
    }

    pub(crate) fn Len(&self) -> usize {
        self.bundles.len()
    }

    fn BundleFor(
        &mut self,
        resources: impl IntoIterator<Item = SceneCommandResource>,
        ownerThreadIndex: Option<usize>,
    ) -> &mut AlterSceneCommandBundle {
        let resources = resources.into_iter().collect::<HashSet<_>>();
        let mut existingIds = resources
            .iter()
            .filter_map(|resource| self.resourceOwners.get(resource).copied())
            .collect::<Vec<_>>();
        existingIds.sort_unstable();
        existingIds.dedup();

        let bundleId = existingIds.first().copied().unwrap_or_else(|| {
            let bundleId = self.nextBundleId;
            self.nextBundleId += 1;
            self.bundles
                .push(AlterSceneCommandBundle::New(bundleId, ownerThreadIndex));
            bundleId
        });

        for mergedId in existingIds.into_iter().skip(1) {
            let mergedIndex = self
                .bundles
                .iter()
                .position(|bundle| bundle.bundleId == mergedId)
                .expect("a resource owner always refers to a live bundle");
            let merged = self.bundles.remove(mergedIndex);
            let primary = self
                .bundles
                .iter_mut()
                .find(|bundle| bundle.bundleId == bundleId)
                .expect("the primary command bundle exists");
            primary.ownerThreadIndex = primary.ownerThreadIndex.or(merged.ownerThreadIndex);
            primary.resources.extend(merged.resources);
            primary.structuralCommands.extend(merged.structuralCommands);
            primary.fieldAlterations.extend(merged.fieldAlterations);
        }

        let bundle = self
            .bundles
            .iter_mut()
            .find(|bundle| bundle.bundleId == bundleId)
            .expect("the selected command bundle exists");
        bundle.ownerThreadIndex = bundle.ownerThreadIndex.or(ownerThreadIndex);
        bundle.resources.extend(resources);
        for resource in &bundle.resources {
            self.resourceOwners.insert(*resource, bundleId);
        }
        bundle
    }
}
