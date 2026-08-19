use std::{
    any::{Any, TypeId, type_name},
    collections::{HashMap, VecDeque},
    error::Error,
    fmt,
    marker::PhantomData,
    ops::{Deref, DerefMut},
    sync::{
        Arc, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

pub const DEFAULT_COMPONENTS_PER_CHUNK: usize = 64;
static NEXT_BUCKET_ID: AtomicU64 = AtomicU64::new(1);

type SharedBucket = Arc<Mutex<Box<dyn ErasedBucket>>>;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]


#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ComponentArenaError {
    ComponentTypeNotRegistered(&'static str),
    HandleBelongsToAnotherArena,
    ComponentTypeAlreadyExists(&'static str),
    ComponentTypeMismatch {
        expected: &'static str,
        actual: &'static str,
    },
    ComponentIsReadOnly,
    ComponentUpdatePanicked(&'static str),
    ComponentFieldSetterPanicked(&'static str),
    InsertComponentsBadEntryIndex(String)
}

impl fmt::Display for ComponentArenaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ComponentTypeNotRegistered(name) => {
                write!(formatter, "component type '{name}' is not registered")
            }
            Self::HandleBelongsToAnotherArena => {
                write!(formatter, "the component handle belongs to another arena")
            }
            Self::ComponentTypeAlreadyExists(name) => {
                write!(
                    formatter,
                    "the object already contains component type '{name}'"
                )
            }
            Self::ComponentTypeMismatch { expected, actual } => write!(
                formatter,
                "component type mismatch: expected '{expected}', found '{actual}'"
            ),
            Self::ComponentIsReadOnly => write!(
                formatter,
                "the component entry is pinned by a read-only scene version"
            ),
            Self::ComponentUpdatePanicked(name) => {
                write!(formatter, "component update for '{name}' panicked")
            }
            Self::ComponentFieldSetterPanicked(name) => {
                write!(formatter, "component field setter for '{name}' panicked")
            }
        }
    }
}

impl Error for ComponentArenaError {}

// struct EntryMetadata 
// {
//     slotIndex: usize,
//     gameReferences: AtomicUsize,
//     readOnlyReferences: AtomicUsize,
// }

// impl EntryMetadata 
// {
//     fn New(slotIndex: usize) -> Self 
//     {
//         Self {
//             slotIndex,
//             gameReferences: AtomicUsize::new(0),
//             readOnlyReferences: AtomicUsize::new(0),
//         }
//     }

//     fn IsAvailable(&self) -> bool 
//     {
//         self.gameReferences.load(Ordering::Acquire) == 0
//             && self.readOnlyReferences.load(Ordering::Acquire) == 0
//     }
// }

// struct ComponentEntry<T: Component> 
// {
//     metadata: EntryMetadata,
//     value: RwLock<Option<T>>,
// }

// impl<T: Component> ComponentEntry<T> 
// {
//     fn New(slotIndex: usize) -> Self 
//     {
//         Self {
//             metadata: EntryMetadata::New(slotIndex),
//             value: RwLock::new(None),
//         }
//     }
// }

impl<T: Component> ErasedComponentChunk for ComponentChunk<T> {
    fn ArenaId(&self) -> u64 {
        self.arenaId
    }

    fn TypeId(&self) -> TypeId {
        TypeId::of::<T>()
    }

    fn TypeName(&self) -> &'static str {
        type_name::<T>()
    }

    fn Metadata(&self, entryIndex: usize) -> &EntryMetadata {
        &self.Entry(entryIndex).metadata
    }

    fn ComponentName(&self, entryIndex: usize) -> &'static str {
        let value = self
            .Entry(entryIndex)
            .value
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        value
            .as_ref()
            .map(Component::Name)
            .expect("a component handle always points to an initialized entry")
    }

    fn CloneValue(&self, entryIndex: usize) -> ErasedComponentValue {
        let value = self
            .Entry(entryIndex)
            .value
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Box::new(
            value
                .as_ref()
                .cloned()
                .expect("a component handle always points to an initialized entry"),
        )
    }

    fn UpdateFrom(
        &self,
        entryIndex: usize,
        previousChunk: &dyn ErasedComponentChunk,
        previousEntryIndex: usize,
        deltaSeconds: f32,
    ) -> Result<(), ComponentArenaError> {
        let previousChunk = previousChunk
            .AsAny()
            .downcast_ref::<ComponentChunk<T>>()
            .ok_or(ComponentArenaError::ComponentTypeMismatch {
                expected: type_name::<T>(),
                actual: previousChunk.TypeName(),
            })?;
        let previousValue = previousChunk
            .Entry(previousEntryIndex)
            .value
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let previousValue = previousValue
            .as_ref()
            .expect("a component handle always points to an initialized entry");

        let entry = self.Entry(entryIndex);
        let mut currentValue = entry
            .value
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if entry.metadata.readOnlyReferences.load(Ordering::Acquire) != 0 {
            return Err(ComponentArenaError::ComponentIsReadOnly);
        }
        currentValue
            .as_mut()
            .expect("a component handle always points to an initialized entry")
            .Update(previousValue, deltaSeconds);
        Ok(())
    }

    fn UpdateFromCurrent(
        &self,
        entryIndex: usize,
        deltaSeconds: f32,
    ) -> Result<(), ComponentArenaError> {
        let entry = self.Entry(entryIndex);
        let mut value = entry
            .value
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if entry.metadata.readOnlyReferences.load(Ordering::Acquire) != 0 {
            return Err(ComponentArenaError::ComponentIsReadOnly);
        }
        let previousValue = value
            .as_ref()
            .cloned()
            .expect("a component handle always points to an initialized entry");
        value
            .as_mut()
            .expect("a component handle always points to an initialized entry")
            .Update(&previousValue, deltaSeconds);
        Ok(())
    }

    fn PinReadOnly(&self, entryIndex: usize) {
        let entry = self.Entry(entryIndex);
        let _value = entry
            .value
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        entry
            .metadata
            .readOnlyReferences
            .fetch_add(1, Ordering::AcqRel);
    }

    fn AsAny(&self) -> &dyn Any {
        self
    }

    fn CreateBucket(&self, arenaId: u64, chunkCapacity: usize) -> Box<dyn ErasedBucket> {
        Box::new(BucketTrait::<T>::New(arenaId, chunkCapacity))
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct BucketStats 
{
    slots: usize,
    gameEntries: usize,
    readOnlyEntries: usize,
}

trait BucketTrait: Send + Sync 
{
    fn AllocateErased(&mut self, componentId: ComponentId, value: ErasedComponentValue) -> Result<ComponentHandle, ComponentArenaError>;
    fn CloneBatch(&mut self, previous: &[ComponentHandle]) -> Result<Vec<ComponentHandle>, ComponentArenaError>;
    fn Stats(&self) -> BucketStats;
}

/// When writing into the component bucket, that is done through component arena commands.
/// The commands are bundled up together around the component's type id. The work of a bundle can be splitup into 
/// multithreaded work as well. But the work is non overlaping. Meaning modifications of the entries array 
/// can be safely split up into to murable slices for each thread. But the availableEntries and occupiedEntries
/// need to be safely gourded and accessed by one thread at a time. Suggestion is for each thread to update the 
/// raw memoty of the VecDeque type in one go and then release the mutex right away.
struct Bucket<T>
{
    id: u64,
    entries: Arc<Vec<T>>,
    availableEntries: Mutex<VecDeque<usize>>,
    occupiedEntries: Mutex<VecDeque<usize>>
}

impl<T> fmt::Display for Bucket<T>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result 
    {
        todo!()
    }
}

impl<T> Bucket<T>
{
    fn New(availableEntriesTemplate: Vec<usize>) -> Self 
    {
        let mut entries = Arc::new(Vec::<T>::new());
        entries.reserve(availableEntriesTemplate.len());

        Self {
            id: NEXT_BUCKET_ID.fetch_add(1, Ordering::Relaxed),
            entries: entries,
            availableEntries: Mutex::new(VecDeque::from(availableEntriesTemplate)),
            occupiedEntries: Mutex::nwe(VecDeque::new())
        }
    }

    /// Boundary checks have to have been made before calling this function.
    /// The bucket has to be able to accept this many components
    fn Insert(&mut self, values: Vec<T>) -> Result<Vec<ComponentHandle>, ComponentArenaError>
    {
        let availableEntriesMutexGuard = self.availableEntries
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

        let availableEntryIndexes: Vec<usize> = availableEntriesMutexGuard
        .drain(0..values.len())
        .collect();

        drop(availableEntriesMutexGuard);

        let occupiedEntriesMutexGuard = self.occupiedEntries
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

        occupiedEntriesMutexGuard.extend(availableEntryIndexes);
        drop(occupiedEntriesMutexGuard);

        for i in 0..availableEntryIndexes.len()
        {
            let mut entry = self.entries.get_mut(availableEntryIndexes[i]);
            if entry.is_none()
            {
                return Err(ComponentArenaError::InsertComponentsBadEntryIndex(format!("Insert tried to access entries index {} inside bucket {}", i, self.id)))
            }

            entry
            .unwrap()
            .value.write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .replace(values[i]);


        }




        

        
        
    }

    fn CloneBatch(
        &mut self,
        previous: &[ComponentHandle],
    ) -> Result<Vec<ComponentHandle>, ComponentArenaError> {
        let values = previous
            .iter()
            .map(|handle| {
                let chunk = handle
                    .chunk
                    .AsAny()
                    .downcast_ref::<ComponentChunk<T>>()
                    .ok_or(ComponentArenaError::ComponentTypeMismatch {
                        expected: type_name::<T>(),
                        actual: handle.TypeName(),
                    })?;
                let value = chunk
                    .Entry(handle.entryIndex)
                    .value
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                Ok((
                    handle.componentId,
                    value
                        .as_ref()
                        .cloned()
                        .expect("a component handle always points to an initialized entry"),
                ))
            })
            .collect::<Result<Vec<_>, ComponentArenaError>>()?;
        Ok(self.AllocateBatch(values))
    }

    fn Stats(&self) -> BucketStats {
        let entries = self.entries.iter().flat_map(|chunk| chunk.entries.iter());
        let (gameEntries, readOnlyEntries) = entries.fold((0, 0), |counts, entry| {
            (
                counts.0 + usize::from(entry.metadata.gameReferences.load(Ordering::Acquire) > 0),
                counts.1
                    + usize::from(entry.metadata.readOnlyReferences.load(Ordering::Acquire) > 0),
            )
        });
        BucketStats {
            chunks: self.entries.len(),
            slots: self.entries.len() * self.chunkCapacity,
            gameEntries,
            readOnlyEntries,
        }
    }
}

/// Each component type can have a different bucket size in the arena.
/// Each component type gets a vector that is comprised of rising numbers
/// 0 .. bucketSize. This vector can be used as a template to quickly initialize the
/// [`ComponentBucket::availableEntries`] VectorDeque variable
type EmptyBucketAvailableEntryIndexesTemplate = Vec<usize>;

struct ComponentArenaInner 
{
    buckets: RwLock<HashMap<TypeId, (Vec<dyn BucketTrait>, EmptyBucketAvailableEntryIndexesTemplate)>>,
}

#[derive(Clone)]
pub struct ComponentArena 
{
    inner: Arc<ComponentArenaInner>,
}

impl Default for ComponentArena 
{
    fn default() -> Self {
        Self::New(DEFAULT_COMPONENTS_PER_CHUNK)
    }
}

impl ComponentArena 
{
    pub fn New(chunkCapacity: usize) -> Self 
    {
        assert!(chunkCapacity > 0, "component chunks cannot be empty");
        Self {
            inner: Arc::new(ComponentArenaInner {
                buckets: RwLock::new(HashMap::new()),
            }),
        }
    }

    /// Creates a new array of buckets for the new component type, if it has not been 
    /// registered beforehand
    pub fn RegisterComponentType<T: Component>(&self, bucketSize: Option<usize>) -> bool 
    {
        use std::collections::hash_map::Entry;
        let mut buckets = self
            .inner
            .buckets
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match buckets.entry(TypeId::of::<T>()) 
        {
            Entry::Occupied(_) => false,
            Entry::Vacant(entry) => {
                let mut availableEntriesTemplate: Vec<usize> = (0..bucketSize.unwrap_or(DEFAULT_COMPONENTS_PER_CHUNK)).collect();
                entry.insert((Arc::new(Mutex::new(Box::new(BucketTrait::<T>::New(availableEntriesTemplate.clone())))), availableEntriesTemplate));
                true
            }
        }
    }

    pub(crate) fn Insert<T: Component>(&self) -> ComponentHandle 
    {
        self.RegisterComponentType::<T>();
        self.GetBucket(TypeId::of::<T>())
            .expect("Register creates the typed component bucket")
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .AllocateNewEntry()
            .expect("the component and its typed bucket must agree")
    }

    pub fn Advance(
        &self,
        previous: &ComponentHandle,
        deltaSeconds: f32,
    ) -> Result<ComponentHandle, ComponentArenaError> {
        let current = self.PrepareBatch(std::slice::from_ref(previous))?.remove(0);
        self.UpdatePrepared(&current, previous, deltaSeconds)?;
        Ok(current)
    }

    /// Clones a deterministic arena range in per-type batches. Input handles
    /// should be ordered by type so every typed bucket is locked once per range.
    pub(crate) fn PrepareBatch(
        &self,
        previous: &[ComponentHandle],
    ) -> Result<Vec<ComponentHandle>, ComponentArenaError> {
        for handle in previous {
            self.ValidateArena(handle.chunk.ArenaId())?;
        }

        let mut current = Vec::with_capacity(previous.len());
        let mut start = 0;
        while start < previous.len() {
            let typeId = previous[start].TypeId();
            let mut end = start + 1;
            while end < previous.len() && previous[end].TypeId() == typeId {
                end += 1;
            }
            let bucket =
                self.GetBucket(typeId)
                    .ok_or(ComponentArenaError::ComponentTypeNotRegistered(
                        previous[start].TypeName(),
                    ))?;
            current.extend(
                bucket
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .CloneBatch(&previous[start..end])?,
            );
            start = end;
        }
        Ok(current)
    }

    pub(crate) fn UpdatePrepared(
        &self,
        current: &ComponentHandle,
        previous: &ComponentHandle,
        deltaSeconds: f32,
    ) -> Result<(), ComponentArenaError> {
        self.ValidateArena(current.chunk.ArenaId())?;
        self.ValidateArena(previous.chunk.ArenaId())?;
        if current.TypeId() != previous.TypeId() {
            return Err(ComponentArenaError::ComponentTypeMismatch {
                expected: previous.TypeName(),
                actual: current.TypeName(),
            });
        }
        current.chunk.UpdateFrom(
            current.entryIndex,
            previous.chunk.as_ref(),
            previous.entryIndex,
            deltaSeconds,
        )
    }

    pub(crate) fn UpdatePreparedFromCurrent(
        &self,
        current: &ComponentHandle,
        deltaSeconds: f32,
    ) -> Result<(), ComponentArenaError> {
        self.ValidateArena(current.chunk.ArenaId())?;
        current
            .chunk
            .UpdateFromCurrent(current.entryIndex, deltaSeconds)
    }

    pub fn CloneIntoArena(
        &self,
        source: &ComponentHandle,
    ) -> Result<ComponentHandle, ComponentArenaError> {
        let typeId = source.TypeId();
        let value = source.chunk.CloneValue(source.entryIndex);
        let bucket = match self.GetBucket(typeId) {
            Some(bucket) => bucket,
            None => {
                let mut buckets = self
                    .inner
                    .buckets
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                Arc::clone(buckets.entry(typeId).or_insert_with(|| {
                    Arc::new(Mutex::new(
                        source
                            .chunk
                            .CreateBucket(self.inner.id, self.inner.chunkCapacity),
                    ))
                }))
            }
        };
        bucket
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .AllocateErased(source.componentId, value)
    }

    pub fn SameArena(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    pub fn Stats(&self) -> ComponentArenaStats {
        let buckets = self
            .inner
            .buckets
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let totals = buckets
            .values()
            .map(|bucket| {
                bucket
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .Stats()
            })
            .fold(BucketStats::default(), |mut total, bucket| {
                total.chunks += bucket.chunks;
                total.slots += bucket.slots;
                total.gameEntries += bucket.gameEntries;
                total.readOnlyEntries += bucket.readOnlyEntries;
                total
            });
        ComponentArenaStats {
            registeredTypes: buckets.len(),
            chunks: totals.chunks,
            slots: totals.slots,
            gameEntries: totals.gameEntries,
            readOnlyEntries: totals.readOnlyEntries,
        }
    }

    fn GetBucket(&self, typeId: TypeId) -> Option<SharedBucket> 
    {
        self.inner
            .buckets
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&typeId)
            .cloned()
    }

    fn ValidateArena(&self, arenaId: u64) -> Result<(), ComponentArenaError> {
        if self.inner.id == arenaId {
            Ok(())
        } else {
            Err(ComponentArenaError::HandleBelongsToAnotherArena)
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ComponentArenaStats {
    pub registeredTypes: usize,
    pub chunks: usize,
    pub slots: usize,
    pub gameEntries: usize,
    pub readOnlyEntries: usize,
}

pub struct ComponentHandle<T: Component>
{
    value: Arc<T>,
    arena: Arc<ComponentArena>,
    componentTypeId: TypeId,
    entryIndex: usize,
}

impl<T: Component> ComponentHandle<T> 
{
    pub fn ID(&self) -> ComponentId {
        self.componentId
    }

    pub fn SlotIndex(&self) -> usize {
        self.chunk.Metadata(self.entryIndex).slotIndex
    }

    pub fn TypeId(&self) -> TypeId {
        self.chunk.TypeId()
    }

    pub fn TypeName(&self) -> &'static str {
        self.chunk.TypeName()
    }

    pub fn Name(&self) -> Result<&'static str, ComponentArenaError> {
        Ok(self.chunk.ComponentName(self.entryIndex))
    }

    pub fn Read<T: Component>(&self) -> Result<ComponentRef<'_, T>, ComponentArenaError> {
        self.ValidateType::<T>()?;
        let chunk = self
            .chunk
            .AsAny()
            .downcast_ref::<ComponentChunk<T>>()
            .expect("the type id and typed component chunk must agree");
        let value = chunk
            .Entry(self.entryIndex)
            .value
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(ComponentRef {
            value,
            marker: PhantomData,
        })
    }

    pub(crate) fn Write<T: Component>(&self) -> Result<ComponentMut<'_, T>, ComponentArenaError> {
        self.ValidateType::<T>()?;
        let chunk = self
            .chunk
            .AsAny()
            .downcast_ref::<ComponentChunk<T>>()
            .expect("the type id and typed component chunk must agree");
        let entry = chunk.Entry(self.entryIndex);
        let value = entry
            .value
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if entry.metadata.readOnlyReferences.load(Ordering::Acquire) != 0 {
            return Err(ComponentArenaError::ComponentIsReadOnly);
        }
        Ok(ComponentMut {
            value,
            marker: PhantomData,
        })
    }

    pub fn ReadOnly(&self) -> Result<ReadOnlyComponentHandle, ComponentArenaError> {
        ReadOnlyComponentHandle::FromGameHandle(self)
    }

    fn ValidateType<T: Component>(&self) -> Result<(), ComponentArenaError> {
        if self.TypeId() == TypeId::of::<T>() {
            Ok(())
        } else {
            Err(ComponentArenaError::ComponentTypeMismatch {
                expected: type_name::<T>(),
                actual: self.TypeName(),
            })
        }
    }
}

impl Clone for ComponentHandle {
    fn clone(&self) -> Self {
        self.chunk
            .Metadata(self.entryIndex)
            .gameReferences
            .fetch_add(1, Ordering::AcqRel);
        Self {
            componentId: self.componentId,
            chunk: Arc::clone(&self.chunk),
            entryIndex: self.entryIndex,
        }
    }
}

impl Drop for ComponentHandle {
    fn drop(&mut self) {
        let previous = self
            .chunk
            .Metadata(self.entryIndex)
            .gameReferences
            .fetch_sub(1, Ordering::AcqRel);
        debug_assert!(previous > 0, "component handle reference count underflow");
    }
}

impl fmt::Debug for ComponentHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ComponentHandle")
            .field("componentId", &self.componentId)
            .field("typeName", &self.TypeName())
            .field("slotIndex", &self.SlotIndex())
            .finish()
    }
}

impl PartialEq for ComponentHandle {
    fn eq(&self, other: &Self) -> bool {
        self.componentId == other.componentId
    }
}

impl Eq for ComponentHandle {}

pub struct ReadOnlyComponentHandle {
    componentId: ComponentId,
    chunk: Arc<dyn ErasedComponentChunk>,
    entryIndex: usize,
}

impl ReadOnlyComponentHandle {
    fn FromGameHandle(handle: &ComponentHandle) -> Result<Self, ComponentArenaError> {
        handle.chunk.PinReadOnly(handle.entryIndex);
        Ok(Self {
            componentId: handle.componentId,
            chunk: Arc::clone(&handle.chunk),
            entryIndex: handle.entryIndex,
        })
    }

    pub fn ID(&self) -> ComponentId {
        self.componentId
    }

    pub fn SlotIndex(&self) -> usize {
        self.chunk.Metadata(self.entryIndex).slotIndex
    }

    pub fn TypeId(&self) -> TypeId {
        self.chunk.TypeId()
    }

    pub fn TypeName(&self) -> &'static str {
        self.chunk.TypeName()
    }

    pub fn Name(&self) -> Result<&'static str, ComponentArenaError> {
        Ok(self.chunk.ComponentName(self.entryIndex))
    }

    pub fn Read<T: Component>(&self) -> Result<ComponentRef<'_, T>, ComponentArenaError> {
        self.ValidateType::<T>()?;
        let chunk = self
            .chunk
            .AsAny()
            .downcast_ref::<ComponentChunk<T>>()
            .expect("the type id and typed component chunk must agree");
        let value = chunk
            .Entry(self.entryIndex)
            .value
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(ComponentRef {
            value,
            marker: PhantomData,
        })
    }

    fn ValidateType<T: Component>(&self) -> Result<(), ComponentArenaError> {
        if self.TypeId() == TypeId::of::<T>() {
            Ok(())
        } else {
            Err(ComponentArenaError::ComponentTypeMismatch {
                expected: type_name::<T>(),
                actual: self.TypeName(),
            })
        }
    }
}

impl Clone for ReadOnlyComponentHandle {
    fn clone(&self) -> Self {
        self.chunk.PinReadOnly(self.entryIndex);
        Self {
            componentId: self.componentId,
            chunk: Arc::clone(&self.chunk),
            entryIndex: self.entryIndex,
        }
    }
}

impl Drop for ReadOnlyComponentHandle {
    fn drop(&mut self) {
        let previous = self
            .chunk
            .Metadata(self.entryIndex)
            .readOnlyReferences
            .fetch_sub(1, Ordering::AcqRel);
        debug_assert!(previous > 0, "read-only handle reference count underflow");
    }
}

impl fmt::Debug for ReadOnlyComponentHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReadOnlyComponentHandle")
            .field("componentId", &self.componentId)
            .field("typeName", &self.TypeName())
            .field("slotIndex", &self.SlotIndex())
            .finish()
    }
}

pub struct ComponentRef<'a, T: Component> {
    value: RwLockReadGuard<'a, Option<T>>,
    marker: PhantomData<&'a T>,
}

impl<T: Component> Deref for ComponentRef<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        self.value
            .as_ref()
            .expect("a component read guard always contains a value")
    }
}

pub struct ComponentMut<'a, T: Component> {
    value: RwLockWriteGuard<'a, Option<T>>,
    marker: PhantomData<&'a mut T>,
}

impl<T: Component> Deref for ComponentMut<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        self.value
            .as_ref()
            .expect("a component write guard always contains a value")
    }
}

impl<T: Component> DerefMut for ComponentMut<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.value
            .as_mut()
            .expect("a component write guard always contains a value")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct Counter(u32);

    impl Component for Counter {
        fn Update(&mut self, previousFrame: &Self, _deltaSeconds: f32) {
            self.0 = previousFrame.0 + 1;
        }

        fn Name(&self) -> &'static str {
            "Counter"
        }
    }

    #[derive(Clone)]
    struct OwnedData {
        name: String,
        values: Vec<u32>,
    }

    impl Component for OwnedData {
        fn Name(&self) -> &'static str {
            "OwnedData"
        }
    }

    #[test]
    fn ArenaClonesTypedBatchesAndRetainsLogicalIds() {
        let arena = ComponentArena::New(2);
        let first = arena.Insert(Counter(1));
        let second = arena.Insert(Counter(10));
        let next = arena
            .PrepareBatch(&[first.clone(), second.clone()])
            .unwrap();

        assert_eq!(next[0].ID(), first.ID());
        assert_eq!(next[1].ID(), second.ID());
        arena.UpdatePrepared(&next[0], &first, 0.016).unwrap();
        arena.UpdatePrepared(&next[1], &second, 0.016).unwrap();
        assert_eq!(next[0].Read::<Counter>().unwrap().0, 2);
        assert_eq!(next[1].Read::<Counter>().unwrap().0, 11);
    }

    #[test]
    fn ReadOnlyPinRejectsWritesUntilEveryCloneIsDropped() {
        let arena = ComponentArena::default();
        let handle = arena.Insert(Counter(4));
        let readOnlyHandle = handle.ReadOnly().unwrap();
        let secondReader = readOnlyHandle.clone();
        assert_eq!(arena.Stats().readOnlyEntries, 1);
        assert!(matches!(
            handle.Write::<Counter>(),
            Err(ComponentArenaError::ComponentIsReadOnly)
        ));

        drop(readOnlyHandle);
        drop(secondReader);
        assert_eq!(arena.Stats().readOnlyEntries, 0);
        handle.Write::<Counter>().unwrap().0 = 9;
        assert_eq!(handle.Read::<Counter>().unwrap().0, 9);
    }

    #[test]
    fn BatchedPreparationUsesCloneForOwnedUserData() {
        let arena = ComponentArena::New(4);
        let previous = arena.Insert(OwnedData {
            name: "component".to_string(),
            values: vec![1, 2, 3],
        });
        let current = arena.PrepareBatch(std::slice::from_ref(&previous)).unwrap();
        let value = current[0].Read::<OwnedData>().unwrap();
        assert_eq!(value.name, "component");
        assert_eq!(value.values, [1, 2, 3]);
    }

    #[test]
    fn RegistrationMacroCanDeclareTypesAtStartup() {
        let arena = ComponentArena::default();
        crate::register_component!(arena, Counter);
        assert_eq!(arena.Stats().registeredTypes, 1);
    }
}
