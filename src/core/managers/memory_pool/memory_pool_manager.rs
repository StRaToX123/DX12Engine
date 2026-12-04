use core::task;
use std::{
    any::{Any, TypeId, type_name}, cell::{RefCell, UnsafeCell}, collections::{BTreeMap, BTreeSet, HashMap, HashSet}, fmt, hash::Hash, marker::PhantomData, ops::Bound::{Excluded, Included, Unbounded}, rc::Rc, sync::{
        Arc, OnceLock, RwLock, RwLockReadGuard, atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

use btreemultimap::BTreeMultiMap;
use windows::Win32::Foundation::ERROR_CLUSTER_OWNER_NOT_IN_PREFLIST;

use crate::core::{managers::threading::{ThreadIndex, ThreadManager}, memory_pool::memory_pool_manager};


#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MemoryPoolManagerError 
{
    TypeAlreadyExists(String),
    TypeNotRegistered(String),
    CouldNotFindBucketByTypeId(String),
    CouldNotFindBucketByIndex(String),
    CouldNotCastBucketToType(String),
    CouldNotFindEntryByIndex(String),
    MultiThreadSplitsCouldNotFindByThreadIndex(String),
    MultiThreadSplitsCouldNotFindItem(String)
}

// impl fmt::Display for MemoryPoolManagerError 
// {
//     fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result 
//     {
//         match self {
//             Self::TypeAlreadyExists(name) => {
//                 write!(formatter, "the object already contains component type '{name}'")
//             }
//             Self::TypeNotRegistered(name) => {
//                 write!(formatter, "type '{name}' is not registered in the memory pool manager")
//             }
//             Self::CouldNotFindBucketByTypeId(name) => {
//                 write!(formatter, "could not find bucket by type id '{name}'")
//             }
//             Self::CouldNotFindBucketByIndex(name) => {
//                 write!(formatter, "could not find bucket by index '{name}'")
//             }
//             Self::CouldNotCastBucketToType(name) => {
//                 write!(formatter, "could not cast bucket to type '{name}'")
//             }
//             Self::CouldNotFindEntryByIndex(name) => {
//                 write!(formatter, "could not find entry by index '{name}'")
//             }
//             MemoryPoolManagerError::TypeAlreadyExists(_) => todo!(),
//             MemoryPoolManagerError::TypeNotRegistered(_) => todo!(),
//             MemoryPoolManagerError::CouldNotFindBucketByTypeId(_) => todo!(),
//             MemoryPoolManagerError::CouldNotFindBucketByIndex(_) => todo!(),
//             MemoryPoolManagerError::CouldNotCastBucketToType(_) => todo!(),
//             MemoryPoolManagerError::CouldNotFindEntryByIndex(_) => todo!(),
//             MemoryPoolManagerError::MultiThreadSplitsCouldNotFindByThreadIndex(_) => todo!(),
//         }
//     }
// }

type ContinuousFreeEntriesHashMapKey = usize;
static NEXT_UNIQUE_OCCUPIED_ENTRIES_UNIQUE_ID: AtomicUsize = AtomicUsize::new(1);
type Length = usize;
type BucketIndex = usize;
type StartingIndex = usize;
#[cfg(target_pointer_width = "64")]
type MyFloat = f64;
#[cfg(target_pointer_width = "32")]
type MyFloat = f32;
type Weight = usize;

pub trait Splittable
{
    fn Split(&mut self, weight: Weight) -> Self;
}

// Refers to an original entry being inserted into a MultiThreadSplits. Each entry can be broken up into smaller pieces, served to different splits/threads. 
//The ReverseMappingGroupKey is the original entry, and the ReverseMappingEntryKey is the key for each of the smaller pieces that have been split up from the original entry.
type ReverseMappingGroupKey<T> = T;
type ReverseMappingEntryKey = usize;


/// Splits up the items given to this container into groups equal to the number of worker threads available to the ThreadManager.
/// The items have to be impl Ord, so that this container can make keep the weights of all the different thread groups as close 
/// to each other as possible in order to balance the workload across threads.
pub struct MultithreadSplits<T: 'static + Splittable + Default + Clone + Eq + Ord + Hash + Send + Sync>
{
    perThreadSplit: Vec<BTreeMap<Weight, HashMap<(ReverseMappingGroupKey<T>, ReverseMappingEntryKey), T>>>,
    reverseMapping: BTreeMap<ReverseMappingGroupKey<T>, HashMap<ReverseMappingEntryKey, (ThreadIndex, Weight)>>,
    totalWeightPerThreadSplit: BTreeMap<Weight, ThreadIndex>,
    totalWeight: Weight,
    nextAvailableReverseMappingEntryKey: ReverseMappingEntryKey
}

impl<T: 'static + Splittable + Default + Clone + Eq + Ord + Hash + Send + Sync> MultithreadSplits<T>
{
    pub fn New() -> Self 
    {
        Self {
            perThreadSplit: (0..ThreadManager::Instance().GetNumberOfWorkerThreads()).map(|_| BTreeMap::new()).collect(),
            reverseMapping: BTreeMap::new(),
            totalWeightPerThreadSplit: BTreeMap::from((0..ThreadManager::Instance().GetNumberOfWorkerThreads()).map(|threadIndex| (0 as Weight, threadIndex)).collect()),
            totalWeight: 0,
            nextAvailableReverseMappingEntryKey: 0
        }
    }

    pub fn Remove(&mut self, item: T) -> Result<(), MemoryPoolManagerError>
    {
        let reverseMappingHashMap = self.reverseMapping.remove(&item)
            .ok_or(MemoryPoolManagerError::MultiThreadSplitsCouldNotFindItem(format!("Item {:?} not found", item)))?;

        for (reverseMappingEntryKey, (threadIndex, weight)) in reverseMappingHashMap
        {
            self.perThreadSplit.get_mut(threadIndex)
                .ok_or(MemoryPoolManagerError::MultiThreadSplitsCouldNotFindByThreadIndex(format!("Thread index {} not found", threadIndex)))
                .unwrap()
                .entry(weight)
                .and_modify(|items| {
                    items.remove(&(item, reverseMappingEntryKey));
                });
        }
        
        Ok(()) 
    }

    pub fn Insert(&mut self, 
        item: T,
        weight: Weight)
    {
        let mut threadSplitWithSmallestWeight = self.totalWeightPerThreadSplit.first_entry().unwrap();
        self.perThreadSplit.get_mut(*threadSplitWithSmallestWeight.get())
                .unwrap()
                .entry(weight)
                .or_insert_with(HashMap::new)
                .insert((item.clone(), self.nextAvailableReverseMappingEntryKey), item);

        self.totalWeight += weight;
        self.reverseMapping.entry(item)
            .or_insert_with(HashMap::new)
            .insert(self.nextAvailableReverseMappingEntryKey, (*threadSplitWithSmallestWeight.get(), weight));

        self.nextAvailableReverseMappingEntryKey += 1;
        let (threadSplitTotalWeight, threadIndex) = threadSplitWithSmallestWeight.remove_entry();
        self.totalWeightPerThreadSplit.insert(threadSplitTotalWeight + weight, threadIndex);
    }

    pub fn BalanceOutWeights(&mut self) -> Result<(), MemoryPoolManagerError>
    {
        //let mut newTotalWeightPerThreadSplit: BTreeMap<Weight, ThreadIndex> = BTreeMap::new();
        let targetWeightDistribution: Vec<Weight> = (0..self.totalWeight % self.perThreadSplit.len()).zip(self.totalWeightPerThreadSplit.iter().rev())
            .map(|(_, (_, threadIndex))| {
                let newTargetWeight = (self.totalWeight / self.perThreadSplit.len()) + 1;
                //newTotalWeightPerThreadSplit.insert(newTargetWeight, *threadIndex);
                newTargetWeight
            })
            .chain(
                (0..self.perThreadSplit.len() - (self.totalWeight % self.perThreadSplit.len()))
                    .map(|_| {self.totalWeight / self.perThreadSplit.len()})
                )
                .collect();

        // We start by balancing out weight per thread split, from left to right, so by the time we get to the last one, it already has the correct weight, and we don't have to do anything with it.
        // This vector is used for looping the algorithm, so we dont need the last entry. 
        targetWeightDistribution.pop();

        let totalWeightPerThreadSplitIter01 = self.totalWeightPerThreadSplit.iter().rev();
        let totalWeightPerThreadSplitIter02 = totalWeightPerThreadSplitIter01.clone();
        totalWeightPerThreadSplitIter02.next();
        let newTotalWeightPerThreadSplit: BTreeMap<Weight, ThreadIndex> = BTreeMap::new();
        let mut destinationThreadSplit: Option<&mut BTreeMap<usize, HashMap<(T, usize), T>>> = None;
        let mut destinationThreadIndex: usize = 0;
        for mut targetWeight in targetWeightDistribution
        {
            let (mut currentSplitTotalWeight, mut currentThreadIndex) = totalWeightPerThreadSplitIter01.next().unwrap();
            destinationThreadSplit = None;
            totalWeightPerThreadSplitIter02 = totalWeightPerThreadSplitIter01.clone();
            let mut diff = 0;
            if targetWeight >= *currentSplitTotalWeight
            {
                diff = targetWeight - *currentSplitTotalWeight;
                destinationThreadSplit = self.perThreadSplit.get_mut(*currentThreadIndex);
                destinationThreadIndex = *currentThreadIndex;
                totalWeightPerThreadSplitIter02.next();
            }
            else 
            {
                diff = *currentSplitTotalWeight - targetWeight;
                let smallestThreadSplit = self.totalWeightPerThreadSplit.first_entry().unwrap();
                destinationThreadSplit = self.perThreadSplit.get_mut(*smallestThreadSplit.get());
                destinationThreadIndex = *smallestThreadSplit.key();
            }

            let (mut smallerSplitTotalWeight, mut smallerThreadIndex) = totalWeightPerThreadSplitIter02.next().unwrap();
            let smallerThreadSplit = self.perThreadSplit.get_mut(*smallerThreadIndex)
                .ok_or(MemoryPoolManagerError::MultiThreadSplitsCouldNotFindByThreadIndex(format!("Could not find thread split under index {}, location 01", *smallerThreadIndex)))?;

            while diff > 0
            {
                let mut bTreeLastEntry  = smallerThreadSplit.last_entry().as_mut().unwrap();
                if bTreeLastEntry.is_none()
                {
                    smallerThreadSplit.pop_last();
                    (smallerSplitTotalWeight, smallerThreadIndex) = totalWeightPerThreadSplitIter02.next().unwrap();
                    smallerThreadSplit = self.perThreadSplit.get_mut(*smallerThreadIndex)
                        .ok_or(MemoryPoolManagerError::MultiThreadSplitsCouldNotFindByThreadIndex(format!("Could not find thread split under index {}, location 02", *smallerThreadIndex)))?;

                    bTreeLastEntry = smallerThreadSplit.last_entry().as_mut().unwrap();
                }

                let bTreeLastEntryWeight = *bTreeLastEntry.key();
                let hashMapEntriesTotalWeight = bTreeLastEntry.get().len() * bTreeLastEntryWeight;
                if hashMapEntriesTotalWeight <= diff
                {
                    if diff == hashMapEntriesTotalWeight
                    {
                        diff = 0;
                    }

                    // We are going to move an entire bTreeMapEntry from one thread split to another.
                    // But we will have to iterate over all the entries inside a bTreeMapEntry's hashMap in order to update the reverse mappings
                    for ((reverseMappingGroupKey, reverseMappingEntryKey), value) in bTreeLastEntry.get().iter()
                    {
                        let (threadIndex, weight) = self.reverseMapping.get(reverseMappingGroupKey)
                            .unwrap()
                            .get_mut(reverseMappingEntryKey)
                            .unwrap();

                        *threadIndex = destinationThreadIndex;
                    }

                    destinationThreadSplit.unwrap()
                        .entry(bTreeLastEntryWeight)
                        .and_modify(|hashMap| { hashMap.extend(bTreeLastEntry.remove()) })
                        .or_insert_with(bTreeLastEntry.remove());
                }
                else 
                {
                    let mut hashMap = bTreeLastEntry.get_mut();
                    let howManyWholeEntriesToTake = diff / bTreeLastEntryWeight;
                    let wholeEntriesDestinationHashMap = destinationThreadSplit.unwrap()
                        .entry(bTreeLastEntryWeight)
                        .or_insert_with(HashMap::new);

                    let howMuchToSplitAnEntry = diff % bTreeLastEntryWeight;
                    let splitEntryDestinationHashMap = destinationThreadSplit.unwrap()
                        .entry(howMuchToSplitAnEntry)
                        .or_insert_with(HashMap::new);

                    for (key, value) in hashMap.extract_if(|_, _| true).take(howManyWholeEntriesToTake)
                    {
                        wholeEntriesDestinationHashMap.insert(key, value);
                        // Update the reverse mappings
                        let (reverseMappingThreadIndex, reverseMappingWeight)= self.reverseMapping.get(&key.0)
                            .unwrap()
                            .get_mut(&key.1)
                            .unwrap();

                        *reverseMappingThreadIndex = destinationThreadIndex;
                    }

                    // Split an entry
                    for (key, value) in hashMap.extract_if(|_, _| true).take(1)
                    {
                        let splitValue = value.Split(howMuchToSplitAnEntry);
                        smallerThreadSplit.entry(bTreeLastEntryWeight - howMuchToSplitAnEntry)
                            .or_insert_with(HashMap::new)
                            .insert(key, value);

                        splitEntryDestinationHashMap.insert((key.0, self.nextAvailableReverseMappingEntryKey), splitValue);

                        // Update the reverse mappings
                        let (reverseMappingThreadIndex, reverseMappingWeight) = self.reverseMapping.get(&key.0)
                            .unwrap()
                            .get_mut(&key.1)
                            .unwrap();

                        *reverseMappingWeight = bTreeLastEntryWeight - howMuchToSplitAnEntry;

                        self.reverseMapping.get(&key.0)
                            .unwrap()
                            .insert(self.nextAvailableReverseMappingEntryKey,(destinationThreadIndex, howMuchToSplitAnEntry));

                        self.nextAvailableReverseMappingEntryKey += 1;
                    }

                    diff = 0;
                    break;
                }
            }            

            newTotalWeightPerThreadSplit.insert(targetWeight, *currentThreadIndex);
        }
                
        self.totalWeightPerThreadSplit = newTotalWeightPerThreadSplit;
        Ok(())  
    } 
}

// Will be used to drive MultithreadSplits, has to be a separate struct so that Splittable can be implemented
#[derive(Default, Clone)]
struct MemoryPoolManagerContinuousEntries
{
    bucketIndex: BucketIndex,
    startIndex: StartingIndex,
    length: Length
}

impl Splittable for MemoryPoolManagerContinuousEntries
{
    fn Split(&mut self, weight: Weight) -> Self 
    {
        if weight >= self.length
        {
            panic!("Cannot split a continuous occupied entries with weight {} greater than or equal to its length {}", weight, self.length);
        }

        let newContinuousOccupiedEntries = MemoryPoolManagerContinuousEntries {
            bucketIndex: self.bucketIndex,
            startIndex: self.startIndex + weight,
            length: self.length - weight,
        };

        self.length = weight;
        newContinuousOccupiedEntries
    }
}

impl PartialEq for MemoryPoolManagerContinuousEntries
{
    fn eq(&self, other: &Self) -> bool 
    {
        self.length == other.length
    }
}

impl Eq for MemoryPoolManagerContinuousEntries
{

}

impl PartialOrd for MemoryPoolManagerContinuousEntries
{
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> 
    {
        self.length.partial_cmp(&other.length)
    }
}

impl Ord for MemoryPoolManagerContinuousEntries
{
    fn cmp(&self, other: &Self) -> std::cmp::Ordering 
    {
        self.length.cmp(&other.length)
    }
}

impl Hash for MemoryPoolManagerContinuousEntries
{
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) 
    {
        self.bucketIndex.hash(state);
        self.startIndex.hash(state);
        self.length.hash(state);
    }
}

pub const DEFAULT_NUMBER_OF_ENTRIES_PER_BUCKET: usize = 64;
/// Writing into the bucket is done through memory pool commands.
/// The commands are bundled up together around the same entry into a command bundle. One thread performs each command inside a bundle,
/// if a command task it too big, then one command can be split amongst multiple bundles (as independant non overlaping work),
/// with each of those bundles being given to a differnt thread. Meaning modifications of the entries array 
/// can be safely split up into to mutable slices for each thread. So no reason to guard the values array. 
pub(crate) struct Bucket<T>
{
    entries: Vec<UnsafeCell<Option<T>>>,
    continuousOccupiedEntriesByPosition: RwLock<BTreeMap<StartingIndex, Length>>,
    numberOfOccupiedEntries: AtomicUsize,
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
            entries: entries,
            continuousOccupiedEntriesByPosition: RwLock::new(BTreeMap::<StartingIndex, Length>::new()),
            numberOfOccupiedEntries: AtomicUsize::new(0),
        }
    }
}

struct MemoryPoolManagerRegisteredType
{
    buckets: RwLock<Vec<Box<dyn Any + Send + Sync>>>, 
    continuousFreeEntriesByLength: RwLock<BTreeMap<Length, HashSet<(BucketIndex, StartingIndex)>>>, 
    numberOfOccupiedEntriesAtomic: AtomicUsize, 
    numberOfFreeEntriesAtomic: AtomicUsize,
    multithreadSplitsContinuousOccupiedEntries: RwLock<MultithreadSplits<MemoryPoolManagerContinuousEntries>>,
    bucketSize: usize
}

struct MemoryPoolManagerInner 
{
    typeIdMap: RwLock<HashMap<TypeId, MemoryPoolManagerRegisteredType>>,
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
                    typeIdMap: RwLock::new(HashMap::<TypeId, MemoryPoolManagerRegisteredType>::new()),
                })
            }
        })
    }

    /// Creates a new array of buckets for the new type and the accompanying data structures, if it has not been registered beforehand
    pub(crate) fn RegisterType<T: 'static + Send + Sync>(&self, bucketSize: Option<usize>) -> Result<(), MemoryPoolManagerError> 
    {
        use std::collections::hash_map::Entry;
        let mut typeIdMapWriteGuard = self
            .inner
            .typeIdMap
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        
        match typeIdMapWriteGuard.entry(TypeId::of::<T>()) 
        {
            Entry::Occupied(_) => Err(MemoryPoolManagerError::TypeAlreadyExists(format!("Type {} is already registered in the memory pool manager", type_name::<T>()))),
            Entry::Vacant(hashMapEntry) => {
                let actualBucketSize = bucketSize.unwrap_or(DEFAULT_NUMBER_OF_ENTRIES_PER_BUCKET); 
                let bucket = Bucket::<T>::New(
                    bucketSize.unwrap_or(DEFAULT_NUMBER_OF_ENTRIES_PER_BUCKET),
                );

                let mut continuesFreeEntriesByLength = BTreeMap::<Length, HashSet<(BucketIndex, StartingIndex)>>::new();
                continuesFreeEntriesByLength.insert(actualBucketSize, HashSet::from((0,(0, 0))));

                hashMapEntry.insert(MemoryPoolManagerRegisteredType {
                    buckets: RwLock::new(vec!(Box::new(bucket) as Box<dyn Any + Send + Sync>)),
                    continuousFreeEntriesByLength: RwLock::new(continuesFreeEntriesByLength),
                    //continuousFreeEntriesByPosition: RwLock::new(continuesFreeEntriesByPosition),
                    numberOfOccupiedEntriesAtomic: AtomicUsize::new(0),
                    numberOfFreeEntriesAtomic: AtomicUsize::new(actualBucketSize),
                    multithreadSplitsContinuousOccupiedEntries: RwLock::new(MultithreadSplits::<MemoryPoolManagerContinuousEntries>::New()),
                    bucketSize: actualBucketSize
                });
                
                Ok(())
            }
        }
    }

    pub(crate) fn Insert<T: 'static + Send + Sync>(&self, values: Vec<T>) -> Result<Vec<EntryHandle>, MemoryPoolManagerError> 
    {
        let typeIdMapReadGuard = self.inner.typeIdMap
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let typeIdEntry = typeIdMapReadGuard
            .get(&TypeId::of::<T>())
            .ok_or_else(|| MemoryPoolManagerError::TypeNotRegistered(format!("Type {} is not registered in the memory pool manager", type_name::<T>())))?;

        let mut allBucketsFreeBTreeByLengthWriteGuard = typeIdEntry.continuousFreeEntriesByLength
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        // Grow the bucket vector if there isn't enough free space for this call. Registering the
        // new bucket's free range here (while still holding the free-list write locks above) means
        // the allocation pass below can immediately see and use it.
        let typeIdNumberOfFreeEntries = typeIdEntry.numberOfFreeEntriesAtomic.load(Ordering::Acquire);
        if typeIdNumberOfFreeEntries <= values.len()
        {
            let mut bucketsWriteGuard = typeIdEntry.buckets
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            bucketsWriteGuard.push(Box::new(Bucket::<T>::New(typeIdEntry.bucketSize)) as Box<dyn Any + Send + Sync>);
            allBucketsFreeBTreeByLengthWriteGuard.insert(typeIdEntry.bucketSize, HashSet::from(((0, 0))));
            typeIdEntry.numberOfFreeEntriesAtomic.fetch_add(typeIdEntry.bucketSize, Ordering::Release);
        }

        let mut consumed: Vec<(Length, usize, BucketIndex, StartingIndex)> = Vec::new();  // (oldLen, (bucket, start), taken)
        let mut remaining = values.len();
        {
            let mut upper: std::iter::Peekable<std::collections::btree_map::Range<'_, usize, HashSet<(BucketIndex, StartingIndex)>>> = allBucketsFreeBTreeByLengthWriteGuard
                .range((Included(values.len()), Unbounded))
                .peekable();

            let iter: Box<dyn Iterator<Item = (&usize, &HashSet<(BucketIndex, StartingIndex)>)>> = if upper.peek().is_some()
            {
                Box::new(upper)
            } 
            else 
            {
                Box::new(allBucketsFreeBTreeByLengthWriteGuard.range((Unbounded, Included(values.len()))).rev())
            };

            for (length, hashSet) in iter 
            {
                if remaining == 0 
                { 
                    break;
                }

                for (bucketIndex, startingIndex) in hashSet.iter()
                {
                    if remaining == 0 
                    { 
                        break;
                    }

                    let take = remaining.min(*length);
                    consumed.push((*length, take, *bucketIndex, *startingIndex));
                    hashSet.remove(&( *bucketIndex, *startingIndex));
                    if hashSet.is_empty()
                    {
                        allBucketsFreeBTreeByLengthWriteGuard.remove(length);
                    }

                    let leftover = *length - take;
                    if leftover > 0 
                    {
                        allBucketsFreeBTreeByLengthWriteGuard.entry(leftover)
                            .or_insert_with(HashSet::<(BucketIndex, StartingIndex)>::new())
                            .insert((*bucketIndex, startingIndex + take));
                    }

                    remaining -= take;
                }
            }
        }

        drop(allBucketsFreeBTreeByLengthWriteGuard); // Explicitly drop the free-list locks before we touch the buckets.

        let mut handles: Vec<EntryHandle> = Vec::with_capacity(values.len());
        // Consume `values` by move so each T is placed into a bucket without cloning.
        let mut valuesIter = values.into_iter();
        let mut typeIdOccupiedEntriesMultithreadSplitsWriteGuard = typeIdEntry.multithreadSplitsContinuousOccupiedEntries
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());

        for (oldLen, taken, bucketIndex, startingIndex) in consumed
        {
            let bucket = typeIdEntry.buckets.read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(bucketIndex)
                .ok_or(MemoryPoolManagerError::CouldNotFindBucketByIndex(bucketIndex.to_string()))?
                .downcast_ref::<Bucket<T>>()
                .ok_or(MemoryPoolManagerError::CouldNotCastBucketToType(format!("For type {} at bucket index {}, could not downcast to Bucket<{}>", type_name::<T>(), bucketIndex, type_name::<T>())))?;

            for i in 0..taken 
            {
                let entryIndex = startingIndex + i;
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
                });
            }
            
            // Update the bucket's continuousOccupiedEntriesByPosition map to reflect the newly occupied entries.
            // In turn this will have to update the multithreadSplits as well.
            {
                let bucketBTreeByPositionWriteGuard = bucket.continuousOccupiedEntriesByPosition
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());

                let leftOccupiedNeighbour = bucketBTreeByPositionWriteGuard
                    .range((Unbounded, Included(startingIndex)))
                    .next_back()
                    .filter(|&(neighbourStart, neighbourLength)| {
                        neighbourStart + neighbourLength + 1 == startingIndex
                    });     
                
                let rightOccupiedNeighbour = bucketBTreeByPositionWriteGuard
                    .range((startingIndex + taken, Unbounded))
                    .next()
                    .filter(|&(neighbourStart, neighbourLength)| {
                        neighbourStart == startingIndex + taken
                    });     

                let mut newStartingIndex = startingIndex;
                let mut newLength = taken;
                if let Some((neighbourStart, neighbourLength)) = leftOccupiedNeighbour
                {
                    typeIdOccupiedEntriesMultithreadSplitsWriteGuard.Remove(MemoryPoolManagerContinuousEntries { bucketIndex, startIndex: *neighbourStart, length: *neighbourLength });
                    bucketBTreeByPositionWriteGuard.remove(&neighbourStart);
                    newStartingIndex = *neighbourStart;
                    newLength += neighbourLength;
                }

                if let Some((neighbourStart, neighbourLength)) = rightOccupiedNeighbour
                {
                    typeIdOccupiedEntriesMultithreadSplitsWriteGuard.Remove(MemoryPoolManagerContinuousEntries { bucketIndex, startIndex: *neighbourStart, length: *neighbourLength });
                    bucketBTreeByPositionWriteGuard.remove(&neighbourStart);
                    newLength += neighbourLength;
                }

                typeIdOccupiedEntriesMultithreadSplitsWriteGuard.Insert(MemoryPoolManagerContinuousEntries { bucketIndex, startIndex: newStartingIndex, length: newLength }, newLength);
                bucketBTreeByPositionWriteGuard.insert(newStartingIndex, newLength);
            }
            
            bucket.numberOfOccupiedEntries.fetch_add(taken, Ordering::Relaxed);
            typeIdEntry.numberOfOccupiedEntriesAtomic.fetch_add(taken, Ordering::Relaxed);
            typeIdEntry.numberOfFreeEntriesAtomic.fetch_sub(taken, Ordering::Relaxed);  
        }

        Ok(handles)
    }

    /// Marks every entry referenced by `entryHandles` as free, coalescing each freed
    /// slot with any directly neighbouring free region in the same bucket so it always describes maximal continuous runs
    pub(crate) fn Remove<T: 'static>(&self, entryHandles: &Vec<EntryHandle>) -> Result<(), MemoryPoolManagerError>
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

        let typeIdMapReadGuard = self.inner.typeIdMap
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let typeIdEntry = typeIdMapReadGuard.get(&TypeId::of::<T>())
            .ok_or(MemoryPoolManagerError::CouldNotFindBucketByTypeId(format!("Type {} is not registered in the memory pool manager", type_name::<T>())))?;

        let bucketsReadGuard = typeIdEntry.buckets.read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        typeIdEntry.numberOfFreeEntriesAtomic.fetch_add(entryHandles.len(), Ordering::Relaxed);
        typeIdEntry.numberOfOccupiedEntriesAtomic.fetch_sub(entryHandles.len(), Ordering::Relaxed);
        
        let mut lastBucketIndex: Option<usize> = None;
        let mut lastBucketRef: Option<&Bucket<T>> = None;
        let mut sameBucketNumberOfFreedEntries : usize = 0;
        for (bucketIndex, mut runStart, mut runEnd) in runs
        {
            let mut bucket = bucketsReadGuard.get(bucketIndex)
                .ok_or(MemoryPoolManagerError::CouldNotFindBucketByIndex(bucketIndex.to_string()))?
                .downcast_ref::<Bucket<T>>()
                .ok_or(MemoryPoolManagerError::CouldNotCastBucketToType(format!("For type {} at bucket index {}, could not downcast to Bucket<{}>", type_name::<T>(), bucketIndex, type_name::<T>())))?;

            let mut bucketBTreeByPositionWriteGuard = bucket.continuousOccupiedEntriesByPosition.write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            // Find if there there are free entries next to the run that is being removed.
            // If so, we might have to consolidate the free run from before and after the occupied run we are removing here, 
            // in order to create a single new big free run 
            let mut mergedFreeRunLength = runEnd - runStart;
            let mut mergedFreeRunStartingIndex = runStart;
            let leftOccupiedNeighbourForFreeRunCalculation = bucketBTreeByPositionWriteGuard
                .range((Unbounded, Excluded(runStart)))
                .next_back()
                .filter(|&(neighbourStart, neighbourLength)| {
                    neighbourStart + neighbourLength <= runStart
                })
                .map(|(position, length)| (*position, *length));

            let rightOccupiedNeighbourForFreeRunCalculation = bucketBTreeByPositionWriteGuard
                .range((Excluded(runStart), Unbounded))
                .next()
                .filter(|&(neighbourStart, neighbourLength)| {
                    *neighbourStart >= runEnd
                })
                .map(|(position, length)| (*position, *length));

            // Before moving on to calculating and consolidating the free runs,
            // we will finish the lookups requiring the bucketBTreeByPositionWrriteGuard so that we can drop the guard asap
            // Thus we will finish updating bucketBTreeByPositionWrriteGuard first
            let leftOccupiedNeighbour = bucketBTreeByPositionWriteGuard
            .range((Unbounded, Included(runStart)))
            .next_back()
            .filter(|&(&neighbourStart, &neighbourLength)| {
                neighbourStart <= runStart && neighbourStart + neighbourLength >= runEnd
            });  
            
            bucketBTreeByPositionWriteGuard.remove(&runStart);
        
            // Split the left occupied neighbour into two runs if needed
            if let Some((&neighbourStart, &neighbourLength)) = leftOccupiedNeighbour
            {
                if neighbourStart < runStart 
                {
                    bucketBTreeByPositionWriteGuard.remove(&neighbourStart);
                    bucketBTreeByPositionWriteGuard.insert(neighbourStart, runStart - neighbourStart);
                }

                if neighbourStart + neighbourLength > runEnd 
                {
                    bucketBTreeByPositionWriteGuard.insert(runEnd, neighbourStart + neighbourLength - runEnd);
                }
            }

            drop(bucketBTreeByPositionWriteGuard);

            let mut leftFreeNeighbour: Option<(StartingIndex, Length)> = None;
            if let Some((occupiedNeighbourStart, occupiedNeighbourLength)) = leftOccupiedNeighbourForFreeRunCalculation
            {
                let occupiedNeighboardEndIndex = occupiedNeighbourStart + occupiedNeighbourLength;
                let leftFreeNeighbourLength = runStart - occupiedNeighboardEndIndex;
                leftFreeNeighbour = Some((occupiedNeighboardEndIndex, leftFreeNeighbourLength));
                mergedFreeRunLength += leftFreeNeighbourLength;
                mergedFreeRunStartingIndex = occupiedNeighboardEndIndex;
            }
            else 
            {
                if runStart > 0
                {
                    leftFreeNeighbour = Some((0, runStart));
                    mergedFreeRunLength += runStart;
                    mergedFreeRunStartingIndex = 0;
                }  
            }

            let mut rightFreeNeighbour: Option<(StartingIndex, Length)> = None;
            if let Some((occupiedNeighbourStart, occupiedNeighbourLength)) = rightOccupiedNeighbourForFreeRunCalculation
            {
                let rightFreeNeighbourLength = occupiedNeighbourStart - runEnd;
                rightFreeNeighbour = Some((runEnd, rightFreeNeighbourLength));
                mergedFreeRunLength += rightFreeNeighbourLength;
            }
            else 
            {
                if runEnd < typeIdEntry.bucketSize
                {
                    let rightFreeNeighbourLength = typeIdEntry.bucketSize - runEnd;
                    rightFreeNeighbour = Some((runEnd, rightFreeNeighbourLength));
                    mergedFreeRunLength += rightFreeNeighbourLength;
                }  
            }

            let mut allBucketsBTreeByLengthWriteGuard = typeIdEntry.continuousFreeEntriesByLength
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            if let Some((leftFreeNeighbourStart, leftFreeNeighbourLength)) = leftFreeNeighbour
            {
                allBucketsBTreeByLengthWriteGuard.entry(leftFreeNeighbourLength)
                    .and_modify(|hashSet| {
                        hashSet.remove(&(bucketIndex, leftFreeNeighbourStart));
                    });
            }

            if let Some((rightFreeNeighbourStart, rightFreeNeighbourLength)) = rightFreeNeighbour
            {
                allBucketsBTreeByLengthWriteGuard.entry(rightFreeNeighbourLength)
                    .and_modify(|hashSet| {
                        hashSet.remove(&(bucketIndex, rightFreeNeighbourStart));
                    });
            }  
            
            allBucketsBTreeByLengthWriteGuard.entry(mergedFreeRunLength)
                .or_insert_with(HashSet::<(BucketIndex, StartingIndex)>::new)
                .insert((bucketIndex, mergedFreeRunStartingIndex));

            match lastBucketIndex 
            {
                Some(lastBucketIndexValue) => {
                    if lastBucketIndexValue != bucketIndex
                    {
                        lastBucketRef.unwrap().numberOfOccupiedEntries.fetch_sub(sameBucketNumberOfFreedEntries, Ordering::Relaxed);
                    }

                    lastBucketIndex = Some(bucketIndex);
                    sameBucketNumberOfFreedEntries = 0;
                },

                _ => {
                    lastBucketIndex = Some(bucketIndex);
                }
            }

            sameBucketNumberOfFreedEntries += runEnd - runStart;
            lastBucketRef = Some(bucket);
        }

        Ok(())
    }

    pub(crate) fn GetEntries<T: 'static, Operation, OperationArgs>(&self, operation: Operation, operationArgs: &OperationArgs) -> Result<(), MemoryPoolManagerError> 
    where 
        Operation: Fn(&T, &OperationArgs)
    {
        let typeIdMapReadGuard = self.inner.typeIdMap
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let bucketsReadGuard = typeIdMapReadGuard
            .get(&TypeId::of::<T>())
            .ok_or(MemoryPoolManagerError::CouldNotFindBucketByTypeId(format!("Type {} is not registered in the memory pool manager", type_name::<T>())))?
            .0
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let mut bucketIndex = 0 as usize;

        let mut bucket = bucketsReadGuard
            .get(bucketIndex)
            .ok_or(MemoryPoolManagerError::CouldNotFindBucketByIndex(format!("Type {} has no bucket at index {}", type_name::<T>(), bucketIndex)))?
            .downcast_ref::<Bucket<T>>()
            .ok_or(MemoryPoolManagerError::CouldNotCastBucketToType(format!("Failed to downcast bucket at index {} for type {}", bucketIndex, type_name::<T>())))?;

        let mut bucketOccupiedEntriesReadGuard = bucket
            .continuousOccupiedEntriesByPosition
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let mut bucketOccupiedEntriedIter = bucketOccupiedEntriesReadGuard.iter();
        let mut entryStartingIndex: usize = 0;
        let mut entryEndingIndex: usize = 0;
        let mut entryCurrentIndex: usize = 0;
        loop 
        {
            if entryCurrentIndex >= entryEndingIndex
            {
                let occupiedEntries = bucketOccupiedEntriedIter.next()
                    .map(|(&newEntryStartingIndex, &newEntryEndingIndex)| {
                        entryStartingIndex = newEntryStartingIndex;
                        entryEndingIndex = newEntryEndingIndex;
                        entryCurrentIndex = newEntryStartingIndex;
                });

                if occupiedEntries.is_none()
                {
                    bucketIndex += 1;
                    drop(bucketOccupiedEntriedIter);
                    drop(bucketOccupiedEntriesReadGuard);
                    let genericBucket = bucketsReadGuard
                        .get(bucketIndex);

                    if genericBucket.is_none()
                    {
                        return Ok(());
                    }

                    bucket = genericBucket
                        .unwrap()
                        .downcast_ref::<Bucket<T>>()
                        .ok_or(MemoryPoolManagerError::CouldNotCastBucketToType(format!("For type {} at bucket index {}, could not downcast to Bucket<{}>", type_name::<T>(), bucketIndex, type_name::<T>())))?;

                    bucketOccupiedEntriesReadGuard = bucket.continuousOccupiedEntriesByPosition.read().unwrap_or_else(|poisoned| poisoned.into_inner());
                    bucketOccupiedEntriedIter = bucketOccupiedEntriesReadGuard.iter();
                    continue;
                }
            }

            let entry = bucket.entries.get(entryCurrentIndex);
            entryCurrentIndex += 1;
           
            operation(entry.map(|cell| unsafe { (*cell.get()).as_ref().unwrap() }).unwrap(), operationArgs);
        }
        
    }

    fn GetMultiThreadSplits<T: 'static, Operation, OperationArgs>(&self, operation: Operation, operationArgs: &OperationArgs) -> Result<(), MemoryPoolManagerError> 
        where
            Operation: Fn(&T, &OperationArgs)
    {
        // Implementation for multi-threaded entry retrieval goes here.
        Ok(())
    }

    /// Should be called once per frame.
    /// Generates commands that upkeeps the manager.
    /// Writes them to the thread manager
    pub(crate) fn Update(&self)
    {

    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct EntryHandle
{
    poolTypeId: TypeId,
    bucketIndex: usize,
    entryIndex: usize,
}

impl EntryHandle
{
    pub(crate) fn New(poolTypeId: TypeId, bucketIndex: usize, entryIndex: usize) -> Self
    {
        Self {
            poolTypeId: poolTypeId,
            bucketIndex: bucketIndex,
            entryIndex: entryIndex,
        }
    }

    pub(crate) fn Get<'call, T: 'static>(&self, context: &UpdateContext<'call>) -> Option<&'call T>
    {
        context.Get::<T>(self)
    }

    /// # Safety contract
    /// The scheduler must guarantee this entry is the caller's own current-frame entry, written by
    /// no other thread and read by no other thread for the duration of the returned borrow.
    pub(crate) fn GetMut<'call, T: 'static>(&self, context: &UpdateContext<'call>) -> Option<&'call mut T>
    {
        context.GetMut::<T>(self)
    }
}

impl fmt::Debug for EntryHandle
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

pub struct UpdateContext<'call>
{
    _phantomData: PhantomData<&'call ()>,
}

impl<'frame> UpdateContext<'frame>
{
    pub fn New() -> Self
    {
        Self { _phantomData: PhantomData }
    }

    /// Reads a previous-frame entry. Shared, so any number of threads may call this concurrently.
    pub fn Get<T: 'static>(&self, entryHandle: &EntryHandle) -> Option<&'frame T>
    {
        let typeIdMapReadGuard = MemoryPoolManager::Instance().inner.typeIdMap
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let bucketsReadGuard = typeIdMapReadGuard
            .get(&entryHandle.poolTypeId)?
            .0
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let cell = bucketsReadGuard
            .get(entryHandle.bucketIndex)?
            .downcast_ref::<Bucket<T>>()?
            .entries
            .get(entryHandle.entryIndex)?;

        unsafe { (*(*cell).get()).as_ref() }
    }

    pub fn GetMut<T: 'static>(&self, entryHandle: &EntryHandle) -> Option<&'frame mut T>
    {
        let typeIdMapReadGuard = MemoryPoolManager::Instance().inner.typeIdMap
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let bucketsReadGuard = typeIdMapReadGuard
            .get(&entryHandle.poolTypeId)?
            .0
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let cell = bucketsReadGuard
            .get(entryHandle.bucketIndex)?
            .downcast_ref::<Bucket<T>>()?
            .entries
            .get(entryHandle.entryIndex)?;

        unsafe { (*(*cell).get()).as_mut() }
    }
}
