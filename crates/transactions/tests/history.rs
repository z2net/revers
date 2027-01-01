use transactions::{CommitError, Store};

#[test]
fn discarded_edits_and_published_edits_leave_readers_unchanged() {
    let mut store = Store::new(vec![1]);
    let reader = store.snapshot();
    let mut cancelled = reader.edit();
    cancelled.value_mut().push(2);
    drop(cancelled);
    assert_eq!(store.snapshot().revision(), 0);
    assert_eq!(store.snapshot().value(), &[1]);

    let mut first = reader.edit();
    first.value_mut().push(3);
    let next = store.commit(first).unwrap();
    assert_eq!(next.value(), &[1, 3]);
    assert_eq!(reader.value(), &[1]);
    assert_eq!(store.commit(reader.edit()).unwrap_err(), CommitError::Conflict);
    assert_eq!(store.snapshot().revision(), 1);
}

#[test]
fn revisions_are_local_to_one_store() {
    let mut left = Store::new(0);
    let right = Store::new(7);
    assert_eq!(left.commit(right.snapshot().edit()).unwrap_err(), CommitError::Conflict);
    assert!(left.undo().unwrap().is_none());
    assert_eq!(*left.snapshot().value(), 0);
}

#[test]
fn undo_never_revives_a_stale_draft_and_new_edits_forget_redo() {
    let mut store = Store::new(0);
    let original = store.snapshot();
    let mut edit = original.edit();
    *edit.value_mut() = 1;
    store.commit(edit).unwrap();
    assert_eq!(store.undo().unwrap().unwrap().revision(), 2);
    assert_eq!(store.commit(original.edit()).unwrap_err(), CommitError::Conflict);
    assert_eq!(*store.redo().unwrap().unwrap().value(), 1);
    let mut branch = store.undo().unwrap().unwrap().edit();
    *branch.value_mut() = 2;
    assert_eq!(store.commit(branch).unwrap().revision(), 5);
    assert!(store.redo().unwrap().is_none());
    assert_eq!(*store.snapshot().value(), 2);
}
