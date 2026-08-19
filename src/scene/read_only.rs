use std::{any::TypeId, fmt, sync::Arc};

use crate::core::components::{
    Component, ComponentArenaError, ComponentId, ComponentRef, ReadOnlyComponentHandle,
};

use super::{Object, ObjectId};

#[derive(Debug)]
pub(crate) struct ObjectVersion {
    id: ObjectId,
    tag: String,
    parent: Option<ObjectId>,
    children: Vec<ObjectId>,
    components: Vec<ReadOnlyComponentHandle>,
}

impl ObjectVersion {
    fn FromObject(object: &Object) -> Result<Self, ComponentArenaError> {
        Ok(Self {
            id: object
                .ID()
                .expect("registered scene objects always have an id"),
            tag: object.Tag().to_string(),
            parent: object.Parent(),
            children: object.Children().to_vec(),
            components: object
                .Components()
                .iter()
                .map(|handle| handle.ReadOnly())
                .collect::<Result<Vec<_>, _>>()?,
        })
    }
}

/// A borrowed, explicitly read-only object view. Its lifetime is tied to the
/// [`SceneReadOnly`] that owns the published object version.
#[derive(Clone, Copy, Debug)]
pub struct ObjectReadOnly<'scene> {
    object: &'scene ObjectVersion,
}

impl<'scene> ObjectReadOnly<'scene> {
    pub fn ID(&self) -> ObjectId {
        self.object.id
    }

    pub fn Tag(&self) -> &'scene str {
        &self.object.tag
    }

    pub fn Parent(&self) -> Option<ObjectId> {
        self.object.parent
    }

    pub fn Children(&self) -> &'scene [ObjectId] {
        &self.object.children
    }

    pub fn Components(&self) -> &'scene [ReadOnlyComponentHandle] {
        &self.object.components
    }

    pub fn ComponentHandle<T: Component>(&self) -> Option<&'scene ReadOnlyComponentHandle> {
        self.object
            .components
            .iter()
            .find(|handle| handle.TypeId() == TypeId::of::<T>())
    }

    pub fn ComponentId<T: Component>(&self) -> Option<ComponentId> {
        self.ComponentHandle::<T>().map(ReadOnlyComponentHandle::ID)
    }

    pub fn GetComponent<T: Component>(&self) -> Option<ComponentRef<'scene, T>> {
        self.object.components.iter().find_map(|handle| {
            (handle.TypeId() == TypeId::of::<T>())
                .then(|| handle.Read::<T>().ok())
                .flatten()
        })
    }

    pub fn GetComponentNamed<T: Component>(
        &self,
        component_name: &str,
    ) -> Option<ComponentRef<'scene, T>> {
        self.object.components.iter().find_map(|handle| {
            if handle.TypeId() == TypeId::of::<T>() && handle.Name().ok() == Some(component_name) {
                handle.Read::<T>().ok()
            } else {
                None
            }
        })
    }
}

#[derive(Debug)]
pub(crate) struct SceneReadOnlyData {
    frameIndex: u64,
    deltaSeconds: f32,
    objects: Vec<ObjectVersion>,
}

/// An owned read capability for one fully processed scene version.
///
/// Clones share one publication lease. Dropping the final clone releases every
/// component entry held by this version back to its component arena.
#[derive(Clone, Debug)]
pub struct SceneReadOnly {
    data: Arc<SceneReadOnlyData>,
}

impl SceneReadOnly {
    pub(crate) fn FromObjects<'a>(
        frame_index: u64,
        delta_seconds: f32,
        objects: impl Iterator<Item = &'a Object>,
    ) -> Result<Self, ComponentArenaError> {
        let objects = objects
            .map(ObjectVersion::FromObject)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            data: Arc::new(SceneReadOnlyData {
                frameIndex: frame_index,
                deltaSeconds: delta_seconds,
                objects,
            }),
        })
    }

    pub fn FrameIndex(&self) -> u64 {
        self.data.frameIndex
    }

    pub fn DeltaSeconds(&self) -> f32 {
        self.data.deltaSeconds
    }

    pub fn ObjectCount(&self) -> usize {
        self.data.objects.len()
    }

    pub fn Objects(
        &self,
    ) -> impl ExactSizeIterator<Item = ObjectReadOnly<'_>> + DoubleEndedIterator {
        self.data
            .objects
            .iter()
            .map(|object| ObjectReadOnly { object })
    }

    pub fn Object(&self, id: ObjectId) -> Option<ObjectReadOnly<'_>> {
        self.data
            .objects
            .iter()
            .find(|object| object.id == id)
            .map(|object| ObjectReadOnly { object })
    }

    pub fn QueryObjectsByTag(&self, tag: &str) -> Vec<ObjectReadOnly<'_>> {
        self.data
            .objects
            .iter()
            .filter(|object| object.tag == tag)
            .map(|object| ObjectReadOnly { object })
            .collect()
    }
}

impl fmt::Display for SceneReadOnly {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "read-only scene {} ({} objects, {:.3} ms)",
            self.data.frameIndex,
            self.data.objects.len(),
            self.data.deltaSeconds * 1_000.0
        )
    }
}
