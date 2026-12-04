// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! A `.tgz` read in place: gzip through the vendored `miniz_oxide`, and a small tar reader (512-byte headers) of our own.

use std::collections::HashMap;

/// The members of one tarball, by name, with their bytes.
pub struct Archive {
    data: Vec<u8>,
    /// name -> (offset, length) in `data`
    index: HashMap<String, (usize, usize)>,
}

fn gunzip(gz: &[u8]) -> Result<Vec<u8>, String> {
    if gz.len() < 18 || gz[0] != 0x1f || gz[1] != 0x8b || gz[2] != 8 {
        return Err("not a gzip file".to_string());
    }
    let flags = gz[3];
    let mut i = 10;
    if flags & 4 != 0 {
        let n = u16::from_le_bytes([gz[i], gz[i + 1]]) as usize;
        i += 2 + n;
    }
    for bit in [8u8, 16] {
        if flags & bit != 0 {
            while *gz.get(i).ok_or("gzip header cut short")? != 0 {
                i += 1;
            }
            i += 1;
        }
    }
    if flags & 2 != 0 {
        i += 2;
    }
    let body = gz.get(i..gz.len() - 8).ok_or("gzip body cut short")?;
    let out = miniz_oxide::inflate::decompress_to_vec(body).map_err(|e| format!("inflate failed: {e:?}"))?;
    let want = u32::from_le_bytes([gz[gz.len() - 4], gz[gz.len() - 3], gz[gz.len() - 2], gz[gz.len() - 1]]);
    if out.len() as u32 != want {
        return Err("gzip length does not match".to_string());
    }
    Ok(out)
}

fn octal(b: &[u8]) -> Result<usize, String> {
    let s: String = b.iter().take_while(|&&c| c != 0 && c != b' ').map(|&c| c as char).collect();
    if s.is_empty() {
        return Ok(0);
    }
    usize::from_str_radix(s.trim(), 8).map_err(|_| "bad tar size".to_string())
}

fn cstr(b: &[u8]) -> String {
    String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]).into_owned()
}

impl Archive {
    pub fn from_tgz(gz: &[u8]) -> Result<Archive, String> {
        let data = gunzip(gz)?;
        let mut index = HashMap::new();
        let mut pos = 0;
        let mut next_name: Option<String> = None;
        while pos + 512 <= data.len() {
            let h = &data[pos..pos + 512];
            if h.iter().all(|&c| c == 0) {
                break;
            }
            let size = octal(&h[124..136])?;
            let kind = h[156];
            let start = pos + 512;
            let body = data.get(start..start + size).ok_or("tar entry cut short")?;
            match kind {
                b'x' => {
                    // pax extended header: "LEN key=value\n" records
                    let text = String::from_utf8_lossy(body);
                    for rec in text.split('\n') {
                        if let Some((_, kv)) = rec.split_once(' ') {
                            if let Some(p) = kv.strip_prefix("path=") {
                                next_name = Some(p.to_string());
                            }
                        }
                    }
                }
                b'g' => {}
                b'L' => next_name = Some(cstr(body)),
                b'0' | 0 => {
                    let name = match next_name.take() {
                        Some(n) => n,
                        None => {
                            let prefix = cstr(&h[345..500]);
                            let n = cstr(&h[..100]);
                            if prefix.is_empty() {
                                n
                            } else {
                                format!("{prefix}/{n}")
                            }
                        }
                    };
                    index.insert(name, (start, size));
                }
                _ => {
                    next_name = None;
                }
            }
            pos = start + size.div_ceil(512) * 512;
        }
        Ok(Archive { data, index })
    }

    /// The bytes of a member (`package/...`), if there.
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.index.get(name).map(|&(o, l)| &self.data[o..o + l])
    }

    pub fn has(&self, name: &str) -> bool {
        self.index.contains_key(name)
    }

    /// The names of the members that start with `prefix`.
    pub fn names_under<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.index.keys().map(|s| s.as_str()).filter(move |n| n.starts_with(prefix))
    }
}
