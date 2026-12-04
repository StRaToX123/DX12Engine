use std::{cell::RefCell, collections::HashMap, rc::Rc};

pub enum BucketArrayError 
{
    DefaultBucketSizeTooLow(String)
}


type EntryId = usize;
type BucketIndexOffset = u32;
type EntryIndexOffset = u32;

#[derive(PartialEq)]
struct EntryHandle
{
    bucketIndex: u32,
    entryIndex: u32
}

impl Clone for EntryHandle
{
    fn clone(&self) -> Self 
    {
        Self { bucketIndex: self.bucketIndex.clone(), entryIndex: self.entryIndex.clone() }
    }
}

impl PartialOrd for EntryHandle
{
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> 
    {
        if self.bucketIndex < other.bucketIndex
        {
            Some(std::cmp::Ordering::Less)
        }
        else 
        {
            if self.bucketIndex == other.bucketIndex
            {
                if self.entryIndex < other.entryIndex
                {
                    Some(std::cmp::Ordering::Less)
                }
                else 
                {
                    if self.entryIndex == other.entryIndex
                    {
                        Some(std::cmp::Ordering::Equal)  
                    }
                    else 
                    {
                        Some(std::cmp::Ordering::Greater)  
                    }
                      
                }
            }   
            else 
            {
                Some(std::cmp::Ordering::Greater)
            } 
        }
    }
}

struct Entry<T: Clone>
{
    entryValue: Option<T>,
    nextOccupiedEntryHandle: Option<EntryHandle>,
    previousOccupiedEntryHandle: Option<EntryHandle>,
    nextFreeEntryHandle: Option<EntryHandle>,
    previousFreeEntryHandle: Option<EntryHandle>,
    id: EntryId
}

impl<T: Clone> Default for Entry<T>
{
    fn default() -> Self 
    {
        Self { 
            entryValue: None, 
            nextOccupiedEntryHandle: None, 
            previousOccupiedEntryHandle: None,
            nextFreeEntryHandle: None,
            previousFreeEntryHandle: None,
            id: 0
        }
    }
}

static BUCKET_DEFAULT_SIZE: u32 = 64;

pub struct BucketArray<T: Clone>
{
    buckets: Vec<Vec<Rc<RefCell<Entry<T>>>>>,
    entryIdToEntryHandleMap: HashMap<EntryId, EntryHandle>,
    bucketDefaultSize: u32,
    firstOccupiedEntryHandle: Option<EntryHandle>,
    lastOccupiedEntryHandle: Option<EntryHandle>,
    firstFreeEntryHandle: Option<EntryHandle>,
    lastFreeEntryHandle: Option<EntryHandle>,
    nextAvailableEntryId: EntryId
}

impl<T: Clone> BucketArray<T>
{
    /// Returns the offset from a to b
    fn CalculateEntryOffset(&self, a: &EntryHandle, b: &EntryHandle) -> (BucketIndexOffset, EntryIndexOffset)
    {
        let mut result: (BucketIndexOffset, EntryIndexOffset) = (0, 0);
        if a.bucketIndex > b.bucketIndex
        {
            result.0 = a.bucketIndex - b.bucketIndex;
            if result.0 == 0
            {
                result.1 = a.entryIndex - b.entryIndex; 
            }
            else 
            {
                result.1 = (self.bucketDefaultSize - 1) - b.entryIndex;
            }
        }
        else 
        {
            result.0 = b.bucketIndex - a.bucketIndex;
            if result.0 == 0
            {
                result.1 = b.entryIndex - a.entryIndex; 
            }
            else 
            {
                result.1 = (self.bucketDefaultSize - 1) - a.entryIndex;
            }
        }

        result
    }

    fn AllocateNewBucket(&mut self)
    {
        let bucketIndex = self.buckets.len() as u32;
        self.buckets.push((0..self.bucketDefaultSize).map(|entryIndex| {
            Rc::new(RefCell::new(Entry::<T> {
                entryValue: None,
                id: 0,
                nextOccupiedEntryHandle: None,
                previousOccupiedEntryHandle: if entryIndex == 0 { self.lastOccupiedEntryHandle.clone() } else { None },
                nextFreeEntryHandle: if entryIndex + 1 >= self.bucketDefaultSize { None } else { Some(EntryHandle { bucketIndex: bucketIndex, entryIndex: entryIndex + 1 }) },
                previousFreeEntryHandle: if entryIndex == 0 { self.lastFreeEntryHandle.clone() } else { Some(EntryHandle { bucketIndex: bucketIndex, entryIndex: entryIndex - 1 }) }
            }))
        })
        .collect());

        self.lastFreeEntryHandle = Some(EntryHandle { bucketIndex: bucketIndex, entryIndex: self.bucketDefaultSize - 1 })
    }

    pub fn New(bucketDefaultSize: u32) -> Result<Self, BucketArrayError>
    {
        if bucketDefaultSize < 2
        {
            return Err(BucketArrayError::DefaultBucketSizeTooLow("bucketDefaultSize arg is less than 2".to_owned()));
        }

        Ok(Self {
            buckets: Vec::<Vec<Rc<RefCell<Entry<T>>>>>::new(),
            entryIdToEntryHandleMap: HashMap::new(),
            bucketDefaultSize,
            firstOccupiedEntryHandle: None,
            lastOccupiedEntryHandle: None,
            firstFreeEntryHandle: Some(EntryHandle { bucketIndex: 0, entryIndex: 0 }),
            lastFreeEntryHandle: None,
            nextAvailableEntryId: 0,
        })
        .map(|bucketArray| {
            bucketArray.AllocateNewBucket();
            bucketArray
        })
    }

    pub fn New() -> Result<Self, BucketArrayError>
    {
        Self::New(BUCKET_DEFAULT_SIZE)
    }

    pub fn Insert(&mut self, value: T)
    {
        let firstFreeEntryHandle = self.firstFreeEntryHandle.unwrap_or_else(|| {
            self.AllocateNewBucket();
            EntryHandle{ bucketIndex: self.buckets.len() as u32 - 1, entryIndex: 0 }
        });
        
        let mut firstFreeEntry = self.buckets.get(firstFreeEntryHandle.bucketIndex as usize)
            .unwrap()
            .get(firstFreeEntryHandle.entryIndex as usize)
            .unwrap()
            .borrow_mut();

        if firstFreeEntry.nextFreeEntryHandle.is_some()
        {
            let nextFreeEntryHandle = firstFreeEntry.nextFreeEntryHandle.as_ref().unwrap();
            let mut nextFreeEntry = self.buckets.get(nextFreeEntryHandle.bucketIndex as usize)
                .unwrap()
                .get(nextFreeEntryHandle.entryIndex as usize)
                .unwrap()
                .borrow_mut();

            nextFreeEntry.previousFreeEntryHandle = None;
            if nextFreeEntry.previousOccupiedEntryHandle.as_ref().is_none_or(|previousOccupiedEntryHandle| {
                previousOccupiedEntryHandle < &firstFreeEntryHandle
            })
            {
                nextFreeEntry.previousOccupiedEntryHandle = Some(firstFreeEntryHandle.clone());
            }
        }
        else 
        {
            self.firstFreeEntryHandle = None;    
            self.lastFreeEntryHandle = None;
        }

        if firstFreeEntry.nextOccupiedEntryHandle.is_some()
        {
            let nextOccupiedEntryHandle = firstFreeEntry.nextOccupiedEntryHandle.as_ref().unwrap();
            let mut nextOccupiedEntry = self.buckets.get(nextOccupiedEntryHandle.bucketIndex as usize)
                .unwrap()
                .get(nextOccupiedEntryHandle.entryIndex as usize)
                .unwrap()
                .borrow_mut();

            nextOccupiedEntry.previousOccupiedEntryHandle = Some(firstFreeEntryHandle.clone());
            if nextOccupiedEntry.previousFreeEntryHandle.as_ref().unwrap() == &firstFreeEntryHandle
            {
                nextOccupiedEntry.previousFreeEntryHandle = None;
            }
        }
        else 
        {
            self.lastOccupiedEntryHandle = Some(firstFreeEntryHandle.clone());
        }

        if firstFreeEntry.previousOccupiedEntryHandle.is_some()
        {
            let previousOccupiedEntryHandle = firstFreeEntry.previousOccupiedEntryHandle.as_ref().unwrap();
            let mut previousOccupiedEntry = self.buckets.get(previousOccupiedEntryHandle.bucketIndex as usize)
                .unwrap()
                .get(previousOccupiedEntryHandle.entryIndex as usize)
                .unwrap()
                .borrow_mut();

            previousOccupiedEntry.nextFreeEntryHandle = firstFreeEntry.nextFreeEntryHandle.clone();
            previousOccupiedEntry.nextOccupiedEntryHandle = Some(firstFreeEntryHandle.clone());
        }
        else 
        {
            self.firstOccupiedEntryHandle = Some(firstFreeEntryHandle.clone());
        }
        
        firstFreeEntry.entryValue.replace(value);
        self.entryIdToEntryHandleMap.insert(self.nextAvailableEntryId, firstFreeEntryHandle.clone());
        self.nextAvailableEntryId += 1;
        self.firstFreeEntryHandle = firstFreeEntry.nextFreeEntryHandle.clone();
    }

    pub fn Remove(&mut self, entryHandle: &EntryHandle)
    {
        let mut entry = self.buckets.get(entryHandle.bucketIndex as usize)
            .unwrap()
            .get(entryHandle.entryIndex as usize)
            .unwrap()
            .get_mut();

        if entry.entryValue.is_none()
        {
            return
        }

        entry.entryValue = None;
        if entry.nextOccupiedEntryHandle.is_some()
        {
            let nextOccupiedEntryHandle = entry.nextOccupiedEntryHandle.as_ref().unwrap();
            let nextOccupiedEntry = self.buckets.get(nextOccupiedEntryHandle.bucketIndex as usize)
                .unwrap()
                .get(nextOccupiedEntryHandle.entryIndex as usize)
                .unwrap()
                .borrow_mut();

            nextOccupiedEntry.previousOccupiedEntryHandle = entry.previousOccupiedEntryHandle.clone();
            if nextOccupiedEntry.previousFreeEntryHandle.as_ref().is_none_or(|peviousFreeEntryHandle| {
                peviousFreeEntryHandle < entryHandle
            })
            {
                nextOccupiedEntry.previousFreeEntryHandle = Some(entryHandle.clone());
            }
        }
        else 
        {
            self.lastOccupiedEntryHandle = entry.previousOccupiedEntryHandle.clone();
        }

        if entry.nextFreeEntryHandle.is_some()
        {
            let nextFreeEntryHandle = entry.nextFreeEntryHandle.as_ref().unwrap();
            let nextFreeEntry = self.buckets.get(nextFreeEntryHandle.bucketIndex as usize)
                .unwrap()
                .get(nextFreeEntryHandle.entryIndex as usize)
                .unwrap()
                .borrow_mut();

            
        }
        else 
        {
            if self.lastFreeEntryHandle.is_none()
            {
                self.lastOccupiedEntryHandle = Some(entryHandle.clone());
            }
        }

        
    }

    pub fn Get(index: u32)
    {

    }
}

impl<T: Clone> Iterator for BucketArray<T>
{
    type Item = T;

    fn next(&mut self) -> Option<Self::Item> 
    {
        todo!()
    }
}

