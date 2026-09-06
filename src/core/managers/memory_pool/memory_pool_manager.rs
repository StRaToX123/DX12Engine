use std::{
    any::{Any, TypeId, type_name}, cell::UnsafeCell, collections::{BTreeMap, HashMap}, fmt, marker::PhantomData, ops::Bound::{Included, Unbounded}, sync::{
        Arc, OnceLock, RwLock, RwLockReadGuard, atomic::AtomicU64,
    },
};

use btreemultimap::BTreeMultiMap;

pub const DEFAULT_NUMBER_OF_ENTRIES_PER_BUCKET: usize = 64;
static NEXT_BUCKET_ID: AtomicU64 = AtomicU64::new(1);


#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MemoryPoolManagerError 
{
    TypeAlreadyExists(String),
    CouldNotFindBucketByTypeId(String),
    CouldNotFindBucketByIndex(String),
    CouldNotCastBucketToType(String),
    CouldNotFindEntryByIndex(String),
}

impl fmt::Display for MemoryPoolManagerError 
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result 
    {
        match self {
            Self::TypeAlreadyExists(name) => {
                write!(formatter, "the object already contains component type '{name}'")
            }
            Self::CouldNotFindBucketByTypeId(name) => {
                write!(formatter, "could not find bucket by type id '{name}'")
            }
            Self::CouldNotFindBucketByIndex(name) => {
                write!(formatter, "could not find bucket by index '{name}'")
            }
            Self::CouldNotCastBucketToType(name) => {
                write!(formatter, "could not cast bucket to type '{name}'")
            }
            Self::CouldNotFindEntryByIndex(name) => {
                write!(formatter, "could not find entry by index '{name}'")
            }
        }
    }
}



/// Writing into the bucket is done through memory pool commands.
/// The commands are bundled up together around the same entry into a command bundle. One thread performs each command inside a bundle,
/// if a command task it too big, then one command can be split amongst multiple bundles (as independant non overlaping work),
/// with each of those bundles being given to a differnt thread. Meaning modifications of the entries array 
/// can be safely split up into to mutable slices for each thread. So no reason to guard the values array. 
struct Bucket<T>
{
    entries: Vec<UnsafeCell<Option<T>>>,
}

// The scheduler guarantees that during an update phase each entry is written by at most one thread
// and never read while written, so a `Bucket` may be shared across threads even though its entries
// are interior-mutable. This is the invariant `UpdateContext::GetMut` relies on.
unsafe impl<T: Send + Sync> Sync for Bucket<T> {}

impl<T: 'static> Bucket<T>
{
    fn New(bucketSize: usize) -> Self 
    {
        let mut entries = Vec::with_capacity(bucketSize);
        entries.resize_with(bucketSize, || UnsafeCell::new(None));
        Self {
            entries: entries
        }
    }
}

/// Each component type can have a different bucket size in the arena.
/// Each component type gets a vector that is comprised of rising numbers
type NumberOfAvailableEntriesPerBucket = usize;
type ContinuousFreeEntriesLength = usize;
type ContinuousFreeEntriesBucketIndex = usize;
type ContinuousFreeEntriesStartingIndex = usize;

struct MemoryPoolManagerInner 
{
    typeIdMap: RwLock<HashMap<TypeId, Vec<Box<dyn Any + Send + Sync>>>>,
    // For allocation: length -> list of (bucket, start)
    continuesFreeEntriesByLength: RwLock<BTreeMultiMap<ContinuousFreeEntriesLength, (ContinuousFreeEntriesBucketIndex, ContinuousFreeEntriesStartingIndex)>>,
    // For coalescing: (bucket, start) -> length
    continuesFreeEntriesByPosition: RwLock<BTreeMap<(ContinuousFreeEntriesBucketIndex, ContinuousFreeEntriesStartingIndex), ContinuousFreeEntriesLength>>
}


#[derive(Clone)]
pub struct MemoryPoolManager
{
    inner: Arc<MemoryPoolManagerInner>,
}

impl MemoryPoolManager 
{
    pub fn Instance() -> &'static Self 
    {
        static MANAGER: OnceLock<MemoryPoolManager> = OnceLock::new();
        MANAGER.get_or_init(|| {
            MemoryPoolManager {
                inner: Arc::new(MemoryPoolManagerInner {
                    typeIdMap: RwLock::new(HashMap::<TypeId, Vec<Box<dyn Any + Send + Sync>>>::new()),
                    continuesFreeEntriesByLength: RwLock::new(BTreeMultiMap::<ContinuousFreeEntriesLength, (ContinuousFreeEntriesBucketIndex, ContinuousFreeEntriesStartingIndex)>::new()),
                    continuesFreeEntriesByPosition: RwLock::new(BTreeMap::<(ContinuousFreeEntriesBucketIndex, ContinuousFreeEntriesStartingIndex), ContinuousFreeEntriesLength>::new())
                })
            }
        })
    }

    /// Creates a new array of buckets for the new type, if it has not been registered beforehand
    pub(crate) fn RegisterType<T: 'static + Send + Sync>(&self, bucketSize: Option<usize>) -> Result<(), MemoryPoolManagerError> 
    {
        use std::collections::hash_map::Entry;
        let mut buckets = self
            .inner
            .typeIdMap
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        
        match buckets.entry(TypeId::of::<T>()) 
        {
            Entry::Occupied(_) => Err(MemoryPoolManagerError::TypeAlreadyExists(format!("Type {} is already registered in the memory pool manager", type_name::<T>()))),
            Entry::Vacant(hashMapEntry) => {
                let bucket = Bucket::<T>::New(
                    bucketSize.unwrap_or(DEFAULT_NUMBER_OF_ENTRIES_PER_BUCKET),
                );

                hashMapEntry.insert(vec!(Box::new(bucket) as Box<dyn Any + Send + Sync>));
                Ok(self)
            }
        }.and_then(|selfRef| {
            let bucketCapacity = bucketSize.unwrap_or(DEFAULT_NUMBER_OF_ENTRIES_PER_BUCKET);
            selfRef.inner.continuesFreeEntriesByLength
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(bucketCapacity, (0, 0));

            selfRef.inner.continuesFreeEntriesByPosition
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert((0, 0), bucketCapacity);
            Ok(())
        })
    }

    /// This function expects that there are enough entries in the memory pool manager to accommodate all the values being inserted.
    /// In order to guarantee this, this function is only called via commands that execute on the game thread manager.
    /// These commands are accumulated and split up into multiple non overlapping bundles before being executed on game threads.
    /// The accumulation process also generates a new command that will allocate this space, it is generated during the Finalize method 
    /// of the game thread command, that one will be executed before the insertion and it will allocate the missing entries in the memory pool manager.
    pub(crate) fn Insert<T: 'static>(&self, values: Vec<T>) -> Result<Vec<EntryHandle<T>>, MemoryPoolManagerError> 
    {
        let mut bTreeByLengthWriteGuard = self.inner.continuesFreeEntriesByLength
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

        let mut bTreeByPositionWriteGuard = self.inner.continuesFreeEntriesByPosition
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

        // Create a local array of all the buckets and indexes that this function call will be writing to.
        // Then let go of the write lock on the continuesFreeEntries bTreeMap so that other threads can continue to insert into the memory pool manager.
        // We will always prioritize writing all the entries in at once. So the first look up in the tree is from values.len() to the end of the tree (larger numbers).
        // So in practise if for example we need to insert 10 entries, but have a bucket with 20 free entries, we will use that bucket and write all 10 entries into it.
        // Only if we can't write all the entries at once, will we look for buckets with smaller free entry counts.
        // We always end up with an iterator, and iterate untill all the entries have been written, this is to not have two code paths for the same logic (one where we 
        // write eveything at once vs writing multiple times into continuous entries of smaller size).
        let mut writePlan: Vec<(usize, usize, usize)> = Vec::new();          // (bucketIndex, startIndex, count)
        let mut consumed: Vec<(usize, (usize, usize), usize)> = Vec::new();  // (oldLen, (bucket, start), taken)
        let mut remaining = values.len();

        // Phase 1: read-only pass, copies data out; borrow ends at block close
        {
            let mut upper = bTreeByLengthWriteGuard
                .range((Included(values.len()), Unbounded))
                .peekable();

            let iter: Box<dyn Iterator<Item = (&usize, &(usize, usize))>> = if upper.peek().is_some()
            {
                Box::new(upper)
            } 
            else 
            {
                Box::new(bTreeByLengthWriteGuard.range((Unbounded, Included(values.len()))).rev())
            };

            for (&length, &(bucketIndex, startIndex)) in iter 
            {
                if remaining == 0 { break; }
                let take = remaining.min(length);
                writePlan.push((bucketIndex, startIndex, take));
                consumed.push((length, (bucketIndex, startIndex), take));
                remaining -= take;
            }
        } // immutable borrow from `range` dropped here, guard now free to mutate

        // Phase 2: apply the mutations now that nothing borrows the tree
        for (oldLen, pair, taken) in consumed 
        {
            // Drop the consumed region from both indices.
            Self::RemoveFromBTreeContinuesFreeEntriesByLength(&mut bTreeByLengthWriteGuard, oldLen, pair);
            bTreeByPositionWriteGuard.remove(&pair);

            // If the region was only partially used, re-insert the shrunken remainder.
            let leftover = oldLen - taken;
            if leftover > 0 
            {
                let (bucketIndex, startIndex) = pair;
                bTreeByLengthWriteGuard.insert(leftover, (bucketIndex, startIndex + taken));
                bTreeByPositionWriteGuard.insert((bucketIndex, startIndex + taken), leftover);
            }
        }

        drop(bTreeByLengthWriteGuard); // Explicitly drop the free-list locks before we touch the buckets.
        drop(bTreeByPositionWriteGuard);

        let mut handles = Vec::with_capacity(values.len());
        let typeIdMapReadGuard = self.inner.typeIdMap
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let buckets = typeIdMapReadGuard
            .get(&TypeId::of::<T>())
            .ok_or(MemoryPoolManagerError::CouldNotFindBucketByTypeId(type_name::<T>().to_string()))?;

        // Consume `values` by move so each T is placed into a bucket without cloning.
        let mut valuesIter = values.into_iter();
        for (bucketIndex, startIndex, count) in writePlan
        {
            let bucket = buckets
                .get(bucketIndex)
                .ok_or(MemoryPoolManagerError::CouldNotFindBucketByIndex(bucketIndex.to_string()))?
                .downcast_ref::<Bucket<T>>()
                .ok_or(MemoryPoolManagerError::CouldNotCastBucketToType(type_name::<T>().to_string()))?;

            for i in 0..count 
            {
                let entryIndex = startIndex + i;
                let value = valuesIter.next().unwrap();
                let cell = bucket.entries
                    .get(entryIndex)
                    .ok_or(MemoryPoolManagerError::CouldNotFindEntryByIndex(entryIndex.to_string()))?;
                // SAFETY: the free-list reservation above hands this call an exclusive, disjoint set
                // of entries, so no other thread reads or writes this slot; a shared `&Bucket` is
                // enough to fill disjoint entries from many threads at once.
                unsafe { *cell.get() = Some(value); }
                handles.push(EntryHandle { 
                    poolTypeId: TypeId::of::<T>(), 
                    bucketIndex, 
                    entryIndex, 
                    _phantomData: PhantomData::<T>::default() 
                });
            }
        }

        Ok(handles)

    }

    /// Removes a single `(bucketIndex, startIndex)` region from the length indexed continuesFreeEntriesByLength,
    /// dropping the length key entirely once its last region is gone.
    fn RemoveFromBTreeContinuesFreeEntriesByLength(
        byLength: &mut BTreeMultiMap<ContinuousFreeEntriesLength, (ContinuousFreeEntriesBucketIndex, ContinuousFreeEntriesStartingIndex)>,
        length: ContinuousFreeEntriesLength,
        position: (ContinuousFreeEntriesBucketIndex, ContinuousFreeEntriesStartingIndex),
    )
    {
        if let Some(regions) = byLength.get_vec_mut(&length)
        {
            if let Some(index) = regions.iter().position(|&candidate| candidate == position)
            {
                regions.remove(index);
            }

            if regions.is_empty()
            {
                byLength.remove(&length);
            }
        }
    }

    /// Marks every entry referenced by `entryHandles` as free, coalescing each freed
    /// slot with any directly neighbouring free region in the same bucket so both
    /// bTrees continuesFreeEntriesByLength and continuesFreeEntriesByPosition always describe maximal continuous runs.
    pub(crate) fn Remove<T: 'static>(&self, entryHandles: &Vec<EntryHandle<T>>) -> Result<(), MemoryPoolManagerError>
    {
        if entryHandles.is_empty()
        {
            return Ok(());
        }

        // Collapse the handles into sorted, maximal continuous runs so each run costs a
        // single neighbour merge instead of one merge per handle. `dedup` also guards
        // against the same slot appearing twice in one batch
        let mut sortedPositions: Vec<(usize, usize)> = entryHandles
            .iter()
            .map(|entryHandle| (entryHandle.bucketIndex, entryHandle.entryIndex))
            .collect();
        sortedPositions.sort_unstable();
        sortedPositions.dedup();

        let mut runs: Vec<(usize, usize, usize)> = Vec::new(); // (bucketIndex, freedStart, freedEnd)
        for (bucketIndex, entryIndex) in sortedPositions
        {
            match runs.last_mut()
            {
                Some((runBucket, _, runEnd)) if *runBucket == bucketIndex && *runEnd == entryIndex =>
                {
                    *runEnd = entryIndex + 1;
                }
                _ =>
                {
                    runs.push((bucketIndex, entryIndex, entryIndex + 1));
                }
            }
        }

        let mut bTreeByLengthWriteGuard = self.inner.continuesFreeEntriesByLength
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

        let mut bTreeByPositionWriteGuard = self.inner.continuesFreeEntriesByPosition
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

        for (bucketIndex, mut freedStart, mut freedEnd) in runs
        {
            // Left neighbour: closest region before the freed slot that ends exactly where it begins.
            let leftNeighbour = bTreeByPositionWriteGuard
                .range(..(bucketIndex, freedStart))
                .next_back()
                .filter(|&(&(neighbourBucket, neighbourStart), &neighbourLength)| {
                    neighbourBucket == bucketIndex && neighbourStart + neighbourLength == freedStart
                })
                .map(|(&position, &length)| (position, length));

            if let Some(((_, neighbourStart), neighbourLength)) = leftNeighbour
            {
                bTreeByPositionWriteGuard.remove(&(bucketIndex, neighbourStart));
                Self::RemoveFromBTreeContinuesFreeEntriesByLength(&mut bTreeByLengthWriteGuard, neighbourLength, (bucketIndex, neighbourStart));
                freedStart = neighbourStart;
            }

            // Right neighbour: region that starts exactly where the freed slot ends.
            let rightNeighbour = bTreeByPositionWriteGuard
                .range((bucketIndex, freedEnd)..)
                .next()
                .filter(|&(&(neighbourBucket, neighbourStart), _)| {
                    neighbourBucket == bucketIndex && neighbourStart == freedEnd
                })
                .map(|(&position, &length)| (position, length));

            if let Some(((_, neighbourStart), neighbourLength)) = rightNeighbour
            {
                bTreeByPositionWriteGuard.remove(&(bucketIndex, neighbourStart));
                Self::RemoveFromBTreeContinuesFreeEntriesByLength(&mut bTreeByLengthWriteGuard, neighbourLength, (bucketIndex, neighbourStart));
                freedEnd = neighbourStart + neighbourLength;
            }

            let mergedLength = freedEnd - freedStart;
            bTreeByLengthWriteGuard.insert(mergedLength, (bucketIndex, freedStart));
            bTreeByPositionWriteGuard.insert((bucketIndex, freedStart), mergedLength);
        }

        Ok(())
    }

    /// Opens a view over the pool for one update phase. The returned [`UpdateContext`] holds only a
    /// shared read lock on the map — uncontended, since no allocation happens during the loop — yet
    /// it hands out both `&T` and `&mut T` because the entries are interior-mutable. Disjointness of
    /// the mutable accesses is guaranteed by the scheduler, not by the lock. Every reference it
    /// produces is bounded by the context, and therefore by the update call.
    pub fn BeginUpdate(&self) -> UpdateContext<'_>
    {
        UpdateContext {
            storage: self.inner.typeIdMap
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        }
    }

    

    /// Should be called once per frame.
    /// Generates commands that upkeeps the manager.
    /// Automatically writes them to the game thread manager
    pub(crate) fn Update(&self)
    {

    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct EntryHandle<T>
{
    poolTypeId: TypeId,
    bucketIndex: usize,
    entryIndex: usize,
    _phantomData: PhantomData<T>,
}

impl<T: 'static> EntryHandle<T>
{
    pub(crate) fn New(poolTypeId: TypeId, bucketIndex: usize, entryIndex: usize) -> Self
    {
        Self {
            poolTypeId: poolTypeId,
            bucketIndex: bucketIndex,
            entryIndex: entryIndex,
            _phantomData: PhantomData::<T>,
        }
    }

    pub fn Get<'a>(&self, context: &'a UpdateContext<'_>) -> Option<&'a T>
    {
        context.Get(self)
    }

    /// # Safety contract
    /// The scheduler must guarantee this entry is the caller's own current-frame entry, written by
    /// no other thread and read by no other thread for the duration of the returned borrow.
    pub fn GetMut<'a>(&self, context: &'a UpdateContext<'_>) -> Option<&'a mut T>
    {
        context.GetMut(self)
    }
}

impl<T> fmt::Debug for EntryHandle<T> 
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result 
    {
        formatter
            .debug_struct("EntryHandle")
            .field("poolTypeId", &self.poolTypeId)
            .field("bucketIndex", &self.bucketIndex)
            .field("entryIndex", &self.entryIndex)
            .finish()
    }
}

/// A view over the memory pool for the duration of one update phase.
///
/// It does **not** own the entries — those live in the [`MemoryPoolManager`] singleton. It holds
/// only a shared read lock on the map (uncontended, since nothing allocates during the loop), and
/// that guard bounds every reference it produces: `Get`/`GetMut` return references tied to `&'a
/// self`, so none can escape the update call. Because entries are interior-mutable, `GetMut` takes
/// `&self`, letting many threads mutate **disjoint** entries through one shared context with no
/// synchronization — disjointness is the scheduler's responsibility, not the lock's.
pub struct UpdateContext<'frame>
{
    storage: RwLockReadGuard<'frame, HashMap<TypeId, Vec<Box<dyn Any + Send + Sync>>>>,
}

impl<'frame> UpdateContext<'frame>
{
    /// Reads a previous-frame entry. Shared, so any number of threads may call this concurrently.
    pub fn Get<'a, T: 'static>(&'a self, entryHandle: &EntryHandle<T>) -> Option<&'a T>
    {
        let cell = self.storage
            .get(&entryHandle.poolTypeId)?
            .get(entryHandle.bucketIndex)?
            .downcast_ref::<Bucket<T>>()?
            .entries
            .get(entryHandle.entryIndex)?;

        // SAFETY: the scheduler guarantees no thread writes this entry while it is read this frame,
        // so the shared `&T` cannot alias a live `&mut T`.
        unsafe { (*cell.get()).as_ref() }
    }

    /// Mutably accesses the caller's own current-frame entry. Takes `&self` (not `&mut self`) so
    /// disjoint entries can be written from different threads through one shared context.
    ///
    /// # Safety contract
    /// The scheduler must guarantee this entry is written by exactly one thread and is neither read
    /// nor written by any other thread for the duration of the returned borrow.
    pub fn GetMut<'a, T: 'static>(&'a self, entryHandle: &EntryHandle<T>) -> Option<&'a mut T>
    {
        let cell = self.storage
            .get(&entryHandle.poolTypeId)?
            .get(entryHandle.bucketIndex)?
            .downcast_ref::<Bucket<T>>()?
            .entries
            .get(entryHandle.entryIndex)?;

        // SAFETY: the scheduler guarantees exclusive access to this entry (see contract above), so
        // producing `&mut T` from the shared context does not create an aliasing violation.
        unsafe { (*cell.get()).as_mut() }
    }
}
