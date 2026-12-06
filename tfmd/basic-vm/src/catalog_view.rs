// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The VM's view of the real `catalog` crate: a file's keyspace and its fields' stored types by position.

use crate::value::*;

impl CatalogView for catalog::Catalog {
    fn names(&self) -> Vec<String> {
        self.state().files.values().map(|m| m.row.name.clone()).collect()
    }

    fn file(&self, name: &str) -> Option<FileInfo> {
        let st = self.state();
        let m = st.file(name).ok().flatten()?;
        let mut fields: Vec<FieldInfo> = Vec::new();
        let mut shapes: Vec<FieldShape> = Vec::new();
        // an encrypted position no field describes still counts: the field list reaches the file's last encrypted position (DF-7)
        let enc_max = m.row.encrypted.iter().map(|p| *p as usize).max().unwrap_or(0);
        if m.def.is_some() || enc_max > 0 {
            let max = m.def.as_ref().map(|d| d.fields.iter().map(|f| f.pos as usize).max().unwrap_or(0)).unwrap_or(0).max(enc_max);
            fields =(1..=max).map(|p| FieldInfo { name: format!("F{}", p), ty: FieldType::Text, checked: false }).collect();
            shapes = vec![FieldShape::default(); max];
            for f in m.def.iter().flat_map(|d| d.fields.iter()) {
                if f.pos >= 1 {
                    shapes[f.pos as usize - 1] = FieldShape {
                        list: f.shape != catalog::model::Shape::Single,
                        group: f.group.clone(),
                        refto: f.refspec.as_ref().map(|r| r.file.clone()),
                    };
                }
            }
            for f in m.def.iter().flat_map(|d| d.fields.iter()) {
                let ty = match &f.ty {
                    catalog::FieldType::Date => FieldType::Date,
                    catalog::FieldType::Time => FieldType::Time,
                    catalog::FieldType::DateTime => FieldType::DateTime,
                    catalog::FieldType::Number(Some(s)) => FieldType::Number { scale: *s },
                    _ => FieldType::Text,
                };
                if f.pos >= 1 {
                    fields[f.pos as usize - 1] = FieldInfo { name: f.name.clone(), ty, checked: f.checked };
                }
            }
        }
        let mut computed = Vec::new();
        if let Some(def) = &m.def {
            for f in def.fields.iter().filter(|f| f.is_virtual()) {
                let ty = match &f.ty {
                    catalog::FieldType::Date => FieldType::Date,
                    catalog::FieldType::Time => FieldType::Time,
                    catalog::FieldType::DateTime => FieldType::DateTime,
                    catalog::FieldType::Number(Some(s)) => FieldType::Number { scale: *s },
                    _ => FieldType::Text,
                };
                computed.push((f.name.clone(), f.group.clone(), ty));
            }
        }
        let mut folds: Vec<u8> = vec![0; fields.len()];
        if let Some(def) = &m.def {
            for f in &def.fields {
                // only a text field compares by a collation of its own (a case-blind or natural one)
                if f.pos >= 1 && (f.pos as usize) <= folds.len() && matches!(f.ty, catalog::FieldType::Text) {
                    folds[f.pos as usize - 1] = u8::from(f.ci) | (u8::from(f.natural) << 1);
                }
            }
        }
        // a number field the catalog shows as money: a fixed code, or the position of the single-valued text field that holds it
        // (a currency field in a group is a list, which a single value of the record cannot resolve: it shows as a plain number here)
        let mut money: Vec<Option<MoneySpec>> = vec![None; fields.len()];
        if let Some(def) = &m.def {
            let n = money.len();
            for f in def.fields.iter().filter(|f| f.pos >= 1 && !f.is_virtual() && (f.pos as usize) <= n) {
                if let Some(c) = &f.currency {
                    money[f.pos as usize - 1] = Some(MoneySpec { code: Some(c.clone()), from: None, row_from: None });
                } else if let Some(cf) = f.currency_field.as_deref().and_then(|n| def.field(n)).filter(|g| g.pos >= 1 && !g.is_virtual()) {
                    // an encrypted currency field is not read here (no oracle on its content): the amount is the plain number (section 9)
                    let readable = !m.is_encrypted(cf.pos);
                    let same_group = f.group.is_some() && cf.group.as_deref().zip(f.group.as_deref()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b));
                    if same_group {
                        money[f.pos as usize - 1] = Some(MoneySpec { code: None, from: None, row_from: if readable { Some(cf.pos as usize - 1) } else { None } });
                    } else if cf.shape == catalog::model::Shape::Single && cf.group.is_none() {
                        money[f.pos as usize - 1] = Some(MoneySpec { code: None, from: if readable { Some(cf.pos as usize - 1) } else { None }, row_from: None });
                    }
                }
            }
        }
        let nfields = fields.len();
        let mut encrypted: Vec<bool> = vec![false; nfields];
        // from the file's own encrypted positions, with or without a field there (DF-7)
        for p in m.row.encrypted.iter().filter(|p| **p >= 1 && (**p as usize) <= nfields) {
            encrypted[*p as usize - 1] = true;
        }
        Some(FileInfo { name: m.row.name.clone(), keyspace: m.row.ks, fields, shapes, computed, folds, money, encrypted, file_id: m.row.id.clone() })
    }

    fn generation(&self) -> u64 {
        catalog::Catalog::generation(self)
    }

    fn partner_ref(&self, file: &str, name: &str, id: &str, record: &str) -> Option<Result<PartnerRef, String>> {
        let st = self.state();
        let m = st.file(file).ok().flatten()?;
        let Some(r) = st.same_key_reach(&m.row.name, name) else {
            let names: Vec<String> = st.same_key_reaches(&m.row.name).into_iter().map(|r| r.name).collect();
            let hint = if names.is_empty() { format!("{} belongs to no same-key set", m.row.name) } else { format!("its members are {}", names.join(", ")) };
            return Some(Err(format!("{} has no same-key member {} ({})", m.row.name, name, hint)));
        };
        let Some(target) = self.file(&r.file) else { return Some(Err(format!("there is no file {}", r.file))) };
        // the key the two share: this record's id, or the value of its joining field
        let key = match r.from_by {
            None => id.to_string(),
            Some(fid) => match m.def.as_ref().and_then(|d| d.field_by_id(fid)) {
                Some(f) => String::from_utf8_lossy(catalog::rec::field_slice(record.as_bytes(), f.pos)).into_owned(),
                None => return Some(Err(format!("the joining field of {} is gone", m.row.name))),
            },
        };
        let index = match r.by {
            None => None,
            Some(fid) => {
                let f = st.field_of(&r.file, fid)?;
                let Some(spec) = st.ready_index(&r.file, fid) else { return Some(Err(format!("the index of {}.{} is not ready", r.file, f.name))) };
                f.key(&key).map(|k| (spec.ks, catalog::value::valid_entry(&k)))
            }
        };
        Some(Ok(PartnerRef { file: target, key, by_id: r.by.is_none(), index }))
    }

    fn computed_unreadable(&self, file: &str, name: &str, readable: &dyn Fn(&str) -> bool) -> Option<(String, String)> {
        let st = self.state();
        let m = st.file(file).ok().flatten()?;
        let f = m.def.as_ref()?.field(name).filter(|f| f.is_virtual())?;
        catalog::computed::first_unreadable(&st, &m.row.name, f, readable)
    }

    fn computed_member(&self, file: &str, id: &str, record: &str, name: &str) -> Option<Result<(String, bool), String>> {
        let st = self.state();
        let m = st.file(file).ok().flatten()?;
        let f = m.def.as_ref()?.field(name).filter(|f| f.is_virtual())?;
        Some(catalog::computed::compute_answer(&st, &m.row.name, f, id.as_bytes(), record.as_bytes(), std::time::Duration::from_secs(5), 0).map(|a| (a.text, a.invalid)))
    }
}
