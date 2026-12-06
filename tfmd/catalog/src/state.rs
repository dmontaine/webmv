// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The catalog as loaded: the files of the database (the `file/1` records in the `FILES`
//! keyspace, which `wmv conv` and the catalog commands write) with their optional descriptions,
//! the reverse relationship names, and the time zone.

use crate::computed::Built;
use crate::model::{FieldDef, FileDef, IndexState};
use crate::value::{self, FieldType};
use crypto::SecretKey;
use record::enc::FieldRing;
use std::collections::BTreeMap;
use std::sync::Arc;
use store::{ks, Keyspace};

/// Gives the keys of one encrypted field across key generations: `(the file's id, the field's key id)` -> a `FieldRing` (the generation in use
/// and the older ones kept for reading). A process that holds the database's keys installs it (`db` does, from the key file's field root slots
/// and the database's id); without it an index on an encrypted field cannot be kept, so writes to such a file are refused.
#[derive(Clone, Default)]
pub struct FieldKeys(pub Option<Arc<dyn Fn(&str, u32) -> FieldRing + Send + Sync>>);

impl std::fmt::Debug for FieldKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() { "FieldKeys(installed)" } else { "FieldKeys(none)" })
    }
}

/// What an index on an encrypted field needs: the keys that open the field's values (every generation the database may read), and for each
/// of those generations the key of the keyed hash that is what the index holds.
#[derive(Clone, Debug)]
pub struct BlindKeys {
    pub open: FieldRing,
    /// `(generation, blind hash key)` for each generation of `open` that may be read, the one in use first.
    pub hashes: Vec<(u32, SecretKey)>,
}

impl BlindKeys {
    /// The blind keys of a ring: one hash key per generation the ring may read.
    pub fn new(open: FieldRing) -> BlindKeys {
        let hashes = open.generations().into_iter().filter_map(|g| open.key_for(g).map(|k| (g, blind_hash_key(k)))).collect();
        BlindKeys { open, hashes }
    }

    /// The blind keys of a database that has only generation 1 (what the storage move and its verification use).
    pub fn gen1(key: SecretKey) -> BlindKeys {
        BlindKeys::new(FieldRing::single(1, key))
    }

    /// The hash key of generation `gen`.
    pub fn hash_for(&self, gen: u32) -> Option<&SecretKey> {
        self.hashes.iter().find(|(g, _)| *g == gen).map(|(_, k)| k)
    }
}

pub const SECTION_BLIND: u8 = 3;
/// The section byte of a blind entry of generation 2 or more: `[4] || u32 BE G || H_G` (key-rotation-names.md section 15 item 2).
pub const SECTION_BLIND_GEN: u8 = 4;

/// The key of the blind index of an encrypted field, derived from the field's key.
pub fn blind_hash_key(field_key: &SecretKey) -> SecretKey {
    // historical identifier (the project was "tfmd"); kept: changing it would make existing data unreadable
    SecretKey::from_bytes(&crypto::keyed_hash(field_key, b"tfmd blind index v1"))
}

/// The index entry of a value (given as its typed key) in a blind index of generation 1: one section byte
/// then the keyed BLAKE2b-256 of the key.
pub fn blind_entry(hash: &SecretKey, typed_key: &[u8]) -> Vec<u8> {
    let mut input = vec![1u8];
    input.extend_from_slice(typed_key);
    let mut e = vec![SECTION_BLIND];
    e.extend_from_slice(&crypto::keyed_hash(hash, &input));
    e
}

/// The entry of a value of key generation `gen`: generation 1 is `[3] || H`, generation 2 and more `[4] || u32 BE gen || H_gen` (`hash` is
/// generation `gen`'s hash key).  An entry is always of the generation of the VALUE it was computed from.
pub fn blind_entry_gen(gen: u32, hash: &SecretKey, typed_key: &[u8]) -> Vec<u8> {
    if gen <= 1 {
        return blind_entry(hash, typed_key);
    }
    let mut input = vec![1u8];
    input.extend_from_slice(typed_key);
    let mut e = vec![SECTION_BLIND_GEN];
    e.extend_from_slice(&gen.to_be_bytes());
    e.extend_from_slice(&crypto::keyed_hash(hash, &input));
    e
}

/// Every entry a lookup of `typed_key` must try: one per generation the database may read (the union of the generations while a re-seal
/// is running; just the current one afterwards).
pub fn blind_entries(bk: &BlindKeys, typed_key: &[u8]) -> Vec<Vec<u8>> {
    bk.hashes.iter().map(|(g, h)| blind_entry_gen(*g, h, typed_key)).collect()
}

/// The format of the text indexes.  Absent or 1: text keys were the bytes of the text (code point
/// order).  2: text keys are SORTKEYs (the Unicode collation).  A database whose format is below
/// `INDEX_FORMAT` has its text indexes rebuilt when it is opened.  Kept, with the count of catalog
/// changes (another process that changed the catalog is noticed by comparing it), in the one record
/// of `CATALOG_STATE` (`settings::state::CatalogState`).
pub const INDEX_FORMAT: u64 = 2;

/// The catalog's own counters as the store holds them (zero changes and no index format when the
/// database never recorded any).  A record that does not read is an error, never zero.
pub fn read_counters(r: &dyn store::Rd) -> Result<settings::state::CatalogState, store::Error> {
    match r.get(ks::CATALOG_STATE, settings::state::CATALOG_KEY)? {
        None => Ok(settings::state::CatalogState::default()),
        Some(v) => settings::state::decode_catalog(&v).ok_or_else(|| store::Error::Corrupt("the catalog's state record does not read".into())),
    }
}

/// The stored index format (1 when none was ever written).
pub fn read_index_format(r: &dyn store::Rd) -> Result<u64, store::Error> {
    Ok(read_counters(r)?.index_format.unwrap_or(1))
}

/// The database's time zone setting: its override in the database's settings record, else UTC.  A
/// record that does not read is an error (a setting is never silently the delivered one).
pub fn read_time_zone(r: &dyn store::Rd) -> Result<oslayer::tz::Zone, store::Error> {
    let o = read_overrides(r)?;
    let def = settings::find("time_zone").expect("in the registry");
    let text = o.value(def);
    Ok(text.as_text().and_then(oslayer::tz::Zone::parse).unwrap_or_default())
}

/// The database's settings record (empty when it has none).
pub fn read_overrides(r: &dyn store::Rd) -> Result<settings::Overrides, store::Error> {
    match r.get(ks::DB_SETTINGS, settings::KEY)? {
        None => Ok(settings::Overrides::new()),
        Some(v) => settings::Overrides::decode(settings::Scope::Database, &v).map_err(store::Error::Corrupt),
    }
}

/// True for the field types whose index keys are text collation keys.
pub fn is_text_keyed(ty: &FieldType) -> bool {
    matches!(ty, FieldType::Text | FieldType::Ref | FieldType::Auto)
}

/// The version counter as the store holds it (0 when no change was ever made).
pub fn read_version(r: &dyn store::Rd) -> Result<u64, store::Error> {
    Ok(read_counters(r)?.version)
}

/// What a file is, apart from its fields: its name, the keyspace its records live in, whether
/// it is sensitive, and the positions stored as ciphertext (the head of its `file/1` record).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRow {
    pub name: String,
    pub ks: Keyspace,
    /// The file's id: 32 hex digits, random, never reused and never changed (a rename keeps it).
    /// Every key of the file's encrypted fields derives from it, and every sealed value is bound
    /// to it.  Empty only in a record written before the key stage.
    pub id: String,
    pub sensitive: bool,
    /// Field positions stored as ciphertext.
    pub encrypted: Vec<u32>,
    /// For each encrypted position, the id its key and its sealed values are bound to: the id of
    /// the field that was there when the position became encrypted (`key_fid`); a position no
    /// field described then has `LOOSE_KEY_FID + position` and keeps it when a field is defined there.
    pub key_fids: BTreeMap<u32, u32>,
}

/// The key id of an encrypted position that no field described when it became encrypted: above
/// every field id (`MAX_FIELD_ID`), so it never meets one.
pub const LOOSE_KEY_FID: u32 = 0x1_0000;

/// A new file id: 128 random bits as 32 hex digits.
pub fn new_file_id() -> String {
    crypto::to_hex(&crypto::random_bytes(16))
}

impl FileRow {
    pub fn new(name: &str, ks: Keyspace) -> FileRow {
        FileRow { name: name.to_string(), ks, id: new_file_id(), sensitive: false, encrypted: Vec::new(), key_fids: BTreeMap::new() }
    }

    /// The id the key of the encrypted field at `pos` and its sealed values are bound to.
    pub fn key_fid(&self, pos: u32) -> u32 {
        self.key_fids.get(&pos).copied().unwrap_or(LOOSE_KEY_FID + pos)
    }

    /// Makes `pos` encrypted with key id `kfid` (an encrypted position stays so, and keeps its key id).
    pub fn add_encrypted(&mut self, pos: u32, kfid: u32) {
        if !self.encrypted.contains(&pos) {
            self.encrypted.push(pos);
            self.encrypted.sort_unstable();
            self.set_key_fid(pos, kfid);
        }
    }

    /// Records the key id of `pos` (nothing is kept for the loose default).
    pub fn set_key_fid(&mut self, pos: u32, kfid: u32) {
        if kfid == LOOSE_KEY_FID + pos {
            self.key_fids.remove(&pos);
        } else {
            self.key_fids.insert(pos, kfid);
        }
    }
}

#[derive(Debug, Clone)]
pub struct FileMeta {
    pub row: FileRow,
    pub def: Option<FileDef>,
}

impl FileMeta {
    pub fn is_encrypted(&self, pos: u32) -> bool {
        self.row.encrypted.contains(&pos)
    }
}

/// One relationship seen from its target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rev {
    pub name: String,
    /// The file that holds the ref field.
    pub file: String,
    pub field_id: u32,
}

/// Everything the catalog knows, frozen at one moment.
#[derive(Debug, Clone, Default)]
pub struct State {
    pub files: BTreeMap<String, FileMeta>,
    /// Target file name -> the relationships that point at it.
    pub reverse: BTreeMap<String, Vec<Rev>>,
    pub tz: oslayer::tz::Zone,
    /// The number of catalog changes made when this was loaded.
    pub version: u64,
    /// Computed fields, ready to compile and run: `(file, field id)`.
    pub built: BTreeMap<(String, u32), Result<Arc<Built>, String>>,
    pub keys: FieldKeys,
    /// The scope of the catalog this was loaded for (see `Catalog::scope`).
    pub scope: u64,
    /// A digest of the `file/1` records this was loaded from (`filerec::digest`).
    pub files_digest: [u8; 32],
    /// The same-key sets (`samekey`), by name.
    pub same_key: BTreeMap<String, crate::samekey::SkSet>,
    /// Keyspace -> file name, made on first use by `file_by_ks`.
    by_ks: std::sync::OnceLock<BTreeMap<Keyspace, String>>,
}

/// The index of a field: where it lives, what it indexes and how.
#[derive(Debug, Clone)]
pub struct IndexSpec {
    pub field_id: u32,
    pub pos: u32,
    pub ty: FieldType,
    pub shape: crate::model::Shape,
    pub ci: bool,
    /// The field is a natural-order text field: the index holds natural keys.
    pub natural: bool,
    pub ks: Keyspace,
    pub state: IndexState,
    /// The field is stored as ciphertext: the index is a blind (keyed-hash) index.
    pub encrypted: bool,
    /// The keys of a blind index (None when this process holds no keys).
    pub blind: Option<BlindKeys>,
    /// What an encrypted field's values are bound to: the file's id and the field's key id.
    pub file_id: String,
    pub key_fid: u32,
}

/// The most keyspaces a file may have: the keyspace of an index holds the file's number in 15
/// bits (the file allocator refuses to go past it).
pub const MAX_FILE_KS: Keyspace = limits::MAX_FILE_NUMBER;
/// The greatest field id: the keyspace of an index holds it in 16 bits.  (Format 1 held it in 11,
/// so a field id above 2047 shared an index keyspace with another one.)
pub const MAX_FIELD_ID: u32 = limits::MAX_FIELD_ID;

/// The keyspace of the index of field `field_id` of the file stored in `file_ks`: above every
/// keyspace the API hands out to files.
pub fn index_ks(file_ks: Keyspace, field_id: u32) -> Keyspace {
    0x8000_0000 | ((file_ks & MAX_FILE_KS) << 16) | (field_id & MAX_FIELD_ID)
}

impl State {
    pub fn load(r: &dyn store::Rd) -> Result<State, store::Error> {
        let mut st = State::default();
        for (row, def) in crate::filerec::list(r)? {
            st.files.insert(row.name.clone(), FileMeta { row, def });
        }
        st.files_digest = crate::filerec::digest(r)?;
        st.same_key = crate::samekey::list(r)?;
        st.tz = read_time_zone(r)?;
        st.version = read_version(r)?;
        st.rebuild_reverse();
        st.rebuild_built();
        Ok(st)
    }

    /// Prepares every computed field's expression (names resolved, the BASIC function written).
    pub fn rebuild_built(&mut self) {
        self.built.clear();
        let cat = crate::computed::schema(self, None);
        for (fname, m) in &self.files {
            let Some(d) = &m.def else { continue };
            for f in d.fields.iter().filter(|f| f.computed.is_some()) {
                let c = f.computed.as_ref().expect("computed");
                // (saved, so checked when it was saved: its calls are held to the safe functions when it runs)
                self.built.insert((fname.clone(), f.id), crate::computed::build(&cat, d, f, &c.expr, &m.row.encrypted, None).map(Arc::new));
            }
        }
    }

    /// The built expression of a computed field.
    pub fn built(&self, file: &str, field_id: u32) -> Option<Result<Arc<Built>, String>> {
        self.built.get(&(file.to_string(), field_id)).cloned()
    }

    pub fn rebuild_reverse(&mut self) {
        self.reverse.clear();
        for (fname, m) in &self.files {
            let Some(d) = &m.def else { continue };
            for f in &d.fields {
                if let Some(r) = &f.refspec {
                    self.reverse.entry(r.file.clone()).or_default().push(Rev { name: r.reverse.clone(), file: fname.clone(), field_id: f.id });
                }
            }
        }
    }

    /// The file named `name`: the exact name, else the one file that matches ignoring case.
    pub fn file(&self, name: &str) -> Result<Option<&FileMeta>, Vec<String>> {
        if let Some(m) = self.files.get(name) {
            return Ok(Some(m));
        }
        let hits: Vec<&FileMeta> = self.files.values().filter(|m| m.row.name.eq_ignore_ascii_case(name)).collect();
        match hits.len() {
            0 => Ok(None),
            1 => Ok(Some(hits[0])),
            _ => Err(hits.iter().map(|m| m.row.name.clone()).collect()),
        }
    }

    /// The file whose records live in keyspace `k`: a map lookup (the map is made on the first call; a state is not changed once it
    /// is installed - the commit trigger asks for every record it judges).
    pub fn file_by_ks(&self, k: Keyspace) -> Option<&FileMeta> {
        let map = self.by_ks.get_or_init(|| self.files.iter().map(|(n, m)| (m.row.ks, n.clone())).collect());
        self.files.get(map.get(&k)?)
    }

    pub fn reverse_of(&self, file: &str) -> &[Rev] {
        self.reverse.get(file).map(|v| v.as_slice()).unwrap_or(&[])
    }

    pub fn reverse_named(&self, file: &str, name: &str) -> Option<&Rev> {
        self.reverse_of(file).iter().find(|r| r.name.eq_ignore_ascii_case(name))
    }

    pub fn field_of(&self, file: &str, field_id: u32) -> Option<&FieldDef> {
        self.files.get(file)?.def.as_ref()?.field_by_id(field_id)
    }

    /// The indexes of a file as they stand (declared and automatic ones in the definition).
    pub fn index_specs(&self, file: &str) -> Vec<IndexSpec> {
        let Some(m) = self.files.get(file) else { return Vec::new() };
        let Some(d) = &m.def else { return Vec::new() };
        d.indexes
            .iter()
            .filter_map(|(id, st)| {
                let f = d.field_by_id(*id)?;
                let encrypted = m.is_encrypted(f.pos);
                let key_fid = m.row.key_fid(f.pos);
                let blind = if encrypted {
                    self.keys.0.as_ref().map(|k| BlindKeys::new(k(&m.row.id, key_fid)))
                } else {
                    None
                };
                Some(IndexSpec { field_id: f.id, pos: f.pos, ty: f.ty.clone(), shape: f.shape, ci: f.ci, natural: f.natural, ks: index_ks(m.row.ks, f.id), state: *st, encrypted, blind, file_id: m.row.id.clone(), key_fid })
            })
            .collect()
    }

    /// The ready index of a field, if it has one.
    pub fn ready_index(&self, file: &str, field_id: u32) -> Option<IndexSpec> {
        self.index_specs(file).into_iter().find(|s| s.field_id == field_id && s.state == IndexState::Ready)
    }
}

/// The index entries (the value part of the key) one record gives one index: one per leaf
/// value; invalid values in their own section; empty values not indexed.
pub fn index_values(spec: &IndexSpec, data: &[u8]) -> Vec<Vec<u8>> {
    index_values_for(spec, &[], data)
}

/// As `index_values`, for the record `id`: a blind index opens the encrypted field (the record
/// id is part of what the ciphertext is bound to) and holds the keyed hash of each value.
pub fn index_values_for(spec: &IndexSpec, id: &[u8], data: &[u8]) -> Vec<Vec<u8>> {
    index_values_try(spec, id, data).unwrap_or_default()
}

/// As `index_values_for`, but a value of an encrypted field that does not open is an ERROR, not an empty answer: a write path (the catalog's
/// trigger at commit, the re-seal, the verification scan) must never keep an index quietly short of an entry (key-rotation-names.md s15 item 2).
/// A field with no value, and an index whose keys this process does not hold, give no entries and no error.
pub fn index_values_try(spec: &IndexSpec, id: &[u8], data: &[u8]) -> Result<Vec<Vec<u8>>, record::enc::FieldError> {
    let stored = crate::rec::field_slice(data, spec.pos);
    let plain: Vec<u8>;
    let mut value_gen = 1u32;
    let field: &[u8] = if spec.encrypted {
        let Some(k) = &spec.blind else { return Ok(Vec::new()) };
        if stored.is_empty() {
            return Ok(Vec::new());
        }
        value_gen = record::enc::value_generation(stored).unwrap_or(1);
        plain = record::enc::open_value(&k.open, record::enc::Bound { file_id: &spec.file_id, fid: spec.key_fid }, id, stored)?;
        &plain
    } else {
        stored
    };
    let mut out: Vec<Vec<u8>> = Vec::new();
    if spec.encrypted {
        // the entry is of the generation of the VALUE it was computed from
        let hk = spec.blind.as_ref().and_then(|b| b.hash_for(value_gen)).ok_or(record::enc::FieldError::Retired(value_gen))?;
        for (_, _, leaf) in crate::rec::leaves(field, spec.shape) {
            if let Some(k) = spec.ty.key_n(&leaf, spec.ci, spec.natural) {
                let e = blind_entry_gen(value_gen, hk, &k);
                if !out.contains(&e) {
                    out.push(e);
                }
            }
        }
        return Ok(out);
    }
    for (_, _, leaf) in crate::rec::leaves(field, spec.shape) {
        let e = match spec.ty.key_n(&leaf, spec.ci, spec.natural) {
            Some(k) => value::valid_entry(&k),
            None => value::invalid_entry(&leaf),
        };
        if !out.contains(&e) {
            out.push(e);
        }
    }
    Ok(out)
}

/// Splits an index key into its value part and the record id.
pub fn decode_index_key(key: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut value = Vec::new();
    let mut i = 0;
    while i < key.len() {
        if key[i] == 0 {
            match key.get(i + 1) {
                Some(0xFF) => {
                    value.push(0);
                    i += 2;
                }
                Some(1) => return Some((value, key[i + 2..].to_vec())),
                _ => return None,
            }
        } else {
            value.push(key[i]);
            i += 1;
        }
    }
    None
}
