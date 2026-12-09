// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Test group 5: transactions - commit and rollback with index entries, a trigger stub,
//! sequences, savepoints, lock interplay.

use locks::{LockError, LockManager, Mode};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use store::{Batch, Direction, MemStore, Op, Pair, Reader, Snapshot, SqlStore, Store};
use txn::{Database, IndexDef, TxnError};

const DATA: u32 = 16;
const IDX: u32 = 17;
const AUDIT: u32 = 18;

/// A store that remembers every batch it was given.
struct Spy {
    inner: Arc<dyn Store>,
    batches: Mutex<Vec<Batch>>,
}

impl Reader for Spy {
    fn get(&self, ks: u32, key: &[u8]) -> store::Result<Option<Vec<u8>>> {
        self.inner.get(ks, key)
    }
    fn range(&self, ks: u32, from: Option<&[u8]>, to: Option<&[u8]>, dir: Direction, limit: Option<usize>) -> store::Result<Vec<Pair>> {
        self.inner.range(ks, from, to, dir, limit)
    }
}

impl Store for Spy {
    fn batch(&self, b: Batch) -> store::Result<()> {
        self.batches.lock().unwrap().push(b.clone());
        self.inner.batch(b)
    }
    fn snapshot(&self) -> store::Result<Box<dyn Snapshot>> {
        self.inner.snapshot()
    }
    fn set_snapshot_limit(&self, d: Duration) {
        self.inner.set_snapshot_limit(d)
    }
}

/// Records are `name|city` (a plain `|` split, for the test); the index holds the city.
fn city_index() -> IndexDef {
    IndexDef {
        index_ks: IDX,
        extract: Arc::new(|_id, data| {
            let s = String::from_utf8_lossy(data).into_owned();
            match s.split('|').nth(1) {
                Some(c) if !c.is_empty() => vec![c.as_bytes().to_vec()],
                _ => vec![],
            }
        }),
    }
}

fn setup(inner: Arc<dyn Store>) -> (Arc<Database>, Arc<Spy>) {
    let spy = Arc::new(Spy { inner, batches: Mutex::new(Vec::new()) });
    let db = Database::new(spy.clone(), Arc::new(LockManager::new()));
    db.register_index(DATA, city_index());
    db.set_lock_timeout(Duration::from_millis(300));
    (db, spy)
}

fn mem() -> (Arc<Database>, Arc<Spy>) {
    setup(Arc::new(MemStore::new()))
}

fn ids(v: Vec<Vec<u8>>) -> Vec<String> {
    v.into_iter().map(|x| String::from_utf8(x).unwrap()).collect()
}

#[test]
fn commit_is_one_batch_with_data_and_index_entries() {
    let (db, spy) = mem();
    let mut s = db.session();
    s.begin();
    s.write(DATA, b"1", b"ann|paris").unwrap();
    s.write(DATA, b"2", b"bob|paris").unwrap();
    s.write(DATA, b"3", b"cy|rome").unwrap();
    assert_eq!(s.next_sequence(b"invoice").unwrap(), 1);
    assert!(spy.batches.lock().unwrap().is_empty(), "nothing is applied before COMMIT");
    s.commit().unwrap();
    let batches = spy.batches.lock().unwrap();
    assert_eq!(batches.len(), 1, "one commit, one batch");
    let kss: Vec<u32> = batches[0].ops.iter().map(|o| match o { Op::Put { ks, .. } | Op::Delete { ks, .. } => *ks }).collect();
    for want in [DATA, IDX, store::ks::SEQUENCES] {
        assert!(kss.contains(&want), "batch lacks keyspace {}", want);
    }
    assert_eq!(kss.iter().filter(|&&k| k == IDX).count(), 3);
    drop(batches);
    let mut other = db.session();
    assert_eq!(ids(other.index_lookup(IDX, b"paris").unwrap()), vec!["1", "2"]);
    assert_eq!(ids(other.index_lookup(IDX, b"rome").unwrap()), vec!["3"]);
    assert!(other.index_lookup(IDX, b"par").unwrap().is_empty(), "an index value is matched whole");
}

#[test]
fn other_sessions_see_all_or_none_and_reads_see_own_writes() {
    let (db, _) = mem();
    let mut a = db.session();
    let mut b = db.session();
    a.write(DATA, b"old", b"x|y").unwrap();
    a.begin();
    a.write(DATA, b"1", b"ann|paris").unwrap();
    a.delete(DATA, b"old").unwrap();
    // own view
    assert_eq!(a.read(DATA, b"1").unwrap(), Some(b"ann|paris".to_vec()));
    assert_eq!(a.read(DATA, b"old").unwrap(), None);
    assert_eq!(ids(a.index_lookup(IDX, b"paris").unwrap()), vec!["1"]);
    assert!(a.index_lookup(IDX, b"y").unwrap().is_empty());
    let own = a.range(DATA, None, None, Direction::Forward, None).unwrap();
    assert_eq!(own, vec![(b"1".to_vec(), b"ann|paris".to_vec())]);
    // another session sees none of it
    assert_eq!(b.read(DATA, b"1").unwrap(), None);
    assert_eq!(b.read(DATA, b"old").unwrap(), Some(b"x|y".to_vec()));
    assert_eq!(ids(b.index_lookup(IDX, b"y").unwrap()), vec!["old"]);
    a.commit().unwrap();
    assert_eq!(b.read(DATA, b"1").unwrap(), Some(b"ann|paris".to_vec()));
    assert_eq!(b.read(DATA, b"old").unwrap(), None);
    assert!(b.index_lookup(IDX, b"y").unwrap().is_empty());
}

#[test]
fn a_transaction_reads_a_stable_snapshot() {
    let (db, _) = mem();
    let mut a = db.session();
    let mut b = db.session();
    a.write(DATA, b"1", b"v1").unwrap();
    b.begin();
    assert_eq!(b.read(DATA, b"1").unwrap(), Some(b"v1".to_vec()));
    a.write(DATA, b"1", b"v2").unwrap();
    assert_eq!(b.read(DATA, b"1").unwrap(), Some(b"v1".to_vec()), "snapshot does not move inside a transaction");
    b.rollback();
    assert_eq!(b.read(DATA, b"1").unwrap(), Some(b"v2".to_vec()));
}

#[test]
fn rollback_discards_data_index_entries_and_sequences() {
    let (db, spy) = mem();
    let mut s = db.session();
    s.write(DATA, b"keep", b"k|paris").unwrap();
    let before = spy.batches.lock().unwrap().len();
    s.begin();
    s.write(DATA, b"1", b"a|paris").unwrap();
    s.write(DATA, b"keep", b"k|rome").unwrap();
    s.delete(DATA, b"nothing").unwrap();
    assert_eq!(s.next_sequence(b"n").unwrap(), 1);
    assert_eq!(s.next_sequence(b"n").unwrap(), 2);
    s.rollback();
    assert!(!s.in_transaction());
    assert_eq!(spy.batches.lock().unwrap().len(), before, "rollback applies nothing");
    assert_eq!(s.read(DATA, b"1").unwrap(), None);
    assert_eq!(s.read(DATA, b"keep").unwrap(), Some(b"k|paris".to_vec()));
    assert_eq!(ids(s.index_lookup(IDX, b"paris").unwrap()), vec!["keep"]);
    assert!(s.index_lookup(IDX, b"rome").unwrap().is_empty());
    assert_eq!(s.next_sequence(b"n").unwrap(), 1, "a rolled-back transaction gives its numbers back");
}

#[test]
fn index_follows_updates_and_deletes() {
    let (db, _) = mem();
    let mut s = db.session();
    s.write(DATA, b"1", b"a|paris").unwrap();
    s.write(DATA, b"1", b"a|rome").unwrap();
    assert!(s.index_lookup(IDX, b"paris").unwrap().is_empty());
    assert_eq!(ids(s.index_lookup(IDX, b"rome").unwrap()), vec!["1"]);
    s.write(DATA, b"1", b"a|").unwrap();
    assert!(s.index_lookup(IDX, b"rome").unwrap().is_empty());
    s.write(DATA, b"1", b"a|oslo").unwrap();
    s.delete(DATA, b"1").unwrap();
    assert!(s.index_lookup(IDX, b"oslo").unwrap().is_empty());
    // the index keyspace holds no leftovers at all
    assert!(s.range(IDX, None, None, Direction::Forward, None).unwrap().is_empty());
}

#[test]
fn outside_a_transaction_each_write_is_its_own_batch() {
    let (db, spy) = mem();
    let mut s = db.session();
    s.write(DATA, b"1", b"a|x").unwrap();
    s.write(DATA, b"2", b"b|x").unwrap();
    s.delete(DATA, b"1").unwrap();
    assert_eq!(spy.batches.lock().unwrap().len(), 3);
    assert!(db.locks().list().is_empty(), "implicit locks are released");
}

#[test]
fn trigger_writes_join_the_batch_and_roll_back_with_it() {
    let (db, spy) = mem();
    let fired = Arc::new(Mutex::new(0));
    let f = fired.clone();
    db.register_trigger(
        DATA,
        Arc::new(move |s, ch| {
            *f.lock().unwrap() += 1;
            // an audit record in another keyspace; also touches DATA once (must not re-fire)
            let n = s.next_sequence(b"audit")?;
            s.write(AUDIT, format!("{:06}", n).as_bytes(), format!("{}:{:?}", String::from_utf8_lossy(&ch.id), ch.new.is_some()).as_bytes())?;
            if ch.id == b"touch" {
                s.write(DATA, b"touched", b"t|x")?;
            }
            Ok(())
        }),
    );
    let mut s = db.session();
    s.begin();
    s.write(DATA, b"1", b"a|x").unwrap();
    s.write(DATA, b"touch", b"b|x").unwrap();
    assert_eq!(s.range(AUDIT, None, None, Direction::Forward, None).unwrap().len(), 0, "triggers run at commit");
    s.commit().unwrap();
    assert_eq!(*fired.lock().unwrap(), 2, "trigger-made writes do not fire triggers again");
    assert_eq!(spy.batches.lock().unwrap().len(), 1, "trigger writes are in the same batch");
    assert_eq!(s.range(AUDIT, None, None, Direction::Forward, None).unwrap().len(), 2);
    assert_eq!(s.read(DATA, b"touched").unwrap(), Some(b"t|x".to_vec()));
    assert_eq!(ids(s.index_lookup(IDX, b"x").unwrap()), vec!["1", "touch", "touched"]);
    // rollback undoes what a trigger would have written (it never ran)
    s.begin();
    s.write(DATA, b"2", b"c|x").unwrap();
    s.rollback();
    assert_eq!(s.range(AUDIT, None, None, Direction::Forward, None).unwrap().len(), 2);
}

#[test]
fn a_refusing_trigger_rolls_everything_back() {
    let (db, spy) = mem();
    db.register_trigger(
        DATA,
        Arc::new(|s, ch| {
            s.write(AUDIT, b"a", b"written before refusing")?;
            if ch.new.as_deref() == Some(b"bad|x") {
                Err(TxnError::Trigger("not allowed".into()))
            } else {
                Ok(())
            }
        }),
    );
    let mut s = db.session();
    s.begin();
    s.write(DATA, b"1", b"good|x").unwrap();
    s.write(DATA, b"2", b"bad|x").unwrap();
    let e = s.commit().unwrap_err();
    assert_eq!(e, TxnError::Trigger("not allowed".into()));
    assert!(!s.in_transaction());
    assert!(spy.batches.lock().unwrap().is_empty());
    assert_eq!(s.read(DATA, b"1").unwrap(), None);
    assert_eq!(s.read(AUDIT, b"a").unwrap(), None);
    assert!(db.locks().list().is_empty());
}

#[test]
fn sequences_are_dense_unique_and_serialised() {
    let (db, _) = mem();
    db.set_lock_timeout(Duration::from_secs(20));
    let mut hs = Vec::new();
    for _ in 0..4 {
        let db = db.clone();
        hs.push(std::thread::spawn(move || {
            let mut s = db.session();
            let mut got = Vec::new();
            for i in 0..40 {
                if i % 2 == 0 {
                    got.push(s.next_sequence(b"seq").unwrap());
                } else {
                    s.begin();
                    let a = s.next_sequence(b"seq").unwrap();
                    let b = s.next_sequence(b"seq").unwrap();
                    assert_eq!(b, a + 1);
                    s.commit().unwrap();
                    got.push(a);
                    got.push(b);
                }
            }
            got
        }));
    }
    let mut all: Vec<u64> = hs.into_iter().flat_map(|h| h.join().unwrap()).collect();
    all.sort_unstable();
    let n = all.len() as u64;
    assert_eq!(all, (1..=n).collect::<Vec<_>>(), "numbers are unique with no gaps");
}

#[test]
fn savepoints_nest_and_commit_with_the_outer_transaction() {
    let (db, spy) = mem();
    let mut s = db.session();
    assert_eq!(s.depth(), 0);
    s.begin();
    s.write(DATA, b"1", b"a|x").unwrap();
    s.begin();
    assert_eq!(s.depth(), 2);
    s.write(DATA, b"2", b"b|x").unwrap();
    assert_eq!(s.next_sequence(b"q").unwrap(), 1);
    s.begin();
    s.write(DATA, b"3", b"c|x").unwrap();
    s.delete(DATA, b"1").unwrap();
    s.rollback(); // innermost only
    assert_eq!(s.depth(), 2);
    assert_eq!(s.read(DATA, b"3").unwrap(), None);
    assert_eq!(s.read(DATA, b"1").unwrap(), Some(b"a|x".to_vec()));
    assert_eq!(ids(s.index_lookup(IDX, b"x").unwrap()), vec!["1", "2"]);
    s.commit().unwrap(); // savepoint: merged into the outer, nothing applied yet
    assert_eq!(s.depth(), 1);
    assert!(spy.batches.lock().unwrap().is_empty());
    s.begin();
    s.write(DATA, b"4", b"d|x").unwrap();
    s.rollback();
    s.commit().unwrap();
    assert_eq!(spy.batches.lock().unwrap().len(), 1);
    assert_eq!(ids(s.index_lookup(IDX, b"x").unwrap()), vec!["1", "2"]);
    assert_eq!(s.next_sequence(b"q").unwrap(), 2);
    // an inner COMMIT followed by an outer ROLLBACK undoes everything
    s.begin();
    s.begin();
    s.write(DATA, b"9", b"z|x").unwrap();
    s.commit().unwrap();
    s.rollback();
    assert_eq!(s.read(DATA, b"9").unwrap(), None);
}

#[test]
fn mandatory_locks_apply_inside_and_outside_transactions() {
    let (db, _) = mem();
    let mut a = db.session();
    let mut b = db.session();
    a.lock_record(DATA, b"r", Mode::Shared).unwrap();
    assert!(matches!(b.write(DATA, b"r", b"b|x"), Err(TxnError::Lock(LockError::Locked { .. }))));
    assert!(matches!(b.delete(DATA, b"r"), Err(TxnError::Lock(LockError::Locked { .. }))));
    assert_eq!(b.read(DATA, b"r").unwrap(), None, "nothing was written");
    // a refusal inside a transaction leaves the transaction usable
    b.begin();
    b.write(DATA, b"free", b"b|x").unwrap();
    assert!(b.write(DATA, b"r", b"b|x").is_err());
    b.commit().unwrap();
    assert!(b.read(DATA, b"free").unwrap().is_some());
    a.unlock_record(DATA, b"r");
    // the lock a transaction's write takes is held to the end of the transaction
    b.begin();
    b.write(DATA, b"r", b"b|x").unwrap();
    assert!(matches!(a.write(DATA, b"r", b"a|x"), Err(TxnError::Lock(LockError::Locked { holder })) if holder == b.id()));
    b.commit().unwrap();
    a.write(DATA, b"r", b"a|y").unwrap();
    // explicit lock taken inside a transaction: held to its end, and an unlock waits for it
    a.begin();
    a.lock_record(DATA, b"e", Mode::Update).unwrap();
    a.unlock_record(DATA, b"e");
    assert!(b.write(DATA, b"e", b"x|x").is_err());
    a.rollback();
    b.write(DATA, b"e", b"x|x").unwrap();
    // update lock wait inside a session times out with a typed error
    a.lock_record(DATA, b"w", Mode::Update).unwrap();
    assert_eq!(b.lock_record(DATA, b"w", Mode::Update), Err(TxnError::Lock(LockError::Timeout)));
}

#[test]
fn dropping_a_session_releases_its_locks_and_buffer() {
    let (db, _) = mem();
    {
        let mut a = db.session();
        a.lock_record(DATA, b"r", Mode::Update).unwrap();
        a.begin();
        a.write(DATA, b"1", b"a|x").unwrap();
        assert!(!db.locks().list().is_empty());
    }
    assert!(db.locks().list().is_empty());
    let mut b = db.session();
    assert_eq!(b.read(DATA, b"1").unwrap(), None);
    b.write(DATA, b"r", b"b|x").unwrap();
}

#[test]
fn transactions_on_the_sqlcipher_backend_survive_reopen() {
    let dir = std::env::temp_dir().join(format!("tfmd-txn-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.tfmd");
    let key = crypto::SecretKey::from_bytes(&[9; 32]);
    {
        let (db, _) = setup(Arc::new(SqlStore::create(&path, &key).unwrap()));
        let mut s = db.session();
        s.begin();
        s.write(DATA, b"1", b"ann|paris").unwrap();
        s.write(DATA, b"2", b"bob|rome").unwrap();
        assert_eq!(s.next_sequence(b"inv").unwrap(), 1);
        s.commit().unwrap();
        s.begin();
        s.write(DATA, b"3", b"cy|paris").unwrap();
        s.rollback();
    }
    {
        let (db, _) = setup(Arc::new(SqlStore::open(&path, Some(&key)).unwrap()));
        let mut s = db.session();
        assert_eq!(ids(s.index_lookup(IDX, b"paris").unwrap()), vec!["1"]);
        assert_eq!(s.read(DATA, b"2").unwrap(), Some(b"bob|rome".to_vec()));
        assert_eq!(s.next_sequence(b"inv").unwrap(), 2);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_programs_own_lock_waits_the_block_wait_inside_and_not_at_all_outside() {
    let (db, _) = mem();
    db.set_lock_timeout(Duration::from_secs(10));
    let mut a = db.session();
    let mut b = db.session();
    a.lock_record(DATA, b"r", Mode::Update).unwrap();
    // outside a block: refused at once, not after the 10 s wait
    let t = std::time::Instant::now();
    let r = b.lock_record_waiting(DATA, b"r", Mode::Update);
    assert!(matches!(r, Err(TxnError::Lock(LockError::Locked { .. }))), "{r:?}");
    assert!(t.elapsed() < Duration::from_secs(1), "waited {:?}", t.elapsed());
    // inside a block: waits the block wait (400 ms here), then times out
    db.set_lock_timeout(Duration::from_millis(400));
    b.begin();
    let t = std::time::Instant::now();
    assert_eq!(b.lock_record_waiting(DATA, b"r", Mode::Update), Err(TxnError::Lock(LockError::Timeout)));
    assert!(t.elapsed() >= Duration::from_millis(300), "waited {:?}", t.elapsed());
    b.rollback();
}

#[test]
fn the_lock_a_write_takes_in_a_block_is_held_until_the_block_ends() {
    let (db, _) = mem();
    let mut a = db.session();
    let mut b = db.session();
    b.begin();
    b.lock_record_waiting(DATA, b"r", Mode::Update).unwrap();
    assert!(matches!(a.write(DATA, b"r", b"a|x"), Err(TxnError::Lock(LockError::Locked { .. }))));
    b.commit().unwrap();
    a.write(DATA, b"r", b"a|x").unwrap();
    // a lock already held is not taken twice
    b.begin();
    b.lock_record(DATA, b"s", Mode::Update).unwrap();
    b.lock_record_waiting(DATA, b"s", Mode::Update).unwrap();
    b.rollback();
    a.write(DATA, b"s", b"a|x").unwrap();
}

#[test]
fn df74_a_session_reads_nothing_until_it_is_given_a_predicate() {
    let (db, _) = mem();
    let mut s = db.session();
    // R1: closed by default - no predicate, nothing readable, for the texts and for a write's refs
    assert!(!s.may_read("ORDERS") && !s.write_may_read("ORDERS"));
    s.set_readable(Some(Arc::new(|f: &str| f == "ORDERS")));
    assert!(s.may_read("ORDERS") && !s.may_read("CUSTOMERS") && s.write_may_read("ORDERS") && !s.write_may_read("CUSTOMERS"));
    // the write's own access (a definer's frame) is separate from the principal's texts
    s.set_write_access(Some(txn::all_readable()));
    assert!(s.write_may_read("CUSTOMERS") && !s.may_read("CUSTOMERS"));
    // saving and putting back (a nested run)
    let (r, w) = (s.readable(), s.write_access());
    s.set_readable(None);
    assert!(!s.may_read("ORDERS") && !s.write_may_read("ORDERS") && s.write_access().is_none());
    s.set_readable(r);
    s.set_write_access(w);
    assert!(s.may_read("ORDERS") && s.write_may_read("CUSTOMERS"));
    // the operator's opt-in reads everything
    s.set_readable(Some(txn::all_readable()));
    assert!(s.may_read("ANY") && s.write_may_read("ANY"));
}
