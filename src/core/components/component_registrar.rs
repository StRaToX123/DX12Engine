use std::{
    any::{TypeId, type_name},
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock, RwLock},
};

use super::Component;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ComponentTypeRegistration {
    pub typeId: TypeId,
    pub typeName: &'static str,
}

#[derive(Clone, Default)]
pub struct ComponentRegistrar {
    registrations: Arc<RwLock<HashMap<TypeId, ComponentTypeRegistration>>>,
}

impl ComponentRegistrar {
    pub fn Instance() -> &'static Mutex<Self> {
        static MANAGER: OnceLock<Mutex<ComponentRegistrar>> = OnceLock::new();
        MANAGER.get_or_init(|| Mutex::new(ComponentRegistrar::New()))
    }

    pub fn New() -> Self {
        Self::default()
    }

    /// Registers a component type. Registering the same type more than once is
    /// harmless and returns `false` after the first registration.
    pub fn Register<T: Component>(&self) -> bool {
        let typeId = TypeId::of::<T>();
        self.registrations
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                typeId,
                ComponentTypeRegistration {
                    typeId,
                    typeName: type_name::<T>(),
                },
            )
            .is_none()
    }

    pub fn IsRegistered<T: Component>(&self) -> bool {
        self.registrations
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains_key(&TypeId::of::<T>())
    }

    pub fn RegistrationCount(&self) -> usize {
        self.registrations
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    pub fn Registrations(&self) -> Vec<ComponentTypeRegistration> {
        let mut registrations: Vec<_> = self
            .registrations
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .copied()
            .collect();
        registrations.sort_by_key(|registration| registration.typeName);
        registrations
    }
}

/// Explicitly registers one or more user component types. Arena insertion also
/// registers types lazily, so this macro is useful for startup registration.
#[macro_export]
macro_rules! register_component {
    ($registry:expr, $($component:ty),+ $(,)?) => {{
        $(
            $registry.Register::<$component>();
        )+
    }};
}
