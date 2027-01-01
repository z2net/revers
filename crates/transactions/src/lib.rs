//! Versioned snapshots with a single publishing owner.

use std::fmt;
use std::sync::Arc;

#[derive(Debug, PartialEq, Eq)]
pub enum CommitError {
    Conflict,
    RevisionExhausted,
}

impl fmt::Display for CommitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict => f.write_str("The document has changed. Reopen the edit on its current revision."),
            Self::RevisionExhausted => f.write_str("No more revisions are available in this document."),
        }
    }
}

impl std::error::Error for CommitError {}

#[derive(Debug)]
struct Version<T> {
    number: u64,
    value: Arc<T>,
}

#[derive(Debug)]
pub struct Snapshot<T>(Arc<Version<T>>);

impl<T> Clone for Snapshot<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> Snapshot<T> {
    pub fn revision(&self) -> u64 {
        self.0.number
    }

    pub fn value(&self) -> &T {
        &self.0.value
    }

    pub fn edit(&self) -> Draft<T>
    where
        T: Clone,
    {
        Draft { base: self.clone(), value: self.value().clone() }
    }
}

pub struct Draft<T> {
    base: Snapshot<T>,
    value: T,
}

impl<T> Draft<T> {
    pub fn value_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

pub struct Store<T> {
    head: Snapshot<T>,
    undo: Vec<Arc<T>>,
    redo: Vec<Arc<T>>,
}

impl<T> Store<T> {
    pub fn new(value: T) -> Self {
        let head = Snapshot(Arc::new(Version { number: 0, value: Arc::new(value) }));
        Self { head, undo: Vec::new(), redo: Vec::new() }
    }

    pub fn snapshot(&self) -> Snapshot<T> {
        self.head.clone()
    }

    pub fn commit(&mut self, draft: Draft<T>) -> Result<Snapshot<T>, CommitError> {
        if !Arc::ptr_eq(&self.head.0, &draft.base.0) {
            return Err(CommitError::Conflict);
        }
        let number = self.next_revision()?;
        self.undo.push(self.head.0.value.clone());
        self.redo.clear();
        self.head = Snapshot(Arc::new(Version { number, value: Arc::new(draft.value) }));
        Ok(self.snapshot())
    }

    pub fn undo(&mut self) -> Result<Option<Snapshot<T>>, CommitError> {
        self.travel(false)
    }

    pub fn redo(&mut self) -> Result<Option<Snapshot<T>>, CommitError> {
        self.travel(true)
    }

    fn next_revision(&self) -> Result<u64, CommitError> {
        self.head.revision().checked_add(1).ok_or(CommitError::RevisionExhausted)
    }

    fn travel(&mut self, forward: bool) -> Result<Option<Snapshot<T>>, CommitError> {
        let (from, to) = if forward {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if from.is_empty() {
            return Ok(None);
        }
        let number = self.head.revision().checked_add(1).ok_or(CommitError::RevisionExhausted)?;
        let value = from.pop().expect("nonempty history");
        to.push(self.head.0.value.clone());
        self.head = Snapshot(Arc::new(Version { number, value }));
        Ok(Some(self.snapshot()))
    }
}
