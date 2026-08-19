use std::any::TypeId;

use crate::core::components::{
    Component, ComponentArena, ComponentArenaError, ComponentHandle, ComponentId, ComponentRef,
};

pub type ObjectId = usize;

#[derive(Clone)]
pub struct Object {
    id: Option<ObjectId>,
    tag: String,
    parent: Option<ObjectId>,
    children: Vec<ObjectId>,
    components: Vec<ComponentHandle>,
    arena: ComponentArena,
}

impl Object {
    pub fn New(tag: &str) -> Self {
        Self::NewInArena(tag, ComponentArena::default())
    }

    pub(crate) fn NewInArena(tag: &str, arena: ComponentArena) -> Self {
        Self {
            id: None,
            tag: tag.to_string(),
            parent: None,
            children: Vec::new(),
            components: Vec::new(),
            arena,
        }
    }

    pub fn ID(&self) -> Option<ObjectId> {
        self.id
    }

    pub(crate) fn SetId(&mut self, id: ObjectId) {
        self.id = Some(id);
    }

    pub fn Tag(&self) -> &str {
        &self.tag
    }

    pub fn SetTag(&mut self, tag: impl Into<String>) {
        self.tag = tag.into();
    }

    /// Standalone objects may create components directly. Registered scene
    /// objects are changed through `SceneManager::CreateComponent` instead.
    pub fn RegisterComponent<T: Component>(
        &mut self,
        component: T,
    ) -> Result<ComponentHandle, ComponentArenaError> {
        self.AddComponent(component)
    }

    pub fn AddComponent<T: Component>(
        &mut self,
        component: T,
    ) -> Result<ComponentHandle, ComponentArenaError> {
        if self.HasComponentType(TypeId::of::<T>()) {
            return Err(ComponentArenaError::ComponentTypeAlreadyExists(
                std::any::type_name::<T>(),
            ));
        }
        let handle = self.arena.Insert(component);
        self.components.push(handle.clone());
        Ok(handle)
    }

    pub fn GetComponent<T: Component>(&self) -> Option<ComponentRef<'_, T>> {
        self.components
            .iter()
            .find(|handle| handle.TypeId() == TypeId::of::<T>())
            .and_then(|handle| handle.Read::<T>().ok())
    }

    pub fn ComponentId<T: Component>(&self) -> Option<ComponentId> {
        self.components
            .iter()
            .find(|handle| handle.TypeId() == TypeId::of::<T>())
            .map(ComponentHandle::ID)
    }

    pub(crate) fn Components(&self) -> &[ComponentHandle] {
        &self.components
    }

    pub fn Parent(&self) -> Option<ObjectId> {
        self.parent
    }

    pub fn Children(&self) -> &[ObjectId] {
        &self.children
    }

    pub fn AddChild(&mut self, childId: ObjectId) {
        if !self.children.contains(&childId) {
            self.children.push(childId);
        }
    }

    pub fn RemoveChild(&mut self, childId: ObjectId) {
        self.children.retain(|current| *current != childId);
    }

    pub fn SetParent(&mut self, parent: Option<ObjectId>) {
        self.parent = parent;
    }

    pub(crate) fn HasComponentType(&self, typeId: TypeId) -> bool {
        self.components
            .iter()
            .any(|handle| handle.TypeId() == typeId)
    }

    pub(crate) fn ComponentById(&self, componentId: ComponentId) -> Option<&ComponentHandle> {
        self.components
            .iter()
            .find(|handle| handle.ID() == componentId)
    }

    pub(crate) fn AttachComponentHandle(
        &mut self,
        handle: ComponentHandle,
    ) -> Result<(), ComponentArenaError> {
        if self.HasComponentType(handle.TypeId()) {
            return Err(ComponentArenaError::ComponentTypeAlreadyExists(
                handle.TypeName(),
            ));
        }
        self.components.push(handle);
        Ok(())
    }

    pub(crate) fn RemoveComponentHandle(
        &mut self,
        componentId: ComponentId,
    ) -> Option<ComponentHandle> {
        self.components
            .iter()
            .position(|handle| handle.ID() == componentId)
            .map(|index| self.components.remove(index))
    }

    pub(crate) fn ReplaceComponentHandle(
        &mut self,
        current: ComponentHandle,
    ) -> Result<(), ComponentArenaError> {
        let previous = self
            .components
            .iter_mut()
            .find(|handle| handle.ID() == current.ID())
            .ok_or(ComponentArenaError::ComponentTypeMismatch {
                expected: current.TypeName(),
                actual: "missing logical component",
            })?;
        *previous = current;
        Ok(())
    }

    pub(crate) fn MoveToArena(
        &mut self,
        arena: &ComponentArena,
    ) -> Result<(), ComponentArenaError> {
        if self.arena.SameArena(arena) {
            return Ok(());
        }

        self.components = self
            .components
            .iter()
            .map(|handle| arena.CloneIntoArena(handle))
            .collect::<Result<Vec<_>, _>>()?;
        self.arena = arena.clone();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::components::{CameraComponent, TransformComponent};

    #[test]
    fn ObjectAllowsOnlyOneComponentOfEachType() {
        let mut object = Object::New("camera");
        object
            .RegisterComponent(TransformComponent::default())
            .unwrap();
        object
            .RegisterComponent(CameraComponent::default())
            .unwrap();

        assert!(object.GetComponent::<TransformComponent>().is_some());
        assert!(object.GetComponent::<CameraComponent>().is_some());
        assert!(matches!(
            object.AddComponent(TransformComponent::default()),
            Err(ComponentArenaError::ComponentTypeAlreadyExists(_))
        ));
        assert_eq!(object.Components().len(), 2);
    }
}
